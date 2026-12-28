//! Edits to an image: what they look like, how they are written into the
//! pixels, and the history that undoes them.
//!
//! An edit is recorded in the coordinates the image had when it was made and
//! they are replayed in order, so a later crop or rotation never has to move an
//! earlier stroke.

use cosmic_text::{Attrs, Buffer, FontSystem, Metrics, Shaping, Style, SwashCache, Weight};
use image::{RgbaImage, imageops};
use tiny_skia::{FillRule, LineCap, LineJoin, Paint, PathBuilder, Pixmap, Stroke, Transform};

const HIGHLIGHT_ALPHA: f32 = 0.35;
const LINE_HEIGHT: f32 = 1.2;

/// A position in image pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

pub const fn point(x: f32, y: f32) -> Point {
    Point { x, y }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    Rectangle,
    Block,
    Ellipse,
    Arrow,
    Line,
    Star,
    Polygon,
}

impl Shape {
    pub const ALL: [Self; 7] = [
        Self::Rectangle,
        Self::Block,
        Self::Ellipse,
        Self::Arrow,
        Self::Line,
        Self::Star,
        Self::Polygon,
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Brush {
    Pen,
    Highlighter,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    RotateLeft,
    RotateRight,
    Crop {
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    },
    Stroke {
        brush: Brush,
        points: Vec<Point>,
        color: [u8; 4],
        width: f32,
    },
    Shape {
        shape: Shape,
        start: Point,
        end: Point,
        color: [u8; 4],
        width: f32,
    },
    Text {
        at: Point,
        content: String,
        color: [u8; 4],
        size: f32,
        bold: bool,
        italic: bool,
    },
}

/// One piece of a drawing. The preview on screen and the saved pixels are both
/// drawn from these, so they cannot disagree.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub points: Vec<Point>,
    pub closed: bool,
    pub fill: bool,
}

/// Points on the ellipse inside `start`..`end`, `count` of them, alternating
/// between the full radius and `inner` of it.
fn around(start: Point, end: Point, count: usize, inner: f32) -> Vec<Point> {
    let (cx, cy) = ((start.x + end.x) / 2.0, (start.y + end.y) / 2.0);
    let (rx, ry) = ((end.x - start.x).abs() / 2.0, (end.y - start.y).abs() / 2.0);
    (0..count)
        .map(|i| {
            let angle =
                -std::f32::consts::FRAC_PI_2 + std::f32::consts::TAU * i as f32 / count as f32;
            let scale = if i % 2 == 1 { inner } else { 1.0 };
            point(cx + rx * scale * angle.cos(), cy + ry * scale * angle.sin())
        })
        .collect()
}

pub fn outline(shape: Shape, start: Point, end: Point, width: f32) -> Vec<Path> {
    let rectangle = || {
        let (left, right) = (start.x.min(end.x), start.x.max(end.x));
        let (top, bottom) = (start.y.min(end.y), start.y.max(end.y));
        vec![
            point(left, top),
            point(right, top),
            point(right, bottom),
            point(left, bottom),
        ]
    };
    let path = |points, closed, fill| {
        vec![Path {
            points,
            closed,
            fill,
        }]
    };
    match shape {
        Shape::Rectangle => path(rectangle(), true, false),
        Shape::Block => path(rectangle(), true, true),
        Shape::Ellipse => path(around(start, end, 64, 1.0), true, false),
        Shape::Line => path(vec![start, end], false, false),
        Shape::Star => path(around(start, end, 10, 0.38), true, true),
        Shape::Polygon => path(around(start, end, 6, 1.0), true, true),
        Shape::Arrow => {
            let (dx, dy) = (end.x - start.x, end.y - start.y);
            let length = dx.hypot(dy);
            if length < 1.0 {
                return path(vec![start, end], false, false);
            }
            // The head follows the stroke width, not the arrow's length.
            let head = (width * 3.0).min(length);
            let half = width * 2.5 / 2.0;
            let (ux, uy) = (dx / length, dy / length);
            let base = point(end.x - ux * head, end.y - uy * head);
            vec![
                // The shaft stops at the head, so the tip stays sharp.
                Path {
                    points: vec![start, base],
                    closed: false,
                    fill: false,
                },
                Path {
                    points: vec![
                        end,
                        point(base.x - uy * half, base.y + ux * half),
                        point(base.x + uy * half, base.y - ux * half),
                    ],
                    closed: true,
                    fill: true,
                },
            ]
        }
    }
}

/// The colour a brush paints with.
pub fn brush_color(brush: Brush, color: [u8; 4]) -> [u8; 4] {
    match brush {
        Brush::Pen => color,
        Brush::Highlighter => {
            let alpha = (f32::from(color[3]) * HIGHLIGHT_ALPHA).round() as u8;
            [color[0], color[1], color[2], alpha]
        }
    }
}

/// Puts straight-alpha `source` over straight-alpha `target`.
fn blend(target: &mut [u8], source: [u8; 4]) {
    let alpha = f32::from(source[3]) / 255.0;
    if alpha == 0.0 {
        return;
    }
    let under = f32::from(target[3]) / 255.0 * (1.0 - alpha);
    let out = alpha + under;
    for i in 0..3 {
        let value = (f32::from(source[i]) * alpha + f32::from(target[i]) * under) / out;
        target[i] = value.round() as u8;
    }
    target[3] = (out * 255.0).round() as u8;
}

fn draw_paths(image: &mut RgbaImage, paths: &[Path], color: [u8; 4], width: f32, cap: LineCap) {
    let Some(mut overlay) = Pixmap::new(image.width(), image.height()) else {
        return;
    };
    let mut paint = Paint::default();
    paint.set_color_rgba8(color[0], color[1], color[2], color[3]);
    paint.anti_alias = true;
    let stroke = Stroke {
        width: width.max(0.5),
        line_cap: cap,
        line_join: LineJoin::Round,
        ..Stroke::default()
    };
    for path in paths {
        let mut builder = PathBuilder::new();
        let mut points = path.points.iter();
        let Some(first) = points.next() else {
            continue;
        };
        builder.move_to(first.x, first.y);
        for point in points {
            builder.line_to(point.x, point.y);
        }
        if path.closed {
            builder.close();
        }
        let Some(built) = builder.finish() else {
            // A flat rectangle has no area to build; it draws nothing.
            continue;
        };
        if path.fill {
            overlay.fill_path(
                &built,
                &paint,
                FillRule::Winding,
                Transform::identity(),
                None,
            );
        } else {
            overlay.stroke_path(&built, &paint, &stroke, Transform::identity(), None);
        }
    }
    for (target, source) in image.pixels_mut().zip(overlay.pixels()) {
        if source.alpha() != 0 {
            let color = source.demultiply();
            blend(
                &mut target.0,
                [color.red(), color.green(), color.blue(), color.alpha()],
            );
        }
    }
}

/// Fonts and glyph pictures, kept between edits because loading them is slow.
pub struct Lettering {
    fonts: FontSystem,
    glyphs: SwashCache,
}

impl Default for Lettering {
    fn default() -> Self {
        Self {
            fonts: FontSystem::new(),
            glyphs: SwashCache::new(),
        }
    }
}

impl Lettering {
    #[allow(clippy::too_many_arguments)]
    fn write(
        &mut self,
        image: &mut RgbaImage,
        at: Point,
        content: &str,
        color: [u8; 4],
        size: f32,
        bold: bool,
        italic: bool,
    ) {
        if content.is_empty() || size <= 0.0 {
            return;
        }
        let metrics = Metrics::new(size, size * LINE_HEIGHT);
        let mut buffer = Buffer::new(&mut self.fonts, metrics);
        buffer.set_size(None, None);
        let attrs = Attrs::new()
            .weight(if bold { Weight::BOLD } else { Weight::NORMAL })
            .style(if italic { Style::Italic } else { Style::Normal });
        buffer.set_text(content, &attrs, Shaping::Advanced, None);
        let (width, height) = (i64::from(image.width()), i64::from(image.height()));
        let (left, top) = (at.x.round() as i64, at.y.round() as i64);
        let ink = cosmic_text::Color::rgba(color[0], color[1], color[2], color[3]);
        buffer.draw(
            &mut self.fonts,
            &mut self.glyphs,
            ink,
            |x, y, w, h, pixel| {
                for dy in 0..i64::from(h) {
                    for dx in 0..i64::from(w) {
                        let px = left + i64::from(x) + dx;
                        let py = top + i64::from(y) + dy;
                        if (0..width).contains(&px) && (0..height).contains(&py) {
                            blend(
                                &mut image.get_pixel_mut(px as u32, py as u32).0,
                                pixel.as_rgba(),
                            );
                        }
                    }
                }
            },
        );
    }
}

pub fn apply(op: &Op, image: &mut RgbaImage, lettering: &mut Lettering) {
    match op {
        Op::RotateLeft => *image = imageops::rotate270(image),
        Op::RotateRight => *image = imageops::rotate90(image),
        Op::Crop {
            x,
            y,
            width,
            height,
        } => *image = imageops::crop_imm(image, *x, *y, *width, *height).to_image(),
        Op::Stroke {
            brush,
            points,
            color,
            width,
        } => {
            let cap = match brush {
                Brush::Pen => LineCap::Round,
                Brush::Highlighter => LineCap::Square,
            };
            let path = Path {
                points: points.clone(),
                closed: false,
                fill: false,
            };
            draw_paths(image, &[path], brush_color(*brush, *color), *width, cap);
        }
        Op::Shape {
            shape,
            start,
            end,
            color,
            width,
        } => {
            let paths = outline(*shape, *start, *end, *width);
            draw_paths(image, &paths, *color, *width, LineCap::Round);
        }
        Op::Text {
            at,
            content,
            color,
            size,
            bold,
            italic,
        } => lettering.write(image, *at, content, *color, *size, *bold, *italic),
    }
}

/// The edits made to one image, with those undone kept for redo.
#[derive(Default)]
pub struct History {
    done: Vec<Op>,
    undone: Vec<Op>,
}

impl History {
    pub fn push(&mut self, op: Op) {
        self.done.push(op);
        self.undone.clear();
    }

    pub fn undo(&mut self) -> bool {
        let op = self.done.pop();
        let undid = op.is_some();
        self.undone.extend(op);
        undid
    }

    pub fn redo(&mut self) -> Option<Op> {
        let op = self.undone.pop()?;
        self.done.push(op.clone());
        Some(op)
    }

    pub fn clear(&mut self) {
        self.done.clear();
        self.undone.clear();
    }

    pub fn ops(&self) -> &[Op] {
        &self.done
    }

    pub fn is_dirty(&self) -> bool {
        !self.done.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const WHITE: Rgba<u8> = Rgba([255, 255, 255, 255]);
    const RED: [u8; 4] = [255, 0, 0, 255];

    fn run(ops: &[Op]) -> RgbaImage {
        let mut image = RgbaImage::from_pixel(40, 20, WHITE);
        let mut lettering = Lettering::default();
        for op in ops {
            apply(op, &mut image, &mut lettering);
        }
        image
    }

    #[test]
    fn a_crop_after_a_stroke_keeps_the_stroke_in_place() {
        let stroke = Op::Stroke {
            brush: Brush::Pen,
            points: vec![point(10.0, 10.0), point(30.0, 10.0)],
            color: RED,
            width: 4.0,
        };
        let crop = Op::Crop {
            x: 10,
            y: 5,
            width: 20,
            height: 10,
        };
        let image = run(&[stroke, crop]);
        assert_eq!(image.dimensions(), (20, 10));
        assert_eq!(image.get_pixel(5, 5).0, RED);
        assert_eq!(*image.get_pixel(5, 0), WHITE);
    }

    #[test]
    fn highlighting_lets_the_picture_through() {
        let image = run(&[Op::Stroke {
            brush: Brush::Highlighter,
            points: vec![point(10.0, 10.0), point(30.0, 10.0)],
            color: RED,
            width: 8.0,
        }]);
        let pixel = image.get_pixel(20, 10).0;
        assert_eq!(pixel[0], 255);
        assert!((160..=170).contains(&pixel[1]), "{pixel:?}");
    }

    #[test]
    fn a_block_fills_and_a_rectangle_only_outlines() {
        let shape = |shape| Op::Shape {
            shape,
            start: point(30.0, 15.0),
            end: point(10.0, 5.0),
            color: RED,
            width: 2.0,
        };
        assert_eq!(run(&[shape(Shape::Block)]).get_pixel(20, 10).0, RED);
        let outlined = run(&[shape(Shape::Rectangle)]);
        assert_eq!(*outlined.get_pixel(20, 10), WHITE);
        assert_eq!(outlined.get_pixel(20, 5).0, RED);
    }

    #[test]
    fn an_arrow_has_a_shaft_and_a_head() {
        let paths = outline(Shape::Arrow, point(0.0, 0.0), point(100.0, 0.0), 4.0);
        assert_eq!(paths.len(), 2);
        assert_eq!(paths[0].points[1], point(88.0, 0.0));
        assert!(paths[1].fill);
    }

    #[test]
    fn rotating_swaps_the_sides() {
        assert_eq!(run(&[Op::RotateLeft]).dimensions(), (20, 40));
    }

    #[test]
    fn undo_and_redo_until_a_new_edit() {
        let mut history = History::default();
        history.push(Op::RotateLeft);
        assert!(history.undo());
        assert!(!history.is_dirty());
        assert_eq!(history.redo(), Some(Op::RotateLeft));
        assert!(history.undo());
        history.push(Op::RotateRight);
        assert_eq!(history.redo(), None);
    }
}

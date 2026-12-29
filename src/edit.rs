//! Edits to an image: what they look like, how they are written into the
//! pixels, and the history that undoes them.
//!
//! An edit is recorded in the coordinates the image had when it was made and
//! they are replayed in order, so a later crop or rotation never has to move an
//! earlier stroke.

use cosmic_text::{Attrs, Buffer, Family, FontSystem, Metrics, Shaping, Style, SwashCache, Weight};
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

/// Which part of a line of text sits where it was clicked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Align {
    #[default]
    Left,
    Center,
    Right,
}

impl Align {
    pub const ALL: [Self; 3] = [Self::Left, Self::Center, Self::Right];

    /// How far left of the clicked point a line `width` wide begins.
    fn shift(self, width: f32) -> f32 {
        match self {
            Self::Left => 0.0,
            Self::Center => width / 2.0,
            Self::Right => width,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TextStyle {
    pub size: f32,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub align: Align,
    /// `None` for the default sans serif.
    pub family: Option<String>,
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
        style: TextStyle,
    },
    /// Shifts the shape or text made by an earlier op. `by` is in the
    /// coordinates that op was made in.
    Move {
        target: usize,
        by: Point,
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
    /// The font families that can be chosen, in order.
    pub fn families(&self) -> Vec<String> {
        let mut families: Vec<String> = self
            .fonts
            .db()
            .faces()
            .filter_map(|face| face.families.first().map(|(name, _)| name.clone()))
            .collect();
        families.sort();
        families.dedup();
        families
    }

    fn lay_out(&mut self, content: &str, style: &TextStyle) -> Buffer {
        let metrics = Metrics::new(style.size, style.size * LINE_HEIGHT);
        let mut buffer = Buffer::new(&mut self.fonts, metrics);
        buffer.set_size(None, None);
        let mut attrs = Attrs::new()
            .weight(if style.bold {
                Weight::BOLD
            } else {
                Weight::NORMAL
            })
            .style(if style.italic {
                Style::Italic
            } else {
                Style::Normal
            });
        if let Some(family) = &style.family {
            attrs = attrs.family(Family::Name(family));
        }
        buffer.set_text(content, &attrs, Shaping::Advanced, None);
        buffer.shape_until_scroll(&mut self.fonts, false);
        buffer
    }

    /// The area the text covers when put at `at`.
    pub fn bounds(&mut self, at: Point, content: &str, style: &TextStyle) -> Bounds {
        let buffer = self.lay_out(content, style);
        let mut width = 0.0_f32;
        let mut height = style.size * LINE_HEIGHT;
        for run in buffer.layout_runs() {
            width = width.max(run.line_w);
            height = height.max(run.line_top + run.line_height);
        }
        let left = at.x - style.align.shift(width);
        Bounds {
            min: point(left, at.y),
            max: point(left + width, at.y + height),
        }
    }

    fn write(
        &mut self,
        image: &mut RgbaImage,
        at: Point,
        content: &str,
        color: [u8; 4],
        style: &TextStyle,
    ) {
        if content.is_empty() || style.size <= 0.0 {
            return;
        }
        let buffer = self.lay_out(content, style);
        let (width, height) = (i64::from(image.width()), i64::from(image.height()));
        let ink = cosmic_text::Color::rgba(color[0], color[1], color[2], color[3]);
        let thickness = (style.size / 14.0).max(1.0).round() as i64;
        for run in buffer.layout_runs() {
            // Each line is placed against the clicked point by itself.
            let left = (at.x - style.align.shift(run.line_w)).round() as i64;
            let top = at.y.round() as i64;
            let mut fill = |x: i64, y: i64, w: i64, h: i64, color: [u8; 4]| {
                for py in y.max(0)..(y + h).min(height) {
                    for px in x.max(0)..(x + w).min(width) {
                        blend(&mut image.get_pixel_mut(px as u32, py as u32).0, color);
                    }
                }
            };
            for glyph in run.glyphs {
                let physical = glyph.physical((left as f32, top as f32 + run.line_y), 1.0);
                self.glyphs
                    .with_pixels(&mut self.fonts, physical.cache_key, ink, |x, y, pixel| {
                        fill(
                            i64::from(physical.x + x),
                            i64::from(physical.y + y),
                            1,
                            1,
                            pixel.as_rgba(),
                        );
                    });
            }
            if style.underline {
                let below = top + (run.line_y + style.size * 0.1).round() as i64;
                fill(left, below, run.line_w.ceil() as i64, thickness, color);
            }
        }
    }
}

/// A rectangle by two opposite corners.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Bounds {
    pub min: Point,
    pub max: Point,
}

impl Bounds {
    fn new(a: Point, b: Point) -> Self {
        Self {
            min: point(a.x.min(b.x), a.y.min(b.y)),
            max: point(a.x.max(b.x), a.y.max(b.y)),
        }
    }

    fn contains(self, at: Point) -> bool {
        (self.min.x..=self.max.x).contains(&at.x) && (self.min.y..=self.max.y).contains(&at.y)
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
            style,
        } => lettering.write(image, *at, content, *color, style),
        // Its effect is already in the ops `resolved` hands out.
        Op::Move { .. } => {}
    }
}

/// `ops` with every move carried out on the op it shifts.
pub fn resolved(ops: &[Op]) -> Vec<Op> {
    let mut out = ops.to_vec();
    for op in ops {
        let &Op::Move { target, by } = op else {
            continue;
        };
        let shift = |p: &mut Point| *p = point(p.x + by.x, p.y + by.y);
        match out.get_mut(target) {
            Some(Op::Shape { start, end, .. }) => {
                shift(start);
                shift(end);
            }
            Some(Op::Text { at, .. }) => shift(at),
            _ => {}
        }
    }
    out
}

/// The size of the image as each op finds it.
fn sizes(ops: &[Op], mut size: (f32, f32)) -> Vec<(f32, f32)> {
    ops.iter()
        .map(|op| {
            let before = size;
            match op {
                Op::RotateLeft | Op::RotateRight => size = (size.1, size.0),
                Op::Crop { width, height, .. } => size = (*width as f32, *height as f32),
                _ => {}
            }
            before
        })
        .collect()
}

/// Where a point of the finished picture was when the op at `index` drew.
fn back(ops: &[Op], original: (f32, f32), index: usize, mut at: Point) -> Point {
    let sizes = sizes(ops, original);
    for (op, size) in ops.iter().zip(sizes).skip(index + 1).rev() {
        at = match op {
            Op::RotateLeft => point(size.0 - at.y, at.x),
            Op::RotateRight => point(at.y, size.1 - at.x),
            Op::Crop { x, y, .. } => point(at.x + *x as f32, at.y + *y as f32),
            _ => at,
        };
    }
    at
}

/// Where a point the op at `index` drew ends up in the finished picture.
fn forward(ops: &[Op], original: (f32, f32), index: usize, mut at: Point) -> Point {
    let sizes = sizes(ops, original);
    for (op, size) in ops.iter().zip(sizes).skip(index + 1) {
        at = match op {
            Op::RotateLeft => point(at.y, size.0 - at.x),
            Op::RotateRight => point(size.1 - at.y, at.x),
            Op::Crop { x, y, .. } => point(at.x - *x as f32, at.y - *y as f32),
            _ => at,
        };
    }
    at
}

/// The topmost shape or text under `at`, and where it shows in the picture.
/// Freehand strokes stay where they were drawn.
pub fn pick(
    ops: &[Op],
    original: (f32, f32),
    at: Point,
    lettering: &mut Lettering,
) -> Option<(usize, Bounds)> {
    let moved = resolved(ops);
    for (index, op) in moved.iter().enumerate().rev() {
        let (bounds, reach) = match op {
            Op::Shape {
                start, end, width, ..
            } => (Bounds::new(*start, *end), width.max(4.0)),
            Op::Text {
                at, content, style, ..
            } => (lettering.bounds(*at, content, style), 0.0),
            _ => continue,
        };
        let padded = Bounds {
            min: point(bounds.min.x - reach, bounds.min.y - reach),
            max: point(bounds.max.x + reach, bounds.max.y + reach),
        };
        if padded.contains(back(ops, original, index, at)) {
            let shown = Bounds::new(
                forward(ops, original, index, bounds.min),
                forward(ops, original, index, bounds.max),
            );
            return Some((index, shown));
        }
    }
    None
}

/// The move that drags the op at `index` from `from` to `to` on screen.
pub fn movement(ops: &[Op], original: (f32, f32), index: usize, from: Point, to: Point) -> Op {
    let from = back(ops, original, index, from);
    let to = back(ops, original, index, to);
    Op::Move {
        target: index,
        by: point(to.x - from.x, to.y - from.y),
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

    fn block() -> Op {
        Op::Shape {
            shape: Shape::Block,
            start: point(2.0, 2.0),
            end: point(8.0, 6.0),
            color: RED,
            width: 2.0,
        }
    }

    #[test]
    fn a_shape_moved_after_a_turn_and_a_crop_follows_the_pointer() {
        let original = (40.0, 20.0);
        let mut lettering = Lettering::default();
        let ops = vec![
            block(),
            Op::RotateRight,
            Op::Crop {
                x: 4,
                y: 0,
                width: 16,
                height: 30,
            },
        ];
        // The block's middle, (5, 4), is at (16, 5) turned and (12, 5) cropped.
        let at = point(12.0, 5.0);
        let (index, bounds) = pick(&ops, original, at, &mut lettering).unwrap();
        assert_eq!(index, 0);
        assert!(bounds.contains(at), "{bounds:?}");
        let moved = movement(&ops, original, index, at, point(12.0, 25.0));
        let mut ops = ops;
        ops.push(moved);
        let image = run(&resolved(&ops));
        assert_eq!(image.get_pixel(12, 25).0, RED);
        assert_eq!(*image.get_pixel(12, 5), WHITE);
        assert!(pick(&ops, original, at, &mut lettering).is_none());
        assert_eq!(
            pick(&ops, original, point(12.0, 25.0), &mut lettering).map(|hit| hit.0),
            Some(0)
        );
    }

    #[test]
    fn text_sits_against_its_point_as_aligned() {
        let mut lettering = Lettering::default();
        let mut style = TextStyle {
            size: 16.0,
            ..TextStyle::default()
        };
        let at = point(100.0, 10.0);
        let left = lettering.bounds(at, "hello", &style);
        style.align = Align::Right;
        let right = lettering.bounds(at, "hello", &style);
        assert_eq!((left.min.x, right.max.x), (100.0, 100.0));
        assert!(left.max.x > 100.0 && right.min.x < 100.0);
    }

    #[test]
    fn underlining_draws_below_the_letters() {
        let ink = |underline| {
            let style = TextStyle {
                size: 14.0,
                underline,
                ..TextStyle::default()
            };
            let image = run(&[Op::Text {
                at: point(0.0, 0.0),
                content: "  .".into(),
                color: RED,
                style,
            }]);
            image.pixels().filter(|pixel| **pixel != WHITE).count()
        };
        assert!(ink(true) > ink(false) + 5);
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

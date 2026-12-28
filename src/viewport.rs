//! Where the image sits in its frame, and the crop rectangle dragged over it.

use crate::edit::{Point, point};

/// An area in whatever units the caller works in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Area {
    pub const fn new(x: f32, y: f32, width: f32, height: f32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }
}

pub const MIN_PERCENT: f32 = 0.05;
pub const MAX_PERCENT: f32 = 16.0;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Zoom {
    /// The whole image, never larger than its real size.
    #[default]
    Fit,
    /// The whole frame covered in one direction, enlarging if need be.
    Fill,
    /// Screen pixels per image pixel.
    Scale(f32),
}

#[derive(Clone, Copy, Debug, Default)]
pub struct View {
    pub zoom: Zoom,
    pub pan: (f32, f32),
}

impl View {
    pub fn scale(&self, frame: (f32, f32), image: (f32, f32)) -> f32 {
        let fill = (frame.0 / image.0).min(frame.1 / image.1);
        match self.zoom {
            Zoom::Fit => fill.min(1.0),
            Zoom::Fill => fill,
            Zoom::Scale(scale) => scale,
        }
    }

    /// Where the image is drawn, in the units of `frame`.
    pub fn place(&self, frame: Area, image: (f32, f32)) -> Area {
        let scale = self.scale((frame.width, frame.height), image);
        let (width, height) = (image.0 * scale, image.1 * scale);
        Area::new(
            frame.x + (frame.width - width) / 2.0 + self.pan.0,
            frame.y + (frame.height - height) / 2.0 + self.pan.1,
            width,
            height,
        )
    }

    /// Changes the size by `factor`, keeping the image point under `at` there.
    pub fn zoom_about(&mut self, factor: f32, at: (f32, f32), frame: Area, image: (f32, f32)) {
        let before = self.place(frame, image);
        let scale = self.scale((frame.width, frame.height), image);
        let next = (scale * factor).clamp(MIN_PERCENT, MAX_PERCENT);
        let ratio = next / scale;
        let left = at.0 - (at.0 - before.x) * ratio;
        let top = at.1 - (at.1 - before.y) * ratio;
        self.zoom = Zoom::Scale(next);
        self.pan.0 = left - frame.x - (frame.width - image.0 * next) / 2.0;
        self.pan.1 = top - frame.y - (frame.height - image.1 * next) / 2.0;
        self.clamp(frame, image);
    }

    /// Keeps the image over the frame: it can only be moved while it is larger.
    pub fn clamp(&mut self, frame: Area, image: (f32, f32)) {
        let scale = self.scale((frame.width, frame.height), image);
        let slack = |image: f32, frame: f32| ((image * scale - frame) / 2.0).max(0.0);
        let (x, y) = (slack(image.0, frame.width), slack(image.1, frame.height));
        self.pan.0 = self.pan.0.clamp(-x, x);
        self.pan.1 = self.pan.1.clamp(-y, y);
    }

    pub fn reset(&mut self, zoom: Zoom) {
        self.zoom = zoom;
        self.pan = (0.0, 0.0);
    }
}

/// The image point under the screen position `at`, held inside the image.
pub fn to_image(at: (f32, f32), placed: Area, image: (f32, f32)) -> Point {
    let x = (at.0 - placed.x) * image.0 / placed.width;
    let y = (at.1 - placed.y) * image.1 / placed.height;
    point(x.clamp(0.0, image.0), y.clamp(0.0, image.1))
}

pub fn to_screen(at: Point, placed: Area, image: (f32, f32)) -> (f32, f32) {
    (
        placed.x + at.x * placed.width / image.0,
        placed.y + at.y * placed.height / image.1,
    )
}

/// The crop shapes offered. Ratios are wide over tall, turned on their side for
/// a portrait image.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Ratio {
    #[default]
    Custom,
    Original,
    Fixed(u32, u32),
}

impl Ratio {
    pub const ALL: [Self; 7] = [
        Self::Custom,
        Self::Original,
        Self::Fixed(1, 1),
        Self::Fixed(16, 9),
        Self::Fixed(7, 5),
        Self::Fixed(4, 3),
        Self::Fixed(3, 2),
    ];

    pub fn value(self, image: (f32, f32)) -> Option<f32> {
        match self {
            Self::Custom => None,
            Self::Original => Some(image.0 / image.1),
            Self::Fixed(w, h) if image.1 > image.0 => Some(h as f32 / w as f32),
            Self::Fixed(w, h) => Some(w as f32 / h as f32),
        }
    }
}

const MIN_CROP: f32 = 8.0;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Grip {
    Move,
    /// Which edges follow the pointer: -1 the left or top one, 1 the right or
    /// bottom one, 0 neither.
    Edge(i8, i8),
}

/// The largest area of `ratio` in the middle of the image.
pub fn initial_crop(ratio: Ratio, image: (f32, f32)) -> Area {
    let (width, height) = match ratio.value(image) {
        Some(ratio) if image.0 / image.1 > ratio => (image.1 * ratio, image.1),
        Some(ratio) => (image.0, image.0 / ratio),
        None => image,
    };
    Area::new(
        (image.0 - width) / 2.0,
        (image.1 - height) / 2.0,
        width,
        height,
    )
}

/// What a press at `at` takes hold of; `reach` is how near an edge counts.
pub fn grip(crop: Area, at: Point, reach: f32) -> Option<Grip> {
    let side = |value: f32, low: f32, high: f32| {
        if value < low - reach || value > high + reach {
            None
        } else if (value - low).abs() <= reach {
            Some(-1)
        } else if (value - high).abs() <= reach {
            Some(1)
        } else {
            Some(0)
        }
    };
    let x = side(at.x, crop.x, crop.x + crop.width)?;
    let y = side(at.y, crop.y, crop.y + crop.height)?;
    Some(if x == 0 && y == 0 {
        Grip::Move
    } else {
        Grip::Edge(x, y)
    })
}

/// `crop` after its `grip` is dragged from `from` to `to`.
pub fn drag_crop(
    crop: Area,
    grip: Grip,
    from: Point,
    to: Point,
    ratio: Option<f32>,
    image: (f32, f32),
) -> Area {
    let (dx, dy) = (to.x - from.x, to.y - from.y);
    let Grip::Edge(x, y) = grip else {
        return Area::new(
            (crop.x + dx).clamp(0.0, image.0 - crop.width),
            (crop.y + dy).clamp(0.0, image.1 - crop.height),
            crop.width,
            crop.height,
        );
    };
    let (mut left, mut right) = (crop.x, crop.x + crop.width);
    let (mut top, mut bottom) = (crop.y, crop.y + crop.height);
    match x {
        -1 => left = (left + dx).clamp(0.0, (right - MIN_CROP).max(0.0)),
        1 => right = (right + dx).clamp((left + MIN_CROP).min(image.0), image.0),
        _ => {}
    }
    match y {
        -1 => top = (top + dy).clamp(0.0, (bottom - MIN_CROP).max(0.0)),
        1 => bottom = (bottom + dy).clamp((top + MIN_CROP).min(image.1), image.1),
        _ => {}
    }
    if let Some(ratio) = ratio {
        // The edge dragged sideways sets the width, otherwise the height does.
        let (mut width, mut height) = (right - left, bottom - top);
        if x != 0 {
            height = width / ratio;
        } else {
            width = height * ratio;
        }
        // Grow from the fixed edges, or from the middle, and stay in the image.
        let room_x = match x {
            -1 => right,
            1 => image.0 - left,
            _ => image.0,
        };
        let room_y = match y {
            -1 => bottom,
            1 => image.1 - top,
            _ => image.1,
        };
        let shrink = (room_x / width).min(room_y / height).min(1.0);
        (width, height) = (width * shrink, height * shrink);
        left = match x {
            -1 => right - width,
            1 => left,
            _ => (crop.x + (crop.width - width) / 2.0).clamp(0.0, image.0 - width),
        };
        top = match y {
            -1 => bottom - height,
            1 => top,
            _ => (crop.y + (crop.height - height) / 2.0).clamp(0.0, image.1 - height),
        };
        (right, bottom) = (left + width, top + height);
    }
    Area::new(left, top, right - left, bottom - top)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: Area = Area::new(0.0, 0.0, 400.0, 200.0);

    #[test]
    fn fit_shrinks_but_never_enlarges() {
        let view = View::default();
        assert_eq!(view.place(FRAME, (800.0, 200.0)).width, 400.0);
        assert_eq!(
            view.place(FRAME, (10.0, 10.0)),
            Area::new(195.0, 95.0, 10.0, 10.0)
        );
    }

    #[test]
    fn zooming_keeps_the_point_under_the_pointer() {
        let mut view = View {
            zoom: Zoom::Scale(1.0),
            pan: (0.0, 0.0),
        };
        let image = (800.0, 800.0);
        let at = (100.0, 50.0);
        let before = to_image(at, view.place(FRAME, image), image);
        view.zoom_about(2.0, at, FRAME, image);
        let after = to_image(at, view.place(FRAME, image), image);
        assert!((before.x - after.x).abs() < 0.01 && (before.y - after.y).abs() < 0.01);
    }

    #[test]
    fn a_locked_crop_keeps_its_shape_inside_the_image() {
        let image = (200.0, 100.0);
        let crop = initial_crop(Ratio::Fixed(1, 1), image);
        assert_eq!(crop, Area::new(50.0, 0.0, 100.0, 100.0));
        let grown = drag_crop(
            crop,
            Grip::Edge(1, 1),
            point(150.0, 100.0),
            point(500.0, 500.0),
            Some(1.0),
            image,
        );
        assert_eq!(grown, crop);
        let shrunk = drag_crop(
            crop,
            Grip::Edge(1, 0),
            point(150.0, 50.0),
            point(100.0, 50.0),
            Some(1.0),
            image,
        );
        assert_eq!(shrunk, Area::new(50.0, 25.0, 50.0, 50.0));
    }

    #[test]
    fn grips_are_edges_then_the_inside() {
        let crop = Area::new(10.0, 10.0, 80.0, 40.0);
        assert_eq!(grip(crop, point(10.0, 10.0), 4.0), Some(Grip::Edge(-1, -1)));
        assert_eq!(grip(crop, point(91.0, 30.0), 4.0), Some(Grip::Edge(1, 0)));
        assert_eq!(grip(crop, point(50.0, 30.0), 4.0), Some(Grip::Move));
        assert_eq!(grip(crop, point(200.0, 30.0), 4.0), None);
    }
}

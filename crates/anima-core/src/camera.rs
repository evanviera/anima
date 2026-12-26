//! The 2D camera of a shot: what part of the paper the finished picture shows.
//!
//! Without keys and moves it shows exactly the canvas. Zooming out shows what
//! was painted past the canvas, and the paper colour where there is nothing.

use crate::geom::{Affine, IRect};
use crate::keyed::{Between, Keyed};

/// Where the camera is at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Centre of the frame, in pixels from the centre of the canvas.
    pub x: f32,
    pub y: f32,
    /// 1 shows the whole canvas, 2 half of it in each direction.
    pub zoom: f32,
    /// Clockwise, in degrees. More than one turn is possible.
    pub turn: f32,
}

impl Default for Pose {
    fn default() -> Self {
        Pose { x: 0.0, y: 0.0, zoom: 1.0, turn: 0.0 }
    }
}

impl Pose {
    pub const ZOOM: std::ops::RangeInclusive<f32> = 0.05..=50.0;
    /// Furthest a camera can go, in pixels.
    pub const REACH: f32 = 20_000.0;

    /// Repairs numbers that would lead nowhere.
    pub fn sane(self) -> Pose {
        let or = |v: f32, d: f32| if v.is_finite() { v } else { d };
        Pose {
            x: or(self.x, 0.0).clamp(-Self::REACH, Self::REACH),
            y: or(self.y, 0.0).clamp(-Self::REACH, Self::REACH),
            zoom: or(self.zoom, 1.0).clamp(*Self::ZOOM.start(), *Self::ZOOM.end()),
            turn: or(self.turn, 0.0).clamp(-36_000.0, 36_000.0),
        }
    }

    /// Takes a point on the paper to where it is in the finished picture.
    ///
    /// `depth` is how much the paper moves with the camera: 1 is the plane
    /// that is being filmed, less is further away and moves less, 0 stays put.
    pub fn to_frame(&self, canvas: IRect, depth: f32) -> Affine {
        let (w, h) = (canvas.width() as f32, canvas.height() as f32);
        if *self == Pose::default() {
            return Affine::translate(-canvas.x0 as f32, -canvas.y0 as f32);
        }
        let zoom = if depth == 1.0 { self.zoom } else { self.zoom.powf(depth) };
        let (cx, cy) = (canvas.x0 as f32 + w / 2.0, canvas.y0 as f32 + h / 2.0);
        let turned = match self.turn {
            0.0 => Affine::IDENTITY,
            t => Affine::rotate(-t.to_radians()),
        };
        Affine::translate(-cx - self.x * depth, -cy - self.y * depth)
            .then(&turned)
            .then(&Affine::scale(zoom, zoom))
            .then(&Affine::translate(w / 2.0, h / 2.0))
    }

    /// Takes a point of the finished picture to the paper.
    pub fn to_paper(&self, canvas: IRect, depth: f32) -> Affine {
        self.to_frame(canvas, depth).invert().unwrap_or(Affine::IDENTITY)
    }

    /// Corners of the frame on the paper: top left, top right, bottom right,
    /// bottom left.
    pub fn corners(&self, canvas: IRect) -> [(f32, f32); 4] {
        let m = self.to_paper(canvas, 1.0);
        let (w, h) = (canvas.width() as f32, canvas.height() as f32);
        [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| m.apply(x, y))
    }
}

impl Between for Pose {
    /// Zooms by equal factors in equal times, which is what looks even, and
    /// moves so that a zoom goes straight at its goal instead of curving.
    fn between(a: &Pose, b: &Pose, t: f32) -> Pose {
        let ratio = b.zoom / a.zoom;
        let zoom = a.zoom * ratio.powf(t);
        // The size of the frame on the paper goes from 1/a to 1/b.
        let moved = if (ratio - 1.0).abs() < 1e-3 { t } else { (ratio.powf(-t) - 1.0) / (1.0 / ratio - 1.0) };
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        Pose { x: mix(a.x, b.x, moved), y: mix(a.y, b.y, moved), zoom, turn: mix(a.turn, b.turn, t) }
    }
}

pub type Camera = Keyed<Pose>;

/// True for a camera that shows the canvas as it is, all the time.
pub fn untouched(c: &Camera) -> bool {
    !c.is_keyed() && c.value == Pose::default()
}

/// Everything the camera sees in these frames, as a rectangle on the paper.
/// `depths` are those of the groups in use.
pub fn seen(c: &Camera, canvas: IRect, frames: std::ops::Range<u32>, depths: &[f32]) -> IRect {
    let frame = IRect::new(0, 0, canvas.width(), canvas.height());
    let frames = if c.is_keyed() { frames } else { frames.start..frames.start + 1 };
    let mut out = IRect::new(0, 0, 0, 0);
    for f in frames {
        let pose = c.at(f as i32);
        for d in depths.iter().chain(&[1.0]) {
            out = out.union(&pose.to_paper(canvas, *d).map_rect(&frame));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: IRect = IRect::new(0, 0, 1920, 1080);

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05
    }

    #[test]
    fn an_untouched_camera_shows_the_canvas() {
        let c = Camera::default();
        assert!(untouched(&c));
        assert_eq!(c.at(12).to_frame(CANVAS, 1.0), Affine::IDENTITY);
        assert_eq!(c.at(0).to_frame(CANVAS, 0.3), Affine::IDENTITY);
        assert_eq!(seen(&c, CANVAS, 0..100, &[0.5]), CANVAS);
    }

    #[test]
    fn the_frame_moves_zooms_and_turns() {
        let p = Pose { x: 100.0, y: -50.0, zoom: 2.0, turn: 0.0 };
        assert!(close(p.to_frame(CANVAS, 1.0).apply(1060.0, 490.0), (960.0, 540.0)), "its centre");
        assert!(close(p.corners(CANVAS)[0], (580.0, 220.0)));
        assert!(close(p.corners(CANVAS)[2], (1540.0, 760.0)));
        // Turning the camera clockwise turns the picture the other way.
        let p = Pose { turn: 90.0, ..Pose::default() };
        assert!(close(p.to_frame(CANVAS, 1.0).apply(960.0, 640.0), (1060.0, 540.0)));
        assert!(close(p.corners(CANVAS)[0], (1500.0, -420.0)));
        let m = Pose { x: 7.0, y: 9.0, zoom: 0.4, turn: 33.0 };
        let (x, y) = m.to_frame(CANVAS, 0.6).apply(12.0, 34.0);
        assert!(close(m.to_paper(CANVAS, 0.6).apply(x, y), (12.0, 34.0)));
    }

    #[test]
    fn what_is_far_away_moves_less() {
        let p = Pose { x: 200.0, ..Pose::default() };
        let x = |depth| p.to_frame(CANVAS, depth).apply(960.0, 540.0).0;
        assert_eq!((x(1.0), x(0.5), x(0.0), x(2.0)), (760.0, 860.0, 960.0, 560.0));
        let p = Pose { zoom: 4.0, ..Pose::default() };
        let size = |depth| p.to_frame(CANVAS, depth).a;
        assert!((size(1.0) - 4.0).abs() < 1e-4 && (size(0.5) - 2.0).abs() < 1e-4 && (size(0.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn zooms_are_even_and_go_straight() {
        let a = Pose::default();
        let b = Pose { x: 300.0, y: 100.0, zoom: 4.0, turn: 0.0 };
        let mid = Pose::between(&a, &b, 0.5);
        assert!((mid.zoom - 2.0).abs() < 1e-5);
        // One point of the paper stays where it is all the way: the one the
        // zoom goes to.
        let fixed = (960.0 + 300.0 * 4.0 / 3.0, 540.0 + 100.0 * 4.0 / 3.0);
        let there = |p: &Pose| p.to_frame(CANVAS, 1.0).apply(fixed.0, fixed.1);
        for t in [0.0, 0.2, 0.5, 0.9, 1.0] {
            assert!(close(there(&Pose::between(&a, &b, t)), there(&a)), "at {t}");
        }
        assert_eq!(Pose::between(&a, &b, 0.0), a);
        // Hardly any zoom is the same as none.
        let c = Pose { x: 100.0, zoom: 1.002, ..a };
        assert!((Pose::between(&a, &c, 0.5).x - 50.0).abs() < 0.2);
    }

    #[test]
    fn seen_covers_the_whole_move() {
        let mut c = Camera::default();
        c.add_key(0, Pose::default());
        c.add_key(10, Pose { x: 1000.0, zoom: 0.5, ..Pose::default() });
        assert_eq!(seen(&c, CANVAS, 0..11, &[]), IRect::new(0, -540, 3880, 1620));
        assert_eq!(seen(&c, CANVAS, 0..1, &[]), CANVAS);
    }

    #[test]
    fn odd_numbers_are_repaired() {
        let p = Pose { x: f32::NAN, y: f32::INFINITY, zoom: 0.0, turn: f32::NAN }.sane();
        assert_eq!(p, Pose { x: 0.0, y: 0.0, zoom: 0.05, turn: 0.0 });
    }
}

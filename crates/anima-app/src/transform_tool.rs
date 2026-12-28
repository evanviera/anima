//! Move, scale and rotate: pixels lifted off a drawing until applied.

use crate::app::{App, Prepare, Target, Tool};
use crate::repeat::{transform_drawing, Action};
use crate::theme;
use anima_core::geom::Affine;
use anima_core::transform::{paste, Bend, Change, Point, Shape as Form, ENDS};
use anima_core::{IRect, Image, Mask};
use egui::{pos2, vec2, Color32, CursorIcon, Pos2, Rect, Shape, Stroke, Vec2};
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Placement {
    /// Where the pivot is.
    pub pos: (f32, f32),
    pub scale: (f32, f32),
    /// Radians, clockwise.
    pub rot: f32,
}

/// A box with handles around something that can be moved, turned and scaled.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Rig {
    /// Where it was to begin with.
    pub bounds: IRect,
    /// The point there that it is scaled and turned around.
    pub pivot: (f32, f32),
    pub place: Placement,
}

/// What was lifted off the drawing of one layer.
struct Piece {
    target: Target,
    /// The drawing without the lifted pixels.
    rest: Arc<Image>,
    lifted: Arc<Image>,
    preview: Arc<Image>,
    composed: Arc<Image>,
    /// From here to the current layer and back, if they lie differently.
    ways: Option<(Affine, Affine)>,
}

impl Piece {
    /// What a move on the current layer is on this one.
    fn matrix(&self, m: &Affine) -> Affine {
        self.ways.map_or(*m, |(there, back)| there.then(m).then(&back))
    }

    fn change(&self, m: &Affine, bend: &Option<Bend>) -> Change {
        let (there, then) = self.ways.map_or((Affine::IDENTITY, *m), |(there, back)| (there, m.then(&back)));
        Change { there, bend: bend.clone(), then }
    }
}

/// What the handles of the box do.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Way {
    /// Move, scale and turn it.
    #[default]
    Free,
    /// Pull each corner on its own.
    Distort,
    /// Bend it like a sheet of rubber.
    Warp,
}

impl Way {
    pub const ALL: [(Way, &'static str, &'static str); 3] = [
        (Way::Free, "Free", "Move, scale and turn it"),
        (Way::Distort, "Distort", "Pull each corner on its own. Hold Ctrl with Free for the same"),
        (Way::Warp, "Warp", "Bend it like a sheet of rubber: drag anywhere on it"),
    ];
}

/// What was taken hold of while transforming.
#[derive(Clone)]
pub struct Hold {
    how: How,
    /// Where, on the layer.
    at: Point,
    /// The shape it had then.
    shape: Form,
}

#[derive(Clone, Copy)]
enum How {
    /// The box as a whole.
    Whole(Grab),
    /// Corners of the shape, one or two.
    Corners([bool; 4]),
    /// A point of the sheet.
    Pin(usize),
    /// Anywhere on it.
    Skin(f32, f32),
    Nothing,
}

/// The points of a sheet that can be seen. The four in the middle go along when
/// it is dragged there.
const PINS: [usize; 12] = [0, 1, 2, 3, 7, 11, 15, 14, 13, 12, 8, 4];

/// Lifted pixels, from all selected layers. They move together.
pub struct Float {
    /// The drawings it was made for, also those with nothing to lift.
    of: Vec<Target>,
    /// From bottom to top.
    pieces: Vec<Piece>,
    rig: Rig,
    /// What happens to it before it goes where the box is.
    bend: Option<Bend>,
    clip: IRect,
    /// False until something was moved: applying then does nothing.
    pub touched: bool,
    /// The pieces are not where the box is yet. While it is dragged the
    /// graphics card shows them there, which is a lot faster.
    loose: bool,
    pasted: bool,
    selection: Option<Arc<Mask>>,
}

/// Which drawings a transform changes.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    One,
    Selected,
    Layer,
}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Move,
    Rotate,
    /// Which edges: -1, 0 or 1 for each axis.
    Scale(f32, f32),
}

#[derive(Clone, Copy)]
pub struct Grab {
    part: Part,
    start: Placement,
    at: (f32, f32),
    /// From the pointer to the handle.
    off: (f32, f32),
}

const HANDLES: [(f32, f32); 8] =
    [(-1.0, -1.0), (0.0, -1.0), (1.0, -1.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0), (-1.0, 1.0), (-1.0, 0.0)];

impl Rig {
    pub fn new(bounds: IRect) -> Rig {
        let pos = middle(&bounds);
        Rig { bounds, pivot: pos, place: Placement { pos, scale: (1.0, 1.0), rot: 0.0 } }
    }

    fn center(&self) -> (f32, f32) {
        middle(&self.bounds)
    }

    pub fn matrix(&self) -> Affine {
        let (c, p) = (self.pivot, self.place);
        Affine::translate(-c.0, -c.1)
            .then(&Affine::scale(p.scale.0, p.scale.1))
            .then(&Affine::rotate(p.rot))
            .then(&Affine::translate(p.pos.0, p.pos.1))
    }

    /// Handle position on screen.
    fn handle(&self, h: (f32, f32), view: &Affine) -> Pos2 {
        let at = self.on_edge(h);
        let p = self.matrix().then(view).apply(at.0, at.1);
        pos2(p.0, p.1)
    }

    /// Where a handle was to begin with.
    fn on_edge(&self, h: (f32, f32)) -> (f32, f32) {
        let c = self.center();
        (c.0 + h.0 * self.bounds.width() as f32 / 2.0, c.1 + h.1 * self.bounds.height() as f32 / 2.0)
    }

    /// Places that are easy to name: corners, edges and the middle.
    pub fn spots(&self) -> [(f32, f32); 9] {
        std::array::from_fn(|i| HANDLES.get(i).map_or(self.center(), |h| self.on_edge(*h)))
    }

    fn part_at(&self, p: Pos2, view: &Affine) -> Part {
        let near = HANDLES.iter().map(|h| (*h, self.handle(*h, view).distance(p))).min_by(|a, b| a.1.total_cmp(&b.1));
        let inside = self.contains(p, view);
        // Small boxes must keep some room in the middle to be moved by.
        let side = |a, b| self.handle(a, view).distance(self.handle(b, view));
        let small = side((-1.0, 0.0), (1.0, 0.0)).min(side((0.0, -1.0), (0.0, 1.0)));
        let reach = if inside { (small * 0.3).min(9.0) } else { 9.0 };
        if let Some((h, _)) = near.filter(|n| n.1 < reach) {
            return Part::Scale(h.0, h.1);
        }
        if inside {
            Part::Move
        } else {
            Part::Rotate
        }
    }

    fn contains(&self, p: Pos2, view: &Affine) -> bool {
        self.matrix().then(view).invert().is_some_and(|m| {
            let q = m.apply(p.x, p.y);
            let b = self.bounds;
            q.0 >= b.x0 as f32 && q.0 <= b.x1 as f32 && q.1 >= b.y0 as f32 && q.1 <= b.y1 as f32
        })
    }

    /// Whether a click here is about the box itself, not the space around it.
    pub fn touches(&self, p: Pos2, view: &Affine) -> bool {
        self.contains(p, view) || matches!(self.part_at(p, view), Part::Scale(..))
    }

    pub fn grab(&self, screen: Pos2, at: (f32, f32), view: &Affine) -> Grab {
        let part = self.part_at(screen, view);
        let off = match part {
            Part::Scale(x, y) => {
                let on = self.on_edge((x, y));
                let to = self.matrix().apply(on.0, on.1);
                (to.0 - at.0, to.1 - at.1)
            }
            _ => (0.0, 0.0),
        };
        Grab { part, start: self.place, at, off }
    }

    /// To move the box, wherever it was grabbed.
    pub fn grab_whole(&self, at: (f32, f32)) -> Grab {
        Grab { part: Part::Move, start: self.place, at, off: (0.0, 0.0) }
    }

    pub fn cursor(&self, p: Pos2, view: &Affine) -> CursorIcon {
        match self.part_at(p, view) {
            Part::Move => CursorIcon::Move,
            Part::Rotate => CursorIcon::Alias,
            Part::Scale(x, y) => {
                // Pick the arrow closest to the direction on screen.
                let d = self.handle((x, y), view) - self.handle((-x, -y), view);
                let a = d.y.atan2(d.x).rem_euclid(std::f32::consts::PI) / (std::f32::consts::PI / 4.0);
                [
                    CursorIcon::ResizeHorizontal,
                    CursorIcon::ResizeNwSe,
                    CursorIcon::ResizeVertical,
                    CursorIcon::ResizeNeSw,
                ][a.round() as usize % 4]
            }
        }
    }

    /// Where the box goes when what was grabbed is dragged to `at`. Scaling
    /// leaves the pivot where it is, or else the opposite edge.
    pub fn dragged(&self, g: &Grab, at: (f32, f32), shift: bool, by_pivot: bool) -> Placement {
        let s = g.start;
        let mut place = s;
        match g.part {
            Part::Move => {
                let (mut dx, mut dy) = ((at.0 - g.at.0).round(), (at.1 - g.at.1).round());
                if shift {
                    if dx.abs() > dy.abs() {
                        dy = 0.0
                    } else {
                        dx = 0.0
                    }
                }
                place.pos = (s.pos.0 + dx, s.pos.1 + dy);
            }
            Part::Rotate => {
                let angle = |p: (f32, f32)| (p.1 - s.pos.1).atan2(p.0 - s.pos.0);
                place.rot = s.rot + angle(at) - angle(g.at);
                if shift {
                    let step = std::f32::consts::PI / 12.0;
                    place.rot = (place.rot / step).round() * step;
                }
            }
            Part::Scale(hx, hy) => {
                let at = (at.0 + g.off.0, at.1 + g.off.1);
                let (w, h) = (self.bounds.width() as f32, self.bounds.height() as f32);
                let rot = Affine::rotate(s.rot);
                let back = Affine::rotate(-s.rot);
                let from_pivot = |p: (f32, f32)| (p.0 - self.pivot.0, p.1 - self.pivot.1);
                let anchor = if by_pivot { (0.0, 0.0) } else { from_pivot(self.on_edge((-hx, -hy))) };
                let handle = from_pivot(self.on_edge((hx, hy)));
                // From what stays to the handle. A handle that is right there
                // cannot scale anything.
                let span = (handle.0 - anchor.0, handle.1 - anchor.1);
                let a = rot.apply(anchor.0 * s.scale.0, anchor.1 * s.scale.1);
                let world = (s.pos.0 + a.0, s.pos.1 + a.1);
                let v = back.apply(at.0 - world.0, at.1 - world.1);
                let limit = |v: f32, size: f32| {
                    let min = 1.0 / size.max(1.0);
                    if v.abs() < min {
                        min.copysign(v)
                    } else {
                        v
                    }
                };
                if hx != 0.0 && span.0.abs() > 0.5 {
                    place.scale.0 = limit(v.0 / span.0, w);
                }
                if hy != 0.0 && span.1.abs() > 0.5 {
                    place.scale.1 = limit(v.1 / span.1, h);
                }
                if shift {
                    let (kx, ky) = ((place.scale.0 / s.scale.0).abs(), (place.scale.1 / s.scale.1).abs());
                    let k = match (hx != 0.0, hy != 0.0) {
                        (true, true) => kx.max(ky),
                        (true, false) => kx,
                        _ => ky,
                    };
                    let sign = |new: f32, old: f32| if new * old < 0.0 { -1.0 } else { 1.0 };
                    place.scale = (
                        s.scale.0 * k * sign(place.scale.0, s.scale.0),
                        s.scale.1 * k * sign(place.scale.1, s.scale.1),
                    );
                }
                let off = rot.apply(anchor.0 * place.scale.0, anchor.1 * place.scale.1);
                place.pos = (world.0 - off.0, world.1 - off.1);
            }
        }
        place
    }

    pub fn paint(&self, painter: &egui::Painter, view: &Affine) {
        let corners: Vec<Pos2> = [0, 2, 4, 6].iter().map(|i| self.handle(HANDLES[*i], view)).collect();
        painter.add(Shape::closed_line(corners.clone(), Stroke::new(2.0, Color32::from_black_alpha(90))));
        painter.add(Shape::closed_line(corners, Stroke::new(1.0, theme::ACCENT)));
        for h in HANDLES {
            let r = Rect::from_center_size(self.handle(h, view), Vec2::splat(8.0));
            painter.rect(r, 1.5, Color32::WHITE, Stroke::new(1.0, theme::ACCENT_DIM), egui::StrokeKind::Outside);
        }
        let c = view.apply(self.place.pos.0, self.place.pos.1);
        let c = pos2(c.0, c.1);
        painter.line_segment([c - vec2(5.0, 0.0), c + vec2(5.0, 0.0)], (1.0, theme::ACCENT));
        painter.line_segment([c - vec2(0.0, 5.0), c + vec2(0.0, 5.0)], (1.0, theme::ACCENT));
    }
}

fn middle(r: &IRect) -> (f32, f32) {
    ((r.x0 + r.x1) as f32 / 2.0, (r.y0 + r.y1) as f32 / 2.0)
}

/// Corners of the shape that go with one of the [`HANDLES`].
fn corners_of(h: (f32, f32)) -> [bool; 4] {
    [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)]
        .map(|c: (f32, f32)| (h.0 == 0.0 || h.0 == c.0) && (h.1 == 0.0 || h.1 == c.1))
}

impl Float {
    /// The shape of the box as it is now.
    fn shape(&self, way: Way) -> Form {
        let now = self.bend.as_ref().map_or_else(|| Form::plain(&self.rig.bounds), |b| b.to.clone());
        match way {
            Way::Warp => Form::Sheet(now.sheet()),
            _ => now,
        }
    }

    pub fn is_bent(&self) -> bool {
        self.bend.is_some()
    }

    /// The box goes around what is there now.
    fn frame_again(&mut self) {
        let Some(b) = &self.bend else { return };
        let mut rig = Rig::new(b.to.bounds());
        rig.place = Placement { pos: self.rig.matrix().apply(rig.pivot.0, rig.pivot.1), ..self.rig.place };
        self.rig = rig;
    }

    /// The handles of a shape on screen, and which corners they move.
    fn ends(&self, view: &Affine) -> [(Pos2, [bool; 4]); 8] {
        let (c, m) = (self.shape(Way::Distort).corners(), self.rig.matrix().then(view));
        HANDLES.map(|h| {
            let which = corners_of(h);
            let n = which.iter().filter(|w| **w).count() as f32;
            let sum = c.iter().zip(which).filter(|c| c.1).fold((0.0, 0.0), |s, (p, _)| (s.0 + p.0, s.1 + p.1));
            let p = m.apply(sum.0 / n, sum.1 / n);
            (pos2(p.0, p.1), which)
        })
    }

    fn how(&self, screen: Pos2, view: &Affine, way: Way) -> How {
        let near = |p: Pos2, by: f32| p.distance(screen) < by;
        let back = self.rig.matrix().then(view).invert().map(|m| m.apply(screen.x, screen.y));
        let shape = self.shape(way);
        let on = back.and_then(|p| shape.find(p));
        match way {
            Way::Free => How::Nothing,
            Way::Distort => {
                let reach = if on.is_some() { 9.0 } else { 12.0 };
                let end = self.ends(view).into_iter().filter(|e| near(e.0, reach));
                let end = end.min_by(|a, b| a.0.distance(screen).total_cmp(&b.0.distance(screen)));
                end.map_or(How::Nothing, |e| How::Corners(e.1))
            }
            Way::Warp => {
                let (Form::Sheet(p), m) = (&shape, self.rig.matrix().then(view)) else { return How::Nothing };
                let place = |i: usize| {
                    let p = m.apply(p[i].0, p[i].1);
                    pos2(p.0, p.1)
                };
                let pin = PINS.into_iter().filter(|i| near(place(*i), 9.0));
                match pin.min_by(|a, b| place(*a).distance(screen).total_cmp(&place(*b).distance(screen))) {
                    Some(i) => How::Pin(i),
                    None => on.map_or(How::Nothing, |(u, v)| How::Skin(u, v)),
                }
            }
        }
    }

    /// Whether a corner or a side can be pulled away here.
    pub fn has_end_at(&self, screen: Pos2, view: &Affine) -> bool {
        matches!(self.how(screen, view, Way::Distort), How::Corners(_))
    }

    pub fn grab(&self, screen: Pos2, at: Point, view: &Affine, way: Way) -> Hold {
        let shape = self.shape(way);
        let whole = || How::Whole(self.rig.grab(screen, at, view));
        let how = match self.how(screen, view, way) {
            // The handles of the box are not there, but it can still be moved
            // and turned.
            How::Nothing if way == Way::Distort => {
                let part = if self.is_on_shape(screen, view) { Part::Move } else { Part::Rotate };
                How::Whole(Grab { part, start: self.rig.place, at, off: (0.0, 0.0) })
            }
            How::Nothing if way == Way::Free => whole(),
            how => how,
        };
        Hold { how, at, shape }
    }

    fn is_on_shape(&self, screen: Pos2, view: &Affine) -> bool {
        let back = self.rig.matrix().then(view).invert().map(|m| m.apply(screen.x, screen.y));
        back.is_some_and(|p| self.shape(Way::Distort).find(p).is_some())
    }

    pub fn cursor(&self, p: Pos2, view: &Affine, way: Way) -> CursorIcon {
        match (self.how(p, view, way), way) {
            (How::Whole(_), _) | (How::Nothing, Way::Free) => self.rig.cursor(p, view),
            (How::Nothing, Way::Distort) if self.is_on_shape(p, view) => CursorIcon::Move,
            (How::Nothing, Way::Distort) => CursorIcon::Alias,
            (How::Nothing, Way::Warp) => CursorIcon::Default,
            (How::Skin(..), _) => CursorIcon::Grab,
            (How::Corners(_) | How::Pin(_), _) => CursorIcon::Crosshair,
        }
    }

    pub fn paint(&self, painter: &egui::Painter, view: &Affine, way: Way) {
        if way == Way::Free {
            return self.rig.paint(painter, view);
        }
        let m = self.rig.matrix().then(view);
        let on = |p: Point| {
            let p = m.apply(p.0, p.1);
            pos2(p.0, p.1)
        };
        let lines = |points: Vec<Pos2>, wide: f32, color: Color32| {
            painter.add(Shape::line(points.clone(), Stroke::new(wide + 1.0, Color32::from_black_alpha(90))));
            painter.add(Shape::line(points, Stroke::new(wide, color)));
        };
        let square = |at: Pos2| {
            let r = Rect::from_center_size(at, Vec2::splat(8.0));
            painter.rect(r, 1.5, Color32::WHITE, Stroke::new(1.0, theme::ACCENT_DIM), egui::StrokeKind::Outside);
        };
        let shape = self.shape(way);
        let Form::Sheet(p) = &shape else {
            let mut c = shape.corners().map(on).to_vec();
            c.push(c[0]);
            lines(c, 1.0, theme::ACCENT);
            return self.ends(view).iter().for_each(|e| square(e.0));
        };
        for i in 0..4 {
            let t = i as f32 / 3.0;
            let color = if i % 3 == 0 { theme::ACCENT } else { theme::ACCENT.gamma_multiply(0.55) };
            let along = |f: &dyn Fn(f32) -> Point| (0..=32).map(|k| on(f(k as f32 / 32.0))).collect::<Vec<_>>();
            lines(along(&|k| shape.at(k, t)), 1.0, color);
            lines(along(&|k| shape.at(t, k)), 1.0, color);
        }
        for i in PINS.into_iter().filter(|i| !ENDS.contains(i)) {
            let (x, y) = (i % 4, i / 4);
            // The corner that it belongs to.
            let end = (y / 2 * 3) * 4 + x / 2 * 3;
            painter.line_segment([on(p[end]), on(p[i])], Stroke::new(1.0, Color32::from_white_alpha(150)));
            painter.circle(on(p[i]), 4.0, Color32::WHITE, Stroke::new(1.0, theme::ACCENT_DIM));
        }
        ENDS.iter().for_each(|i| square(on(p[*i])));
    }

    pub fn drag(&mut self, h: &Hold, at: Point, shift: bool, alt: bool) {
        if let How::Whole(g) = &h.how {
            return self.set(self.rig.dragged(g, at, shift, alt));
        }
        let Some(back) = self.rig.matrix().invert() else { return };
        let (a, b) = (back.apply(h.at.0, h.at.1), back.apply(at.0, at.1));
        let mut d = (b.0 - a.0, b.1 - a.1);
        if shift {
            // Straight along one side.
            match d.0.abs() > d.1.abs() {
                true => d.1 = 0.0,
                false => d.0 = 0.0,
            }
        }
        let add = |p: Point, k: f32| (p.0 + d.0 * k, p.1 + d.1 * k);
        let new = match (h.how, &h.shape) {
            (How::Corners(which), shape) => {
                let mut c = shape.corners();
                (0..4).filter(|i| which[*i]).for_each(|i| c[i] = add(c[i], 1.0));
                if let (true, Some(i)) =
                    (alt && which.iter().filter(|w| **w).count() == 1, which.iter().position(|w| *w))
                {
                    // Even on both sides, as something that is looked at from
                    // the middle.
                    let (side, other) =
                        if d.0.abs() > d.1.abs() { ([1, 0, 3, 2], (-d.0, d.1)) } else { ([3, 2, 1, 0], (d.0, -d.1)) };
                    let j = side[i];
                    c[j] = (c[j].0 + other.0, c[j].1 + other.1);
                }
                shape.with_corners(c)
            }
            (How::Pin(i), Form::Sheet(p)) => {
                let mut p = *p;
                p[i] = add(p[i], 1.0);
                if ENDS.contains(&i) {
                    // What is right next to a corner goes along.
                    let (x, y) = if i % 4 == 0 { (i + 1, 1) } else { (i - 1, -1) };
                    let down: isize = if i < 4 { 4 } else { -4 };
                    let next = [x as isize, i as isize + down, i as isize + down + y];
                    next.iter().for_each(|n| p[*n as usize] = add(p[*n as usize], 1.0));
                }
                Some(Form::Sheet(p))
            }
            (How::Skin(u, v), Form::Sheet(p)) => {
                // Each point as much as it counts here, so that this place
                // ends up right under the pen.
                let one = |t: f32| [(1.0 - t).powi(3), 3.0 * t * (1.0 - t).powi(2), 3.0 * t * t * (1.0 - t), t.powi(3)];
                let (a, b) = (one(u.clamp(0.0, 1.0)), one(v.clamp(0.0, 1.0)));
                let count = |i: usize| a[i % 4] * b[i / 4];
                let all: f32 = (0..16).map(|i| count(i).powi(2)).sum();
                Some(Form::Sheet(std::array::from_fn(|i| add(p[i], count(i) / all))))
            }
            _ => None,
        };
        let Some(to) = new else { return };
        let from = self.bend.as_ref().map_or(self.rig.bounds, |b| b.from);
        if self.bend.as_ref().is_none_or(|b| b.to != to) && (d != (0.0, 0.0) || self.bend.is_some()) {
            self.bend = Some(Bend { from, to });
            (self.touched, self.loose) = (true, true);
        }
    }

    fn set(&mut self, place: Placement) {
        if place == self.rig.place {
            return;
        }
        self.rig.place = place;
        (self.touched, self.loose) = (true, true);
    }

    /// Works out what the drawings look like now.
    /// Returns the tiles that are not needed any more.
    pub fn settle(&mut self) -> Vec<u64> {
        if !std::mem::take(&mut self.loose) {
            return Vec::new();
        }
        let old = |p: &Piece| p.composed.tiles().map(|(_, t)| t.id()).collect::<Vec<_>>();
        let old: Vec<u64> = self.pieces.iter().flat_map(old).collect();
        let (m, clip, bend) = (self.rig.matrix(), self.clip, &self.bend);
        self.pieces.par_iter_mut().for_each(|p| {
            p.preview = Arc::new(p.change(&m, bend).apply(&p.lifted, clip));
            p.composed = Arc::new(paste(&p.rest, &p.preview));
        });
        let kept: HashSet<u64> = self
            .pieces
            .iter()
            .flat_map(|p| [&p.composed, &p.target.image])
            .flat_map(|i| i.tiles().map(|(_, t)| t.id()))
            .collect();
        old.into_iter().filter(|t| !kept.contains(t)).collect()
    }

    /// Which layers look different while this is going on, and how.
    pub fn live(&self) -> Vec<(usize, &Arc<Image>)> {
        self.pieces.iter().map(|p| (p.target.layer, &p.composed)).collect()
    }

    /// For a layer with a piece that is not in place: the rest of the drawing,
    /// what was lifted, and where it belongs.
    pub fn loose_on(&self, layer: usize) -> Option<(&Arc<Image>, &Arc<Image>, Affine)> {
        // The graphics card only knows how to move things.
        let piece = self.pieces.iter().find(|p| self.loose && self.bend.is_none() && p.target.layer == layer)?;
        Some((&piece.rest, &piece.lifted, piece.matrix(&self.rig.matrix())))
    }

    pub fn is_on(&self, layer: impl Fn(usize) -> bool) -> bool {
        self.pieces.iter().any(|p| layer(p.target.layer))
    }

    /// The moved pixels of each layer.
    pub fn previews(&self) -> impl Iterator<Item = (usize, &Arc<Image>)> {
        self.pieces.iter().map(|p| (p.target.layer, &p.preview))
    }
}

impl App {
    /// Starts moving a pasted picture, which lies on top of `target`'s drawing.
    pub fn start_float(&mut self, target: Target, image: Arc<Image>) {
        self.commit_float();
        let rest = target.image.clone();
        self.lift(vec![(target, rest, image)], true);
        self.tool = Tool::Transform;
    }

    /// Takes hold of (drawing, what stays of it, what is lifted).
    fn lift(&mut self, parts: Vec<(Target, Arc<Image>, Arc<Image>)>, pasted: bool) {
        let of = parts.iter().map(|p| p.0.clone()).collect();
        let parts = parts.into_iter().filter(|p| !p.2.content_bounds().is_empty());
        let current = self.cursor.layer;
        let pieces: Vec<Piece> = parts
            .map(|(target, rest, lifted)| Piece {
                ways: self.between(target.layer, current).zip(self.between(current, target.layer)),
                composed: target.image.clone(),
                preview: lifted.clone(),
                target,
                rest,
                lifted,
            })
            .collect();
        let bounds = |p: &Piece| {
            let r = p.lifted.content_bounds();
            p.ways.map_or(r, |(m, _)| m.map_rect(&r))
        };
        let Some(bounds) = pieces.iter().map(bounds).reduce(|a, b| a.union(&b)) else { return };
        let mut f = Float {
            of,
            pieces,
            rig: Rig::new(bounds),
            bend: None,
            clip: self.project.sheet(),
            touched: pasted,
            loose: pasted,
            pasted,
            selection: self.selection.as_ref().map(|s| s.mask.clone()),
        };
        f.settle();
        self.canvas.float = Some(f);
    }

    /// The layers a transform works on: the selected ones, or all in the
    /// folder that is selected.
    fn moved_layers(&self) -> Vec<usize> {
        if self.layer().folder {
            self.shot().leaves(&self.picked())
        } else {
            self.drawn()
        }
    }

    /// The drawings under the playhead that can be moved.
    fn movable(&self) -> Vec<Target> {
        let list = self.moved_layers().into_iter().filter_map(|i| self.target_on(i).ok());
        list.filter(|t| t.prepare != Prepare::NewDrawing && !t.image.is_blank()).collect()
    }

    /// While the transform tool is active, something is always lifted: the
    /// selection or the whole drawing.
    pub fn refresh_float(&mut self) {
        if self.tool != Tool::Transform || self.player.is_some() {
            if !self.canvas.touched() {
                self.canvas.float = None;
            }
            return;
        }
        if self.canvas.touched() {
            return;
        }
        let targets = self.movable();
        if self.canvas.float.as_ref().is_some_and(|f| self.is_current(f, &targets)) {
            return;
        }
        self.canvas.float = None;
        let masks = self.masks(None);
        let parts = targets.into_par_iter().map(|t| {
            let (lifted, rest) = match &masks.on(t.layer) {
                Some(m) => m.cut(&t.image),
                None => ((*t.image).clone(), Image::new()),
            };
            (t, Arc::new(rest), Arc::new(lifted))
        });
        self.lift(parts.collect(), false);
    }

    fn is_current(&self, f: &Float, targets: &[Target]) -> bool {
        let same_selection = match (&self.selection, &f.selection) {
            (Some(a), Some(b)) => Arc::ptr_eq(&a.mask, b),
            (a, b) => a.is_none() && b.is_none(),
        };
        let same = |a: &Target, b: &Target| (a.layer, a.frame) == (b.layer, b.frame) && Arc::ptr_eq(&a.image, &b.image);
        same_selection && f.of.len() == targets.len() && f.of.iter().zip(targets).all(|(a, b)| same(a, b))
    }

    fn reach(&self) -> Reach {
        if self.transform_all {
            Reach::Layer
        } else if self.timeline.range.is_some() {
            Reach::Selected
        } else {
            Reach::One
        }
    }

    /// What the options bar says about it.
    pub fn transform_reach(&self) -> String {
        let list = self.moved_layers();
        let count = |i: &usize| self.shot().layers[*i].instances.len();
        let what = match self.reach() {
            Reach::Selected => {
                let n: usize = list.iter().filter_map(|i| self.chosen_on(*i)).map(|r| r.count()).sum();
                format!("{n} selected drawings")
            }
            Reach::Layer => format!("All {} drawings", list.iter().map(count).sum::<usize>()),
            Reach::One if list.len() > 1 => "The drawings here".into(),
            Reach::One => "This drawing".into(),
        };
        if list.len() > 1 {
            format!("{what} on {} layers", list.len())
        } else {
            what
        }
    }

    /// Applies a pending transform.
    pub fn commit_float(&mut self) {
        let Some(mut f) = self.canvas.float.take().filter(|f| f.touched) else { return };
        f.settle();
        self.transform_way = Way::Free;
        let (matrix, reach) = (f.rig.matrix(), if f.pasted { Reach::One } else { self.reach() });
        if reach == Reach::One {
            self.edit_shot(if f.pasted { "Paste" } else { "Transform" }, |s, _| {
                f.pieces.iter().for_each(|p| p.target.put(s, p.composed.clone()));
            });
        } else {
            let layers = self.moved_layers();
            let usable = |i: &usize| self.target_on(*i).is_ok() || !self.shot().layers[*i].locked;
            let chosen: Vec<_> = layers
                .into_iter()
                .filter(usable)
                .filter_map(|i| match reach {
                    Reach::Selected => Some((i, self.chosen_on(i)?)),
                    _ => Some((i, 0..=self.shot().layers[i].instances.len() - 1)),
                })
                .collect();
            let keep = self.timeline.range.clone();
            let (masks, clip, current) = (self.masks(f.selection.clone()), f.clip, self.cursor.layer);
            let ways: Vec<_> = chosen.iter().map(|(i, _)| self.change_on(&matrix, &f.bend, current, *i)).collect();
            self.edit_shot("Transform drawings", |s, _| {
                // Drawings that are used twice stay the same drawing.
                for ((i, r), way) in chosen.into_iter().zip(ways) {
                    let list = &mut s.layer_mut(i).instances[r];
                    let mut images: HashMap<u64, Arc<Image>> =
                        list.iter().map(|i| (i.image.rev(), i.image.clone())).collect();
                    let mask = masks.on(i);
                    images.par_iter_mut().for_each(|(_, image)| {
                        *image = Arc::new(transform_drawing(image, mask.as_deref(), &way, clip));
                    });
                    list.iter_mut().for_each(|d| d.image = images[&d.image.rev()].clone());
                }
            });
            self.timeline.range = keep;
        }
        if !f.pasted {
            self.last_action = Some(Arc::new(Action::Transform { matrix, bend: f.bend, mask: f.selection }));
            self.selection = None;
        }
    }

    /// Puts lifted pixels back. False if there were none.
    pub fn cancel_float(&mut self) -> bool {
        let touched = self.canvas.float.take().is_some_and(|f| f.touched);
        if touched {
            self.transform_way = Way::Free;
        }
        touched
    }

    /// Deletes the lifted pixels.
    pub fn drop_float(&mut self, label: &str) {
        if let Some(f) = self.canvas.float.take() {
            if !f.pasted {
                self.edit_shot(label, |s, _| f.pieces.iter().for_each(|p| p.target.put(s, p.rest.clone())));
            }
        }
    }

    /// Lets the handles do something else.
    pub fn set_transform_way(&mut self, way: Way) {
        self.transform_way = way;
        if let Some(f) = &mut self.canvas.float {
            match way {
                Way::Free => f.frame_again(),
                Way::Distort => {}
                Way::Warp => {
                    let sheet = f.shape(way);
                    f.bend.iter_mut().for_each(|b| b.to = sheet.clone());
                }
            }
        }
    }

    pub fn flip_float(&mut self, horizontal: bool) {
        if let Some(f) = &mut self.canvas.float {
            let mut p = f.rig.place;
            if horizontal {
                p.scale.0 = -p.scale.0
            } else {
                p.scale.1 = -p.scale.1
            }
            f.set(p);
        }
    }

    /// (width %, height %, degrees) for the options bar.
    pub fn float_numbers(&self) -> Option<(f32, f32, f32)> {
        self.canvas.float.as_ref().map(|f| {
            let place = f.rig.place;
            let deg = place.rot.to_degrees();
            (place.scale.0 * 100.0, place.scale.1 * 100.0, (deg + 180.0).rem_euclid(360.0) - 180.0)
        })
    }
    pub fn set_float_numbers(&mut self, (w, h, deg): (f32, f32, f32)) {
        if let Some(f) = &mut self.canvas.float {
            f.set(Placement { scale: (w / 100.0, h / 100.0), rot: deg.to_radians(), ..f.rig.place });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn float() -> Float {
        let r = IRect::new(100, 100, 140, 120);
        let image = Arc::new(Image::from_pixels(r, &vec![[255; 4]; r.area()]));
        let blank = Arc::new(Image::new());
        let piece = |layer| Piece {
            target: Target { layer, frame: 0, prepare: Prepare::Nothing, image: image.clone() },
            rest: blank.clone(),
            lifted: image.clone(),
            preview: image.clone(),
            composed: image.clone(),
            ways: None,
        };
        Float {
            of: Vec::new(),
            pieces: vec![piece(0), piece(2)],
            rig: Rig::new(r),
            bend: None,
            clip: IRect::from_size(400, 400),
            touched: false,
            loose: false,
            pasted: false,
            selection: None,
        }
    }

    fn part(h: &Hold) -> Option<Part> {
        match h.how {
            How::Whole(g) => Some(g.part),
            _ => None,
        }
    }

    #[test]
    fn a_corner_can_be_pulled_away_alone() {
        let mut f = float();
        let view = Affine::IDENTITY;
        let g = f.grab(pos2(140.0, 120.0), (140.0, 120.0), &view, Way::Distort);
        assert!(matches!(g.how, How::Corners([false, false, true, false])));
        assert!(f.has_end_at(pos2(140.0, 120.0), &view) && !f.has_end_at(pos2(120.0, 111.0), &view));
        f.drag(&g, (180.0, 160.0), false, false);
        f.settle();
        assert_eq!(f.shape(Way::Distort).corners(), [(100.0, 100.0), (140.0, 100.0), (180.0, 160.0), (100.0, 120.0)]);
        assert!(f.pieces[0].preview.get(170, 150)[3] == 255 && f.pieces[0].preview.get(110, 118)[3] > 200);
        // Not past the others.
        f.drag(&g, (90.0, 90.0), false, false);
        assert_eq!(f.shape(Way::Distort).corners()[2], (180.0, 160.0));
        // Then the box is around all of it, and nothing moves.
        let before = f.pieces[0].preview.clone();
        f.frame_again();
        assert_eq!((f.rig.bounds, f.rig.place.scale), (IRect::new(100, 100, 180, 160), (1.0, 1.0)));
        let g = f.grab(pos2(140.0, 125.0), (140.0, 125.0), &view, Way::Free);
        f.drag(&g, (150.0, 125.0), false, false);
        f.settle();
        assert_eq!(f.pieces[0].preview.get(180, 150), before.get(170, 150));
    }

    #[test]
    fn a_sheet_comes_along_with_the_pen() {
        let mut f = float();
        let view = Affine::IDENTITY;
        let g = f.grab(pos2(120.0, 110.0), (120.0, 110.0), &view, Way::Warp);
        assert!(matches!(g.how, How::Skin(..)));
        f.drag(&g, (120.0, 125.0), false, false);
        let on = f.shape(Way::Warp).at(0.5, 0.5);
        assert!((on.0 - 120.0).abs() < 1e-2 && (on.1 - 125.0).abs() < 1e-2, "{on:?}");
        // A corner takes its neighbours along.
        let c = f.shape(Way::Warp).corners()[0];
        let g = f.grab(pos2(c.0, c.1), c, &view, Way::Warp);
        assert!(matches!(g.how, How::Pin(0)));
        let Form::Sheet(old) = g.shape.clone() else { panic!() };
        f.drag(&g, (c.0 - 20.0, c.1), false, false);
        let Form::Sheet(new) = f.shape(Way::Warp) else { panic!() };
        let moved: Vec<usize> = (0..16).filter(|i| (new[*i].0 - old[*i].0).abs() > 1.0).collect();
        assert_eq!(moved, [0, 1, 4, 5]);
    }

    #[test]
    fn scaling_keeps_the_opposite_corner() {
        let mut f = float();
        let view = Affine::IDENTITY;
        let g = f.grab(pos2(140.0, 120.0), (140.0, 120.0), &view, Way::Free);
        assert!(part(&g) == Some(Part::Scale(1.0, 1.0)));
        f.drag(&g, (180.0, 160.0), false, false);
        f.settle();
        assert_eq!(f.rig.place.scale, (2.0, 3.0));
        assert_eq!(f.rig.handle((-1.0, -1.0), &view), pos2(100.0, 100.0));
        // Enlarging softens the edge, but the solid part ends exactly there.
        let solid = |x, y| f.pieces[0].preview.get(x, y)[3] > 127;
        assert!(solid(100, 130) && solid(179, 130) && solid(140, 100) && solid(140, 159));
        assert!(!solid(99, 130) && !solid(180, 130) && !solid(140, 99) && !solid(140, 160));
        f.drag(&g, (180.0, 160.0), true, false);
        f.settle();
        assert_eq!(f.rig.place.scale, (3.0, 3.0));
    }

    #[test]
    fn moving_and_rotating() {
        let mut f = float();
        let view = Affine::IDENTITY;
        let g = f.grab(pos2(110.0, 110.0), (110.0, 110.0), &view, Way::Free);
        assert!(part(&g) == Some(Part::Move));
        f.drag(&g, (115.3, 90.0), false, false);
        f.settle();
        for (layer, image) in f.live() {
            assert_eq!(image.content_bounds(), IRect::new(105, 80, 145, 100), "{layer}");
        }
        let g = f.grab(pos2(225.0, 90.0), (225.0, 90.0), &view, Way::Free);
        assert!(part(&g) == Some(Part::Rotate));
        f.drag(&g, (125.0, 190.0), true, false);
        f.settle();
        assert_eq!(f.pieces[1].composed.content_bounds(), IRect::new(115, 70, 135, 110));
    }
}

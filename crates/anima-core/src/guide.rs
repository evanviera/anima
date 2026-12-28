//! Guides to draw along: perspective with one to three vanishing points, and
//! isometric and square grids.
//!
//! Everything is on the paper. The vanishing points that lie on the horizon are
//! kept as places along it, so they stay there whatever happens to it, and a
//! perspective can never fall apart.

use crate::geom::{Affine, IRect};
use serde::{Deserialize, Serialize};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

pub type Point = (f32, f32);

/// As far away as anything gets. Lines that go there are parallel for the eye.
const FAR: f32 = 1.0e6;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash, Serialize, Deserialize)]
pub enum Kind {
    One,
    #[default]
    Two,
    Three,
    Isometric,
    Square,
}

impl Kind {
    pub const ALL: [Kind; 5] = [Kind::One, Kind::Two, Kind::Three, Kind::Isometric, Kind::Square];

    pub fn label(self) -> &'static str {
        match self {
            Kind::One => "1 point",
            Kind::Two => "2 points",
            Kind::Three => "3 points",
            Kind::Isometric => "Isometric",
            Kind::Square => "Square",
        }
    }

    /// How many vanishing points it has.
    pub fn points(self) -> usize {
        match self {
            Kind::One => 1,
            Kind::Two => 2,
            Kind::Three => 3,
            Kind::Isometric | Kind::Square => 0,
        }
    }

    /// The sides of a box, each with the two directions that its edges go.
    pub fn planes(self) -> &'static [(&'static str, [usize; 2])] {
        match self {
            Kind::One => &[("Floor", [0, 1]), ("Side", [0, 2]), ("Front", [1, 2])],
            Kind::Square => &[("Flat", [0, 1])],
            _ => &[("Floor", [0, 1]), ("Left side", [0, 2]), ("Right side", [1, 2])],
        }
    }
}

/// One of the directions that lines go along a guide.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Axis {
    /// They meet here.
    Point(Point),
    /// They are parallel. Its length is 1.
    Way(Point),
}

impl Axis {
    /// The direction at a place, 1 long. None in the vanishing point itself.
    pub fn at(self, p: Point) -> Option<Point> {
        match self {
            Axis::Way(w) => Some(w),
            Axis::Point(v) => unit((v.0 - p.0, v.1 - p.1)),
        }
    }

    /// In homogeneous coordinates.
    fn whole(self) -> [f64; 3] {
        match self {
            Axis::Point(p) => [p.0 as f64, p.1 as f64, 1.0],
            Axis::Way(w) => [w.0 as f64, w.1 as f64, 0.0],
        }
    }
}

fn unit(v: Point) -> Option<Point> {
    let l = v.0.hypot(v.1);
    (l > 1e-3 && l.is_finite()).then_some((v.0 / l, v.1 / l))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Where two lines meet that are given by two points each. None if they are
/// parallel.
fn meet(a: [[f64; 3]; 2], b: [[f64; 3]; 2]) -> Option<Point> {
    let p = cross(cross(a[0], a[1]), cross(b[0], b[1]));
    let (x, y) = ((p[0] / p[2]) as f32, (p[1] / p[2]) as f32);
    (x.abs() < 2.0 * FAR && y.abs() < 2.0 * FAR).then_some((x, y))
}

fn whole(p: Point) -> [f64; 3] {
    [p.0 as f64, p.1 as f64, 1.0]
}

/// A line of the grid, ready to be painted.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Line {
    pub from: Point,
    pub to: Point,
    pub axis: usize,
    /// It stands out a little.
    pub strong: bool,
}

/// The guide of a shot.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Guide {
    pub kind: Kind,
    /// The horizon goes through here. Places on it count from this one.
    pub eye: Point,
    /// How far the horizon is turned, in radians. Grids turn by it as well.
    pub tilt: f32,
    /// Where on the horizon the only vanishing point is.
    pub one: f32,
    /// Where the first two are, of two or three.
    pub two: [f32; 2],
    /// The third one: along the horizon, and how far below it.
    pub third: Point,
    /// Where one takes hold of it: a corner whose edges go along the guide.
    /// Grids have a line through it in every direction.
    pub corner: Point,
    /// Between two lines, in the middle of the picture.
    pub spacing: f32,
}

impl Guide {
    pub fn new(kind: Kind, canvas: IRect) -> Guide {
        let (w, h) = (canvas.width() as f32, canvas.height() as f32);
        Guide {
            kind,
            eye: (w / 2.0, (h * 0.45).round()),
            tilt: 0.0,
            one: 0.0,
            two: [-0.8 * w, 1.0 * w],
            third: (0.0, 2.6 * h),
            corner: ((w * 0.5).round(), (h * 0.68).round()),
            spacing: (w.min(h) / 9.0).max(4.0).round(),
        }
    }

    /// Whatever a file says, one can draw with it.
    pub fn sane(self) -> Guide {
        let n = |v: f32| if v.is_finite() { v.clamp(-FAR, FAR) } else { 0.0 };
        let p = |p: Point| (n(p.0), n(p.1));
        Guide {
            eye: p(self.eye),
            tilt: turned(n(self.tilt)),
            one: n(self.one),
            two: self.two.map(n),
            third: p(self.third),
            corner: p(self.corner),
            spacing: n(self.spacing).clamp(4.0, 4000.0),
            ..self
        }
    }

    /// Goes along when everything gets `k` times as large and is put elsewhere.
    pub(crate) fn resize(&mut self, k: f32, way: &Affine) {
        for p in [&mut self.eye, &mut self.corner] {
            *p = way.apply(p.0, p.1);
        }
        self.one *= k;
        self.two = self.two.map(|v| v * k);
        self.third = (self.third.0 * k, self.third.1 * k);
        self.spacing *= k;
        *self = self.sane();
    }

    pub fn move_by(&mut self, dx: f32, dy: f32) {
        for p in [&mut self.eye, &mut self.corner] {
            *p = (p.0 + dx, p.1 + dy);
        }
    }

    /// Along the horizon, 1 long.
    pub fn level(&self) -> Point {
        let (s, c) = self.tilt.sin_cos();
        (c, s)
    }

    /// From along the horizon and below it to the paper.
    fn paper(&self, (u, v): Point) -> Point {
        let (c, s) = self.level();
        (self.eye.0 + u * c - v * s, self.eye.1 + u * s + v * c)
    }

    /// And back.
    fn local(&self, p: Point) -> Point {
        let (c, s) = self.level();
        let (x, y) = (p.0 - self.eye.0, p.1 - self.eye.1);
        (x * c + y * s, y * c - x * s)
    }

    pub fn has_horizon(&self) -> bool {
        self.kind.points() > 0
    }

    /// How far below the horizon a point is.
    pub fn below(&self, p: Point) -> f32 {
        self.local(p).1
    }

    /// The vanishing points.
    pub fn points(&self) -> Vec<Point> {
        let own = [(self.two[0], 0.0), (self.two[1], 0.0), self.third];
        match self.kind {
            Kind::One => vec![self.paper((self.one, 0.0))],
            k => own[..k.points()].iter().map(|p| self.paper(*p)).collect(),
        }
    }

    /// All directions, those with a vanishing point first.
    pub fn axes(&self) -> Vec<Axis> {
        let (c, s) = self.level();
        let way = |degrees: f32| {
            let (s, c) = (self.tilt + degrees.to_radians()).sin_cos();
            Axis::Way((c, s))
        };
        let mut out: Vec<Axis> = self.points().into_iter().map(Axis::Point).collect();
        match self.kind {
            Kind::One => out.extend([Axis::Way((c, s)), Axis::Way((-s, c))]),
            Kind::Two => out.push(Axis::Way((-s, c))),
            Kind::Three => {}
            Kind::Isometric => out.extend([way(30.0), way(-30.0), way(90.0)]),
            Kind::Square => out.extend([way(0.0), way(90.0)]),
        }
        out
    }

    // ---- Drawing along it --------------------------------------------------

    /// The direction that somebody means who goes from one place to another.
    pub fn nearest(&self, from: Point, to: Point) -> Option<usize> {
        let d = unit((to.0 - from.0, to.1 - from.1))?;
        let near = |a: &Axis| a.at(from).map_or(-1.0, |w| (w.0 * d.0 + w.1 * d.1).abs());
        let axes = self.axes();
        (0..axes.len()).max_by(|a, b| near(&axes[*a]).total_cmp(&near(&axes[*b])))
    }

    /// The point next to `to` on the line that goes from `from` along a
    /// direction.
    pub fn along(&self, axis: usize, from: Point, to: Point) -> Point {
        let Some(w) = self.axes().get(axis).and_then(|a| a.at(from)) else { return to };
        let t = (to.0 - from.0) * w.0 + (to.1 - from.1) * w.1;
        (from.0 + w.0 * t, from.1 + w.1 * t)
    }

    /// Both at once.
    pub fn snap(&self, from: Point, to: Point) -> Point {
        self.nearest(from, to).map_or(to, |a| self.along(a, from, to))
    }

    /// A rectangle on one side of a box, from one corner to the opposite one.
    /// None if there is no such thing: it cannot reach across the horizon.
    pub fn rect(&self, plane: usize, a: Point, b: Point) -> Option<Side> {
        let planes = self.kind.planes();
        let [i, j] = planes[plane.min(planes.len() - 1)].1;
        let axes = self.axes();
        let (i, j) = (axes[i].whole(), axes[j].whole());
        // Where this side vanishes. What is in front of us is all on one side
        // of it.
        let end = cross(i, j);
        let side = |p: Point| end[0] * p.0 as f64 + end[1] * p.1 as f64 + end[2];
        if side(a) * side(b) <= 0.0 && (end[0] != 0.0 || end[1] != 0.0) {
            return None;
        }
        let (p, q) = (whole(a), whole(b));
        let corners = [a, meet([p, i], [q, j])?, b, meet([q, i], [p, j])?];
        Side::new(corners)
    }

    // ---- Changing it --------------------------------------------------------

    /// Moves a vanishing point. The horizon goes along, unless the point is to
    /// stay on it as it is.
    pub fn set_point(&mut self, i: usize, to: Point, stay: bool) {
        let (u, v) = self.local(to);
        let u = u.clamp(-FAR, FAR);
        match (self.kind, i) {
            (_, 2) => return self.third = (u, v.clamp(-FAR, FAR)),
            (Kind::One, _) => self.one = u,
            _ => self.two[i.min(1)] = u,
        }
        if !stay {
            self.eye = self.paper((0.0, v));
        }
    }

    /// Turns the scene: the other point of the horizon moves as well, so that
    /// corners stay square.
    pub fn turn_scene(&mut self, i: usize, to: Point) {
        let i = i.min(1);
        let f = -self.two[0] * self.two[1];
        let u = self.local(to).0;
        // On the way from one side to the other it goes through the far end.
        let u = if u.abs() < 1.0 { 1.0f32.copysign(u) } else { u };
        if f > 1.0 && self.kind.points() >= 2 {
            self.two[i] = u.clamp(-FAR, FAR);
            self.two[1 - i] = (-f / u).clamp(-FAR, FAR);
        }
    }

    /// Lifts or lowers the horizon until it goes through a point.
    pub fn set_horizon(&mut self, through: Point) {
        let v = self.local(through).1;
        self.eye = self.paper((0.0, v));
    }

    /// Turns it around a point of the horizon. It rests when it is level.
    pub fn set_tilt(&mut self, tilt: f32, around: Point) {
        let u = self.local(around).0;
        let rest = if self.kind == Kind::Square || self.kind == Kind::Isometric { FRAC_PI_2 } else { PI };
        let near = (tilt / rest).round() * rest;
        self.tilt = turned(if (tilt - near).abs() < 0.0175 { near } else { tilt });
        if self.has_horizon() {
            let (c, s) = self.level();
            self.eye = (around.0 - u * c, around.1 - u * s);
        }
    }

    /// Lets a direction go from one place to another one: its vanishing point
    /// moves along the horizon.
    pub fn aim(&mut self, axis: usize, from: Point, to: Point) {
        let (a, b) = (self.local(from), self.local(to));
        let (du, dv) = (b.0 - a.0, b.1 - a.1);
        if du.hypot(dv) < 1e-3 {
            return;
        }
        // Where the line is at a height.
        let at = |v: f32| {
            let u = if dv.abs() < 1e-6 { f32::INFINITY.copysign(du) } else { a.0 + du * ((v - a.1) / dv) };
            u.clamp(-FAR, FAR)
        };
        match (self.kind, axis) {
            (Kind::Isometric | Kind::Square, _) => {
                let was = [30.0, if self.kind == Kind::Square { 90.0 } else { -30.0 }, 90.0][axis.min(2)];
                let was: f32 = if self.kind == Kind::Square && axis == 0 { 0.0 } else { was };
                let now = (to.1 - from.1).atan2(to.0 - from.0) - was.to_radians();
                // A line has two ends.
                let now = if turned(now - self.tilt).abs() > FRAC_PI_2 { now + PI } else { now };
                self.set_tilt(turned(now), from);
            }
            (Kind::Three, 2) => self.third.0 = at(self.third.1),
            (Kind::One, 0) => self.one = at(0.0),
            (Kind::Two | Kind::Three, 0 | 1) => self.two[axis] = at(0.0),
            _ => {}
        }
    }

    /// The perspective of a drawing, from lines traced along its edges. Every
    /// two of them go to the same vanishing point. `middle` is that of the
    /// picture.
    pub fn traced(&self, lines: &[[Point; 2]], middle: Point) -> Guide {
        let mut out = *self;
        let found: Vec<Point> = lines.chunks_exact(2).take(self.kind.points()).map(|l| vanishing(l[0], l[1])).collect();
        if let Some(a) = found.first() {
            // Which of the two it is shows when the other one is known.
            let i = usize::from(self.kind != Kind::One && self.local(*a).0 > self.local(middle).0);
            out.set_point(i, *a, false);
        }
        if let [mut a, mut b, ..] = found[..] {
            if a.0 > b.0 {
                std::mem::swap(&mut a, &mut b);
            }
            // By hand nobody draws it quite level.
            let tilt = (b.1 - a.1).atan2(b.0 - a.0);
            out.tilt = if tilt.abs() < 0.06 { 0.0 } else { tilt };
            // The nearer one is known best.
            let far = |p: Point| (p.0 - middle.0).hypot(p.1 - middle.1).max(1.0);
            let (wa, wb) = (1.0 / far(a), 1.0 / far(b));
            let k = wb / (wa + wb);
            out.eye = (a.0 + (b.0 - a.0) * k, a.1 + (b.1 - a.1) * k);
            let u = out.local(middle).0;
            out.eye = out.paper((u, 0.0));
            out.two = [out.local(a).0, out.local(b).0].map(|u| u.clamp(-FAR, FAR));
        }
        if let Some(c) = found.get(2) {
            out.set_point(2, *c, true);
        }
        out.sane()
    }

    // ---- Painting it --------------------------------------------------------

    /// The lines of the grid within a rectangle of the paper. `scale` is how
    /// many pixels of the screen one of the paper has: lines that would be too
    /// close to each other are left out.
    pub fn lines(&self, area: [f32; 4], middle: Point, scale: f32) -> Vec<Line> {
        let mut out = Vec::new();
        for (axis, a) in self.axes().into_iter().enumerate() {
            match a {
                Axis::Point(v) => self.fan(axis, v, area, middle, scale, &mut out),
                // With a vanishing point these would only be in the way.
                Axis::Way(w) if !self.has_horizon() => self.parallel(axis, w, area, scale, &mut out),
                Axis::Way(_) => {}
            }
        }
        out
    }

    fn fan(&self, axis: usize, v: Point, area: [f32; 4], middle: Point, scale: f32, out: &mut Vec<Line>) {
        /// Closer than this on the screen lines end.
        const ROOM: f32 = 7.0;
        let [x0, y0, x1, y1] = area;
        let away = (v.0 - middle.0).hypot(v.1 - middle.1).max(self.spacing * 6.0).min(FAR);
        // Only a few different numbers of lines, so that they do not change all
        // the time while somebody moves the point.
        let want = TAU * away / self.spacing;
        let n = (0..64).map(|i| (32u32 << (i / 2).min(24)) + (16u32 << (i / 2).min(24)) * (i % 2));
        let n = n.into_iter().find(|n| *n as f32 * 1.2 >= want).unwrap_or(1 << 24);
        let step = TAU / n as f32;
        let corners = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)];
        let inside = v.0 > x0 && v.0 < x1 && v.1 > y0 && v.1 < y1;
        let (first, last) = if inside {
            (0, n as i64 - 1)
        } else {
            // What can be seen of them from there.
            let ahead = ((y0 + y1) / 2.0 - v.1).atan2((x0 + x1) / 2.0 - v.0);
            let off = corners.map(|c| turned((c.1 - v.1).atan2(c.0 - v.0) - ahead));
            let base = turned(ahead - self.tilt);
            let low = off.iter().copied().fold(f32::MAX, f32::min);
            let high = off.iter().copied().fold(f32::MIN, f32::max);
            (((base + low) / step).ceil() as i64, ((base + high) / step).floor() as i64)
        };
        if last - first > 4000 {
            return;
        }
        for i in first..=last {
            // The horizon is painted by itself.
            if axis < 2 && i.rem_euclid(n as i64 / 2) == 0 {
                continue;
            }
            let round = (i.rem_euclid(n as i64) as u32).trailing_zeros().min(4);
            let near = ROOM / (scale * step * (1 << round) as f32);
            let (s, c) = (self.tilt + i as f32 * step).sin_cos();
            let from = (v.0 + c * near, v.1 + s * near);
            let reach = corners.iter().map(|p| (p.0 - v.0).hypot(p.1 - v.1)).fold(0.0, f32::max);
            if near < reach {
                let to = (v.0 + c * reach, v.1 + s * reach);
                out.extend(clipped(from, to, area).map(|(from, to)| Line { from, to, axis, strong: round >= 3 }));
            }
        }
    }

    fn parallel(&self, axis: usize, w: Point, area: [f32; 4], scale: f32, out: &mut Vec<Line>) {
        let [x0, y0, x1, y1] = area;
        let mut step = self.spacing;
        while step * scale < 9.0 {
            step *= 2.0;
        }
        let side = (-w.1, w.0);
        let off = |p: Point| (p.0 - self.corner.0) * side.0 + (p.1 - self.corner.1) * side.1;
        let all = [(x0, y0), (x1, y0), (x1, y1), (x0, y1)].map(off);
        let low = (all.iter().copied().fold(f32::MAX, f32::min) / step).ceil() as i64;
        let high = (all.iter().copied().fold(f32::MIN, f32::max) / step).floor() as i64;
        let reach = (x1 - x0).hypot(y1 - y0) + (self.corner.0 - x0).hypot(self.corner.1 - y0);
        for i in (low..=high).take(4000) {
            let d = i as f32 * step;
            let p = (self.corner.0 + side.0 * d, self.corner.1 + side.1 * d);
            let ends = [-reach, reach].map(|t| (p.0 + w.0 * t, p.1 + w.1 * t));
            out.extend(clipped(ends[0], ends[1], area).map(|(from, to)| Line { from, to, axis, strong: i % 4 == 0 }));
        }
    }
}

/// An angle between -180 and 180 degrees.
fn turned(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

/// Where two lines go. Hardly ever is there no such place, and then it is far
/// away.
fn vanishing(a: [Point; 2], b: [Point; 2]) -> Point {
    let mid = |l: [Point; 2]| ((l[0].0 + l[1].0) / 2.0, (l[0].1 + l[1].1) / 2.0);
    let (ma, mb) = (mid(a), mid(b));
    let near = |p: &Point| (p.0 - ma.0).hypot(p.1 - ma.1) < FAR / 10.0;
    meet(a.map(whole), b.map(whole)).filter(near).unwrap_or_else(|| {
        let w = unit((a[1].0 - a[0].0, a[1].1 - a[0].1)).unwrap_or((1.0, 0.0));
        let m = ((ma.0 + mb.0) / 2.0, (ma.1 + mb.1) / 2.0);
        (m.0 + w.0 * FAR / 10.0, m.1 + w.1 * FAR / 10.0)
    })
}

/// The part of a line that is in a rectangle.
pub fn clipped(a: Point, b: Point, [x0, y0, x1, y1]: [f32; 4]) -> Option<(Point, Point)> {
    let d = (b.0 - a.0, b.1 - a.1);
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (p, q) in [(-d.0, a.0 - x0), (d.0, x1 - a.0), (-d.1, a.1 - y0), (d.1, y1 - a.1)] {
        if p == 0.0 {
            if q < 0.0 {
                return None;
            }
        } else if p < 0.0 {
            t0 = t0.max(q / p);
        } else {
            t1 = t1.min(q / p);
        }
    }
    (t0 < t1).then_some(((a.0 + d.0 * t0, a.1 + d.1 * t0), (a.0 + d.0 * t1, a.1 + d.1 * t1)))
}

/// A rectangle in perspective.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Side {
    pub corners: [Point; 4],
    /// From a square with sides of 1 to the paper.
    m: [f64; 8],
}

impl Side {
    fn new(corners: [Point; 4]) -> Option<Side> {
        let p = corners.map(|p| (p.0 as f64, p.1 as f64));
        let sum = (p[0].0 - p[1].0 + p[2].0 - p[3].0, p[0].1 - p[1].1 + p[2].1 - p[3].1);
        let (d1, d2) = ((p[1].0 - p[2].0, p[1].1 - p[2].1), (p[3].0 - p[2].0, p[3].1 - p[2].1));
        let den = d1.0 * d2.1 - d2.0 * d1.1;
        if den.abs() < 1e-6 {
            return None;
        }
        let g = (sum.0 * d2.1 - d2.0 * sum.1) / den;
        let h = (d1.0 * sum.1 - sum.0 * d1.1) / den;
        let m = [
            p[1].0 - p[0].0 + g * p[1].0,
            p[3].0 - p[0].0 + h * p[3].0,
            p[0].0,
            p[1].1 - p[0].1 + g * p[1].1,
            p[3].1 - p[0].1 + h * p[3].1,
            p[0].1,
            g,
            h,
        ];
        m.iter().all(|v| v.is_finite()).then_some(Side { corners, m })
    }

    /// A place on it: from 0 to 1 it is between the edges. None behind us.
    pub fn at(&self, u: f32, v: f32) -> Option<Point> {
        let (u, v, m) = (u as f64, v as f64, &self.m);
        let w = m[6] * u + m[7] * v + 1.0;
        (w > 1e-6).then(|| (((m[0] * u + m[1] * v + m[2]) / w) as f32, ((m[3] * u + m[4] * v + m[5]) / w) as f32))
    }

    /// The circle that fits into it.
    pub fn circle(&self) -> Vec<Point> {
        let size = self.corners.iter().zip(self.corners.iter().cycle().skip(1));
        let around: f32 = size.map(|(a, b)| (a.0 - b.0).hypot(a.1 - b.1)).sum();
        let n = (around / 4.0).clamp(24.0, 720.0) as usize;
        let at = |i: usize| (i as f32 / n as f32 * TAU).sin_cos();
        (0..n).map(at).filter_map(|(s, c)| self.at(0.5 + 0.5 * c, 0.5 + 0.5 * s)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PAPER: IRect = IRect::new(0, 0, 1920, 1080);
    const MIDDLE: Point = (960.0, 540.0);

    fn near(a: Point, b: Point, by: f32) -> bool {
        (a.0 - b.0).hypot(a.1 - b.1) < by
    }

    /// How far a point is from a line.
    fn off(p: Point, a: Point, b: Point) -> f32 {
        let d = unit((b.0 - a.0, b.1 - a.1)).unwrap();
        ((p.0 - a.0) * d.1 - (p.1 - a.1) * d.0).abs()
    }

    #[test]
    fn strokes_go_to_the_vanishing_point_that_is_meant() {
        let g = Guide::new(Kind::Two, PAPER);
        let [l, r] = g.points()[..] else { panic!() };
        let from = (900.0, 800.0);
        // Roughly to the left and up, then to the right, then down.
        for (to, axis) in [((700.0, 760.0), 0), ((1100.0, 780.0), 1), ((905.0, 1000.0), 2)] {
            assert_eq!(g.nearest(from, to), Some(axis));
            let p = g.snap(from, to);
            assert!(near(p, to, 80.0));
            match axis {
                2 => assert_eq!(p.0, from.0),
                _ => assert!(off([l, r][axis], from, p) < 1.0),
            }
        }
        // The other way along the same line is as good.
        assert_eq!(g.nearest(from, (1100.0, 860.0)), Some(0));
        assert_eq!(g.nearest(from, from), None);
    }

    #[test]
    fn one_point_has_level_and_upright_lines_too() {
        let g = Guide::new(Kind::One, PAPER);
        let from = (300.0, 900.0);
        assert_eq!(g.snap(from, (500.0, 910.0)), (500.0, 900.0));
        assert_eq!(g.snap(from, (310.0, 700.0)), (300.0, 700.0));
        assert!(off(g.points()[0], from, g.snap(from, (400.0, 830.0))) < 1.0);
    }

    #[test]
    fn vanishing_points_never_leave_the_horizon() {
        let mut g = Guide::new(Kind::Three, PAPER);
        g.set_tilt(0.2, g.eye);
        g.set_point(0, (-400.0, 200.0), false);
        assert!(near(g.points()[0], (-400.0, 200.0), 0.5), "it is where it was put");
        g.set_point(1, (3000.0, 400.0), true);
        let all = g.points();
        assert!(g.below(all[0]).abs() < 0.01 && g.below(all[1]).abs() < 0.5);
        assert!(near(all[0], (-400.0, 200.0), 0.5), "the other one stayed");
        g.set_horizon((960.0, 100.0));
        assert!(g.below((960.0, 100.0)).abs() < 0.01);
        g.set_tilt(0.01, (960.0, 100.0));
        assert_eq!(g.tilt, 0.0, "it rests when it is level");
        assert!(near((960.0, g.eye.1), (960.0, 100.0), 0.5));
    }

    #[test]
    fn an_arm_moves_its_point_along_the_horizon() {
        let mut g = Guide::new(Kind::Two, PAPER);
        let height = g.eye.1;
        g.aim(0, (960.0, 900.0), (760.0, 800.0));
        let p = g.points()[0];
        assert!((p.1 - height).abs() < 0.01 && off(p, (960.0, 900.0), (760.0, 800.0)) < 0.1);
        // Level lines go on for ever.
        g.aim(1, (960.0, 900.0), (1200.0, 900.0));
        assert!(g.points()[1].0 >= FAR && g.sane() == g);
        let mut g = Guide::new(Kind::Isometric, PAPER);
        g.aim(0, (0.0, 0.0), (100.0, 100.0));
        assert!((g.tilt.to_degrees() - 15.0).abs() < 0.01);
        g.aim(0, (0.0, 0.0), (-100.0, -58.0));
        assert_eq!(g.tilt, 0.0, "from its other end");
    }

    #[test]
    fn turning_the_scene_keeps_corners_square() {
        let mut g = Guide::new(Kind::Two, PAPER);
        let square = |g: &Guide| g.two[0] * g.two[1];
        let was = square(&g);
        g.turn_scene(0, (g.eye.0 - 700.0, 0.0));
        assert_eq!(g.two[0], -700.0);
        assert!((square(&g) / was - 1.0).abs() < 1e-4);
        g.turn_scene(1, (g.eye.0 + 5.0, 0.0));
        assert!(g.two[0] <= -300_000.0 && g.sane() == g);
    }

    #[test]
    fn a_box_in_perspective_has_edges_that_vanish() {
        let g = Guide::new(Kind::Two, PAPER);
        let [l, r] = g.points()[..] else { panic!() };
        let (a, b) = ((960.0, 1000.0), (1000.0, 700.0));
        let s = g.rect(0, a, b).unwrap();
        assert_eq!((s.corners[0], s.corners[2]), (a, b));
        assert!(off(l, a, s.corners[1]) < 1.0 && off(l, b, s.corners[3]) < 1.0);
        assert!(off(r, a, s.corners[3]) < 1.0 && off(r, b, s.corners[1]) < 1.0);
        for (at, c) in [(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)].iter().zip(s.corners) {
            assert!(near(s.at(at.0, at.1).unwrap(), c, 0.1));
        }
        // The middle is where the diagonals meet.
        let m = s.at(0.5, 0.5).unwrap();
        assert!(off(m, a, b) < 0.1 && off(m, s.corners[1], s.corners[3]) < 0.1);
        assert!(s.circle().iter().all(|p| p.1 < 1000.0 && p.1 > 700.0));
        assert_eq!(g.rect(0, a, (1000.0, 200.0)), None, "no floor reaches across the horizon");
        assert!(g.rect(1, a, (700.0, 200.0)).is_some(), "but a wall does");
        let g = Guide::new(Kind::Square, PAPER);
        let s = g.rect(0, (10.0, 20.0), (110.0, 220.0)).unwrap();
        assert!(near(s.corners[1], (110.0, 20.0), 0.01) && near(s.corners[3], (10.0, 220.0), 0.01));
    }

    #[test]
    fn traced_edges_give_the_perspective() {
        let mut real = Guide::new(Kind::Three, PAPER);
        (real.eye, real.two) = ((960.0, 300.0), [-1500.0, 900.0]);
        real.third = (100.0, 4000.0);
        let v = real.points();
        let edge = |p: Point, to: Point, by: f32| [p, (p.0 + (to.0 - p.0) * by, p.1 + (to.1 - p.1) * by)];
        let lines = [
            edge((900.0, 900.0), v[1], 0.4),
            edge((900.0, 500.0), v[1], 0.4),
            edge((900.0, 900.0), v[0], 0.2),
            edge((900.0, 500.0), v[0], 0.2),
            edge((900.0, 500.0), v[2], 0.1),
            edge((400.0, 500.0), v[2], 0.1),
        ];
        let start = Guide::new(Kind::Three, PAPER);
        assert_eq!(start.traced(&lines[..1], MIDDLE), start, "one line says nothing");
        let first = start.traced(&lines[..3], MIDDLE);
        assert!(near(first.points()[1], v[1], 3.0), "{:?} {:?}", first.points(), v);
        let all = start.traced(&lines, MIDDLE);
        for (a, b) in all.points().into_iter().zip(v) {
            assert!(near(a, b, 12.0), "{a:?} {b:?}");
        }
        assert_eq!(all.tilt, 0.0);
        let level = [[(0.0, 100.0), (500.0, 100.0)], [(0.0, 400.0), (500.0, 400.0)]];
        assert!(Guide::new(Kind::One, PAPER).traced(&level, MIDDLE).points()[0].0 > 50_000.0);
    }

    #[test]
    fn the_grid_fills_the_view_and_no_more() {
        let area = [0.0, 0.0, 1920.0, 1080.0];
        for kind in Kind::ALL {
            let g = Guide::new(kind, PAPER);
            for (scale, area) in
                [(1.0, area), (0.05, [-9000.0, -9000.0, 9000.0, 9000.0]), (20.0, [0.0, 0.0, 90.0, 50.0])]
            {
                let lines = g.lines(area, MIDDLE, scale);
                assert!(lines.len() < 700, "{kind:?} {scale}: {}", lines.len());
                let ok = |p: Point| {
                    p.0 >= area[0] - 1.0 && p.0 <= area[2] + 1.0 && p.1 >= area[1] - 1.0 && p.1 <= area[3] + 1.0
                };
                assert!(lines.iter().all(|l| ok(l.from) && ok(l.to)));
            }
            let lines = g.lines(area, MIDDLE, 1.0);
            assert!(lines.len() > 20, "{kind:?}: {}", lines.len());
            for l in &lines {
                if let Axis::Point(v) = g.axes()[l.axis] {
                    assert!(off(v, l.from, l.to) < 2.0);
                }
            }
        }
    }

    #[test]
    fn far_away_points_do_no_harm() {
        let mut g = Guide::new(Kind::Two, PAPER);
        g.two = [-FAR, FAR];
        let lines = g.lines([0.0, 0.0, 1920.0, 1080.0], MIDDLE, 1.0);
        assert!((10..200).contains(&lines.len()), "{}", lines.len());
        let odd = Guide { tilt: f32::NAN, spacing: -4.0, eye: (f32::INFINITY, 0.0), ..g }.sane();
        assert_eq!((odd.tilt, odd.spacing, odd.eye), (0.0, 4.0, (0.0, 0.0)));
    }
}

//! Clean shapes from rough strokes: a line that is held at its end becomes the
//! line, arc, ellipse or box that was meant.
//!
//! [`Rough`] looks at a stroke and knows what else it could be. The [`Shape`]
//! it gives is held by a few points that can be moved afterwards.

use crate::brush::InputSample;
use crate::geom::Affine;
use crate::guide::{Guide, Kind as GuideKind, Point};
use std::f32::consts::{FRAC_PI_2, PI, TAU};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Kind {
    Line,
    Arc,
    /// One sweep that bends as it likes.
    Curve,
    Polyline,
    Ellipse,
    Circle,
    Triangle,
    Quad,
    Rectangle,
    Square,
    Polygon,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Line => "Line",
            Kind::Arc => "Arc",
            Kind::Curve => "Curve",
            Kind::Polyline => "Polyline",
            Kind::Ellipse => "Ellipse",
            Kind::Circle => "Circle",
            Kind::Triangle => "Triangle",
            Kind::Quad => "Quadrilateral",
            Kind::Rectangle => "Rectangle",
            Kind::Square => "Square",
            Kind::Polygon => "Polygon",
        }
    }

    pub fn closed(self) -> bool {
        !matches!(self, Kind::Line | Kind::Arc | Kind::Curve | Kind::Polyline)
    }
}

/// A shape, held by its points:
///
/// * lines, polylines and everything with corners: the corners
/// * arcs: the start, any place on the way and the end
/// * curves: the four points of a Bezier curve
/// * ellipses: the middle and the ends of both axes; circles: the middle and
///   one place on it
#[derive(Clone, PartialEq, Debug)]
pub struct Shape {
    pub kind: Kind,
    pub points: Vec<Point>,
}

fn dist(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

fn mix(a: Point, b: Point, t: f32) -> Point {
    (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
}

fn middle(points: &[Point]) -> Point {
    let n = points.len().max(1) as f32;
    points.iter().fold((0.0, 0.0), |s, p| (s.0 + p.0 / n, s.1 + p.1 / n))
}

/// From a point to a line that ends.
fn to_edge(p: Point, a: Point, b: Point) -> f32 {
    let d = (b.0 - a.0, b.1 - a.1);
    let l = d.0 * d.0 + d.1 * d.1;
    let t = if l > 0.0 { (((p.0 - a.0) * d.0 + (p.1 - a.1) * d.1) / l).clamp(0.0, 1.0) } else { 0.0 };
    dist(p, mix(a, b, t))
}

/// Twice the area, with its direction.
fn area(points: &[Point]) -> f32 {
    let next = points.iter().cycle().skip(1);
    points.iter().zip(next).map(|(a, b)| a.0 * b.1 - b.0 * a.1).sum()
}

/// An angle between -180 and 180 degrees.
fn turned(a: f32) -> f32 {
    (a + PI).rem_euclid(TAU) - PI
}

/// The circle through three points: its middle and size. None if they are on a
/// line.
fn circle(a: Point, b: Point, c: Point) -> Option<(Point, f32)> {
    let (bx, by, cx, cy) = (b.0 - a.0, b.1 - a.1, c.0 - a.0, c.1 - a.1);
    let d = 2.0 * (bx * cy - by * cx);
    if d.abs() < 1e-3 * (dist(a, b) + dist(b, c)).max(1e-6) {
        return None;
    }
    let (bb, cc) = (bx * bx + by * by, cx * cx + cy * cy);
    let m = ((cy * bb - by * cc) / d, (bx * cc - cx * bb) / d);
    let r = m.0.hypot(m.1);
    (r < 1.0e5).then_some(((a.0 + m.0, a.1 + m.1), r))
}

fn bezier(p: &[Point], t: f32) -> Point {
    let s = 1.0 - t;
    let w = [s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t];
    p.iter().zip(w).fold((0.0, 0.0), |o, (p, w)| (o.0 + p.0 * w, o.1 + p.1 * w))
}

impl Shape {
    pub fn new(kind: Kind, points: Vec<Point>) -> Shape {
        Shape { kind, points }
    }

    /// What it turns around and grows from.
    pub fn center(&self) -> Point {
        match self.kind {
            Kind::Ellipse | Kind::Circle => self.points[0],
            k if k.closed() => middle(&self.points),
            _ => self.points[0],
        }
    }

    fn each(&self, f: impl Fn(Point) -> Point) -> Shape {
        Shape { kind: self.kind, points: self.points.iter().map(|p| f(*p)).collect() }
    }

    /// The middle and the two axes of an ellipse.
    fn axes(&self) -> (Point, Point, Point) {
        let c = self.points[0];
        let a = (self.points[1].0 - c.0, self.points[1].1 - c.1);
        let b = match self.points.get(2) {
            Some(b) => (b.0 - c.0, b.1 - c.1),
            None => (-a.1, a.0),
        };
        (c, a, b)
    }

    /// Places along it, about `step` apart, with all corners among them. A
    /// closed one does not come back to its start.
    pub fn outline(&self, step: f32) -> Vec<Point> {
        self.ways(step).into_iter().map(|w| self.at(w)).collect()
    }

    /// The same places, as [`Shape::at`] takes them.
    fn ways(&self, step: f32) -> Vec<f32> {
        let p = &self.points;
        let count = |len: f32| (len / step).ceil().clamp(1.0, 4000.0) as usize;
        let evenly = |n: usize| (0..=n).map(|i| i as f32 / n as f32).collect::<Vec<f32>>();
        match self.kind {
            Kind::Arc => evenly(match self.bow() {
                Some((_, r, _, sweep)) => count(sweep.abs() * r),
                None => count(dist(p[0], p[2])),
            }),
            Kind::Curve => evenly(count(dist(p[0], p[1]) + dist(p[1], p[2]) + dist(p[2], p[3]))),
            Kind::Ellipse | Kind::Circle => {
                let (_, a, b) = self.axes();
                let mut all = evenly(count(PI * (a.0.hypot(a.1) + b.0.hypot(b.1))).max(16));
                all.pop();
                all
            }
            _ => {
                let mut out = Vec::new();
                let edges = self.edges();
                for i in 0..edges {
                    let n = count(dist(p[i], p[(i + 1) % p.len()]));
                    out.extend((0..n).map(|k| (i as f32 + k as f32 / n as f32) / edges as f32));
                }
                if !self.kind.closed() {
                    out.push(1.0);
                }
                out
            }
        }
    }

    /// A place on it, from 0 at its start to 1 at its end. Closed ones go on
    /// around.
    fn at(&self, way: f32) -> Point {
        let p = &self.points;
        let way = if self.kind.closed() { way.rem_euclid(1.0) } else { way.clamp(0.0, 1.0) };
        match self.kind {
            Kind::Arc => match self.bow() {
                Some((c, r, from, sweep)) => {
                    let (s, k) = (from + sweep * way).sin_cos();
                    (c.0 + r * k, c.1 + r * s)
                }
                None => mix(p[0], p[2], way),
            },
            Kind::Curve => bezier(p, way),
            Kind::Ellipse | Kind::Circle => {
                let (c, a, b) = self.axes();
                let (s, k) = (way * TAU).sin_cos();
                (c.0 + a.0 * k + b.0 * s, c.1 + a.1 * k + b.1 * s)
            }
            _ => {
                let edges = self.edges();
                let i = ((way * edges as f32 + 1e-4) as usize).min(edges - 1);
                let t = (way * edges as f32 - i as f32).clamp(0.0, 1.0);
                mix(p[i], p[(i + 1) % p.len()], t)
            }
        }
    }

    fn edges(&self) -> usize {
        if self.kind.closed() {
            self.points.len()
        } else {
            self.points.len() - 1
        }
    }

    /// An arc: its middle and size, where it begins and how far it goes. None
    /// if it is straight.
    fn bow(&self) -> Option<(Point, f32, f32, f32)> {
        let p = &self.points;
        let (c, r) = circle(p[0], p[1], p[2])?;
        let angle = |p: Point| (p.1 - c.1).atan2(p.0 - c.0);
        let from = angle(p[0]);
        let [mid, end] = [p[1], p[2]].map(|p| (angle(p) - from).rem_euclid(TAU));
        // Whichever way comes past the point in between.
        Some((c, r, from, if mid <= end { end } else { end - TAU }))
    }

    /// What a stroke along it would have been like, with the pressure of the
    /// rough one.
    pub fn samples(&self, rough: &[InputSample]) -> Vec<InputSample> {
        let mut line = self.outline(1.5);
        let (Some(first), Some(last)) = (rough.first(), rough.last()) else { return Vec::new() };
        let closed = self.kind.closed();
        if closed {
            // From where it was begun, and the same way around.
            let way: Vec<Point> = rough.iter().map(|s| (s.x, s.y)).collect();
            if area(&way) * area(&line) < 0.0 {
                line.reverse();
            }
            let near = |i: &usize| dist(line[*i], way[0]);
            let start = (0..line.len()).min_by(|a, b| near(a).total_cmp(&near(b))).unwrap_or(0);
            line.rotate_left(start);
            line.push(line[0]);
        }
        let feel = Feel::new(rough);
        let mut far = vec![0.0];
        for w in line.windows(2) {
            far.push(far[far.len() - 1] + dist(w[0], w[1]));
        }
        let all = far[far.len() - 1].max(1e-3);
        let time = (last.time - first.time).max(0.05);
        let sample = |(p, far): (&Point, &f32)| {
            let t = far / all;
            let pressure = if closed { feel.around(t) } else { feel.at(t) };
            InputSample { x: p.0, y: p.1, pressure, time: first.time + time * t as f64, ..feel.pen }
        };
        line.iter().zip(&far).map(sample).collect()
    }

    // ---- Changing it ---------------------------------------------------------

    /// Turns it around its middle, or around where it begins if it is open,
    /// along with a pen that goes from one place to another.
    pub fn turning(&self, from: Point, to: Point) -> Affine {
        let c = self.center();
        // Right at the middle there is no direction.
        if dist(from, c) < 1.0 || dist(to, c) < 1.0 {
            return Affine::IDENTITY;
        }
        let angle = |p: Point| (p.1 - c.1).atan2(p.0 - c.0);
        self.about(&Affine::rotate(turned(angle(to) - angle(from))))
    }

    /// The same for its size.
    pub fn sizing(&self, from: Point, to: Point) -> Affine {
        let c = self.center();
        let before = dist(from, c);
        if before < 1.0 {
            return Affine::IDENTITY;
        }
        let k = (dist(to, c) / before).max(0.02);
        self.about(&Affine::scale(k, k))
    }

    fn about(&self, m: &Affine) -> Affine {
        let c = self.center();
        Affine::translate(-c.0, -c.1).then(m).then(&Affine::translate(c.0, c.1))
    }

    pub fn moved(&self, m: &Affine) -> Shape {
        self.each(|p| m.apply(p.0, p.1))
    }

    /// Moves one of its points. What makes it a rectangle or an ellipse stays.
    pub fn with_point(&self, i: usize, to: Point) -> Shape {
        let mut out = self.clone();
        let p = &self.points;
        match self.kind {
            Kind::Ellipse | Kind::Circle if i == 0 => {
                let d = (to.0 - p[0].0, to.1 - p[0].1);
                return self.each(|p| (p.0 + d.0, p.1 + d.1));
            }
            Kind::Ellipse => {
                let (c, a, b) = self.axes();
                let d = (to.0 - c.0, to.1 - c.1);
                let new = d.0.hypot(d.1).max(0.5);
                let (own, other) = if i == 1 { (a, b) } else { (b, a) };
                let turn = turned(d.1.atan2(d.0) - own.1.atan2(own.0));
                let (s, cos) = turn.sin_cos();
                out.points[i] =
                    (c.0 + d.0 / d.0.hypot(d.1).max(1e-3) * new, c.1 + d.1 / d.0.hypot(d.1).max(1e-3) * new);
                out.points[3 - i] = (c.0 + other.0 * cos - other.1 * s, c.1 + other.0 * s + other.1 * cos);
            }
            Kind::Rectangle | Kind::Square => {
                let far = p[(i + 2) % 4];
                let unit = |a: Point, b: Point| {
                    let l = dist(a, b).max(1e-3);
                    ((b.0 - a.0) / l, (b.1 - a.1) / l)
                };
                let (u, v) = (unit(far, p[(i + 3) % 4]), unit(far, p[(i + 1) % 4]));
                let d = (to.0 - far.0, to.1 - far.1);
                let (mut w, mut h) = (d.0 * u.0 + d.1 * u.1, d.0 * v.0 + d.1 * v.1);
                if self.kind == Kind::Square {
                    let size = (w.abs() + h.abs()) / 2.0;
                    (w, h) = (size.copysign(w), size.copysign(h));
                }
                out.points[(i + 3) % 4] = (far.0 + u.0 * w, far.1 + u.1 * w);
                out.points[(i + 1) % 4] = (far.0 + v.0 * h, far.1 + v.1 * h);
                out.points[i] = (far.0 + u.0 * w + v.0 * h, far.1 + u.1 * w + v.1 * h);
            }
            _ => out.points[i] = to,
        }
        out
    }

    /// As even as it gets: circles, squares, triangles with three equal sides,
    /// and lines in steps of 15 degrees.
    pub fn even(&self) -> Shape {
        match self.kind {
            Kind::Line => {
                let (a, b) = (self.points[0], self.points[1]);
                let step = PI / 12.0;
                let angle = ((b.1 - a.1).atan2(b.0 - a.0) / step).round() * step;
                let l = dist(a, b);
                Shape::new(Kind::Line, vec![a, (a.0 + l * angle.cos(), a.1 + l * angle.sin())])
            }
            Kind::Ellipse => {
                let (c, a, b) = self.axes();
                let r = (a.0.hypot(a.1) + b.0.hypot(b.1)) / 2.0;
                let k = r / a.0.hypot(a.1).max(1e-3);
                Shape::new(Kind::Circle, vec![c, (c.0 + a.0 * k, c.1 + a.1 * k)])
            }
            Kind::Triangle => {
                let (c, p) = (self.center(), &self.points);
                let r = p.iter().map(|p| dist(*p, c)).sum::<f32>() / 3.0;
                let way = area(p).signum() * TAU / 3.0;
                // Each corner has a say in how it is turned.
                let say = p.iter().enumerate().map(|(i, p)| ((p.1 - c.1).atan2(p.0 - c.0) - way * i as f32).sin_cos());
                let (s, k) = say.fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
                // An edge that is nearly level is meant to be.
                let step = PI / 6.0;
                let turn = s.atan2(k);
                let near = (turn / step).round() * step;
                let turn = if (turn - near).abs() < 0.14 { near } else { turn };
                let at = |i: usize| (turn + way * i as f32).sin_cos();
                Shape::new(Kind::Triangle, (0..3).map(at).map(|(s, k)| (c.0 + r * k, c.1 + r * s)).collect())
            }
            Kind::Quad | Kind::Rectangle => square(&self.points),
            _ => self.clone(),
        }
    }

    /// Lines and boxes that go along a guide, if they nearly do already.
    pub fn along(&self, guide: &Guide) -> Shape {
        match self.kind {
            Kind::Line => {
                let (a, b) = (self.points[0], self.points[1]);
                let to = guide.snap(a, b);
                // Up to 15 degrees.
                let fits = dist(b, to) < 0.26 * dist(a, b);
                Shape::new(Kind::Line, vec![a, if fits { to } else { b }])
            }
            Kind::Quad | Kind::Rectangle | Kind::Square if guide.kind != GuideKind::Square => {
                let p = &self.points;
                let size = dist(p[0], p[2]).max(dist(p[1], p[3]));
                let mut best: Option<(f32, [Point; 4])> = None;
                for plane in 0..guide.kind.planes().len() {
                    // From either pair of corners, both ways around.
                    for k in 0..4 {
                        let Some(s) = guide.rect(plane, p[k], p[(k + 2) % 4]) else { continue };
                        let off = dist(s.corners[1], p[(k + 1) % 4]) + dist(s.corners[3], p[(k + 3) % 4]);
                        if best.is_none_or(|b| off < b.0) {
                            best = Some((off, s.corners));
                        }
                    }
                }
                match best {
                    Some((off, corners)) if off < 0.5 * size => Shape::new(Kind::Quad, corners.to_vec()),
                    _ => self.clone(),
                }
            }
            _ => self.clone(),
        }
    }
}

/// Everything between a rough stroke and the clean shape it became: which place
/// of the one belongs to which of the other, in the order the pen went.
#[derive(Clone)]
pub struct Between(Vec<Pair>);

#[derive(Clone, Copy)]
struct Pair {
    /// Where on the shape.
    way: f32,
    /// From there to the rough stroke.
    off: Point,
    /// The pen there, and how it would press on the clean one.
    rough: InputSample,
    pressure: f32,
}

impl Between {
    /// So many places are looked at on each of them.
    const PLACES: f32 = 480.0;

    pub fn new(rough: &[InputSample], shape: &Shape) -> Between {
        let way: Vec<Point> = rough.iter().map(|s| (s.x, s.y)).collect();
        let len: f32 = way.windows(2).map(|w| dist(w[0], w[1])).sum();
        if way.len() < 2 || len < 1.0 {
            return Between(Vec::new());
        }
        let hand = evenly(rough, (len / 1.5).clamp(16.0, Self::PLACES) as usize);
        let hand_at: Vec<Point> = hand.iter().map(|s| (s.x, s.y)).collect();
        let around: f32 = shape.outline(8.0).windows(2).map(|w| dist(w[0], w[1])).sum();
        let mut ways = shape.ways((around / Self::PLACES).max(1.5));
        if shape.kind.closed() {
            ways = around_from(shape, ways, &way);
        }
        let line: Vec<Point> = ways.iter().map(|w| shape.at(*w)).collect();
        let feel = Feel::new(rough);
        let pairs = matched(&hand_at, &line);
        let last = pairs.len() - 1;
        // The one that waits for the other makes kinks in what is in between.
        let calm = |k: usize, f: fn(&(usize, usize)) -> usize| {
            let r = 9.min(k).min(last - k);
            pairs[k - r..=k + r].iter().map(|p| f(p) as f32).sum::<f32>() / (2 * r + 1) as f32
        };
        let pair = |k: usize| {
            let (i, j) = (calm(k, |p| p.0), calm(k, |p| p.1));
            let (a, b) = (i as usize, (i as usize + 1).min(hand.len() - 1));
            let rough = hand[a].lerp(&hand[b], i.fract());
            let (a, b) = (j as usize, (j as usize + 1).min(ways.len() - 1));
            let way = ways[a] + (ways[b] - ways[a]) * j.fract();
            let on = shape.at(way);
            let t = j / (ways.len() - 1).max(1) as f32;
            let pressure = if shape.kind.closed() { feel.around(t) } else { feel.at(t) };
            Pair { way, off: (rough.x - on.0, rough.y - on.1), rough, pressure }
        };
        Between((0..=last).map(pair).collect())
    }

    /// A stroke between the two: `clean` is 0 for the rough one and 1 for the
    /// clean one. `shape` may have been changed since, and `placed` is how it
    /// was turned and sized.
    pub fn samples(&self, shape: &Shape, clean: f32, placed: &Affine) -> Vec<InputSample> {
        let k = 1.0 - clean.clamp(0.0, 1.0);
        let turn = Affine { e: 0.0, f: 0.0, ..*placed };
        let sample = |p: &Pair| {
            let (on, off) = (shape.at(p.way), turn.apply(p.off.0, p.off.1));
            let pressure = p.pressure + (p.rough.pressure - p.pressure) * k;
            InputSample { x: on.0 + off.0 * k, y: on.1 + off.1 * k, pressure, ..p.rough }
        };
        self.0.iter().map(sample).collect()
    }
}

/// `n` samples, the same way apart from each other.
fn evenly(rough: &[InputSample], n: usize) -> Vec<InputSample> {
    let mut far = vec![0.0f32];
    for w in rough.windows(2) {
        far.push(far[far.len() - 1] + (w[0].x - w[1].x).hypot(w[0].y - w[1].y));
    }
    let all = far[far.len() - 1];
    let at = |i: usize| {
        let want = all * i as f32 / (n - 1) as f32;
        let k = far.partition_point(|f| *f < want).clamp(1, rough.len() - 1);
        let step = far[k] - far[k - 1];
        let t = if step > 0.0 { ((want - far[k - 1]) / step).clamp(0.0, 1.0) } else { 1.0 };
        rough[k - 1].lerp(&rough[k], t)
    };
    (0..n).map(at).collect()
}

/// The places of a closed shape from where the pen began, the way it went, and
/// back to there.
fn around_from(shape: &Shape, ways: Vec<f32>, way: &[Point]) -> Vec<f32> {
    let n = ways.len();
    let line: Vec<Point> = ways.iter().map(|w| shape.at(*w)).collect();
    let near = |i: &usize| dist(line[*i], way[0]);
    let start = (0..n).min_by(|a, b| near(a).total_cmp(&near(b))).unwrap_or(0);
    // Counted on past the end, so that the way never jumps.
    if area(way) * area(&line) < 0.0 {
        return (0..=n).map(|i| ways[(start + n - i % n) % n] - ((i + n - 1 - start) / n) as f32).collect();
    }
    (0..=n).map(|i| ways[(start + i) % n] + ((start + i) / n) as f32).collect()
}

/// Goes along two lines at once and stays as close together as it can.
fn matched(a: &[Point], b: &[Point]) -> Vec<(usize, usize)> {
    let (n, m) = (a.len(), b.len());
    let size = extent(b).max(1.0);
    let far = |i: usize, j: usize| {
        let d = dist(a[i], b[j]) / size;
        // Where a line comes close to itself, distance alone does not say.
        let ahead = i as f32 / n as f32 - j as f32 / m as f32;
        d * d + 0.08 * ahead * ahead + 1e-6
    };
    // How it got to each pair: 0 both went on, 1 only the first, 2 the second.
    let mut from = vec![0u8; n * m];
    let mut row = vec![f32::MAX; m];
    for i in 0..n {
        let mut before = f32::MAX; // both one back
        for j in 0..m {
            let up = row[j];
            let left = if j > 0 { row[j - 1] } else { f32::MAX };
            let (best, how) = match (i, j) {
                (0, 0) => (0.0, 0),
                _ if before <= up && before <= left => (before, 0),
                _ if up <= left => (up, 1),
                _ => (left, 2),
            };
            (before, row[j]) = (up, best + far(i, j));
            from[i * m + j] = how;
        }
    }
    let (mut i, mut j) = (n - 1, m - 1);
    let mut out = vec![(i, j)];
    while (i, j) != (0, 0) {
        match from[i * m + j] {
            0 => (i, j) = (i - 1, j - 1),
            1 => i -= 1,
            _ => j -= 1,
        }
        out.push((i, j));
    }
    out.reverse();
    out
}

/// How somebody pressed along a stroke.
struct Feel {
    /// Evenly spaced from its start to its end.
    pressure: Vec<f32>,
    /// How the pen was held for most of it.
    pen: InputSample,
}

impl Feel {
    fn new(rough: &[InputSample]) -> Feel {
        const N: usize = 48;
        let mut far = vec![0.0f32];
        for w in rough.windows(2) {
            far.push(far[far.len() - 1] + (w[0].x - w[1].x).hypot(w[0].y - w[1].y));
        }
        let all = far[far.len() - 1];
        let at = |i: usize| {
            let want = all * i as f32 / (N - 1) as f32;
            let k = far.partition_point(|f| *f < want).min(rough.len() - 1);
            rough[k].pressure
        };
        let raw: Vec<f32> = (0..N).map(at).collect();
        // Without the trembling, and without the end where the pen was held.
        let smooth = |i: usize| {
            let part = &raw[i.saturating_sub(3)..(i + 4).min(N)];
            part.iter().sum::<f32>() / part.len() as f32
        };
        Feel { pressure: (0..N).map(smooth).collect(), pen: rough[rough.len() / 2] }
    }

    fn at(&self, t: f32) -> f32 {
        let x = t.clamp(0.0, 1.0) * (self.pressure.len() - 1) as f32;
        let i = (x as usize).min(self.pressure.len() - 2);
        self.pressure[i] + (self.pressure[i + 1] - self.pressure[i]) * (x - i as f32)
    }

    /// For a closed shape: without a thin place where its ends meet.
    fn around(&self, t: f32) -> f32 {
        let own = |t: f32| self.at(0.12 + 0.76 * t);
        let last = ((t - 0.75) / 0.25).clamp(0.0, 1.0);
        own(t) + (own(0.0) - own(t)) * last
    }
}

/// A stroke that is looked at.
pub struct Rough {
    /// Evenly spaced.
    points: Vec<Point>,
    pub closed: bool,
    size: f32,
    best: Kind,
}

/// So many points a stroke has while it is looked at.
const N: usize = 96;

impl Rough {
    /// None if there is hardly anything.
    pub fn new(way: &[Point]) -> Option<Rough> {
        let way = without_steps(way);
        let len: f32 = way.windows(2).map(|w| dist(w[0], w[1])).sum();
        if way.len() < 2 || len < 1.0 {
            return None;
        }
        let points = even(&way, N, false);
        let size = extent(&points);
        let mut out = Rough { points, closed: false, size, best: Kind::Line };
        let gap = dist(way[0], way[way.len() - 1]);
        if len > 2.2 * size.max(gap) || (gap < 0.12 * len && len > 1.6 * size) {
            out.close(len);
        }
        out.best = if out.closed { out.best_closed() } else { out.best_open() };
        Some(out)
    }

    /// Joins the ends if they come close to each other, without what goes
    /// beyond the place where they meet.
    fn close(&mut self, len: f32) {
        let p = &self.points;
        let reach = N * 3 / 16;
        let pairs = (0..reach).flat_map(|i| (N - reach..N).map(move |j| (i, j)));
        // Rather less cut off than a hair closer together.
        let cost = |(i, j): &(usize, usize)| dist(p[*i], p[*j]) + 0.12 * (len / N as f32) * (i + N - 1 - j) as f32;
        let Some((i, j)) = pairs.min_by(|a, b| cost(a).total_cmp(&cost(b))) else { return };
        if dist(p[i], p[j]) < 0.13 * len {
            self.points = even(&p[i..=j], N, true);
            self.closed = true;
        }
    }

    /// What it looks like most.
    pub fn best(&self) -> Shape {
        self.shape(self.best).unwrap_or_else(|| Shape::new(Kind::Line, vec![self.points[0], self.points[N - 1]]))
    }

    /// All that it could be, the usual ones first.
    pub fn kinds(&self) -> Vec<Kind> {
        let all: &[Kind] = if self.closed {
            &[Kind::Ellipse, Kind::Circle, Kind::Triangle, Kind::Quad, Kind::Rectangle, Kind::Square, Kind::Polygon]
        } else {
            &[Kind::Line, Kind::Arc, Kind::Curve, Kind::Polyline]
        };
        all.iter().copied().filter(|k| self.shape(*k).is_some()).collect()
    }

    pub fn shape(&self, kind: Kind) -> Option<Shape> {
        let p = &self.points;
        let points = match kind {
            _ if kind.closed() != self.closed => return None,
            Kind::Line => vec![p[0], p[N - 1]],
            Kind::Arc => self.arc()?,
            Kind::Curve => fit_curve(p).to_vec(),
            Kind::Polyline => {
                let found = corners(p, false);
                let c = if found.is_empty() { simplified(p, 0.05 * self.size) } else { found };
                if c.is_empty() {
                    return None;
                }
                self.with_edges(&[&[0], &c[..], &[N - 1]].concat())
            }
            Kind::Ellipse => self.ellipse(),
            Kind::Circle => return Some(Shape::new(Kind::Ellipse, self.ellipse()).even()),
            Kind::Triangle => self.with_edges(&fewest(p, 3)),
            Kind::Quad => self.with_edges(&fewest(p, 4)),
            Kind::Rectangle => rectangle(&self.with_edges(&fewest(p, 4))).points,
            Kind::Square => return Some(square(&self.with_edges(&fewest(p, 4)))),
            Kind::Polygon => {
                let c = corners(p, true);
                if c.len() < 5 {
                    return None;
                }
                self.with_edges(&c)
            }
        };
        Some(Shape::new(kind, points))
    }

    fn best_open(&self) -> Kind {
        let p = &self.points;
        let (a, b) = (p[0], p[N - 1]);
        let chord = dist(a, b);
        let line = Off::new(p.iter().map(|p| to_edge(*p, a, b)));
        let sharp = corners(p, false);
        let arc = self.arc().map(|a| self.off(&Shape::new(Kind::Arc, a)));
        let bent = arc.as_ref().is_some_and(|a| a.mean < 0.4 * line.mean);
        // Corners count if the edges between them are straight, more or less,
        // and nothing simpler does nearly as well: hands tremble.
        let simple = arc.as_ref().map_or(line.mean, |a| a.mean.min(line.mean));
        let poly = (!sharp.is_empty()).then(|| self.shape(Kind::Polyline)).flatten().map(|s| self.off(&s));
        let sharp = poly.is_some_and(|o| o.mean < 0.03 * self.size && o.mean < 0.55 * simple);
        if line.most < 0.02 * chord || (line.most < 0.07 * chord && !sharp && !bent) {
            return Kind::Line;
        }
        if sharp {
            return Kind::Polyline;
        }
        if arc.is_some_and(|a| a.most < 0.07 * self.size) {
            return Kind::Arc;
        }
        let curve = self.off(&Shape::new(Kind::Curve, fit_curve(p).to_vec()));
        if curve.most < 0.09 * self.size {
            Kind::Curve
        } else {
            Kind::Polyline
        }
    }

    fn best_closed(&self) -> Kind {
        let p = &self.points;
        let round = self.off(&Shape::new(Kind::Ellipse, self.ellipse()));
        let c = corners(p, true);
        let kind = match c.len() {
            0..=2 => Kind::Ellipse,
            3 => Kind::Triangle,
            4 => Kind::Quad,
            _ => Kind::Polygon,
        };
        let off = |k: Kind| self.shape(k).map_or(f32::MAX, |s| self.off(&s).mean);
        let sharp = off(kind);
        // One corner may have been missed, or one too many been found.
        let kind = [kind, Kind::Triangle, Kind::Quad]
            .into_iter()
            .filter(|k| c.len() > 2 && *k != Kind::Ellipse && (*k == kind || off(*k) < 0.7 * sharp))
            .min_by(|a, b| off(*a).total_cmp(&off(*b)))
            .unwrap_or(Kind::Ellipse);
        if kind == Kind::Ellipse || round.mean < off(kind) {
            let e = self.ellipse();
            let (a, b) = (dist(e[0], e[1]), dist(e[0], e[2]));
            return if b > 0.88 * a { Kind::Circle } else { Kind::Ellipse };
        }
        if kind != Kind::Quad {
            return kind;
        }
        let q = self.with_edges(&fewest(p, 4));
        let right = (0..4).all(|i| {
            let (a, b, c) = (q[(i + 3) % 4], q[i], q[(i + 1) % 4]);
            let angle = turned((a.1 - b.1).atan2(a.0 - b.0) - (c.1 - b.1).atan2(c.0 - b.0)).abs();
            (angle - FRAC_PI_2).abs() < 0.27
        });
        let r = rectangle(&q).points;
        let (w, h) = (dist(r[0], r[1]), dist(r[1], r[2]));
        match right {
            true if (w - h).abs() < 0.12 * w.max(h) => Kind::Square,
            true => Kind::Rectangle,
            false => Kind::Quad,
        }
    }

    /// How far the stroke is from a shape.
    fn off(&self, shape: &Shape) -> Off {
        let mut line = shape.outline((self.size / 60.0).max(0.5));
        if shape.kind.closed() {
            line.push(line[0]);
        }
        let near = |p: &Point| line.windows(2).map(|w| to_edge(*p, w[0], w[1])).fold(f32::MAX, f32::min);
        Off::new(self.points.iter().map(near))
    }

    /// The best arc from the first point to the last one.
    fn arc(&self) -> Option<Vec<Point>> {
        let p = &self.points;
        let (a, b) = (p[0], p[N - 1]);
        // What all points between them say about its height.
        let tries = [0.5, 0.42, 0.58, 0.35, 0.65].map(|t| p[((N - 1) as f32 * t) as usize]);
        let found = tries.into_iter().filter(|m| circle(a, *m, b).is_some_and(|(_, r)| r < 20.0 * self.size));
        let all = found.map(|m| {
            let s = Shape::new(Kind::Arc, vec![a, m, b]);
            (self.off(&s).mean, s)
        });
        let best = all.min_by(|a, b| a.0.total_cmp(&b.0))?.1;
        // The point in the middle is where one would look for it.
        let line = best.outline(self.size / 200.0);
        Some(vec![a, line[line.len() / 2], b])
    }

    /// The ellipse with the same middle, size and spread as the area inside.
    fn ellipse(&self) -> Vec<Point> {
        let p = &self.points;
        let o = middle(p);
        let (mut a, mut mx, mut my, mut xx, mut yy, mut xy) = (0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64, 0.0f64);
        for (p, q) in p.iter().zip(p.iter().cycle().skip(1)) {
            let (x0, y0) = ((p.0 - o.0) as f64, (p.1 - o.1) as f64);
            let (x1, y1) = ((q.0 - o.0) as f64, (q.1 - o.1) as f64);
            let c = x0 * y1 - x1 * y0;
            a += c / 2.0;
            mx += (x0 + x1) * c / 6.0;
            my += (y0 + y1) * c / 6.0;
            xx += (x0 * x0 + x0 * x1 + x1 * x1) * c / 12.0;
            yy += (y0 * y0 + y0 * y1 + y1 * y1) * c / 12.0;
            xy += (x0 * y1 + 2.0 * x0 * y0 + 2.0 * x1 * y1 + x1 * y0) * c / 24.0;
        }
        let a = if a.abs() < 1e-3 { 1e-3 } else { a };
        let (mx, my) = (mx / a, my / a);
        let (xx, yy, xy) = (xx / a - mx * mx, yy / a - my * my, xy / a - mx * my);
        let (mean, half) = ((xx + yy) / 2.0, ((xx - yy) / 2.0).hypot(xy));
        let (long, short) = (2.0 * (mean + half).max(0.25).sqrt(), 2.0 * (mean - half).max(0.0625).sqrt());
        let turn = if half < 1e-3 * mean { 0.0 } else { (xy.atan2((xx - yy) / 2.0) / 2.0) as f32 };
        // It is level or upright if it nearly is.
        let near = (turn / PI * 2.0).round() / 2.0 * PI;
        let turn = if (turn - near).abs() < 0.07 { near } else { turn };
        let c = (o.0 + mx as f32, o.1 + my as f32);
        let (s, k) = turn.sin_cos();
        let (long, short) = (long as f32, short as f32);
        vec![c, (c.0 + long * k, c.1 + long * s), (c.0 - short * s, c.1 + short * k)]
    }

    /// Corners where the edges meet that fit the points between them.
    fn with_edges(&self, at: &[usize]) -> Vec<Point> {
        let p = &self.points;
        let n = at.len();
        let edges = if self.closed { n } else { n - 1 };
        let edge = |i: usize| {
            let (a, b) = (at[i], at[(i + 1) % n] + if i + 1 == n { N } else { 0 });
            // Not what is round at its ends.
            let rim = (b - a) / 6;
            let part: Vec<Point> = (a + rim..=b - rim).map(|i| p[i % N]).collect();
            fit_line(&part)
        };
        let lines: Vec<_> = (0..edges).map(edge).collect();
        let corner = |i: usize| {
            let own = p[at[i]];
            let (before, after) = match (i, self.closed) {
                (0, false) => return own,
                (i, false) if i + 1 == n => return own,
                (i, _) => (lines[(i + edges - 1) % edges], lines[i]),
            };
            cross(before, after).filter(|c| dist(*c, own) < 0.22 * self.size).unwrap_or(own)
        };
        (0..n).map(corner).collect()
    }
}

/// How well something fits.
struct Off {
    mean: f32,
    most: f32,
}

impl Off {
    fn new(all: impl Iterator<Item = f32>) -> Off {
        let (mut sum, mut n, mut most) = (0.0, 0.0f32, 0.0f32);
        for d in all {
            sum += d;
            n += 1.0;
            most = most.max(d);
        }
        Off { mean: sum / n.max(1.0), most }
    }
}

fn extent(p: &[Point]) -> f32 {
    let of = |f: fn(&Point) -> f32| {
        let (low, high) = p.iter().map(f).fold((f32::MAX, f32::MIN), |a, v| (a.0.min(v), a.1.max(v)));
        high - low
    };
    of(|p| p.0).hypot(of(|p| p.1)).max(1e-3)
}

/// Without points in the same place, and without the steps that a mouse makes.
fn without_steps(way: &[Point]) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(way.len());
    for p in way.iter().filter(|p| p.0.is_finite() && p.1.is_finite()) {
        if out.last().is_none_or(|l| dist(*l, *p) > 0.5) {
            out.push(*p);
        }
    }
    out
}

/// `n` points at equal distances. On a closed way the last one is as far from
/// the first as from the one before.
fn even(way: &[Point], n: usize, closed: bool) -> Vec<Point> {
    let mut way = way.to_vec();
    if closed {
        way.push(way[0]);
    }
    let mut far = vec![0.0f32];
    for w in way.windows(2) {
        far.push(far[far.len() - 1] + dist(w[0], w[1]));
    }
    let all = far[far.len() - 1];
    let parts = if closed { n } else { n - 1 };
    let at = |i: usize| {
        let want = all * i as f32 / parts as f32;
        let k = far.partition_point(|f| *f < want).clamp(1, way.len() - 1);
        let len = far[k] - far[k - 1];
        mix(way[k - 1], way[k], if len > 0.0 { ((want - far[k - 1]) / len).clamp(0.0, 1.0) } else { 0.0 })
    };
    (0..n).map(at).collect()
}

/// Where the way turns sharply.
fn corners(p: &[Point], closed: bool) -> Vec<usize> {
    /// So far apart directions are compared.
    const K: usize = N / 14;
    const SHARP: f32 = 0.72;
    let at = |i: isize| p[i.rem_euclid(N as isize) as usize];
    let bend = |i: usize| {
        if !closed && (i < K || i + K >= N) {
            return 0.0;
        }
        let i = i as isize;
        let way = |a: Point, b: Point| (b.1 - a.1).atan2(b.0 - a.0);
        let k = K as isize;
        turned(way(at(i), at(i + k)) - way(at(i - k), at(i))).abs()
    };
    let bends: Vec<f32> = (0..N).map(bend).collect();
    let mut out: Vec<usize> = Vec::new();
    let mut order: Vec<usize> = (0..N).filter(|i| bends[*i] > SHARP).collect();
    order.sort_by(|a, b| bends[*b].total_cmp(&bends[*a]));
    for i in order {
        let apart = |j: usize| {
            let d = i.abs_diff(j);
            if closed {
                d.min(N - d)
            } else {
                d
            }
        };
        if out.iter().all(|j| apart(*j) > K + 1) {
            out.push(i);
        }
    }
    out.sort_unstable();
    out
}

/// Corners of an open way that has none that are sharp.
fn simplified(p: &[Point], off: f32) -> Vec<usize> {
    fn go(p: &[Point], a: usize, b: usize, off: f32, out: &mut Vec<usize>) {
        let far = (a + 1..b).map(|i| (i, to_edge(p[i], p[a], p[b]))).max_by(|x, y| x.1.total_cmp(&y.1));
        if let Some((i, _)) = far.filter(|f| f.1 > off) {
            go(p, a, i, off, out);
            out.push(i);
            go(p, i, b, off, out);
        }
    }
    let mut out = Vec::new();
    go(p, 0, p.len() - 1, off, &mut out);
    out
}

/// The `n` points of a closed way that say most about its shape.
fn fewest(p: &[Point], n: usize) -> Vec<usize> {
    let mut left: Vec<usize> = (0..p.len()).collect();
    while left.len() > n {
        let m = left.len();
        let lost = |i: usize| area(&[p[left[(i + m - 1) % m]], p[left[i]], p[left[(i + 1) % m]]]).abs();
        let least = (0..m).min_by(|a, b| lost(*a).total_cmp(&lost(*b))).unwrap_or(0);
        left.remove(least);
    }
    left
}

/// A place on the line that fits best, and its direction.
fn fit_line(p: &[Point]) -> (Point, Point) {
    let m = middle(p);
    let (mut xx, mut yy, mut xy) = (0.0f32, 0.0f32, 0.0f32);
    for q in p {
        let (x, y) = (q.0 - m.0, q.1 - m.1);
        (xx, yy, xy) = (xx + x * x, yy + y * y, xy + x * y);
    }
    let a = (2.0 * xy).atan2(xx - yy) / 2.0;
    (m, (a.cos(), a.sin()))
}

fn cross(a: (Point, Point), b: (Point, Point)) -> Option<Point> {
    let d = a.1 .0 * b.1 .1 - a.1 .1 * b.1 .0;
    if d.abs() < 0.05 {
        return None;
    }
    let (x, y) = (b.0 .0 - a.0 .0, b.0 .1 - a.0 .1);
    let t = (x * b.1 .1 - y * b.1 .0) / d;
    Some((a.0 .0 + a.1 .0 * t, a.0 .1 + a.1 .1 * t))
}

/// The rectangle next to four corners.
fn rectangle(q: &[Point]) -> Shape {
    let c = middle(q);
    // Edges say how it is turned, long ones more than short ones. A quarter turn
    // makes no difference.
    let say = (0..4).map(|i| {
        let (a, b) = (q[i], q[(i + 1) % 4]);
        let (s, k) = (4.0 * (b.1 - a.1).atan2(b.0 - a.0)).sin_cos();
        (s * dist(a, b), k * dist(a, b))
    });
    let (s, k) = say.fold((0.0, 0.0), |a, b| (a.0 + b.0, a.1 + b.1));
    let turn = s.atan2(k) / 4.0;
    let turn = if turn.abs() < 0.09 { 0.0 } else { turn };
    let (s, k) = turn.sin_cos();
    let local = |p: &Point| ((p.0 - c.0) * k + (p.1 - c.1) * s, (p.1 - c.1) * k - (p.0 - c.0) * s);
    let own: Vec<Point> = q.iter().map(local).collect();
    let (w, h) = (own.iter().map(|p| p.0.abs()).sum::<f32>() / 4.0, own.iter().map(|p| p.1.abs()).sum::<f32>() / 4.0);
    let at = |x: f32, y: f32| (c.0 + x * k - y * s, c.1 + x * s + y * k);
    // The corners stay in their order.
    let mut points: Vec<Point> = [(-w, -h), (w, -h), (w, h), (-w, h)].map(|(x, y)| at(x, y)).to_vec();
    if area(q) < 0.0 {
        points.reverse();
    }
    let near = |i: &usize| (0..4).map(|j| dist(points[(i + j) % 4], q[j])).sum::<f32>();
    let first = (0..4).min_by(|a, b| near(a).total_cmp(&near(b))).unwrap_or(0);
    points.rotate_left(first);
    Shape::new(Kind::Rectangle, points)
}

fn square(q: &[Point]) -> Shape {
    let r = rectangle(q).points;
    let c = middle(&r);
    let half = (dist(r[0], r[1]) + dist(r[1], r[2])) / 4.0;
    let unit = |a: Point, b: Point| ((b.0 - a.0) / dist(a, b).max(1e-3), (b.1 - a.1) / dist(a, b).max(1e-3));
    let (u, v) = (unit(r[0], r[1]), unit(r[1], r[2]));
    let at = |(x, y): (f32, f32)| (c.0 + (u.0 * x + v.0 * y) * half, c.1 + (u.1 * x + v.1 * y) * half);
    Shape::new(Kind::Square, [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)].map(at).to_vec())
}

/// The Bezier curve next to points that are evenly spaced. Its ends are theirs.
fn fit_curve(p: &[Point]) -> [Point; 4] {
    let (a, d) = (p[0], p[p.len() - 1]);
    let mut t: Vec<f32> = (0..p.len()).map(|i| i as f32 / (p.len() - 1) as f32).collect();
    let mut out = [a, mix(a, d, 1.0 / 3.0), mix(a, d, 2.0 / 3.0), d];
    for _ in 0..8 {
        // Least squares for the two points between the ends.
        let (mut bb, mut bc, mut cc) = (0.0f32, 0.0f32, 0.0f32);
        let (mut x, mut y) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32));
        for (t, p) in t.iter().zip(p) {
            let s = 1.0 - t;
            let (w0, w1, w2, w3) = (s * s * s, 3.0 * s * s * t, 3.0 * s * t * t, t * t * t);
            let r = (p.0 - w0 * a.0 - w3 * d.0, p.1 - w0 * a.1 - w3 * d.1);
            (bb, bc, cc) = (bb + w1 * w1, bc + w1 * w2, cc + w2 * w2);
            (x, y) = ((x.0 + w1 * r.0, x.1 + w1 * r.1), (y.0 + w2 * r.0, y.1 + w2 * r.1));
        }
        let det = bb * cc - bc * bc;
        if det.abs() < 1e-6 {
            break;
        }
        let solve = |x: f32, y: f32| ((x * cc - y * bc) / det, (y * bb - x * bc) / det);
        let ((bx, cx), (by, cy)) = (solve(x.0, y.0), solve(x.1, y.1));
        out = [a, (bx, by), (cx, cy), d];
        // Every point looks for the nearest place on it.
        let line: Vec<Point> = (0..=200).map(|i| bezier(&out, i as f32 / 200.0)).collect();
        for (t, p) in t.iter_mut().zip(p).skip(1) {
            let around = ((*t * 200.0) as usize).saturating_sub(12)..((*t * 200.0) as usize + 13).min(201);
            let near = around.min_by(|a, b| dist(line[*a], *p).total_cmp(&dist(line[*b], *p)));
            *t = near.unwrap_or(0) as f32 / 200.0;
        }
        t[p.len() - 1] = 1.0;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::IRect;

    /// A way with the trembling of a hand.
    fn shaky(way: &[Point], by: f32) -> Vec<Point> {
        let mut state = 7u32;
        let mut wave = [0.0f32; 4];
        for w in &mut wave {
            state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
            *w = (state >> 16) as f32 / 65536.0 * TAU;
        }
        let n = way.len() as f32;
        let tremble = |i: usize, k: usize| {
            let t = i as f32 / n * TAU;
            ((t * 3.0 + wave[k]).sin() + 0.6 * (t * 7.0 + wave[k + 1]).sin()) * by
        };
        way.iter().enumerate().map(|(i, p)| (p.0 + tremble(i, 0), p.1 + tremble(i, 2))).collect()
    }

    fn along(points: &[Point]) -> Vec<Point> {
        Shape::new(Kind::Polyline, points.to_vec()).outline(3.0)
    }

    fn round(c: Point, a: f32, b: f32, turn: f32, from: f32, sweep: f32) -> Vec<Point> {
        let at = |i: i32| {
            let (s, k) = (from + sweep * i as f32 / 120.0).to_radians().sin_cos();
            let (x, y) = (a * k, b * s);
            let (s, k) = turn.to_radians().sin_cos();
            (c.0 + x * k - y * s, c.1 + x * s + y * k)
        };
        (0..=120).map(at).collect()
    }

    fn best(way: &[Point]) -> Shape {
        Rough::new(way).unwrap().best()
    }

    #[test]
    fn rough_strokes_become_what_was_meant() {
        let c = (400.0, 300.0);
        let cases: Vec<(Kind, Vec<Point>)> = vec![
            (Kind::Line, along(&[(100.0, 100.0), (600.0, 180.0)])),
            (Kind::Line, along(&[(100.0, 600.0), (120.0, 80.0)])),
            (Kind::Arc, round(c, 200.0, 200.0, 0.0, 200.0, 140.0)),
            (Kind::Arc, round(c, 200.0, 200.0, 0.0, 200.0, 50.0)),
            (Kind::Arc, round(c, 150.0, 150.0, 0.0, 10.0, 250.0)),
            (Kind::Polyline, along(&[(100.0, 100.0), (400.0, 120.0), (420.0, 400.0)])),
            (Kind::Polyline, along(&[(100.0, 300.0), (200.0, 100.0), (300.0, 300.0), (400.0, 100.0)])),
            (Kind::Circle, round(c, 200.0, 200.0, 0.0, 30.0, 360.0)),
            (Kind::Circle, round(c, 200.0, 195.0, 0.0, 30.0, 385.0)),
            (Kind::Circle, round(c, 200.0, 200.0, 0.0, 30.0, 335.0)),
            (Kind::Ellipse, round(c, 260.0, 130.0, 25.0, 80.0, 365.0)),
            (Kind::Ellipse, round(c, 300.0, 60.0, 70.0, 0.0, 360.0)),
            (Kind::Triangle, along(&[(100.0, 500.0), (300.0, 100.0), (560.0, 480.0), (105.0, 490.0)])),
            (Kind::Rectangle, along(&[(100.0, 100.0), (600.0, 110.0), (595.0, 350.0), (95.0, 345.0), (102.0, 108.0)])),
            (Kind::Square, along(&[(100.0, 100.0), (400.0, 105.0), (395.0, 405.0), (98.0, 400.0), (102.0, 95.0)])),
            (Kind::Quad, along(&[(100.0, 100.0), (600.0, 200.0), (560.0, 400.0), (60.0, 520.0), (100.0, 104.0)])),
        ];
        for (kind, way) in cases {
            for by in [0.0, 1.5, 4.0] {
                let got = best(&shaky(&way, by));
                assert_eq!(got.kind, kind, "{:?} … shaky by {by}: {got:?}", &way[..2]);
            }
        }
    }

    #[test]
    fn a_sweep_becomes_a_curve() {
        let s: Vec<Point> =
            (0..100).map(|i| i as f32 / 99.0).map(|t| (100.0 + 500.0 * t, 300.0 + 90.0 * (t * TAU).sin())).collect();
        let c = best(&shaky(&s, 2.0));
        assert_eq!(c.kind, Kind::Curve);
        let line = c.outline(2.0);
        let off = |p: &Point| line.iter().map(|q| dist(*p, *q)).fold(f32::MAX, f32::min);
        assert!(s.iter().map(off).fold(0.0, f32::max) < 25.0);
    }

    #[test]
    fn corners_are_where_the_edges_meet() {
        // With round corners, as fast strokes have them.
        let way = along(&[
            (130.0, 100.0),
            (570.0, 100.0),
            (590.0, 106.0),
            (600.0, 130.0),
            (600.0, 370.0),
            (594.0, 392.0),
            (570.0, 400.0),
            (130.0, 400.0),
            (106.0, 394.0),
            (100.0, 370.0),
            (100.0, 130.0),
            (106.0, 108.0),
            (130.0, 101.0),
        ]);
        let r = best(&way);
        assert_eq!(r.kind, Kind::Rectangle);
        for c in [(100.0, 100.0), (600.0, 100.0), (600.0, 400.0), (100.0, 400.0)] {
            assert!(r.points.iter().any(|p| dist(*p, c) < 8.0), "{r:?}");
        }
        assert!(r
            .points
            .iter()
            .zip(r.points.iter().cycle().skip(1))
            .all(|(a, b)| { (a.0 - b.0).abs() < 0.01 || (a.1 - b.1).abs() < 0.01 }));
    }

    #[test]
    fn an_ellipse_fits_well() {
        let e = best(&shaky(&round((400.0, 300.0), 260.0, 130.0, 30.0, 0.0, 360.0), 2.0));
        assert!(dist(e.points[0], (400.0, 300.0)) < 6.0);
        assert!((dist(e.points[0], e.points[1]) - 260.0).abs() < 8.0);
        assert!((dist(e.points[0], e.points[2]) - 130.0).abs() < 8.0);
        let turn = (e.points[1].1 - e.points[0].1).atan2(e.points[1].0 - e.points[0].0).to_degrees();
        assert!((turn.rem_euclid(180.0) - 30.0).abs() < 3.0);
    }

    #[test]
    fn it_can_be_something_else() {
        let r = Rough::new(&round((400.0, 300.0), 200.0, 120.0, 0.0, 0.0, 360.0)).unwrap();
        let kinds = r.kinds();
        assert!([Kind::Ellipse, Kind::Circle, Kind::Triangle, Kind::Quad, Kind::Rectangle, Kind::Square]
            .iter()
            .all(|k| kinds.contains(k)));
        for k in kinds {
            assert_eq!(r.shape(k).unwrap().kind, k);
        }
        let r = Rough::new(&along(&[(0.0, 0.0), (300.0, 10.0)])).unwrap();
        assert_eq!(r.kinds().first(), Some(&Kind::Line));
        assert!(r.shape(Kind::Circle).is_none());
        assert!(Rough::new(&[(1.0, 1.0)]).is_none() && Rough::new(&[(1.0, 1.0), (1.2, 1.0)]).is_none());
    }

    #[test]
    fn it_turns_and_grows_around_its_middle() {
        let l = Shape::new(Kind::Line, vec![(0.0, 0.0), (100.0, 0.0)]);
        let t = l.moved(&l.turning((100.0, 0.0), (0.0, 200.0)));
        assert!(dist(t.points[1], (0.0, 100.0)) < 0.01 && t.points[0] == (0.0, 0.0), "{t:?}");
        let t = l.moved(&l.sizing((100.0, 0.0), (0.0, 200.0)));
        assert!(dist(t.points[1], (200.0, 0.0)) < 0.01, "only longer: {t:?}");
        let c = Shape::new(Kind::Ellipse, vec![(100.0, 100.0), (200.0, 100.0), (100.0, 150.0)]);
        let t = c.moved(&c.turning((200.0, 100.0), (100.0, 300.0)));
        assert!(dist(t.points[1], (100.0, 200.0)) < 0.01 && dist(t.points[0], c.points[0]) < 0.01);
        assert_eq!(c.turning((100.0, 100.0), (300.0, 100.0)), Affine::IDENTITY, "nothing to go by");
    }

    fn pen(way: &[Point]) -> Vec<InputSample> {
        let at = |(i, p): (usize, &Point)| InputSample {
            x: p.0,
            y: p.1,
            pressure: 0.5,
            time: i as f64 * 0.01,
            ..Default::default()
        };
        way.iter().enumerate().map(at).collect()
    }

    /// How far the points of one line are from another, at most.
    fn off(a: &[Point], b: &[Point]) -> f32 {
        let near = |p: &Point| b.windows(2).map(|w| to_edge(*p, w[0], w[1])).fold(f32::MAX, f32::min);
        a.iter().map(near).fold(0.0, f32::max)
    }

    #[test]
    fn between_the_rough_and_the_clean_one() {
        let c = (400.0, 300.0);
        let ways = [
            round(c, 260.0, 130.0, 25.0, 80.0, 385.0),
            round(c, 260.0, 130.0, 25.0, 80.0, -350.0),
            round(c, 200.0, 200.0, 0.0, 200.0, 140.0),
            along(&[(100.0, 100.0), (600.0, 180.0)]),
            along(&[(100.0, 100.0), (600.0, 110.0), (595.0, 350.0), (95.0, 345.0), (102.0, 108.0)]),
            along(&[(100.0, 300.0), (200.0, 100.0), (300.0, 300.0), (400.0, 100.0)]),
        ];
        for way in ways {
            let way = shaky(&way, 5.0);
            let (rough, shape) = (pen(&way), best(&way));
            let b = Between::new(&rough, &shape);
            let at =
                |t: f32| -> Vec<Point> { b.samples(&shape, t, &Affine::IDENTITY).iter().map(|s| (s.x, s.y)).collect() };
            let mut line = shape.outline(1.0);
            if shape.kind.closed() {
                line.push(line[0]);
            }
            let whole = off(&way, &line);
            assert!(off(&at(1.0), &line) < 0.5, "{:?}: clean at one end", shape.kind);
            assert!(off(&at(0.0), &way) < 1.5 && off(&way, &at(0.0)) < 4.0, "{:?}: rough at the other", shape.kind);
            let half = off(&at(0.5), &line);
            assert!(half < whole * 0.5 + 1.0 && half > whole * 0.3, "{:?}: {half} of {whole}", shape.kind);
            // It goes on smoothly, without going back over itself.
            let (len, all) = (|p: &[Point]| p.windows(2).map(|w| dist(w[0], w[1])).sum::<f32>(), at(0.5));
            assert!(len(&all) < len(&way).max(len(&line)) * 1.02, "{:?}", shape.kind);
            assert!(all.windows(2).all(|w| dist(w[0], w[1]) < 12.0));
        }
    }

    #[test]
    fn what_was_rough_comes_along() {
        let way = shaky(&round((400.0, 300.0), 200.0, 120.0, 0.0, 0.0, 360.0), 6.0);
        let (rough, shape) = (pen(&way), best(&way));
        let b = Between::new(&rough, &shape);
        let m = shape.turning((600.0, 300.0), (400.0, 500.0));
        let now = b.samples(&shape.moved(&m), 0.0, &m);
        let want: Vec<Point> = way.iter().map(|p| m.apply(p.0, p.1)).collect();
        let now: Vec<Point> = now.iter().map(|s| (s.x, s.y)).collect();
        assert!(off(&now, &want) < 1.5, "all of it is turned");
    }

    #[test]
    fn points_keep_the_shape_what_it_is() {
        let square_corners = |s: &Shape| {
            (0..4).all(|i| {
                let (a, b, c) = (s.points[i], s.points[(i + 1) % 4], s.points[(i + 2) % 4]);
                ((a.0 - b.0) * (c.0 - b.0) + (a.1 - b.1) * (c.1 - b.1)).abs() < 1.0
            })
        };
        let r = Shape::new(Kind::Rectangle, vec![(0.0, 0.0), (100.0, 0.0), (100.0, 50.0), (0.0, 50.0)]);
        for i in 0..4 {
            let m = r.with_point(i, (170.0, 130.0));
            assert!(square_corners(&m), "{m:?}");
            assert!(dist(m.points[i], (170.0, 130.0)) < 0.01 && m.points[(i + 2) % 4] == r.points[(i + 2) % 4]);
        }
        let s = Shape { kind: Kind::Square, ..r }.with_point(2, (80.0, 40.0));
        assert!((dist(s.points[0], s.points[1]) - dist(s.points[1], s.points[2])).abs() < 0.01);
        let e = Shape::new(Kind::Ellipse, vec![(0.0, 0.0), (100.0, 0.0), (0.0, 40.0)]);
        let t = e.with_point(1, (0.0, 150.0));
        assert!(dist(t.points[2], (-40.0, 0.0)) < 0.01 && dist(t.points[1], (0.0, 150.0)) < 0.01);
        assert_eq!(e.with_point(0, (5.0, 5.0)).points[2], (5.0, 45.0));
    }

    #[test]
    fn even_shapes() {
        let l = Shape::new(Kind::Line, vec![(0.0, 0.0), (100.0, 8.0)]).even();
        assert!(l.points[1].1.abs() < 0.01);
        let t = Shape::new(Kind::Triangle, vec![(0.0, 0.0), (100.0, 6.0), (45.0, 80.0)]).even();
        let sides: Vec<f32> = (0..3).map(|i| dist(t.points[i], t.points[(i + 1) % 3])).collect();
        assert!((sides[0] - sides[1]).abs() < 0.01 && (sides[1] - sides[2]).abs() < 0.01);
        assert!((t.points[0].1 - t.points[1].1).abs() < 0.01, "level: {t:?}");
    }

    #[test]
    fn shapes_go_along_the_guide() {
        let g = Guide::new(GuideKind::Two, IRect::from_size(1920, 1080));
        let from = (900.0, 900.0);
        let to = g.along(0, from, (500.0, 800.0));
        let l = Shape::new(Kind::Line, vec![from, (to.0, to.1 + 30.0)]).along(&g);
        assert!(dist(l.points[1], to) < 15.0);
        // A wall, drawn a bit off.
        let real = g.rect(2, (1000.0, 900.0), (1400.0, 300.0)).unwrap().corners;
        let off = [(8.0, -5.0), (-10.0, 6.0), (4.0, 9.0), (-6.0, -8.0)];
        let rough: Vec<Point> = real.iter().zip(off).map(|(p, o)| (p.0 + o.0, p.1 + o.1)).collect();
        let s = Shape::new(Kind::Quad, rough).along(&g);
        assert_eq!(s.kind, Kind::Quad);
        for p in real {
            assert!(s.points.iter().any(|q| dist(p, *q) < 25.0), "{s:?} {real:?}");
        }
    }

    #[test]
    fn the_pressure_of_the_stroke_stays() {
        let press = |i: usize, n: usize| 0.2 + 0.6 * (i as f32 / n as f32);
        let way = along(&[(0.0, 0.0), (400.0, 6.0)]);
        let n = way.len();
        let rough: Vec<InputSample> = (0..n)
            .map(|i| InputSample { x: way[i].0, y: way[i].1, pressure: press(i, n), pen: true, ..Default::default() })
            .collect();
        let s = Shape::new(Kind::Line, vec![(0.0, 0.0), (400.0, 6.0)]).samples(&rough);
        assert!((s[0].pressure - 0.22).abs() < 0.05 && (s[s.len() - 1].pressure - 0.78).abs() < 0.05);
        assert!(s.iter().all(|s| s.pen) && s.windows(2).all(|w| w[0].time < w[1].time));
        // A closed one has no seam.
        let way = round((300.0, 300.0), 100.0, 100.0, 0.0, 90.0, 360.0);
        let n = way.len();
        let rough: Vec<InputSample> = (0..n)
            .map(|i| InputSample { x: way[i].0, y: way[i].1, pressure: press(i, n), ..Default::default() })
            .collect();
        let s = best(&way).samples(&rough);
        assert!((s[0].pressure - s[s.len() - 1].pressure).abs() < 0.02);
        assert!(dist((s[0].x, s[0].y), way[0]) < 3.0);
    }
}

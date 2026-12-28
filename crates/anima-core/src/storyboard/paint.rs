//! Turns a vector drawing into pixels.

use std::collections::HashMap;
use std::sync::Arc;

use rayon::prelude::*;

use super::tvg::{Affine, Drawing, Fill, Ink, Knot, Node, Pencil, Stroke, Texture};
use crate::color::to_u8;
use crate::geom::IRect;
use crate::image::{Image, Tile, TileKey, TILE, TILE_US};

type Point = (f64, f64);

/// How far, in pixels, a curve may be from the lines it is drawn with.
const FLAT: f64 = 0.05;

/// The drawing as `map` lays it on the canvas, as far as it lies in `clip`, and
/// whether there was more.
pub(super) fn paint(drawing: &Drawing, map: &Affine, clip: IRect) -> (Image, bool) {
    let mut inks = Inks { drawing, map, clip, pictures: HashMap::new(), cut: false };
    let groups: Vec<Group> = drawing.groups.iter().filter_map(|g| Group::new(g, &mut inks)).collect();
    let cut = inks.cut;
    let all = groups.iter().fold(IRect::new(0, 0, 0, 0), |r, g| r.union(&g.area));
    let mut out = Image::new();
    if all.is_empty() {
        return (out, cut);
    }
    let (left, right) = (all.x0.div_euclid(TILE), (all.x1 - 1).div_euclid(TILE) + 1);
    let rows = all.y0.div_euclid(TILE)..(all.y1 - 1).div_euclid(TILE) + 1;
    let tiles: Vec<(TileKey, Tile)> = rows
        .into_par_iter()
        .flat_map_iter(|row| {
            let area = IRect::new(left * TILE, row * TILE, right * TILE, (row + 1) * TILE).intersect(&IRect {
                x0: i32::MIN,
                x1: i32::MAX,
                ..clip
            });
            let band = band(&groups, area);
            let w = area.width() as usize;
            let skip = (area.y0 - row * TILE) as usize * TILE_US;
            (left..right).filter_map(move |col| {
                let mut px = vec![[0u8; 4]; TILE_US * TILE_US];
                let x = (col - left) as usize * TILE_US;
                for (to, from) in px[skip..].chunks_exact_mut(TILE_US).zip(band.chunks_exact(w)) {
                    for (to, from) in to.iter_mut().zip(&from[x..]) {
                        *to = from.map(to_u8);
                    }
                }
                let tile = Tile::new(px);
                (!tile.is_blank()).then_some(((col, row), tile))
            })
        })
        .collect();
    for (key, tile) in tiles {
        out.set_tile(key, Some(Arc::new(tile)));
    }
    (out, cut)
}

/// All groups over each other, in `area`.
fn band(groups: &[Group], area: IRect) -> Vec<[f32; 4]> {
    let w = area.width() as usize;
    let mut out = vec![[0f32; 4]; area.area()];
    for group in groups {
        let r = group.area.intersect(&area);
        if r.is_empty() {
            continue;
        }
        // Shapes that touch each other share the pixels along their common
        // edge. Added up, they fill them; laid over each other, what is below
        // would show through between them.
        let mut layer = vec![[0f32; 4]; r.area()];
        let mut used = vec![0f32; if group.shapes.len() > 1 { r.area() } else { 0 }];
        for shape in &group.shapes {
            let s = shape.area.intersect(&r);
            if s.is_empty() {
                continue;
            }
            let cover = shape.outline.cover(s);
            for (y, row) in (s.y0..s.y1).zip(cover.chunks_exact(s.width() as usize)) {
                let start = ((y - r.y0) * r.width() + s.x0 - r.x0) as usize;
                for (i, c) in row.iter().enumerate().filter(|(_, c)| **c > 0.0) {
                    let c = match used.get_mut(start + i) {
                        Some(used) => {
                            let c = c.min(1.0 - *used);
                            *used += c;
                            c
                        }
                        None => *c,
                    };
                    let ink = shape.ink.at(s.x0 + i as i32, y);
                    let to = &mut layer[start + i];
                    (0..4).for_each(|k| to[k] += ink[k] * c);
                }
            }
        }
        for line in &group.lines {
            let s = line.area.intersect(&r);
            if s.is_empty() {
                continue;
            }
            let cover = line.outline.cover(s);
            for (y, row) in (s.y0..s.y1).zip(cover.chunks_exact(s.width() as usize)) {
                let start = ((y - r.y0) * r.width() + s.x0 - r.x0) as usize;
                for (i, c) in row.iter().enumerate().filter(|(_, c)| **c > 0.0) {
                    let ink = line.ink.at(s.x0 + i as i32, y).map(|v| v * c);
                    over(&mut layer[start + i], ink);
                }
            }
        }
        for (y, row) in (r.y0..r.y1).zip(layer.chunks_exact(r.width() as usize)) {
            let start = (y - area.y0) as usize * w + (r.x0 - area.x0) as usize;
            for (to, from) in out[start..].iter_mut().zip(row).filter(|(_, from)| from[3] > 0.0) {
                over(to, *from);
            }
        }
    }
    out
}

fn over(low: &mut [f32; 4], top: [f32; 4]) {
    let keep = 1.0 - top[3];
    (0..4).for_each(|k| low[k] = top[k] + low[k] * keep);
}

struct Group<'a> {
    shapes: Vec<Shape<'a>>,
    /// Pencil lines, over the shapes.
    lines: Vec<Shape<'a>>,
    area: IRect,
}

struct Shape<'a> {
    outline: Outline,
    ink: Shade<'a>,
    area: IRect,
}

impl<'a> Group<'a> {
    fn new(strokes: &[Stroke], inks: &mut Inks<'a>) -> Option<Self> {
        let d = inks.drawing;
        // Every fill with the runs around it, each with the fill to its left.
        let mut around: Vec<(usize, Vec<Vec<Point>>)> = Vec::new();
        let mut place = HashMap::new();
        let mut pencils: Vec<(u64, Vec<Capsule>)> = Vec::new();
        for s in strokes {
            let nodes = &d.curves[s.curve];
            if s.left != s.right {
                let points = flatten(nodes, inks.map);
                for (side, back) in [(s.left, false), (s.right, true)] {
                    let Some(fill) = side else { continue };
                    let i = *place.entry(look(d, fill)).or_insert_with(|| {
                        around.push((fill, Vec::new()));
                        around.len() - 1
                    });
                    let mut run = points.clone();
                    if back {
                        run.reverse();
                    }
                    around[i].1.push(run);
                }
            }
            if let Some(pencil) = &s.pencil {
                let line = capsules(nodes, pencil, d, inks.map);
                match pencils.last_mut() {
                    Some((colour, all)) if *colour == pencil.colour => all.extend(line),
                    _ => pencils.push((pencil.colour, line)),
                }
            }
        }
        let mut shapes = Vec::new();
        for (fill, runs) in around {
            let outline = Outline::Lines(loops(runs));
            let area = inks.visible(&outline);
            if !area.is_empty() {
                shapes.extend(inks.fill(&d.fills[fill]).map(|ink| Shape { outline, ink, area }));
            }
        }
        let mut lines = Vec::new();
        for (colour, line) in pencils {
            let outline = Outline::Capsules(line);
            let area = inks.visible(&outline);
            if !area.is_empty() {
                let fill = Fill { colour, place: Affine::IDENTITY, grain: None };
                lines.extend(inks.fill(&fill).map(|ink| Shape { outline, ink, area }));
            }
        }
        let area = shapes.iter().chain(&lines).fold(IRect::new(0, 0, 0, 0), |r, s| r.union(&s.area));
        (!area.is_empty()).then_some(Group { shapes, lines, area })
    }
}

/// Shapes of one plain colour are one shape, whatever else their fills say.
fn look(d: &Drawing, fill: usize) -> (u64, Option<usize>) {
    let f = &d.fills[fill];
    let plain = f.grain.is_none() && matches!(d.inks.get(&f.colour), Some(Ink::Solid(_)));
    (f.colour, (!plain).then_some(fill))
}

/// The curves as points on the canvas, close enough together.
fn flatten(nodes: &[Node], map: &Affine) -> Vec<Point> {
    let mut out: Vec<Point> = Vec::with_capacity(nodes.len());
    let mut handles: Vec<Point> = Vec::new();
    for node in nodes {
        let p = map.apply((node.at.0 as f64, node.at.1 as f64));
        if !node.on {
            handles.push(p);
            continue;
        }
        if let (Some(from), [a, b]) = (out.last().copied(), handles.as_slice()) {
            let bend = |p: Point, q: Point, r: Point| (p.0 - 2.0 * q.0 + r.0).hypot(p.1 - 2.0 * q.1 + r.1);
            let bend = bend(from, *a, *b).max(bend(*a, *b, p));
            let steps = (0.75 * bend / FLAT).sqrt().ceil().clamp(1.0, 400.0) as usize;
            out.extend((1..steps).map(|i| cubic([from, *a, *b, p], i as f64 / steps as f64)));
        }
        handles.clear();
        out.push(p);
    }
    out
}

fn cubic(p: [Point; 4], t: f64) -> Point {
    let u = 1.0 - t;
    let k = [u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t];
    let sum = |f: fn(&Point) -> f64| p.iter().zip(k).map(|(p, k)| f(p) * k).sum();
    (sum(|p| p.0), sum(|p| p.1))
}

/// Strings runs together to closed loops. Where the next one does not begin
/// exactly where the last one ends, a straight line goes to the nearest.
fn loops(runs: Vec<Vec<Point>>) -> Vec<Vec<Point>> {
    let key = |p: Point| (p.0.to_bits(), p.1.to_bits());
    let mut starts: HashMap<_, Vec<usize>> = HashMap::new();
    for (i, run) in runs.iter().enumerate().rev() {
        if let Some(p) = run.first() {
            starts.entry(key(*p)).or_default().push(i);
        }
    }
    let mut runs: Vec<Option<Vec<Point>>> = runs.into_iter().map(|r| (r.len() > 1).then_some(r)).collect();
    let mut left = runs.iter().flatten().count();
    let mut out = Vec::new();
    for i in 0..runs.len() {
        let Some(mut whole) = runs[i].take() else { continue };
        left -= 1;
        while let (Some(first), Some(end)) = (whole.first().copied(), whole.last().copied()) {
            if first == end || left == 0 {
                break;
            }
            let far = |p: Point| (p.0 - end.0).powi(2) + (p.1 - end.1).powi(2);
            let exact = starts.get_mut(&key(end)).and_then(|list| {
                list.retain(|i| runs[*i].is_some());
                list.pop()
            });
            // Not worth the time in a drawing with thousands of loose ends.
            let next = exact.or_else(|| {
                let near = |i: &usize| runs[*i].as_ref().map_or(f64::MAX, |r| far(r[0]));
                let all = (0..runs.len()).filter(|i| runs[*i].is_some()).take(4000);
                all.min_by(|a, b| near(a).total_cmp(&near(b))).filter(|i| near(i) < far(first))
            });
            let Some(run) = next.and_then(|i| runs[i].take()) else { break };
            left -= 1;
            whole.extend(run);
        }
        out.push(whole);
    }
    out
}

/// A piece of a pencil line: from one round end to another.
struct Capsule {
    from: Point,
    to: Point,
    /// Half the thickness there and there.
    half: (f64, f64),
}

fn capsules(nodes: &[Node], pencil: &Pencil, d: &Drawing, map: &Affine) -> Vec<Capsule> {
    let points = flatten(nodes, map);
    let steps: Vec<f64> = points.windows(2).map(|p| (p[1].0 - p[0].0).hypot(p[1].1 - p[0].1)).collect();
    let whole: f64 = steps.iter().sum();
    let [a, b, c, e, ..] = map.0;
    let det = a * e - b * c;
    let (scale, flip) = (det.abs().sqrt(), if det < 0.0 { -1.0 } else { 1.0 });
    let knots = pencil.knots.and_then(|i| d.knots.get(i)).map_or(&[][..], |k| k.as_slice());
    let at = |far: f64| {
        let t = if whole > 0.0 { far / whole } else { 0.0 };
        let t = pencil.part.0 as f64 + t * (pencil.part.1 - pencil.part.0) as f64;
        [0, 1].map(|side| thickness(knots, side, t).unwrap_or(pencil.width as f64).max(0.0) * scale / 2.0)
    };
    let mut far = 0.0;
    let mut out = Vec::with_capacity(steps.len());
    for (p, step) in points.windows(2).zip(&steps) {
        let (from, to) = (at(far), at(far + step));
        far += step;
        // Where the sides differ, the line lies next to its curve.
        let normal =
            if *step > 0.0 { (-(p[1].1 - p[0].1) / step * flip, (p[1].0 - p[0].0) / step * flip) } else { (0.0, 0.0) };
        let shift = |p: Point, sides: [f64; 2]| {
            let by = (sides[0] - sides[1]) / 2.0;
            (p.0 + normal.0 * by, p.1 + normal.1 * by)
        };
        let half = ((from[0] + from[1]) / 2.0, (to[0] + to[1]) / 2.0);
        out.push(Capsule { from: shift(p[0], from), to: shift(p[1], to), half });
    }
    out
}

/// The thickness on one side at `t`.
fn thickness(knots: &[Knot], side: usize, t: f64) -> Option<f64> {
    let next = knots.iter().position(|k| k.at as f64 >= t).unwrap_or(knots.len());
    let (Some(b), Some(a)) = (knots.get(next), next.checked_sub(1).and_then(|i| knots.get(i))) else {
        return knots.get(next).or(knots.last()).map(|k| k.sides[side].width as f64);
    };
    let (from, to) = (&a.sides[side], &b.sides[side]);
    let points = [
        (a.at as f64, from.width as f64),
        (a.at as f64 + from.after.0 as f64, from.after.1 as f64),
        (b.at as f64 - to.before.0 as f64, to.before.1 as f64),
        (b.at as f64, to.width as f64),
    ];
    let (mut low, mut high) = (0.0, 1.0);
    for _ in 0..20 {
        let mid = (low + high) / 2.0;
        if cubic(points, mid).0 < t {
            low = mid;
        } else {
            high = mid;
        }
    }
    Some(cubic(points, (low + high) / 2.0).1)
}

enum Outline {
    /// Closed loops: what they go around is filled.
    Lines(Vec<Vec<Point>>),
    Capsules(Vec<Capsule>),
}

impl Outline {
    fn area(&self) -> IRect {
        let (mut low, mut high) = ((f64::MAX, f64::MAX), (f64::MIN, f64::MIN));
        let mut add = |p: &Point, by: f64| {
            low = (low.0.min(p.0 - by), low.1.min(p.1 - by));
            high = (high.0.max(p.0 + by), high.1.max(p.1 + by));
        };
        match self {
            Outline::Lines(loops) => loops.iter().flatten().for_each(|p| add(p, 0.0)),
            Outline::Capsules(all) => all.iter().for_each(|c| {
                add(&c.from, c.half.0 + 1.0);
                add(&c.to, c.half.1 + 1.0);
            }),
        }
        if low.0 > high.0 || !(high.0 - low.0 + high.1 - low.1).is_finite() {
            return IRect::new(0, 0, 0, 0);
        }
        // Within a range that can be reckoned with.
        let whole = |v: f64| v.clamp(-1e8, 1e8) as i32;
        IRect::new(whole(low.0.floor()), whole(low.1.floor()), whole(high.0.ceil()), whole(high.1.ceil()))
    }

    /// How much of each pixel of `r` is covered.
    fn cover(&self, r: IRect) -> Vec<f32> {
        match self {
            Outline::Lines(loops) => {
                let mut sums = Sums::new(r);
                for points in loops {
                    let ends = points.iter().skip(1).chain(points.first());
                    points.iter().zip(ends).for_each(|(a, b)| sums.line(*a, *b));
                }
                sums.cover()
            }
            Outline::Capsules(all) => {
                let mut out = vec![0.0; r.area()];
                all.iter().for_each(|c| c.cover(r, &mut out));
                out
            }
        }
    }
}

impl Capsule {
    fn cover(&self, r: IRect, out: &mut [f32]) {
        let reach = self.half.0.max(self.half.1) + 1.0;
        let (low, high) =
            (|a: f64, b: f64| (a.min(b) - reach).floor() as i32, |a: f64, b: f64| (a.max(b) + reach).ceil() as i32);
        let near = r.intersect(&IRect::new(
            low(self.from.0, self.to.0),
            low(self.from.1, self.to.1),
            high(self.from.0, self.to.0),
            high(self.from.1, self.to.1),
        ));
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let square = dx * dx + dy * dy;
        for y in near.y0..near.y1 {
            for x in near.x0..near.x1 {
                let (px, py) = (x as f64 + 0.5 - self.from.0, y as f64 + 0.5 - self.from.1);
                let t = if square > 0.0 { ((px * dx + py * dy) / square).clamp(0.0, 1.0) } else { 0.0 };
                let far = (px - t * dx).hypot(py - t * dy);
                let half = self.half.0 + t * (self.half.1 - self.half.0);
                // How much of a pixel-wide strip across the line it covers.
                let c = ((far + 0.5).min(half) - (far - 0.5).max(-half)).clamp(0.0, 1.0) as f32;
                let to = &mut out[((y - r.y0) * r.width() + x - r.x0) as usize];
                *to = to.max(c);
            }
        }
    }
}

/// For every pixel, how much more of it lies inside than of the one before.
/// That makes the exact share of each that is covered, without samples.
struct Sums {
    r: IRect,
    w: usize,
    sums: Vec<f32>,
}

impl Sums {
    fn new(r: IRect) -> Self {
        let w = r.width() as usize + 2;
        Sums { r, w, sums: vec![0.0; w * r.height() as usize] }
    }

    fn line(&mut self, a: Point, b: Point) {
        let (h, right) = (self.r.height() as f64, (self.w - 2) as f64);
        let (a, b) =
            ((a.0 - self.r.x0 as f64, a.1 - self.r.y0 as f64), (b.0 - self.r.x0 as f64, b.1 - self.r.y0 as f64));
        let (dir, a, b) = if a.1 < b.1 { (1.0, a, b) } else { (-1.0, b, a) };
        if b.1 <= 0.0 || a.1 >= h || b.1 <= a.1 {
            return;
        }
        let slope = (b.0 - a.0) / (b.1 - a.1);
        for y in a.1.max(0.0) as usize..b.1.min(h).ceil() as usize {
            let (top, bottom) = (a.1.max(y as f64), b.1.min(y as f64 + 1.0));
            if bottom <= top {
                continue;
            }
            let x = |y: f64| (a.0 + (y - a.1) * slope).clamp(0.0, right);
            let (p, q) = (x(top), x(bottom));
            let (p, q) = (p.min(q), p.max(q));
            let all = (bottom - top) * dir;
            let row = &mut self.sums[y * self.w..(y + 1) * self.w];
            // How much of each pixel lies to the right of the line, on average
            // over its height.
            let (from, to) = (p as usize, q as usize);
            let mut before = 0.0;
            for i in from..=to {
                let (start, end) = (i as f64, i as f64 + 1.0);
                let part = if q - p < 1e-9 {
                    (end - p).clamp(0.0, 1.0)
                } else {
                    let (low, high) = (p.max(start), q.min(end));
                    let slant = if high > low { (end - (low + high) / 2.0) * (high - low) } else { 0.0 };
                    ((start - p).max(0.0) + slant) / (q - p)
                };
                row[i] += (all * (part - before)) as f32;
                before = part;
            }
            row[to + 1] += (all * (1.0 - before)) as f32;
        }
    }

    fn cover(self) -> Vec<f32> {
        let mut out = Vec::with_capacity(self.r.area());
        for row in self.sums.chunks_exact(self.w) {
            let mut sum = 0.0;
            out.extend(row[..self.w - 2].iter().map(|v| {
                sum += v;
                // What rounding leaves behind is not ink.
                let c = sum.abs();
                if c < 1e-3 {
                    0.0
                } else {
                    c.min(1.0)
                }
            }));
        }
        out
    }
}

/// The colours of a drawing on the canvas.
struct Inks<'a> {
    drawing: &'a Drawing,
    map: &'a Affine,
    /// Pictures as they were asked for: which, and how often halved.
    pictures: HashMap<(u64, u32), Option<Arc<Texture>>>,
    clip: IRect,
    /// Something reaches out of `clip`.
    cut: bool,
}

/// The colour of any pixel, premultiplied, 0 to 1.
struct Shade<'a> {
    base: Base<'a>,
    grain: Option<Picture>,
}

enum Base<'a> {
    Solid([f32; 4]),
    /// From a pixel to where it is along the gradient.
    Gradient(&'a [(f64, [u8; 4])], Affine),
    Picture(Picture),
}

struct Picture {
    texture: Arc<Texture>,
    /// From the canvas to the pixels of the texture.
    inv: Affine,
    /// How many samples a side.
    taps: usize,
}

impl<'a> Inks<'a> {
    fn visible(&mut self, outline: &Outline) -> IRect {
        let whole = outline.area();
        let part = whole.intersect(&self.clip);
        self.cut |= !whole.is_empty() && part != whole;
        part
    }

    fn fill(&mut self, fill: &Fill) -> Option<Shade<'a>> {
        let base = match self.drawing.inks.get(&fill.colour)? {
            Ink::Solid(c) => Base::Solid(premultiplied(*c)),
            Ink::Gradient(stops) => Base::Gradient(stops, fill.place.then(self.map).invert()?),
            Ink::Picture(_) | Ink::Tiles(..) => Base::Picture(self.picture(fill.colour, &fill.place)?),
        };
        let grain = match &fill.grain {
            Some((id, place)) => Some(self.picture(*id, place)?),
            None => None,
        };
        Some(Shade { base, grain })
    }

    fn picture(&mut self, id: u64, place: &Affine) -> Option<Picture> {
        let whole = self.halved(id, 0)?;
        let (w, h) = (whole.w as f64, whole.h as f64);
        let inv = place.then(self.map).invert()?.then(&Affine([w, 0.0, 0.0, h, 0.0, 0.0]));
        let shrink = inv.stretch();
        let halvings = shrink.log2().ceil().clamp(1.0, 12.0) as u32 - 1;
        let texture = self.halved(id, halvings)?;
        let small = 0.5f64.powi(halvings as i32);
        let taps = if shrink * small > 1.01 { 2 } else { 1 };
        Some(Picture { texture, inv: inv.then(&Affine([small, 0.0, 0.0, small, 0.0, 0.0])), taps })
    }

    fn halved(&mut self, id: u64, halvings: u32) -> Option<Arc<Texture>> {
        if let Some(known) = self.pictures.get(&(id, halvings)) {
            return known.clone();
        }
        let made = match halvings {
            0 => self.drawing.texture(id).map(Arc::new),
            n => self.halved(id, n - 1).map(|t| Arc::new(t.half())),
        };
        self.pictures.insert((id, halvings), made.clone());
        made
    }
}

impl Texture {
    fn half(&self) -> Texture {
        let (w, h, d) = (self.w.div_ceil(2), self.h.div_ceil(2), self.depth);
        let mut px = Vec::with_capacity(w * h * d);
        for y in 0..h {
            let (a, b) = (2 * y, (2 * y + 1).min(self.h - 1));
            for x in 0..w {
                let (l, r) = (2 * x, (2 * x + 1).min(self.w - 1));
                for k in 0..d {
                    let at = |x: usize, y: usize| self.px[(y * self.w + x) * d + k] as u32;
                    px.push(((at(l, a) + at(r, a) + at(l, b) + at(r, b) + 2) / 4) as u8);
                }
            }
        }
        Texture { w, h, depth: d, px }
    }
}

impl Shade<'_> {
    fn at(&self, x: i32, y: i32) -> [f32; 4] {
        let c = match &self.base {
            Base::Solid(c) => *c,
            Base::Gradient(stops, inv) => gradient(stops, inv.apply((x as f64 + 0.5, y as f64 + 0.5)).0),
            Base::Picture(p) => p.at(x, y),
        };
        match &self.grain {
            Some(p) => {
                let a = p.at(x, y)[3];
                c.map(|v| v * a)
            }
            None => c,
        }
    }
}

fn premultiplied(c: [u8; 4]) -> [f32; 4] {
    let a = c[3] as f32 / 255.0;
    let part = |v: u8| v as f32 / 255.0 * a;
    [part(c[0]), part(c[1]), part(c[2]), a]
}

fn gradient(stops: &[(f64, [u8; 4])], t: f64) -> [f32; 4] {
    let next = stops.iter().position(|s| s.0 >= t).unwrap_or(stops.len());
    let (Some(b), Some(a)) = (stops.get(next), next.checked_sub(1).and_then(|i| stops.get(i))) else {
        return stops.get(next).or(stops.last()).map_or([0.0; 4], |s| premultiplied(s.1));
    };
    let k = if b.0 > a.0 { ((t - a.0) / (b.0 - a.0)) as f32 } else { 1.0 };
    let mix = |i: usize| a.1[i] as f32 + (b.1[i] as f32 - a.1[i] as f32) * k;
    let alpha = mix(3) / 255.0;
    [mix(0) / 255.0 * alpha, mix(1) / 255.0 * alpha, mix(2) / 255.0 * alpha, alpha]
}

impl Picture {
    fn at(&self, x: i32, y: i32) -> [f32; 4] {
        let n = self.taps;
        if n == 1 {
            return self.sample(self.inv.apply((x as f64 + 0.5, y as f64 + 0.5)));
        }
        let mut sum = [0.0; 4];
        for i in 0..n * n {
            let part = |i: usize| (i as f64 + 0.5) / n as f64;
            let s = self.sample(self.inv.apply((x as f64 + part(i % n), y as f64 + part(i / n))));
            (0..4).for_each(|k| sum[k] += s[k]);
        }
        sum.map(|v| v / (n * n) as f32)
    }

    fn sample(&self, (x, y): Point) -> [f32; 4] {
        let t = &*self.texture;
        let (x, y) = (x.clamp(0.0, t.w as f64) - 0.5, y.clamp(0.0, t.h as f64) - 0.5);
        let (fx, fy) = (x.floor(), y.floor());
        let (ax, ay) = ((x - fx) as f32, (y - fy) as f32);
        let whole = |v: f64, n: usize| (v.max(0.0) as usize).min(n - 1);
        let (l, r) = (whole(fx, t.w), whole(fx + 1.0, t.w));
        let (a, b) = (whole(fy, t.h) * t.w, whole(fy + 1.0, t.h) * t.w);
        let mix = |k: usize| {
            let at = |i: usize| t.px[i * t.depth + k] as f32;
            let top = at(a + l) + (at(a + r) - at(a + l)) * ax;
            let low = at(b + l) + (at(b + r) - at(b + l)) * ax;
            (top + (low - top) * ay) / 255.0
        };
        if t.depth == 4 {
            [mix(0), mix(1), mix(2), mix(3)]
        } else {
            [0.0, 0.0, 0.0, mix(0)]
        }
    }
}

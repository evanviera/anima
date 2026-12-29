//! Gives a project another picture size, with everything in it.
//!
//! The size is that of the finished picture. What lies around it, such as a
//! background for a pan, grows or shrinks by the same factor.

use crate::camera;
use crate::color::to_u8;
use crate::comp::{group, Kind, Look, Node, Unit, Value, What};
use crate::doc::{Project, Shot};
use crate::export::Progress;
use crate::geom::{Affine, IRect};
use crate::image::{tile_rect, tiles_in, Image, Px, Tile};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// How drawings get larger.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Method {
    /// Edges stay as sharp as they were, soft shading stays soft.
    #[default]
    Sharp,
    /// Even and a little softer, like a photo.
    Smooth,
    /// Every pixel turns into a block.
    Pixels,
}

impl Method {
    pub const ALL: [Method; 3] = [Method::Sharp, Method::Smooth, Method::Pixels];

    pub fn label(self) -> &'static str {
        match self {
            Method::Sharp => "Sharp",
            Method::Smooth => "Smooth",
            Method::Pixels => "Hard pixels",
        }
    }
    pub fn about(self) -> &'static str {
        match self {
            Method::Sharp => "Lines and edges stay crisp, soft shading stays soft. Best for drawings",
            Method::Smooth => "Everything gets a little softer. Best for photos and scans",
            Method::Pixels => "Every pixel becomes a block. For pixel art, at 200 %, 300 % and so on",
        }
    }
}

/// What to do if the new picture has another shape than the old one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Fit {
    /// All of the old picture is seen, with room on two sides.
    #[default]
    Whole,
    /// The new one is filled, and something is cut off on two sides.
    Fill,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Resize {
    pub width: u32,
    pub height: u32,
    pub fit: Fit,
    pub method: Method,
}

/// What could not be kept as it was.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    /// Layers that reach further out than one can see while drawing. Nothing
    /// is cut off, and it is there in the finished picture.
    pub beyond: Vec<String>,
}

impl Resize {
    /// How many times larger everything gets.
    pub fn factor(&self, p: &Project) -> f32 {
        let (x, y) = (self.width as f32 / p.width as f32, self.height as f32 / p.height as f32);
        if self.fit == Fit::Fill {
            x.max(y)
        } else {
            x.min(y)
        }
    }

    /// From the old paper to the new one. The middle stays in the middle.
    pub fn way(&self, p: &Project) -> Affine {
        let k = self.factor(p);
        let off = |new: u32, old: u32| (new as f32 - old as f32 * k) / 2.0;
        let (mut x, mut y) = (off(self.width, p.width), off(self.height, p.height));
        if k == 1.0 {
            // Drawings that only move do so by whole pixels.
            (x, y) = (x.floor(), y.floor());
        }
        Affine::scale(k, k).then(&Affine::translate(x, y))
    }

    /// Drawings that have to be made anew, each counted once.
    pub fn drawings(p: &Project) -> usize {
        let mut all: Vec<u64> = images(p).map(|i| i.0.rev()).collect();
        all.sort_unstable();
        all.dedup();
        all.len()
    }

    /// The project at the new size. An error only if it was cancelled.
    pub fn run(&self, p: &Project, progress: &Progress) -> Result<(Project, Report), String> {
        let (k, way) = (self.factor(p), self.way(p));
        // The colours of marks say what goes where. They must not mix.
        let mut all: HashMap<(u64, bool), &Arc<Image>> = HashMap::new();
        all.extend(images(p).map(|(i, marks)| ((i.rev(), marks), i)));
        progress.total.store(all.len() as u32, Ordering::Relaxed);
        let mut done = HashMap::new();
        for (key, image) in all {
            if progress.cancel.load(Ordering::Relaxed) {
                return Err("Resizing was cancelled".into());
            }
            done.insert(key, Arc::new(scaled(image, k, (way.e, way.f), self.method, key.1, Some(p.canvas()))));
            progress.done.fetch_add(1, Ordering::Relaxed);
        }

        let mut out = p.clone();
        (out.width, out.height) = (self.width, self.height);
        for s in &mut out.shots {
            let s = Arc::make_mut(s);
            for l in &mut s.layers {
                let l = Arc::make_mut(l);
                let marks = l.coloring.is_some();
                l.motion.resize(k, &way);
                l.instances.iter_mut().for_each(|i| i.image = done[&(i.image.rev(), marks)].clone());
                if let Some(c) = &mut l.coloring {
                    c.gaps = (c.gaps as f32 * k).round() as u32;
                }
            }
            s.camera.resize(k);
            if let Some(g) = &mut s.guide {
                g.resize(k, &way);
            }
        }
        for t in out.cuts.iter_mut().flat_map(|c| &mut Arc::make_mut(c).video) {
            for s in t.strips.iter_mut().filter(|s| !camera::untouched(&s.view)) {
                let s = Arc::make_mut(s);
                s.view = s.view.map(|p| p.larger(k));
            }
        }
        // Those about linked scenes are as large as their pictures.
        for n in out.notes.iter_mut().filter(|n| n.scene.is_none()) {
            for [x, y, w] in Arc::make_mut(n).strokes.iter_mut().flat_map(|s| &mut s.points) {
                ((*x, *y), *w) = (way.apply(*x, *y), *w * k);
            }
        }
        let place = Place { k, way, old: (p.width, p.height), new: (self.width, self.height) };
        for l in &mut out.looks {
            place.look(Arc::make_mut(l), &p.node_groups);
        }
        for l in &mut out.node_groups {
            place.look(Arc::make_mut(l), &p.node_groups);
        }
        let beyond = far_out(&out);
        Ok((out, Report { beyond }))
    }
}

/// All drawings, and whether they say where colours go.
fn images(p: &Project) -> impl Iterator<Item = (&Arc<Image>, bool)> {
    let layers = p.shots.iter().flat_map(|s| &s.layers);
    layers.flat_map(|l| l.instances.iter().map(|i| (&i.image, l.coloring.is_some())))
}

/// Names of the layers with paint outside of the sheet.
fn far_out(p: &Project) -> Vec<String> {
    let sheet = p.sheet();
    let out = |i: &Image| i.tile_bounds().intersect(&sheet) != i.tile_bounds();
    let far = |i: &Image| out(i) && i.content_bounds().intersect(&sheet) != i.content_bounds();
    let named = |s: &Arc<Shot>| {
        let of = s.name.clone();
        let layers = s.layers.iter().filter(|l| l.instances.iter().any(|i| far(&i.image)));
        layers.map(move |l| format!("{of}, {}", l.name)).collect::<Vec<_>>()
    };
    p.shots.iter().flat_map(named).collect()
}

/// Where the values of looks go.
struct Place {
    k: f32,
    way: Affine,
    old: (u32, u32),
    new: (u32, u32),
}

impl Place {
    /// `groups` are those of before.
    fn look(&self, l: &mut Look, groups: &[Arc<Look>]) {
        for n in &mut l.nodes {
            if n.kind != Kind::Group {
                let params = n.kind.spec().params;
                params.iter().zip(&mut n.values).for_each(|(p, v)| self.value(p.key, &p.what, v));
                continue;
            }
            // Values that a use of a group has of its own.
            let own: Vec<(String, &'static str, &What)> = {
                let shown = group::shown(n, groups);
                shown.iter().filter(|s| s.own).map(|s| (s.key.to_owned(), s.param.key, &s.param.what)).collect()
            };
            for (dial, key, what) in own {
                self.dial(n, &dial, key, what);
            }
        }
    }

    fn dial(&self, n: &mut Node, dial: &str, key: &str, what: &What) {
        let Some(mut v) = n.value(dial).cloned() else { return };
        self.value(key, what, &mut v);
        n.set(dial, v);
    }

    fn value(&self, key: &str, what: &What, v: &mut Value) {
        let (What::Number { min, max, unit, .. }, Value::Number(n)) = (what, v) else { return };
        // Places across and down the frame are in percent of it.
        let part = |old: u32, new: u32, off: f32, v: f32| {
            let at = v / 100.0 * old as f32 * self.k + off;
            100.0 * at / new as f32
        };
        let new = |v: f32| match (unit, key) {
            (Unit::Pixels, _) => v * self.k,
            (Unit::Percent, "x" | "cx" | "x1" | "x2" | "x3" | "x4") => part(self.old.0, self.new.0, self.way.e, v),
            (Unit::Percent, "y" | "cy" | "y1" | "y2" | "y3" | "y4") => part(self.old.1, self.new.1, self.way.f, v),
            _ => v,
        };
        *n = n.map(|v| new(*v).clamp(*min, *max));
    }
}

// ---- Drawings ----------------------------------------------------------------

type Rgba = [f32; 4];

/// Catmull-Rom: exact where pixels meet pixels.
fn cubic(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}

/// The source pixels that one result pixel is made of, in one direction.
struct Taps {
    first: i32,
    weights: Vec<f32>,
    /// The nearest one.
    near: i32,
}

/// For the result pixels `from..to`. `k` is how much larger they get, `off`
/// where the edge of the first pixel goes.
fn taps(from: i32, to: i32, k: f32, off: f32) -> Vec<Taps> {
    // In the middle of a wide sheet small numbers are not exact enough.
    let at = |v: f64| (v - off as f64) / k as f64;
    let one = |x: i32| {
        let c = at(x as f64 + 0.5) - 0.5;
        let (first, mut weights): (i32, Vec<f32>) = if k < 1.0 {
            // As much of each as is under the new pixel. That leaves no halo
            // and loses no paint.
            let (a, b) = (at(x as f64), at(x as f64 + 1.0));
            let part = |i: i32| (b.min(i as f64 + 1.0) - a.max(i as f64)).max(0.0) as f32;
            let first = (a + 1e-4).floor() as i32;
            (first, (first..((b - 1e-4).ceil() as i32).max(first + 1)).map(part).collect())
        } else {
            let first = c.floor() as i32 - 1;
            (first, (first..first + 4).map(|i| cubic((i as f64 - c) as f32)).collect())
        };
        let sum: f32 = weights.iter().sum();
        weights.iter_mut().for_each(|w| *w /= sum);
        Taps { first, weights, near: (c + 0.5).floor() as i32 }
    };
    (from..to).map(one).collect()
}

/// Source pixels further out than the taps that say how sharp an edge is.
const AROUND: i32 = 3;
/// How much steeper edges have to get. Measured on drawings that were made at
/// both sizes, this comes closest to the larger one. Beyond 200 % it is as much
/// as they are stretched.
fn steepness(k: f32) -> f32 {
    if k <= 1.0 {
        return 1.0;
    }
    k.max((0.7 + 0.8 * k).min(1.9))
}

/// A drawing `k` times as large, with its first pixel at `off`. With `plain`,
/// or if it had no soft edges before, there are only colours that were there.
/// What ends right at a side of the `frame` was cut off there, such as a photo,
/// and is so again.
fn scaled(image: &Image, k: f32, off: (f32, f32), method: Method, plain: bool, frame: Option<IRect>) -> Image {
    if k == 1.0 && off.0.fract() == 0.0 && off.1.fract() == 0.0 {
        return image.translated(off.0 as i32, off.1 as i32);
    }
    let old = image.tile_bounds();
    if old.is_empty() {
        return Image::new();
    }
    let blocks = method == Method::Pixels;
    let hard = plain || (method == Method::Sharp && k > 1.0 && is_hard(image));
    let way = Affine::scale(k, k).then(&Affine::translate(off.0, off.1));
    let cut = Cut::new(image, frame);
    let new_cut = cut.scaled(k, off);
    let keys: Vec<_> = tiles_in(way.map_rect(&old).inflate(2)).collect();
    let made: Vec<_> = keys
        .into_par_iter()
        .filter_map(|key| {
            let r = tile_rect(key);
            let (tx, ty) = (taps(r.x0, r.x1, k, off.0), taps(r.y0, r.y1, k, off.1));
            let ends = |t: &[Taps]| {
                let last = &t[t.len() - 1];
                (t[0].first - AROUND, last.first + last.weights.len() as i32 + AROUND)
            };
            let ((x0, x1), (y0, y1)) = (ends(&tx), ends(&ty));
            let from = IRect::new(x0, y0, x1, y1);
            tiles_in(from).any(|t| image.tile(t).is_some()).then_some(())?;
            let px = cut.read(image, from);
            let whole = new_cut.has(r);
            if px.iter().all(|p| *p == px[0]) && (whole || px[0][3] == 0) {
                return (px[0][3] > 0).then(|| (key, Arc::new(Tile::solid(px[0]))));
            }
            let source = Source { from, px };
            let mut out = if blocks {
                let row = |y: &Taps| tx.iter().map(|x| source.at(x.near, y.near)).collect::<Vec<_>>();
                ty.iter().flat_map(row).collect()
            } else if hard && k > 1.0 {
                source.rounded(r, k, off)
            } else {
                source.make(&tx, &ty, if method == Method::Sharp { steepness(k) } else { 1.0 }, hard)
            };
            if !whole {
                let places = (r.y0..r.y1).flat_map(|y| (r.x0..r.x1).map(move |x| (x, y)));
                places.zip(&mut out).filter(|((x, y), _)| !new_cut.0.contains(*x, *y)).for_each(|(_, p)| *p = [0; 4]);
            }
            Some((key, Arc::new(Tile::new(out))))
        })
        .collect();
    let mut out = Image::new();
    made.into_iter().for_each(|(key, t)| out.set_tile(key, Some(t)));
    out
}

/// Where a picture ends without an edge of its own. Other sides are far away.
#[derive(Clone, Copy)]
struct Cut(IRect);

impl Cut {
    const FAR: i32 = i32::MAX / 4;

    fn new(image: &Image, frame: Option<IRect>) -> Cut {
        let far = IRect::new(-Self::FAR, -Self::FAR, Self::FAR, Self::FAR);
        let Some(f) = frame else { return Cut(far) };
        let b = image.content_bounds();
        let side = |ends: i32, at: i32, far: i32| if ends == at { at } else { far };
        Cut(IRect::new(
            side(b.x0, f.x0, far.x0),
            side(b.y0, f.y0, far.y0),
            side(b.x1, f.x1, far.x1),
            side(b.y1, f.y1, far.y1),
        ))
    }

    fn scaled(self, k: f32, off: (f32, f32)) -> Cut {
        let at = |v: i32, off: f32| if v.abs() == Self::FAR { v } else { (v as f32 * k + off).round() as i32 };
        let r = self.0;
        Cut(IRect::new(at(r.x0, off.0), at(r.y0, off.1), at(r.x1, off.0), at(r.y1, off.1)))
    }

    fn has(self, r: IRect) -> bool {
        self.0.intersect(&r) == r
    }

    /// Goes on past the cut with what is next to it.
    fn read(self, image: &Image, r: IRect) -> Vec<Px> {
        let there = self.0.intersect(&r);
        if there == r || there.is_empty() {
            return image.read_rect(r);
        }
        let (px, w) = (image.read_rect(there), there.width() as usize);
        let x_of = |x: i32| (x.clamp(there.x0, there.x1 - 1) - there.x0) as usize;
        let row = |y: i32| {
            let line = &px[(y.clamp(there.y0, there.y1 - 1) - there.y0) as usize * w..][..w];
            (r.x0..r.x1).map(move |x| line[x_of(x)])
        };
        (r.y0..r.y1).flat_map(row).collect()
    }
}

/// Whether every pixel is either there or not, as the pencil leaves them.
fn is_hard(image: &Image) -> bool {
    let hard = |t: &Arc<Tile>| t.is_opaque() || t.with(|px| px.iter().all(|p| p[3] == 0 || p[3] == 255));
    // A picture that fills all of it has edges between its colours, which
    // could well be soft.
    let tiles: Vec<_> = image.tiles().map(|t| t.1).collect();
    tiles.iter().any(|t| !t.is_opaque()) && tiles.par_iter().all(|t| hard(t)) && few_colours(&tiles)
}

/// Soft shading has many colours, even on something with hard edges.
fn few_colours(tiles: &[&Arc<Tile>]) -> bool {
    const MOST: usize = 64;
    let mut seen: Vec<Px> = Vec::new();
    for t in tiles {
        let more = t.with(|px| {
            let mut last = px[0];
            for p in px.iter().filter(|p| p[3] > 0) {
                if *p != last && !seen.contains(p) {
                    seen.push(*p);
                    if seen.len() > MOST {
                        return true;
                    }
                }
                last = *p;
            }
            false
        });
        if more {
            return false;
        }
    }
    true
}

struct Source {
    from: IRect,
    px: Vec<Px>,
}

/// The least and the most of each channel.
type Range = (Rgba, Rgba);

fn join(a: Range, b: Range) -> Range {
    (std::array::from_fn(|c| a.0[c].min(b.0[c])), std::array::from_fn(|c| a.1[c].max(b.1[c])))
}

impl Source {
    fn at(&self, x: i32, y: i32) -> Px {
        self.px[((y - self.from.y0) * self.from.width() + x - self.from.x0) as usize]
    }

    /// One tile. Edges are made `steep` times as steep where they were sharp.
    fn make(&self, tx: &[Taps], ty: &[Taps], steep: f32, hard: bool) -> Vec<Px> {
        let w = self.from.width() as usize;
        let sharpen = steep > 1.0;
        let edges = sharpen || hard;
        let n = tx.len();
        // First along the rows, then down the columns.
        let rows = self.from.height() as usize;
        let mut across = vec![[0f32; 4]; rows * n];
        let mut ranges: Vec<(Range, Range)> = Vec::with_capacity(if edges { rows * n } else { 0 });
        for y in 0..rows {
            let line = &self.px[y * w..(y + 1) * w];
            for (x, t) in tx.iter().enumerate() {
                let at = (t.first - self.from.x0) as usize;
                let mut sum = [0f32; 4];
                for (p, k) in line[at..].iter().zip(&t.weights) {
                    (0..4).for_each(|c| sum[c] += p[c] as f32 * k);
                }
                across[y * n + x] = sum;
                if edges {
                    let near = (t.near - self.from.x0) as usize;
                    ranges.push(spread(line, near));
                }
            }
        }
        let mut out = Vec::with_capacity(n * ty.len());
        for t in ty {
            let at = (t.first - self.from.y0) as usize;
            let near = (t.near - self.from.y0) as usize;
            for (x, tap) in tx.iter().enumerate() {
                let mut v = [0f32; 4];
                for (i, k) in t.weights.iter().enumerate() {
                    let p = &across[(at + i) * n + x];
                    (0..4).for_each(|c| v[c] += p[c] * k);
                }
                if edges {
                    let part = |r: usize| {
                        let list = &ranges;
                        (near - r..=near + r).map(move |y| list[y * n + x])
                    };
                    let close = part(1).map(|r| r.0).reduce(join).unwrap_or_default();
                    if sharpen {
                        let wide = part(AROUND as usize + 1).map(|r| r.1).reduce(join).unwrap_or_default();
                        v = steeper(v, close, wide, steep);
                    }
                    if hard {
                        out.push(self.nearest(v, tap.near, t.near));
                        continue;
                    }
                }
                let a = v[3].clamp(0.0, 255.0);
                out.push([v[0], v[1], v[2], a].map(|c| to_u8(c.clamp(0.0, a) / 255.0)));
            }
        }
        out
    }

    /// One tile of a drawing with hard edges. They stay hard, but their steps
    /// do not get as large as the pixels.
    fn rounded(self, r: IRect, k: f32, off: (f32, f32)) -> Vec<Px> {
        let passes = if k == 2.0 { 1 } else { (k.log2().ceil() as u32).clamp(1, 3) + 1 };
        let (mut px, mut w) = (self.px, self.from.width() as usize);
        for _ in 0..passes {
            px = doubled(&px, w);
            w *= 2;
        }
        let much = (1u32 << passes) as f64;
        let place = |v: i32, off: f32, from: i32| {
            let at = (v as f64 + 0.5 - off as f64) / k as f64 - from as f64;
            (at * much) as usize
        };
        let xs: Vec<usize> = (r.x0..r.x1).map(|x| place(x, off.0, self.from.x0)).collect();
        let row = |y: i32| {
            let line = &px[place(y, off.1, self.from.y0) * w..];
            xs.iter().map(|x| line[*x]).collect::<Vec<_>>()
        };
        (r.y0..r.y1).flat_map(row).collect()
    }

    /// The colour around a place that comes closest to one.
    fn nearest(&self, v: Rgba, x: i32, y: i32) -> Px {
        let around = (-1..=1).flat_map(|j| (-1..=1).map(move |i| (i, j)));
        let far = |p: Px| (0..4).map(|c| (p[c] as f32 - v[c]).powi(2)).sum::<f32>();
        let all = around.map(|(i, j)| self.at(x + i, y + j));
        all.min_by(|a, b| far(*a).total_cmp(&far(*b))).unwrap_or_default()
    }
}

/// Twice as large, with only the colours that are there. Where two neighbours
/// of a pixel are the same and meet at its corner, the corner joins them. This
/// is known as Scale2x.
fn doubled(px: &[Px], w: usize) -> Vec<Px> {
    let h = px.len() / w;
    let mut out = vec![[0u8; 4]; px.len() * 4];
    for y in 0..h {
        let line = |y: usize| &px[y * w..(y + 1) * w];
        let (up, now, down) = (line(y.saturating_sub(1)), line(y), line((y + 1).min(h - 1)));
        let (top, low) = out[y * w * 4..(y + 1) * w * 4].split_at_mut(w * 2);
        for x in 0..w {
            let (n, s, e) = (up[x], down[x], now[x]);
            let (l, r) = (now[x.saturating_sub(1)], now[(x + 1).min(w - 1)]);
            let round = n != s && l != r;
            let corner = |a: Px, b: Px| if round && a == b { a } else { e };
            (top[x * 2], top[x * 2 + 1]) = (corner(l, n), corner(n, r));
            (low[x * 2], low[x * 2 + 1]) = (corner(l, s), corner(s, r));
        }
    }
    out
}

/// What there is right around a pixel of a row, and a little further away.
fn spread(line: &[Px], at: usize) -> (Range, Range) {
    let of = |r: usize| {
        let mut out = ([255u8; 4], [0u8; 4]);
        for p in &line[at - r..=at + r] {
            (0..4).for_each(|c| (out.0[c], out.1[c]) = (out.0[c].min(p[c]), out.1[c].max(p[c])));
        }
        (out.0.map(f32::from), out.1.map(f32::from))
    };
    (of(1), of(AROUND as usize + 1))
}

/// Pushes a value away from the middle between its neighbours. On a slope that
/// goes on for longer nothing happens, as that is meant to be soft.
fn steeper(v: Rgba, close: Range, wide: Range, steep: f32) -> Rgba {
    // All channels together, or colours would shift.
    let size = |r: &Range| (0..4).map(|c| r.1[c] - r.0[c]).fold(0f32, f32::max);
    let (near, far) = (size(&close), size(&wide));
    if near < 1.0 {
        return v;
    }
    let t = ((near / far - 0.45) / 0.35).clamp(0.0, 1.0);
    let part = t * t * (3.0 - 2.0 * t);
    let gain = 1.0 + (steep - 1.0) * part;
    std::array::from_fn(|c| {
        let (low, high) = (close.0[c], close.1[c]);
        let mid = (low + high) / 2.0;
        (mid + (v[c] - mid) * gain).clamp(low, high)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::{Path, Shape};
    use crate::doc::Layer;
    use crate::gradient::{Gradient, Hue, Ramp, Style};
    use crate::{Brush, InputSample, Stroke, StrokeParams};

    fn resize(width: u32, height: u32) -> Resize {
        Resize { width, height, fit: Fit::Whole, method: Method::Sharp }
    }
    fn run(p: &Project, r: Resize) -> Project {
        r.run(p, &Progress::default()).unwrap().0
    }

    /// The same drawing at any size: lines, a wash and some shading.
    fn drawing(k: f32, hard: bool) -> Image {
        let all = IRect::from_size((400.0 * k) as u32, (300.0 * k) as u32);
        let mut i = Image::new();
        let mut line = |size: f32, color, points: &[(f32, f32)]| {
            let b = Brush::new("Line", "", Shape::round(size * k, 0.95, 0.04));
            let p = StrokeParams { hard, ..StrokeParams::new(color, all) };
            let way =
                points.iter().map(|(x, y)| InputSample { x: x * k, y: y * k, pressure: 1.0, ..Default::default() });
            i = Stroke::replay(&Path::exact(way), &b, p, &Arc::new(i.clone())).unwrap();
        };
        let round = |r: f32| {
            let at = move |a: i32| (a as f32 * 0.05).sin_cos();
            (0..=126).map(|a| (200.0 + r * at(a).1, 150.0 + 0.7 * r * at(a).0)).collect::<Vec<_>>()
        };
        line(14.0, [0.8, 0.3, 0.2], &[(30.0, 250.0), (360.0, 210.0)]);
        line(3.0, [0.1, 0.1, 0.12], &round(120.0));
        line(1.5, [0.1, 0.1, 0.12], &round(70.0));
        line(2.0, [0.1, 0.2, 0.5], &[(20.0, 20.0), (380.0, 90.0)]);
        i
    }

    fn wrong(a: &Image, b: &Image, area: IRect) -> f32 {
        let (a, b) = (a.read_rect(area), b.read_rect(area));
        let one = |(a, b): (&Px, &Px)| (0..4).map(|c| (a[c] as f32 - b[c] as f32).powi(2)).sum::<f32>() / 4.0;
        (a.iter().zip(&b).map(one).sum::<f32>() / a.len() as f32).sqrt()
    }

    /// Every `n` by `n` pixels become one.
    fn reduced(i: &Image, size: (i32, i32), n: i32) -> Image {
        let one = |x: i32, y: i32| {
            let px = i.read_rect(IRect::new(x * n, y * n, (x + 1) * n, (y + 1) * n));
            let sum = |c: usize| px.iter().map(|p| p[c] as u32).sum::<u32>();
            std::array::from_fn(|c| ((sum(c) + (n * n / 2) as u32) / (n * n) as u32) as u8)
        };
        let r = IRect::new(0, 0, size.0 / n, size.1 / n);
        let px: Vec<Px> = (0..r.y1).flat_map(|y| (0..r.x1).map(move |x| (x, y))).map(|(x, y)| one(x, y)).collect();
        Image::from_pixels(r, &px)
    }

    #[test]
    fn sharp_comes_closest_to_a_larger_drawing() {
        let huge = drawing(6.0, false);
        let at = |n| reduced(&huge, (2400, 1800), n);
        let small = at(6);
        for (n, k) in [(5, 1.2), (4, 1.5), (3, 2.0), (2, 3.0)] {
            let large = at(n);
            let off = |m| wrong(&scaled(&small, k, (0.0, 0.0), m, false, None), &large, large.tile_bounds());
            let (sharp, smooth, blocks) = (off(Method::Sharp), off(Method::Smooth), off(Method::Pixels));
            assert!(sharp < smooth * 0.68 && sharp < blocks * 0.5, "{k}: {sharp} {smooth} {blocks}");
        }
    }

    #[test]
    fn pencil_lines_stay_hard() {
        let small = drawing(1.0, true);
        let got = scaled(&small, 2.0, (0.0, 0.0), Method::Sharp, false, None);
        assert!(is_hard(&small) && is_hard(&got));
        assert!(!is_hard(&drawing(1.0, false)));
        let blocks = scaled(&small, 2.0, (0.0, 0.0), Method::Pixels, false, None);
        assert_eq!(blocks.get(301, 201), small.get(150, 100));
        // As much paint as before, but without the steps of the blocks.
        let count = |i: &Image| i.read_rect(i.tile_bounds()).iter().filter(|p| p[3] > 0).count() as f32;
        assert!((count(&got) / count(&blocks) - 1.0).abs() < 0.05, "{} {}", count(&got), count(&blocks));
        assert!(!got.same_pixels(&blocks));
    }

    #[test]
    fn soft_shading_stays_soft() {
        let area = IRect::from_size(300, 200);
        let g = |k: f32| Gradient {
            style: Style::Radial,
            from: (150.0 * k, 100.0 * k),
            to: (150.0 * k, 190.0 * k),
            ramp: Ramp::new(&[(0.0, Hue::Own([0.9, 0.4, 0.1]), 1.0), (1.0, Hue::Own([0.1, 0.2, 0.6]), 0.0)]),
            reverse: false,
            opacity: 1.0,
            dither: false,
        };
        let p = |k: i32| StrokeParams::new([0.0; 3], IRect::new(0, 0, 300 * k, 200 * k));
        let small = g(1.0).paint(&Image::new(), area, None, &p(1)).unwrap();
        let large = g(2.0).paint(&Image::new(), p(2).clip, None, &p(2)).unwrap();
        let got = scaled(&small, 2.0, (0.0, 0.0), Method::Sharp, false, None);
        assert!(wrong(&got, &large, p(2).clip) < 0.6, "{}", wrong(&got, &large, p(2).clip));
        // A flat area with straight edges stays exactly that, at any size.
        let r = IRect::new(-300, 40, 500, 170);
        let flat = Image::from_pixels(r, &vec![[90, 60, 30, 255]; r.area()]);
        for k in [0.5, 1.5, 2.0] {
            let got = scaled(&flat, k, (0.0, 0.0), Method::Sharp, false, None);
            let want = Affine::scale(k, k).map_rect(&r);
            assert_eq!((got.content_bounds(), got.get(20, 82)), (want, [90, 60, 30, 255]), "{k}");
            assert_eq!(got.get(want.x0, 82), [90, 60, 30, 255], "{k}");
        }
    }

    #[test]
    fn a_background_reaches_the_sides_of_the_frame() {
        let frame = IRect::from_size(200, 120);
        let photo = |x: i32, y: i32| [(x % 7 * 30) as u8, (y * 2) as u8, 90, 255];
        let px: Vec<Px> = (0..120).flat_map(|y| (0..200).map(move |x| photo(x, y))).collect();
        let full = Image::from_pixels(frame, &px);
        // And one that goes on past the right side.
        let wide = Image::from_pixels(IRect::new(0, 0, 320, 120), &vec![[80, 90, 100, 255]; 320 * 120]);
        for method in Method::ALL {
            for k in [0.5, 1.5, 2.0, 2.5] {
                let new = IRect::from_size((200.0 * k) as u32, (120.0 * k) as u32);
                let got = scaled(&full, k, (0.0, 0.0), method, false, Some(frame));
                assert_eq!(got.content_bounds(), new, "{method:?} {k}");
                assert!(got.read_rect(new).iter().all(|p| p[3] == 255), "{method:?} {k}");
                let got = scaled(&wide, k, (0.0, 0.0), method, false, Some(frame));
                assert!(got.content_bounds().x1 >= (320.0 * k) as i32, "{method:?} {k}");
                assert!(got.read_rect(new).iter().all(|p| *p == [80, 90, 100, 255]), "{method:?} {k}");
            }
        }
    }

    #[test]
    fn getting_smaller_loses_no_paint() {
        let large = drawing(2.0, false);
        let got = scaled(&large, 0.5, (0.0, 0.0), Method::Sharp, false, None);
        let area = IRect::from_size(400, 300);
        assert!(wrong(&got, &reduced(&large, (800, 600), 2), area) < 0.6);
        let mass = |i: &Image| i.read_rect(i.tile_bounds()).iter().map(|p| p[3] as f64).sum::<f64>();
        for k in [0.9, 0.5, 0.31, 0.1] {
            let got = mass(&scaled(&large, k, (0.0, 0.0), Method::Sharp, false, None)) / (k * k) as f64;
            assert!((got / mass(&large) - 1.0).abs() < 0.01, "{k}: {}", got / mass(&large));
        }
    }

    #[test]
    fn everything_goes_along() {
        use crate::motion::Channel;
        let mut p = Project::new("p", 400, 300, 24.0);
        let mut l = Layer::new("Wide");
        l.instances[0].image = Arc::new(drawing(1.0, false).translated(-600, 0));
        l.motion.pivot = Some((100.0, 50.0));
        l.motion.curve_mut(Channel::X).add_key(0, 10.0);
        l.motion.curve_mut(Channel::X).add_key(20, 210.0);
        l.motion.curve_mut(Channel::Turn).value = 30.0;
        let shot = p.shot_mut(0);
        shot.layers = vec![Arc::new(l)];
        shot.insert_coloring(0, "colour");
        shot.camera.set(0, camera::Pose { x: 40.0, y: -20.0, zoom: 2.0, turn: 5.0 });
        shot.guide = Some(crate::guide::Guide::new(Default::default(), IRect::from_size(400, 300)));
        let mut look = Look::new("Look");
        let mut blur = Node::new(Kind::Blur, [0.0; 2]);
        blur.set("size", Value::Number(crate::keyed::Keyed::new(12.0)));
        let blur = look.add(blur);
        shot.look = Some(look.id);
        p.looks.push(Arc::new(look));
        let mut note = crate::film::Note::new(p.film().pin(&p, 0).unwrap());
        note.strokes = vec![crate::film::Stroke { colour: [0; 3], points: vec![[33.0, 44.0, 5.0]] }];
        p.notes.push(Arc::new(note));

        // Other shapes too, with the same place on the picture under each pixel.
        for (r, k) in [
            (resize(800, 600), 2.0),
            (resize(200, 150), 0.5),
            (resize(1600, 600), 2.0),
            (Resize { fit: Fit::Fill, ..resize(800, 900) }, 3.0),
        ] {
            let new = run(&p, r);
            let way = r.way(&p);
            assert_eq!((r.factor(&p), new.width, new.height), (k, r.width, r.height));
            let (a, b) = (&p.shots[0], &new.shots[0]);
            let same = |a: (f32, f32), b: (f32, f32)| {
                let a = way.apply(a.0, a.1);
                assert!((a.0 - b.0).hypot(a.1 - b.1) < 0.05, "{r:?} {a:?} {b:?}");
            };
            let [x, y, w] = new.notes[0].strokes[0].points[0];
            same((33.0, 44.0), (x, y));
            assert_eq!(w, 5.0 * k);
            let wide = (0..a.layers.len()).find(|i| a.layers[*i].name == "Wide").unwrap();
            for f in [0, 7, 20] {
                let on = |l: &Layer, p: (f32, f32)| l.motion.place(f).unwrap().apply(p.0, p.1);
                let at = way.apply(33.0, 44.0);
                same(on(&a.layers[wide], (33.0, 44.0)), on(&b.layers[wide], at));
            }
            let c = (r.width as f32 / 2.0, r.height as f32 / 2.0);
            let (x, y) = b.camera.at(0).to_paper(new.canvas(), 1.0).apply(c.0, c.1);
            same(a.camera.at(0).to_paper(p.canvas(), 1.0).apply(200.0, 150.0), (x, y));
            let (g, h) = (a.guide.unwrap(), b.guide.unwrap());
            same(g.eye, h.eye);
            assert!((h.two[0] - g.two[0] * k).abs() < 0.01);
            let size = |p: &Project| match p.looks[0].node(blur).unwrap().value("size") {
                Some(Value::Number(n)) => n.value,
                _ => 0.0,
            };
            assert_eq!(size(&new), 12.0 * k);
            let gaps = |s: &Shot| s.layers.iter().find_map(|l| l.coloring.as_ref()).unwrap().gaps;
            assert_eq!(gaps(b), (gaps(a) as f32 * k).round() as u32);
            // Paint outside of the frame is still there.
            let far = &b.layers[wide].instances[0].image;
            let was = way.map_rect(&a.layers[wide].instances[0].image.content_bounds());
            let is = far.content_bounds();
            assert!(((is.x0 - was.x0).abs() as f32) < 3.0 * k.max(1.0), "{is:?} {was:?}");
            assert!(((is.x1 - was.x1).abs() as f32) < 3.0 * k.max(1.0), "{is:?} {was:?}");
        }
    }

    #[test]
    fn marks_keep_their_colours() {
        let r = IRect::new(10, 10, 60, 40);
        let marks = Image::from_pixels(r, &vec![[200, 30, 90, 255]; r.area()]);
        for k in [0.4, 1.37, 2.0] {
            for m in Method::ALL {
                let got = scaled(&marks, k, (0.3, 0.7), m, true, None);
                let px = got.read_rect(got.tile_bounds());
                assert!(!got.is_blank() && px.iter().all(|p| *p == [0; 4] || *p == [200, 30, 90, 255]), "{k} {m:?}");
            }
        }
    }

    #[test]
    fn it_says_what_is_too_far_out() {
        let mut p = Project::new("p", 4000, 3000, 24.0);
        let r = IRect::new(6000, 0, 6010, 10);
        let l = p.shot_mut(0).layer_mut(0);
        l.name = "Pan".into();
        l.instances[0].image = Arc::new(Image::from_pixels(r, &vec![[9, 9, 9, 255]; r.area()]));
        let progress = Progress::default();
        let (new, report) = resize(8000, 6000).run(&p, &progress).unwrap();
        assert_eq!(report.beyond, ["Shot 010, Pan"]);
        assert_eq!(new.shots[0].layers[0].instances[0].image.content_bounds(), IRect::new(12000, 0, 12020, 20));
        assert_eq!(progress.done.load(Ordering::Relaxed), 1);
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(resize(8000, 6000).run(&p, &progress).is_err());
    }
}

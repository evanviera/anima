//! Affine resampling of drawings.

use crate::geom::{Affine, IRect};
use crate::image::patch::Patch;
use crate::image::{tile_rect, tiles_in, Image, Px, Tile, TileKey, TILE_LEN, TILE_US};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

/// Transforms `src` by `m`, keeping only what lands inside `clip`. Whole-pixel
/// moves are lossless; everything else is bilinear, supersampled when shrinking.
pub fn transform(src: &Image, m: &Affine, clip: IRect) -> Image {
    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
    let is_move = *m == Affine::translate(m.e, m.f);
    if is_move && whole(m.e) && whole(m.f) {
        return src.translated(m.e.round() as i32, m.f.round() as i32);
    }
    let Some(back) = m.invert() else { return Image::new() };
    let shrink = back.a.hypot(back.b).max(back.c.hypot(back.d));
    let area = m.map_rect(&src.content_bounds()).inflate(1).intersect(&clip);
    resample(src, area, &Straight { back, taps: taps(shrink, 6) })
}

/// How many places in each direction make a pixel, if so many old ones lie next
/// to each other in it. Nobody sees a few hundredths.
fn taps(wide: f32, most: usize) -> usize {
    ((wide - 0.05).ceil() as usize).clamp(1, most)
}

/// New drawings are made in blocks of so many pixels. Most of them are empty.
const BLOCK: usize = 16;

/// Where the pixels of a new drawing come from.
trait Way: Sync {
    /// What all blocks of a tile need.
    type Tile;
    /// None if nothing gets there.
    fn tile(&self, key: TileKey) -> Option<Self::Tile>;
    /// About where all of an area comes from, and how many places in each
    /// direction make a pixel.
    fn near(&self, t: &Self::Tile, r: &IRect) -> Option<(IRect, usize)>;
    /// Where each of these places comes from, row by row. Those from nowhere
    /// are not a number.
    fn from(&self, t: &Self::Tile, b: &IRect, taps: usize, xs: &mut [f32], ys: &mut [f32]);
}

/// All that lies around some places, with the pixels that are needed to read
/// between them, and whether none of the places is from nowhere.
fn extent(xs: &[f32], ys: &[f32]) -> (IRect, bool) {
    let ends = |v: &[f32]| {
        // This leaves out what is not a number.
        let (mut low, mut high, mut odd) = ([f32::MAX; 8], [f32::MIN; 8], [false; 8]);
        for v in v.as_chunks::<8>().0 {
            for i in 0..8 {
                low[i] = if v[i] < low[i] { v[i] } else { low[i] };
                high[i] = if v[i] > high[i] { v[i] } else { high[i] };
                odd[i] |= v[i].is_nan();
            }
        }
        let whole = |v: f32| (v - 0.5).clamp(-1e6, 1e6).floor() as i32;
        let (low, high) = (low.into_iter().fold(f32::MAX, f32::min), high.into_iter().fold(f32::MIN, f32::max));
        (whole(low), whole(high) + 2, !odd.contains(&true))
    };
    let ((x0, x1, all), (y0, y1, _)) = (ends(xs), ends(ys));
    (IRect::new(x0, y0, x1.max(x0), y1.max(y0)), all)
}

/// From here on numbers have no room for anything after the point.
const LARGE: f32 = 8_388_608.0;

/// The whole part of a number that is not below 0 nor large, and the rest. For
/// many at once this is far quicker than to ask for it, as nothing has to be
/// done about those that do not fit.
#[inline(always)]
fn split(v: f32) -> (i32, f32) {
    let near = v + LARGE;
    let rest = v - (near - LARGE);
    let less = rest < 0.0;
    ((near.to_bits() & 0x7f_ffff) as i32 - less as i32, if less { rest + 1.0 } else { rest })
}

/// 0 to 255 to bytes, to the nearest step.
fn to_bytes(v: &[f32], norm: f32, out: &mut [Px]) {
    let bytes = out.as_flattened_mut().iter_mut().zip(v);
    bytes.for_each(|(p, v)| *p = (v * norm + LARGE).to_bits() as u8);
}

/// Most places in a row of a block.
const ROW: usize = BLOCK * 8;
const FLAT: usize = ROW * 4;

/// The four pixels around each place of a row, and how far it is from the
/// first of them.
struct Around {
    px: [[Px; ROW]; 4],
    right: [f32; FLAT],
    down: [f32; FLAT],
}

impl Around {
    /// Reads the colours at some places between pixels, 0 to 255. What is
    /// outside of what was read is empty.
    fn row(&mut self, read: &Patch, xs: &[f32], ys: &[f32], out: &mut [f32]) {
        let (n, w, r) = (xs.len(), read.rect.width(), &read.rect);
        let (x0, y0) = (r.x0 as f32 + 0.5, r.y0 as f32 + 0.5);
        let (x1, y1) = ((w - 1) as f32, (r.height() - 1) as f32);
        let mut at = [0i32; ROW];
        let places = at.iter_mut().zip(xs.iter().zip(ys));
        let parts = self.right.as_chunks_mut::<4>().0.iter_mut().zip(self.down.as_chunks_mut::<4>().0);
        for ((at, (x, y)), (right, down)) in places.zip(parts) {
            let (x, y) = (x - x0, y - y0);
            let is_in = (x >= 0.0) & (y >= 0.0) & (x < x1) & (y < y1);
            // What comes from nowhere must not spoil the mean.
            let (x, y) = if is_in { (x, y) } else { (0.0, 0.0) };
            let ((ix, ax), (iy, ay)) = (split(x), split(y));
            *at = if is_in { iy.wrapping_mul(w).wrapping_add(ix) } else { -1 };
            (*right, *down) = ([ax; 4], [ay; 4]);
        }
        let [a, b, c, d] = &mut self.px;
        for (i, at) in at[..n].iter().enumerate() {
            let two = |at: usize| *read.px[at..].first_chunk::<2>().unwrap();
            let (up, low) = match *at >= 0 {
                true => (two(*at as usize), two((*at + w) as usize)),
                false => ([[0; 4]; 2], [[0; 4]; 2]),
            };
            ([a[i], b[i]], [c[i], d[i]]) = (up, low);
        }
        let [a, b, c, d] = [a, b, c, d].map(|v| v[..n].as_flattened());
        let parts = self.right.iter().zip(&self.down);
        for (((((o, a), b), c), d), (right, down)) in out.iter_mut().zip(a).zip(b).zip(c).zip(d).zip(parts) {
            let (a, b, c, d) = (*a as f32, *b as f32, *c as f32, *d as f32);
            let (up, low) = (a + (b - a) * right, c + (d - c) * right);
            *o = up + (low - up) * down;
        }
    }
}

/// Makes the tiles of a new drawing.
fn resample(src: &Image, area: IRect, way: &impl Way) -> Image {
    // There is nothing in the outermost pixels.
    let bounds = src.content_bounds().inflate(1);
    let mut out = Image::new();
    if bounds.area() <= 4 {
        return out;
    }
    let all = OnceLock::new();
    out.replace_tiles(area, |key, _| {
        let (tr, t) = (tile_rect(key), way.tile(key)?);
        let is_empty = |r: &IRect| !src.may_have_paint(r.intersect(&bounds));
        if is_empty(&way.near(&t, &tr)?.0) {
            return None;
        }
        let mut patch = Patch::new(src);
        let mut px: Option<Vec<Px>> = None;
        let (mut xs, mut ys) = (Vec::new(), Vec::new());
        let around = &mut Around { px: [[[0; 4]; ROW]; 4], right: [0.0; FLAT], down: [0.0; FLAT] };
        for i in 0..(TILE_US / BLOCK).pow(2) {
            let (x, y) = (i % (TILE_US / BLOCK) * BLOCK, i / (TILE_US / BLOCK) * BLOCK);
            let b = IRect::new(0, 0, BLOCK as i32, BLOCK as i32).translate(tr.x0 + x as i32, tr.y0 + y as i32);
            let Some((near, taps)) = way.near(&t, &b) else { continue };
            if is_empty(&near) {
                continue;
            }
            let side = BLOCK * taps;
            xs.resize(side * side, 0.0);
            ys.resize(side * side, 0.0);
            way.from(&t, &b, taps, &mut xs, &mut ys);
            let (whole, is_all) = extent(&xs, &ys);
            let from = whole.intersect(&bounds);
            if is_empty(&from) {
                continue;
            }
            // Close to the horizon a block can have half of the drawing in it.
            let read = match from.area() > 65_536 {
                true => all.get_or_init(|| {
                    let mut all = Patch::new(src);
                    all.load(bounds);
                    all
                }),
                false => {
                    patch.load(from);
                    &patch
                }
            };
            let px = px.get_or_insert_with(|| vec![[0; 4]; TILE_LEN]);
            let rows = px.chunks_exact_mut(TILE_US).skip(y).take(BLOCK).map(|row| &mut row[x..x + BLOCK]);
            if let Some(p) = read.plain().filter(|_| is_all && from == whole) {
                rows.for_each(|row| row.fill(p));
                continue;
            }
            mean(read, taps, &xs, &ys, around, rows);
        }
        px.map(|px| Arc::new(Tile::new(px)))
    });
    out
}

/// Each pixel is the mean of so many places in both directions.
fn mean<'a>(
    read: &Patch,
    taps: usize,
    xs: &[f32],
    ys: &[f32],
    around: &mut Around,
    rows: impl Iterator<Item = &'a mut [Px]>,
) {
    let (side, norm) = (BLOCK * taps, 1.0 / (taps * taps) as f32);
    let rows = rows.zip(xs.chunks_exact(side * taps).zip(ys.chunks_exact(side * taps)));
    let mut colors = [0.0f32; FLAT];
    for (row, (xs, ys)) in rows {
        if taps == 1 {
            around.row(read, xs, ys, &mut colors[..side * 4]);
            to_bytes(&colors, 1.0, row);
            continue;
        }
        let mut sum = [[0.0f32; 4]; BLOCK];
        for (xs, ys) in xs.chunks_exact(side).zip(ys.chunks_exact(side)) {
            let colors = &mut colors[..side * 4];
            around.row(read, xs, ys, colors);
            for (sum, c) in sum.iter_mut().zip(colors.chunks_exact(taps * 4)) {
                for c in c.as_chunks::<4>().0 {
                    (0..4).for_each(|k| sum[k] += c[k]);
                }
            }
        }
        to_bytes(sum.as_flattened(), norm, row);
    }
}

/// Every place in a block that is looked at, in one direction.
fn places(from: i32, taps: usize) -> impl Iterator<Item = f32> {
    (0..BLOCK * taps).map(move |i| from as f32 + (i as f32 + 0.5) / taps as f32)
}

/// Turned, moved and made larger or smaller.
struct Straight {
    back: Affine,
    taps: usize,
}

/// A row of places that go on evenly.
#[inline(always)]
fn even(m: &Affine, b: &IRect, taps: usize, y: f32, xs: &mut [f32], ys: &mut [f32]) {
    let ((x0, y0), k) = (m.apply(b.x0 as f32, y), 1.0 / taps as f32);
    for (i, (x, y)) in xs.iter_mut().zip(ys).enumerate() {
        let along = (i as i32 as f32 + 0.5) * k;
        (*x, *y) = (x0 + m.a * along, y0 + m.b * along);
    }
}

impl Way for Straight {
    type Tile = ();
    fn tile(&self, _: TileKey) -> Option<()> {
        Some(())
    }
    fn near(&self, _: &(), r: &IRect) -> Option<(IRect, usize)> {
        Some((self.back.map_rect(r).inflate(1), self.taps))
    }
    fn from(&self, _: &(), b: &IRect, taps: usize, xs: &mut [f32], ys: &mut [f32]) {
        let side = BLOCK * taps;
        for (y, (xs, ys)) in places(b.y0, taps).zip(xs.chunks_exact_mut(side).zip(ys.chunks_exact_mut(side))) {
            even(&self.back, b, taps, y, xs, ys);
        }
    }
}

pub type Point = (f32, f32);

/// Another shape for a box: its corners pulled apart, or bent like a sheet.
#[derive(Clone, Debug, PartialEq)]
pub enum Shape {
    /// Top left, top right, bottom right, bottom left. Straight lines stay
    /// straight, as on something seen from the side.
    Corners([Point; 4]),
    /// Four rows of four points that pull at the sheet. It only goes through
    /// those in the corners.
    Sheet([Point; 16]),
}

/// Where the corners are among the points of a sheet.
pub const ENDS: [usize; 4] = [0, 3, 15, 12];

/// How much each of four points counts at `t`, and how that changes there.
/// Outside of 0 to 1 everything goes straight on.
fn weights(t: f32) -> ([f32; 4], f32) {
    let c = t.clamp(0.0, 1.0);
    let u = 1.0 - c;
    ([u * u * u, 3.0 * u * u * c, 3.0 * u * c * c, c * c * c], t - c)
}

impl Shape {
    /// The box as it is.
    pub fn plain(r: &IRect) -> Shape {
        let (x0, y0, x1, y1) = (r.x0 as f32, r.y0 as f32, r.x1 as f32, r.y1 as f32);
        Shape::Corners([(x0, y0), (x1, y0), (x1, y1), (x0, y1)])
    }

    pub fn corners(&self) -> [Point; 4] {
        match self {
            Shape::Corners(c) => *c,
            Shape::Sheet(p) => ENDS.map(|i| p[i]),
        }
    }

    /// Where a place in the box ends up. Its corners are at 0 and 1.
    pub fn at(&self, u: f32, v: f32) -> Point {
        match self {
            Shape::Corners(c) => {
                let [x, y, w] = square_to(c).apply(u, v);
                (x / w, y / w)
            }
            Shape::Sheet(p) => {
                let ((a, past_u), (b, past_v)) = (weights(u), weights(v));
                let sum = |a: [f32; 4], b: [f32; 4]| {
                    p.iter().enumerate().fold((0.0, 0.0), |s, (i, p)| {
                        let k = a[i % 4] * b[i / 4];
                        (s.0 + p.0 * k, s.1 + p.1 * k)
                    })
                };
                let mut at = sum(a, b);
                // The slope of the edge it left by.
                let slope = |past: f32| if past < 0.0 { [-3.0, 3.0, 0.0, 0.0] } else { [0.0, 0.0, -3.0, 3.0] };
                for (past, s) in [(past_u, sum(slope(past_u), b)), (past_v, sum(a, slope(past_v)))] {
                    if past != 0.0 {
                        at = (at.0 + s.0 * past, at.1 + s.1 * past);
                    }
                }
                at
            }
        }
    }

    /// A sheet that lies just like this.
    pub fn sheet(&self) -> [Point; 16] {
        match self {
            Shape::Sheet(p) => *p,
            Shape::Corners(_) => {
                // Points that make it go through nine places of the old shape.
                let on: [Point; 16] = std::array::from_fn(|i| self.at((i % 4) as f32 / 3.0, (i / 4) as f32 / 3.0));
                let line = |p: [f32; 4]| {
                    let (a, b) = (
                        (-5.0 * p[0] + 18.0 * p[1] - 9.0 * p[2] + 2.0 * p[3]) / 6.0,
                        (2.0 * p[0] - 9.0 * p[1] + 18.0 * p[2] - 5.0 * p[3]) / 6.0,
                    );
                    [p[0], a, b, p[3]]
                };
                let both = |of: fn(&Point) -> f32| {
                    let rows: Vec<[f32; 4]> =
                        (0..4).map(|y| line(std::array::from_fn(|x| of(&on[y * 4 + x])))).collect();
                    let cols: Vec<[f32; 4]> = (0..4).map(|x| line(std::array::from_fn(|y| rows[y][x]))).collect();
                    move |i: usize| cols[i % 4][i / 4]
                };
                let (x, y) = (both(|p| p.0), both(|p| p.1));
                std::array::from_fn(|i| (x(i), y(i)))
            }
        }
    }

    /// Which place in the box is at this point now, if it is on it.
    pub fn find(&self, p: Point) -> Option<(f32, f32)> {
        const N: usize = 24;
        let knot = |x: usize, y: usize| {
            let (u, v) = (x as f32 / N as f32, y as f32 / N as f32);
            (self.at(u, v), (u, v))
        };
        let parts = (0..N * N).flat_map(|i| {
            let (x, y) = (i % N, i / N);
            let (a, b, c, d) = (knot(x, y), knot(x + 1, y), knot(x + 1, y + 1), knot(x, y + 1));
            [[a, b, c], [a, c, d]]
        });
        // What was drawn last is on top.
        let on = |t: [(Point, Point); 3]| {
            let part = Part::new(t)?;
            let side = |i: usize| {
                let (a, b) = (part.at[i], part.at[(i + 1) % 3]);
                (b.0 - a.0) * (p.1 - a.1) - (b.1 - a.1) * (p.0 - a.0)
            };
            let sides = [side(0), side(1), side(2)];
            let inside = sides.iter().all(|s| *s >= 0.0) || sides.iter().all(|s| *s <= 0.0);
            inside.then(|| part.back.apply(p.0, p.1))
        };
        parts.filter_map(on).next_back()
    }

    /// The same with its corners elsewhere, and all between them along with
    /// them. None if that would turn part of it inside out.
    pub fn with_corners(&self, to: [Point; 4]) -> Option<Shape> {
        if !is_open(&to) {
            return None;
        }
        Some(match self {
            Shape::Corners(_) => Shape::Corners(to),
            Shape::Sheet(p) => {
                let from = self.corners();
                if !is_open(&from) {
                    return None;
                }
                let way = square_to(&from).inverse().then(&square_to(&to));
                let moved = p.map(|p| {
                    let [x, y, w] = way.apply(p.0, p.1);
                    (w.abs() > 1e-6).then_some((x / w, y / w))
                });
                if moved.iter().any(Option::is_none) {
                    return None;
                }
                Shape::Sheet(moved.map(Option::unwrap))
            }
        })
    }

    pub fn moved(&self, m: &Affine) -> Shape {
        match self {
            Shape::Corners(p) => Shape::Corners(p.map(|p| m.apply(p.0, p.1))),
            Shape::Sheet(p) => Shape::Sheet(p.map(|p| m.apply(p.0, p.1))),
        }
    }

    /// Around all of it.
    pub fn bounds(&self) -> IRect {
        let n = if matches!(self, Shape::Corners(_)) { 1 } else { 24 };
        let at = |i: i32| self.at((i % (n + 1)) as f32 / n as f32, (i / (n + 1)) as f32 / n as f32);
        bounds_of((0..(n + 1) * (n + 1)).map(at))
    }
}

fn bounds_of(points: impl Iterator<Item = Point>) -> IRect {
    let first = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    let r = points.fold(first, |r, p| (r.0.min(p.0), r.1.min(p.1), r.2.max(p.0), r.3.max(p.1)));
    let whole = |v: f32| v.clamp(-1e6, 1e6);
    IRect::new(whole(r.0).floor() as i32, whole(r.1).floor() as i32, whole(r.2).ceil() as i32, whole(r.3).ceil() as i32)
}

/// Whether four corners go around in one direction, with some room between.
fn is_open(c: &[Point; 4]) -> bool {
    let turn = |i: usize| {
        let (a, b, c) = (c[i], c[(i + 1) % 4], c[(i + 2) % 4]);
        (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0)
    };
    let turns: [f32; 4] = std::array::from_fn(turn);
    turns.iter().all(|t| *t > 0.5) || turns.iter().all(|t| *t < -0.5)
}

/// Straight lines to straight lines: three rows of three.
#[derive(Clone, Copy)]
struct Flat([[f64; 3]; 3]);

impl Flat {
    fn apply(&self, x: f32, y: f32) -> [f32; 3] {
        self.0.map(|r| (r[0] * x as f64 + r[1] * y as f64 + r[2]) as f32)
    }
    /// First this, then the other.
    fn then(&self, o: &Flat) -> Flat {
        Flat(o.0.map(|r| std::array::from_fn(|c| (0..3).map(|i| r[i] * self.0[i][c]).sum())))
    }
    fn of(m: &Affine) -> Flat {
        let v = [m.a, m.b, m.c, m.d, m.e, m.f].map(f64::from);
        Flat([[v[0], v[2], v[4]], [v[1], v[3], v[5]], [0.0, 0.0, 1.0]])
    }
    /// The way back. How large the numbers are does not matter, but on what
    /// can be seen the last one stays above 0.
    fn inverse(&self) -> Flat {
        let m = &self.0;
        let det = |r: [usize; 2], c: [usize; 2]| m[r[0]][c[0]] * m[r[1]][c[1]] - m[r[0]][c[1]] * m[r[1]][c[0]];
        const O: [[usize; 2]; 3] = [[1, 2], [0, 2], [0, 1]];
        let mut out: [[f64; 3]; 3] = std::array::from_fn(|r| {
            std::array::from_fn(|c| if (r + c) % 2 == 0 { det(O[c], O[r]) } else { -det(O[c], O[r]) })
        });
        let whole = (0..3).map(|i| m[0][i] * out[i][0]).sum::<f64>();
        if whole != 0.0 {
            out.iter_mut().flatten().for_each(|v| *v /= whole);
        }
        Flat(out)
    }
}

/// From the square between 0 and 1 to four corners.
fn square_to(c: &[Point; 4]) -> Flat {
    let p = c.map(|p| (p.0 as f64, p.1 as f64));
    let (dx1, dx2) = (p[1].0 - p[2].0, p[3].0 - p[2].0);
    let (dy1, dy2) = (p[1].1 - p[2].1, p[3].1 - p[2].1);
    let (sx, sy) = (p[0].0 - p[1].0 + p[2].0 - p[3].0, p[0].1 - p[1].1 + p[2].1 - p[3].1);
    let det = dx1 * dy2 - dx2 * dy1;
    let det = if det == 0.0 { 1e-9 } else { det };
    let (g, h) = ((sx * dy2 - dx2 * sy) / det, (dx1 * sy - sx * dy1) / det);
    Flat([
        [p[1].0 - p[0].0 + g * p[1].0, p[3].0 - p[0].0 + h * p[3].0, p[0].0],
        [p[1].1 - p[0].1 + g * p[1].1, p[3].1 - p[0].1 + h * p[3].1, p[0].1],
        [g, h, 1.0],
    ])
}

/// A box and the shape it gets.
#[derive(Clone, Debug, PartialEq)]
pub struct Bend {
    pub from: IRect,
    pub to: Shape,
}

/// Everything that can happen to a drawing: brought to where the box is, bent,
/// and moved.
#[derive(Clone, Debug)]
pub struct Change {
    pub there: Affine,
    pub bend: Option<Bend>,
    pub then: Affine,
}

impl Change {
    pub fn apply(&self, src: &Image, clip: IRect) -> Image {
        match &self.bend {
            None => transform(src, &self.there.then(&self.then), clip),
            Some(b) => bend(src, &self.there, b, &self.then, clip),
        }
    }
}

fn bend(src: &Image, there: &Affine, b: &Bend, then: &Affine, clip: IRect) -> Image {
    let bounds = src.content_bounds();
    if bounds.is_empty() || b.from.is_empty() {
        return Image::new();
    }
    let to = b.to.moved(then);
    let (w, h) = (b.from.width() as f32, b.from.height() as f32);
    // From the drawing to the box between 0 and 1.
    let unit =
        there.then(&Affine::translate(-b.from.x0 as f32, -b.from.y0 as f32)).then(&Affine::scale(1.0 / w, 1.0 / h));
    let Some(from_unit) = unit.invert() else { return Image::new() };
    let r = bounds.inflate(1);
    match &to {
        Shape::Corners(c) => {
            let flat = Flat::of(&unit).then(&square_to(c));
            let ends = corners(&r).map(|p| flat.apply(p.0, p.1));
            // Some of it may go past the horizon.
            let area = match ends.iter().all(|e| e[2] > 1e-3) {
                true => bounds_of(ends.iter().map(|e| (e[0] / e[2], e[1] / e[2]))),
                false => clip,
            };
            resample(src, area.inflate(1).intersect(&clip), &Leaning { back: flat.inverse(), all: r })
        }
        Shape::Sheet(_) => {
            let edges = corners(&r).map(|p| unit.apply(p.0, p.1));
            let (sheet, area) = Bent::new(&to, &edges, &from_unit, clip);
            resample(src, area, &sheet)
        }
    }
}

fn corners(r: &IRect) -> [Point; 4] {
    [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| (p.0 as f32, p.1 as f32))
}

/// Something flat, seen from the side.
struct Leaning {
    back: Flat,
    /// All of the drawing.
    all: IRect,
}

impl Way for Leaning {
    type Tile = ();
    fn tile(&self, _: TileKey) -> Option<()> {
        Some(())
    }

    fn near(&self, _: &(), r: &IRect) -> Option<(IRect, usize)> {
        let m = &self.back.0;
        let mut wide = 1.0f32;
        let ends = corners(r).map(|(x, y)| {
            let [sx, sy, w] = self.back.apply(x, y);
            let at = (w > 0.0).then_some((sx / w, sy / w))?;
            // Far away, many pixels come together in one.
            let step = |i: usize| {
                let [a, b, c] = [m[0][i] as f32, m[1][i] as f32, m[2][i] as f32];
                ((a - at.0 * c) / w).hypot((b - at.1 * c) / w)
            };
            wide = wide.max(step(0)).max(step(1));
            Some(at)
        });
        if ends.iter().all(Option::is_none) {
            return None;
        }
        // Part of it can be past the horizon.
        let past = ends.iter().any(Option::is_none);
        let near = if past { self.all } else { bounds_of(ends.into_iter().flatten()).inflate(1) };
        Some((near, taps(if past { f32::MAX } else { wide }, 8)))
    }

    fn from(&self, _: &(), b: &IRect, taps: usize, xs: &mut [f32], ys: &mut [f32]) {
        let (side, k) = (BLOCK * taps, 1.0 / taps as f32);
        let [a, b_, c] = self.back.0.map(|r| r[0] as f32);
        for (y, (xs, ys)) in places(b.y0, taps).zip(xs.chunks_exact_mut(side).zip(ys.chunks_exact_mut(side))) {
            let [x0, y0, w0] = self.back.apply(b.x0 as f32, y);
            for (i, (x, y)) in xs.iter_mut().zip(ys).enumerate() {
                let along = (i as i32 as f32 + 0.5) * k;
                let w = w0 + c * along;
                let by = if w > 0.0 { 1.0 / w } else { f32::NAN };
                (*x, *y) = ((x0 + a * along) * by, (y0 + b_ * along) * by);
            }
        }
    }
}

/// A sheet is made of so many small pieces in each direction that nobody sees
/// that each of them is flat.
const PIECES: usize = 48;

struct Bent {
    parts: Vec<Part>,
    /// Which of them lie on a tile, the topmost last.
    on: HashMap<TileKey, Vec<u32>>,
    taps: usize,
}

impl Bent {
    /// Also returns where it is.
    fn new(to: &Shape, edges: &[Point; 4], from_unit: &Affine, clip: IRect) -> (Bent, IRect) {
        const N: usize = PIECES;
        let (lo, hi) = edges.iter().fold(((f32::MAX, f32::MAX), (f32::MIN, f32::MIN)), |(lo, hi), p| {
            ((lo.0.min(p.0), lo.1.min(p.1)), (hi.0.max(p.0), hi.1.max(p.1)))
        });
        let knots: Vec<(Point, Point)> = (0..(N + 1) * (N + 1))
            .map(|i| {
                let t = |i: usize, lo: f32, hi: f32| lo + (hi - lo) * i as f32 / N as f32;
                let (u, v) = (t(i % (N + 1), lo.0, hi.0), t(i / (N + 1), lo.1, hi.1));
                (to.at(u, v), from_unit.apply(u, v))
            })
            .collect();
        let area = bounds_of(knots.iter().map(|k| k.0)).inflate(1).intersect(&clip);
        let mut parts = Vec::with_capacity(N * N * 2);
        for y in 0..N {
            for x in 0..N {
                let i = y * (N + 1) + x;
                let (a, b, c, d) = (knots[i], knots[i + 1], knots[i + N + 2], knots[i + N + 1]);
                let two = [Part::new([a, b, c]), Part::new([a, c, d])];
                parts.extend(two.into_iter().flatten().filter(|p| !p.area.intersect(&area).is_empty()));
            }
        }
        // Thin slivers would make all of it slow.
        let mut wide: Vec<f32> = parts.iter().map(|p| p.wide).collect();
        wide.sort_by(f32::total_cmp);
        let taps = wide.get(wide.len() * 9 / 10).map_or(1, |w| taps(*w, 4));
        let mut on: HashMap<TileKey, Vec<u32>> = HashMap::new();
        for (i, p) in parts.iter().enumerate() {
            tiles_in(p.area.intersect(&area)).for_each(|key| on.entry(key).or_default().push(i as u32));
        }
        (Bent { parts, on, taps }, area)
    }

    fn on<'a>(&'a self, t: &'a [u32], r: &'a IRect) -> impl Iterator<Item = (&'a Part, IRect)> {
        let parts = t.iter().map(|i| &self.parts[*i as usize]);
        parts.map(|p| (p, p.area.intersect(r))).filter(|p| !p.1.is_empty())
    }
}

impl Way for Bent {
    type Tile = Vec<u32>;
    fn tile(&self, key: TileKey) -> Option<Vec<u32>> {
        self.on.get(&key).cloned()
    }

    fn near(&self, t: &Vec<u32>, r: &IRect) -> Option<(IRect, usize)> {
        let near = self.on(t, r).map(|(p, on)| p.back.map_rect(&on).inflate(1)).reduce(|a, b| a.union(&b))?;
        Some((near, self.taps))
    }

    fn from(&self, t: &Vec<u32>, b: &IRect, taps: usize, xs: &mut [f32], ys: &mut [f32]) {
        xs.fill(f32::NAN);
        ys.fill(f32::NAN);
        self.on(t, b).for_each(|(p, _)| p.mark(xs, ys, b, taps));
    }
}

/// A triangle of a sheet, and where its corners were.
struct Part {
    at: [Point; 3],
    /// From the new place to the old one.
    back: Affine,
    area: IRect,
    /// How many old pixels lie next to each other in a new one.
    wide: f32,
}

impl Part {
    fn new(p: [(Point, Point); 3]) -> Option<Part> {
        let sides = |of: [Point; 3]| Affine {
            a: of[1].0 - of[0].0,
            b: of[1].1 - of[0].1,
            c: of[2].0 - of[0].0,
            d: of[2].1 - of[0].1,
            e: of[0].0,
            f: of[0].1,
        };
        let at = p.map(|p| p.0);
        let back = sides(at).invert()?.then(&sides(p.map(|p| p.1)));
        let wide = back.a.hypot(back.b).max(back.c.hypot(back.d));
        Some(Part { at, back, area: bounds_of(at.into_iter()).inflate(1), wide }).filter(|p| p.wide.is_finite())
    }

    /// Notes for all places of a block in it where they come from.
    fn mark(&self, xs: &mut [f32], ys: &mut [f32], b: &IRect, taps: usize) {
        let (k, side) = (taps as f32, BLOCK * taps);
        let p = self.at.map(|p| ((p.0 - b.x0 as f32) * k - 0.5, (p.1 - b.y0 as f32) * k - 0.5));
        let (top, end) = (p[0].1.min(p[1].1).min(p[2].1), p[0].1.max(p[1].1).max(p[2].1));
        let first = top.ceil().max(0.0) as usize;
        let last = end.floor().min(side as f32 - 1.0);
        if last < 0.0 {
            return;
        }
        for y in first..=last as usize {
            let fy = y as f32;
            let (mut x0, mut x1) = (f32::MAX, f32::MIN);
            for i in 0..3 {
                let (a, b) = (p[i], p[(i + 1) % 3]);
                if a.1.min(b.1) <= fy && a.1.max(b.1) >= fy {
                    let t = if a.1 == b.1 { 0.0 } else { (fy - a.1) / (b.1 - a.1) };
                    let x = a.0 + (b.0 - a.0) * t;
                    (x0, x1) = (x0.min(x), x1.max(x));
                    if a.1 == b.1 {
                        (x0, x1) = (x0.min(b.0), x1.max(b.0));
                    }
                }
            }
            let (x0, x1) = ((x0 - 1e-3).ceil().max(0.0), (x1 + 1e-3).floor().min(side as f32 - 1.0));
            if x0 > x1 {
                continue;
            }
            let (x0, x1) = (x0 as usize, x1 as usize + 1);
            let (fx, fy) = self.back.apply(b.x0 as f32, (fy + 0.5) / k + b.y0 as f32);
            let row = y * side;
            let of = xs[row + x0..row + x1].iter_mut().zip(&mut ys[row + x0..row + x1]);
            for (i, (x, y)) in of.enumerate() {
                let along = ((x0 + i) as i32 as f32 + 0.5) / k;
                (*x, *y) = (fx + self.back.a * along, fy + self.back.b * along);
            }
        }
    }
}

/// Pastes `top` over `low` with normal blending.
pub fn paste(low: &Image, top: &Image) -> Image {
    let both = |(key, t): (TileKey, &Arc<Tile>)| {
        let Some(l) = low.tile(key).filter(|_| !t.is_opaque()) else { return (key, t.clone()) };
        let mut px = l.px().to_vec();
        // Whole rows at a time, which computers are quick at.
        for (d, s) in px.chunks_exact_mut(TILE_US).zip(t.px().chunks_exact(TILE_US)) {
            let mut k = [0u16; TILE_US * 4];
            k.as_chunks_mut::<4>().0.iter_mut().zip(s).for_each(|(k, s)| *k = [255 - s[3] as u16; 4]);
            for ((d, s), k) in d.as_flattened_mut().iter_mut().zip(s.as_flattened()).zip(&k) {
                // The same as to divide by 255 and round.
                let part = *d as u16 * k + 128;
                *d = s.saturating_add(((part + (part >> 8)) >> 8) as u8);
            }
        }
        (key, Arc::new(Tile::new(px)))
    };
    let new: Vec<_> = top.tiles().collect::<Vec<_>>().into_par_iter().map(both).collect();
    let mut out = low.clone();
    new.into_iter().for_each(|(key, t)| out.set_tile(key, Some(t)));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: IRect = IRect::new(-500, -500, 500, 500);

    fn block() -> Image {
        let r = IRect::new(10, 20, 50, 40);
        Image::from_pixels(r, &vec![[200, 100, 0, 255]; r.area()])
    }
    fn mass(i: &Image) -> f64 {
        i.read_rect(CLIP).iter().map(|p| p[3] as f64 / 255.0).sum()
    }

    /// How it was done before: one pixel at a time, from a copy of all of it.
    mod before {
        use super::super::*;
        use crate::color::to_u8;
        use crate::image::TILE;

        /// Transforms `src` by `m`, keeping only what lands inside `clip`. Whole-pixel
        /// moves are lossless; everything else is bilinear, supersampled when shrinking.
        pub fn old_transform(src: &Image, m: &Affine, clip: IRect) -> Image {
            let whole = |v: f32| (v - v.round()).abs() < 1e-3;
            let is_move = *m == Affine::translate(m.e, m.f);
            if is_move && whole(m.e) && whole(m.f) {
                return src.translated(m.e.round() as i32, m.f.round() as i32);
            }
            let mut out = Image::new();
            let bounds = src.content_bounds();
            let Some(inv) = m.invert() else { return out };
            if bounds.is_empty() {
                return out;
            }
            let src_rect = bounds.inflate(1);
            let (w, h) = (src_rect.width(), src_rect.height());
            let px = src.read_rect(src_rect);
            let at = |x: i32, y: i32| -> [f32; 4] {
                if x >= 0 && y >= 0 && x < w && y < h {
                    px[(y * w + x) as usize].map(|c| c as f32)
                } else {
                    [0.0; 4]
                }
            };
            let sample = |x: f32, y: f32| -> [f32; 4] {
                let (x, y) = (x - src_rect.x0 as f32 - 0.5, y - src_rect.y0 as f32 - 0.5);
                let (fx, fy) = (x.floor(), y.floor());
                let (ax, ay, ix, iy) = (x - fx, y - fy, fx as i32, fy as i32);
                if ix < -1 || iy < -1 || ix >= w || iy >= h {
                    return [0.0; 4];
                }
                let (a, b, c, d) = (at(ix, iy), at(ix + 1, iy), at(ix, iy + 1), at(ix + 1, iy + 1));
                std::array::from_fn(|i| {
                    let top = a[i] + (b[i] - a[i]) * ax;
                    let bot = c[i] + (d[i] - c[i]) * ax;
                    top + (bot - top) * ay
                })
            };
            let shrink = inv.a.hypot(inv.b).max(inv.c.hypot(inv.d));
            let taps = (shrink - 0.05).ceil().clamp(1.0, 6.0) as i32;
            let norm = 1.0 / (255.0 * (taps * taps) as f32);

            out.update_tiles(m.map_rect(&bounds).inflate(1).intersect(&clip), |key, out| {
                let r = tile_rect(key);
                for (i, p) in out.iter_mut().enumerate() {
                    let (x, y) = (r.x0 + i as i32 % TILE, r.y0 + i as i32 / TILE);
                    let mut sum = [0f32; 4];
                    for j in 0..taps {
                        for k in 0..taps {
                            let ox = (k as f32 + 0.5) / taps as f32;
                            let oy = (j as f32 + 0.5) / taps as f32;
                            let (sx, sy) = inv.apply(x as f32 + ox, y as f32 + oy);
                            let s = sample(sx, sy);
                            (0..4).for_each(|c| sum[c] += s[c]);
                        }
                    }
                    *p = sum.map(|v| to_u8(v * norm));
                }
            });
            out
        }

        /// Where each point of a tile comes from, if it comes from anywhere.
        type Whence = Option<Point>;

        pub fn old_bend(src: &Image, there: &Affine, b: &Bend, then: &Affine, clip: IRect) -> Image {
            let mut out = Image::new();
            let bounds = src.content_bounds();
            if bounds.is_empty() || b.from.is_empty() {
                return out;
            }
            let to = b.to.moved(then);
            let (w, h) = (b.from.width() as f32, b.from.height() as f32);
            // From the drawing to the box between 0 and 1.
            let unit = there
                .then(&Affine::translate(-b.from.x0 as f32, -b.from.y0 as f32))
                .then(&Affine::scale(1.0 / w, 1.0 / h));
            let Some(from_unit) = unit.invert() else { return out };
            let r = bounds.inflate(1);
            let edges =
                [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)].map(|p| unit.apply(p.0 as f32, p.1 as f32));
            let read = Reader::new(src, bounds);
            match &to {
                Shape::Corners(c) => {
                    let flat = Flat::of(&unit).then(&square_to(c));
                    let back = flat.inverse();
                    let ends = [(r.x0, r.y0), (r.x1, r.y0), (r.x1, r.y1), (r.x0, r.y1)]
                        .map(|p| flat.apply(p.0 as f32, p.1 as f32));
                    // Some of it may go past the horizon.
                    let area = match ends.iter().all(|e| e[2] > 1e-3) {
                        true => bounds_of(ends.iter().map(|e| (e[0] / e[2], e[1] / e[2]))),
                        false => clip,
                    };
                    let from = |x: f32, y: f32| -> Whence {
                        let [sx, sy, w] = back.apply(x, y);
                        (w > 0.0).then_some((sx / w, sy / w))
                    };
                    out.update_tiles(area.inflate(1).intersect(&clip), |key, px| {
                        let r = tile_rect(key);
                        for (i, p) in px.iter_mut().enumerate() {
                            let (x, y) = ((r.x0 + i as i32 % TILE) as f32, (r.y0 + i as i32 / TILE) as f32);
                            let Some(a) = from(x + 0.5, y + 0.5) else { continue };
                            if !read.is_near(a, 60.0) {
                                continue;
                            }
                            // Far away, many pixels come together in one.
                            let step = [from(x + 1.5, y + 0.5), from(x + 0.5, y + 1.5)];
                            let wide = step.iter().flatten().map(|s| (s.0 - a.0).hypot(s.1 - a.1)).fold(1.0, f32::max);
                            let taps = (wide - 0.05).ceil().clamp(1.0, 8.0) as i32;
                            *p = read.mean(taps, |ox, oy| from(x + ox, y + oy));
                        }
                    });
                }
                Shape::Sheet(_) => {
                    // So many small pieces that nobody sees that each is flat.
                    const N: usize = 48;
                    let (lo, hi) = edges.iter().fold(((f32::MAX, f32::MAX), (f32::MIN, f32::MIN)), |(lo, hi), p| {
                        ((lo.0.min(p.0), lo.1.min(p.1)), (hi.0.max(p.0), hi.1.max(p.1)))
                    });
                    let knots: Vec<(Point, Point)> = (0..(N + 1) * (N + 1))
                        .map(|i| {
                            let t = |i: usize, lo: f32, hi: f32| lo + (hi - lo) * i as f32 / N as f32;
                            let (u, v) = (t(i % (N + 1), lo.0, hi.0), t(i / (N + 1), lo.1, hi.1));
                            (to.at(u, v), from_unit.apply(u, v))
                        })
                        .collect();
                    let mut parts = Vec::with_capacity(N * N * 2);
                    for y in 0..N {
                        for x in 0..N {
                            let i = y * (N + 1) + x;
                            let (a, b, c, d) = (knots[i], knots[i + 1], knots[i + N + 2], knots[i + N + 1]);
                            parts.extend([Part::new([a, b, c]), Part::new([a, c, d])].into_iter().flatten());
                        }
                    }
                    let area = bounds_of(knots.iter().map(|k| k.0)).inflate(1).intersect(&clip);
                    let wide = parts.iter().filter(|p| !p.area.intersect(&area).is_empty()).map(|p| p.wide);
                    // Thin slivers would make all of it slow.
                    let mut wide: Vec<f32> = wide.collect();
                    wide.sort_by(f32::total_cmp);
                    let taps = wide.get(wide.len() * 9 / 10).map_or(1, |w| (w - 0.05).ceil().clamp(1.0, 4.0) as i32);
                    out.update_tiles(area, |key, px| {
                        let r = tile_rect(key);
                        let here: Vec<&Part> = parts.iter().filter(|p| !p.area.intersect(&r).is_empty()).collect();
                        if here.is_empty() {
                            return;
                        }
                        let side = (TILE * taps) as usize;
                        let mut from: Vec<Whence> = vec![None; side * side];
                        here.iter().for_each(|p| old_mark(p, &mut from, &r, taps));
                        for (i, p) in px.iter_mut().enumerate() {
                            let (x, y) = (i as i32 % TILE, i as i32 / TILE);
                            let at = |ox: f32, oy: f32| {
                                let (k, j) = ((ox * taps as f32) as usize, (oy * taps as f32) as usize);
                                from[((y * taps) as usize + j) * side + (x * taps) as usize + k]
                            };
                            *p = read.mean(taps, at);
                        }
                    });
                }
            }
            out
        }

        /// Notes for all points of a tile in it where they come from.
        fn old_mark(part: &Part, from: &mut [Whence], tile: &IRect, taps: i32) {
            let k = taps as f32;
            let p = part.at.map(|p| ((p.0 - tile.x0 as f32) * k - 0.5, (p.1 - tile.y0 as f32) * k - 0.5));
            let side = (TILE * taps) as usize;
            let (top, end) = (p[0].1.min(p[1].1).min(p[2].1), p[0].1.max(p[1].1).max(p[2].1));
            let first = top.ceil().max(0.0) as usize;
            let last = end.floor().min(side as f32 - 1.0);
            if last < 0.0 {
                return;
            }
            for y in first..=last as usize {
                let fy = y as f32;
                let (mut x0, mut x1) = (f32::MAX, f32::MIN);
                for i in 0..3 {
                    let (a, b) = (p[i], p[(i + 1) % 3]);
                    if a.1.min(b.1) <= fy && a.1.max(b.1) >= fy {
                        let t = if a.1 == b.1 { 0.0 } else { (fy - a.1) / (b.1 - a.1) };
                        let x = a.0 + (b.0 - a.0) * t;
                        (x0, x1) = (x0.min(x), x1.max(x));
                        if a.1 == b.1 {
                            (x0, x1) = (x0.min(b.0), x1.max(b.0));
                        }
                    }
                }
                let (x0, x1) = ((x0 - 1e-3).ceil().max(0.0), (x1 + 1e-3).floor().min(side as f32 - 1.0));
                if x0 > x1 {
                    continue;
                }
                for x in x0 as usize..=x1 as usize {
                    let (px, py) = ((x as f32 + 0.5) / k + tile.x0 as f32, (fy + 0.5) / k + tile.y0 as f32);
                    from[y * side + x] = Some(part.back.apply(px, py));
                }
            }
        }

        /// Reads between the pixels of a drawing.
        struct Reader {
            rect: IRect,
            px: Vec<crate::image::Px>,
        }

        impl Reader {
            fn new(src: &Image, bounds: IRect) -> Reader {
                let rect = bounds.inflate(1);
                Reader { rect, px: src.read_rect(rect) }
            }

            fn is_near(&self, p: Point, by: f32) -> bool {
                let r = &self.rect;
                p.0 > r.x0 as f32 - by && p.1 > r.y0 as f32 - by && p.0 < r.x1 as f32 + by && p.1 < r.y1 as f32 + by
            }

            #[inline]
            fn at(&self, p: Point) -> [f32; 4] {
                let (w, h) = (self.rect.width(), self.rect.height());
                let (x, y) = (p.0 - self.rect.x0 as f32 - 0.5, p.1 - self.rect.y0 as f32 - 0.5);
                let (fx, fy) = (x.floor(), y.floor());
                // There is nothing in the outermost pixels.
                if !(fx >= 0.0 && fy >= 0.0 && fx < (w - 1) as f32 && fy < (h - 1) as f32) {
                    return [0.0; 4];
                }
                let (ax, ay, i) = (x - fx, y - fy, (fy as i32 * w + fx as i32) as usize);
                let (row, w) = (|i: usize| (self.px[i], self.px[i + 1]), w as usize);
                let ((a, b), (c, d)) = (row(i), row(i + w));
                std::array::from_fn(|k| {
                    let top = a[k] as f32 + (b[k] as f32 - a[k] as f32) * ax;
                    let low = c[k] as f32 + (d[k] as f32 - c[k] as f32) * ax;
                    top + (low - top) * ay
                })
            }

            /// The mean of so many places in each direction within a pixel.
            #[inline]
            fn mean(&self, taps: i32, from: impl Fn(f32, f32) -> Whence) -> crate::image::Px {
                let mut sum = [0f32; 4];
                for j in 0..taps {
                    for k in 0..taps {
                        let o = |i: i32| (i as f32 + 0.5) / taps as f32;
                        if let Some(p) = from(o(k), o(j)) {
                            let s = self.at(p);
                            (0..4).for_each(|c| sum[c] += s[c]);
                        }
                    }
                }
                let norm = 1.0 / (255.0 * (taps * taps) as f32);
                sum.map(|v| to_u8(v * norm))
            }
        }
    }

    /// Lines, a soft area and a full one.
    fn drawing() -> Image {
        let r = IRect::new(-40, -30, 300, 260);
        let px: Vec<Px> = (0..r.area() as i32)
            .map(|i| {
                let (x, y) = (r.x0 + i % r.width(), r.y0 + i / r.width());
                let soft = (200.0 - (x as f32 - 200.0).hypot(y as f32 - 80.0) * 4.0).clamp(0.0, 200.0) as u8;
                match (x * 3 + y).rem_euclid(97) < 6 || (0..60).contains(&x) && (100..200).contains(&y) {
                    true => [20, (x & 63) as u8, 90, 255],
                    false => [soft / 2, soft / 3, soft, soft],
                }
            })
            .collect();
        Image::from_pixels(r, &px)
    }

    /// The largest difference, and the part of the pixels that have one.
    fn difference(a: &Image, b: &Image) -> (u8, f32) {
        let (a, b) = (a.read_rect(CLIP), b.read_rect(CLIP));
        let by = |(a, b): (&Px, &Px)| (0..4).map(|i| a[i].abs_diff(b[i])).max().unwrap();
        let all: Vec<u8> = a.iter().zip(&b).map(by).collect();
        (*all.iter().max().unwrap(), all.iter().filter(|d| **d > 0).count() as f32 / all.len() as f32)
    }

    #[test]
    fn blocks_give_the_same_as_one_pixel_at_a_time() {
        let i = drawing();
        let c = Affine::translate(-100.0, -100.0);
        for m in [
            c.then(&Affine::rotate(0.6)),
            c.then(&Affine::scale(1.7, 0.8)).then(&Affine::translate(0.3, 0.0)),
            c.then(&Affine::scale(-0.3, 0.45)).then(&Affine::rotate(1.0)),
            c.then(&Affine::scale(0.05, 0.05)),
            Affine::translate(0.5, 0.25),
        ] {
            let (most, part) = difference(&transform(&i, &m, CLIP), &before::old_transform(&i, &m, CLIP));
            assert!(most <= 1 && part < 0.01, "{m:?}: {most}, {part}");
        }
        let from = i.content_bounds();
        let mut sheet = Shape::plain(&from).sheet();
        (sheet[5].0, sheet[10].1, sheet[3].0) = (sheet[5].0 + 90.0, sheet[10].1 - 150.0, sheet[3].0 + 40.0);
        let small = Shape::Sheet(Shape::plain(&IRect::new(0, 0, 90, 70)).sheet());
        for to in [Shape::Sheet(sheet), small] {
            let b = Bend { from, to };
            let (there, then) = (Affine::IDENTITY, Affine::rotate(0.1));
            let (new, old) = (bend(&i, &there, &b, &then, CLIP), before::old_bend(&i, &there, &b, &then, CLIP));
            let (most, part) = difference(&new, &old);
            // Between two pieces it can be the one or the other.
            assert!(most <= 5 && part < 0.01, "{:?}: {most}, {part}", b.to);
        }
        for to in [
            [(-200.0, -100.0), (330.0, -20.0), (280.0, 300.0), (-210.0, 280.0)],
            [(-200.0, 0.0), (100.0, 0.0), (400.0, 300.0), (-450.0, 300.0)],
        ] {
            // Here a whole block takes as many samples as the place in it that
            // needs the most.
            let b = Bend { from, to: Shape::Corners(to) };
            let m = Affine::IDENTITY;
            let (new, old) = (bend(&i, &m, &b, &m, CLIP), before::old_bend(&i, &m, &b, &m, CLIP));
            let (a, b) = (new.read_rect(CLIP), old.read_rect(CLIP));
            let sum: f64 = a.iter().zip(&b).map(|(a, b)| a[3].abs_diff(b[3]) as f64 / 255.0).sum();
            assert!(sum / mass(&old) < 0.004, "{sum} of {}", mass(&old));
        }
    }

    #[test]
    fn what_goes_past_the_horizon_is_not_drawn() {
        let i = drawing();
        let from = IRect::new(100, 100, 200, 200);
        let to = Shape::Corners([(-20.0, 0.0), (20.0, 0.0), (150.0, 100.0), (-150.0, 100.0)]);
        let (b, m) = (Bend { from, to }, Affine::IDENTITY);
        let (new, old) = (bend(&i, &m, &b, &m, CLIP), before::old_bend(&i, &m, &b, &m, CLIP));
        assert!((mass(&new) - mass(&old)).abs() < 0.01 * mass(&old), "{} and {}", mass(&new), mass(&old));
    }

    #[test]
    fn moves_are_lossless() {
        let out = transform(&block(), &Affine::translate(-30.0, 7.0), CLIP);
        assert_eq!(out.content_bounds(), IRect::new(-20, 27, 20, 47));
        assert_eq!(out.get(0, 30), [200, 100, 0, 255]);
    }

    #[test]
    fn area_follows_the_determinant() {
        let c = Affine::translate(-30.0, -30.0);
        for (m, k) in [
            (c.then(&Affine::rotate(0.6)), 1.0),
            (c.then(&Affine::scale(2.0, 3.0)), 6.0),
            (c.then(&Affine::scale(0.3, 0.3)), 0.09),
            (c.then(&Affine::scale(-1.0, 1.0)), 1.0),
        ] {
            let got = mass(&transform(&block(), &m, CLIP)) / 800.0;
            assert!((got - k).abs() < 0.03 * k.max(1.0), "{got} vs {k}");
        }
        assert!(transform(&block(), &Affine::scale(0.0, 1.0), CLIP).is_blank());
    }

    fn bent(i: &Image, to: Shape) -> Image {
        let from = i.content_bounds();
        Change { there: Affine::IDENTITY, bend: Some(Bend { from, to }), then: Affine::IDENTITY }.apply(i, CLIP)
    }

    #[test]
    fn a_shape_like_the_box_changes_nothing() {
        let plain = Shape::plain(&block().content_bounds());
        assert!(bent(&block(), plain.clone()).same_pixels(&block()));
        let sheet = Shape::Sheet(plain.sheet());
        assert!(bent(&block(), sheet.clone()).same_pixels(&block()));
        for (u, v) in [(0.0, 0.0), (0.3, 0.8), (1.0, 0.5), (-0.4, 1.7)] {
            let (a, b) = (plain.at(u, v), sheet.at(u, v));
            assert!((a.0 - b.0).hypot(a.1 - b.1) < 1e-3, "{a:?} {b:?}");
        }
    }

    #[test]
    fn corners_go_where_they_are_pulled() {
        let to = [(0.0, 0.0), (100.0, 20.0), (100.0, 60.0), (0.0, 80.0)];
        let shape = Shape::Corners(to);
        for (p, (u, v)) in to.iter().zip([(0.0, 0.0), (1.0, 0.0), (1.0, 1.0), (0.0, 1.0)]) {
            let q = shape.at(u, v);
            assert!((p.0 - q.0).hypot(p.1 - q.1) < 1e-3);
        }
        // The far side is the shorter one: the middle comes closer to it.
        assert!(shape.at(0.5, 0.5).0 > 60.0);
        let out = bent(&block(), shape);
        assert!((mass(&out) - 6000.0).abs() < 60.0, "{}", mass(&out));
        assert_eq!((out.get(2, 5)[3], out.get(98, 5)[3], out.get(98, 40)), (255, 0, [200, 100, 0, 255]));
        // Not inside out.
        let plain = Shape::plain(&IRect::new(0, 0, 100, 100));
        let bad = [(0.0, 0.0), (100.0, 0.0), (20.0, 20.0), (0.0, 100.0)];
        assert!(plain.with_corners(bad).is_none() && plain.with_corners(to).is_some());
    }

    #[test]
    fn a_sheet_bends_and_goes_along_with_its_corners() {
        let r = block().content_bounds();
        let mut p = Shape::plain(&r).sheet();
        // The middle of the upper edge goes up.
        (p[1].1, p[2].1) = (p[1].1 - 40.0, p[2].1 - 40.0);
        let bump = Shape::Sheet(p);
        assert!((bump.at(0.5, 0.0).1 - (20.0 - 30.0)).abs() < 1e-3);
        let out = bent(&block(), bump.clone());
        assert!(out.get(30, -5)[3] == 255 && out.get(11, 5)[3] == 0, "{:?}", out.content_bounds());
        assert!((mass(&out) - (800.0 + 800.0)).abs() < 25.0, "{}", mass(&out));
        let far = bump.corners().map(|c| (c.0 + 100.0, c.1));
        let on = bump.at(0.4, 0.7);
        let found = bump.find(on).unwrap();
        assert!((found.0 - 0.4).abs() < 0.01 && (found.1 - 0.7).abs() < 0.01 && bump.find((0.0, 0.0)).is_none());
        let gone = bump.with_corners(far).unwrap();
        assert!((gone.at(0.5, 0.0).0 - bump.at(0.5, 0.0).0 - 100.0).abs() < 1e-2);
        // Smaller stays smooth.
        let small = Shape::Sheet(Shape::plain(&IRect::new(0, 0, 10, 5)).sheet());
        assert!((mass(&bent(&block(), small)) - 50.0).abs() < 2.0);
    }

    #[test]
    fn paste_is_over() {
        let top = Image::from_pixels(IRect::new(10, 20, 11, 21), &[[0, 0, 128, 128]]);
        let out = paste(&block(), &top);
        assert_eq!(out.get(10, 20), [100, 50, 128, 255]);
        assert_eq!(out.get(11, 20), [200, 100, 0, 255]);
    }
}

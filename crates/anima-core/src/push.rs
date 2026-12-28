//! Pushing paint into place, as one would with a finger in wet clay.
//!
//! What is kept is not the paint but the way it went: for every place of the
//! paper, where the paint comes from that is there now. The drawing is made
//! anew from the original each time, so that lines stay as crisp after a
//! hundred little pushes as after one.

use crate::geom::{Affine, IRect};
use crate::image::patch::{bits, Patch};
use crate::image::{tile_rect, Image, Px, Tile, TileKey, TILE, TILE_LEN};
use crate::mask::Mask;
use crate::paint::four;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

type Point = (f32, f32);

/// The way is known at every second pixel. In between it is even.
const CELL: i32 = 2;
/// So many of these places are stored together, in each direction.
const PART: i32 = 64;
const PART_LEN: usize = (PART * PART) as usize;
/// The drawing is made in blocks of so many pixels. Most of them are empty or
/// did not move.
const BLOCK: i32 = 16;
/// Paint that moved less than this stays as it is.
const STILL: f32 = 0.004;

/// One push with a round finger.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shove {
    pub from: Point,
    pub to: Point,
    pub radius: f32,
    /// 1 takes what is under the middle all the way along.
    pub strength: f32,
}

#[derive(Clone, Default)]
pub struct Push {
    /// How far away the paint comes from.
    parts: HashMap<(i32, i32), Arc<Vec<Point>>>,
    changed: Option<IRect>,
    room: Room,
}

/// Memory that every dab needs again.
#[derive(Default)]
struct Room {
    old: Vec<Point>,
    new: Vec<Point>,
}

impl Clone for Room {
    fn clone(&self) -> Self {
        Room::default()
    }
}

impl Push {
    pub fn is_empty(&self) -> bool {
        self.parts.is_empty()
    }

    /// Pushes along a line.
    pub fn shove(&mut self, s: &Shove) {
        let (dx, dy) = (s.to.0 - s.from.0, s.to.1 - s.from.1);
        let far = dx.hypot(dy);
        let radius = s.radius.max(1.0);
        if !far.is_finite() || far < 1e-3 || s.strength <= 0.0 {
            return;
        }
        // Small steps, or the paint would fold over itself.
        let n = (far / (radius * 0.2)).ceil().clamp(1.0, 2000.0);
        let step = (dx / n, dy / n);
        for i in 1..=n as i32 {
            let at = (s.from.0 + step.0 * i as f32, s.from.1 + step.1 * i as f32);
            self.dab(at, step, radius, s.strength.min(1.0));
        }
    }

    fn dab(&mut self, at: Point, step: Point, radius: f32, strength: f32) {
        let cell = CELL as f32;
        let low = |v: f32| ((v - radius) / cell).floor() as i32;
        let high = |v: f32| ((v + radius) / cell).ceil() as i32 + 1;
        let nodes = IRect::new(low(at.0), low(at.1), high(at.0), high(at.1));
        // Room for what comes from further away.
        let rim = (step.0.abs().max(step.1.abs()) / cell).ceil() as i32 + 1;
        let around = nodes.inflate(rim);
        let Room { mut old, mut new } = std::mem::take(&mut self.room);
        self.read(around, &mut old);
        let w = around.width() as usize;
        let was = |x: f32, y: f32| -> Point {
            let (x, y) = (x / cell - around.x0 as f32, y / cell - around.y0 as f32);
            let (ix, iy) = (x as i32, y as i32);
            let (ax, ay) = (x - ix as f32, y - iy as f32);
            let k = iy as usize * w + ix as usize;
            let (&[a, b], &[c, d]) = (old[k..].first_chunk().unwrap(), old[k + w..].first_chunk().unwrap());
            let l = |a: f32, b: f32, c: f32, d: f32| {
                let (top, low) = (a + (b - a) * ax, c + (d - c) * ax);
                top + (low - top) * ay
            };
            (l(a.0, b.0, c.0, d.0), l(a.1, b.1, c.1, d.1))
        };
        // The circle, one row at a time. Nothing else moves.
        let span = |y: i32| {
            let off = (y as f32 * cell - at.1) / radius;
            let half = (1.0 - off * off).max(0.0).sqrt() * radius;
            let (a, b) = (((at.0 - half) / cell).floor() as i32, ((at.0 + half) / cell).ceil() as i32 + 1);
            (a.max(nodes.x0), b.min(nodes.x1))
        };
        let wide = nodes.width() as usize;
        if new.len() < nodes.area() {
            new.resize(nodes.area(), (0.0, 0.0));
        }
        let row = |(j, row): (usize, &mut [Point])| {
            let (x0, x1) = span(nodes.y0 + j as i32);
            let y = (nodes.y0 + j as i32) as f32 * cell;
            let far = (y - at.1).powi(2);
            for (d, x) in row[(x0 - nodes.x0) as usize..(x1 - nodes.x0) as usize].iter_mut().zip(x0..x1) {
                let x = x as f32 * cell;
                let r = ((x - at.0).powi(2) + far) / (radius * radius);
                let k = if r < 1.0 { (1.0 - r) * (1.0 - r) * strength } else { 0.0 };
                let (sx, sy) = (step.0 * k, step.1 * k);
                let o = was(x - sx, y - sy);
                *d = (o.0 - sx, o.1 - sy);
            }
        };
        let rows = &mut new[..nodes.area()];
        if nodes.area() > 10_000 {
            rows.par_chunks_mut(wide).with_min_len(16).enumerate().for_each(row);
        } else {
            rows.chunks_mut(wide).enumerate().for_each(row);
        }
        self.write(nodes, &new, span);
        self.room = Room { old, new };
        let c = CELL;
        let r = IRect::new(nodes.x0 * c - c, nodes.y0 * c - c, nodes.x1 * c + c, nodes.y1 * c + c);
        self.changed = Some(self.changed.map_or(r, |o| o.union(&r)));
    }

    /// Returns whether anything moved there.
    fn read(&self, r: IRect, out: &mut Vec<Point>) -> bool {
        out.resize(r.area(), (0.0, 0.0));
        let w = r.width() as usize;
        let mut any = false;
        for (key, c) in parts_in(r) {
            let part = self.parts.get(&key);
            any |= part.is_some();
            for y in c.y0..c.y1 {
                let s = ((y - key.1 * PART) * PART + c.x0 - key.0 * PART) as usize;
                let d = (y - r.y0) as usize * w + (c.x0 - r.x0) as usize;
                let n = c.width() as usize;
                match part {
                    Some(p) => out[d..d + n].copy_from_slice(&p[s..s + n]),
                    None => out[d..d + n].fill((0.0, 0.0)),
                }
            }
        }
        any
    }

    /// Only what is in the span of each row.
    fn write(&mut self, r: IRect, new: &[Point], span: impl Fn(i32) -> (i32, i32)) {
        let w = r.width() as usize;
        for (key, c) in parts_in(r) {
            let mut part = self.parts.get_mut(&key);
            for y in c.y0..c.y1 {
                let (x0, x1) = span(y);
                let (x0, x1) = (x0.max(c.x0), x1.min(c.x1));
                if x0 >= x1 {
                    continue;
                }
                if part.is_none() {
                    part = Some(self.parts.entry(key).or_insert_with(|| Arc::new(vec![(0.0, 0.0); PART_LEN])));
                }
                let p = Arc::make_mut(part.as_mut().expect("it is there now"));
                let d = ((y - key.1 * PART) * PART + x0 - key.0 * PART) as usize;
                let s = (y - r.y0) as usize * w + (x0 - r.x0) as usize;
                let n = (x1 - x0) as usize;
                p[d..d + n].copy_from_slice(&new[s..s + n]);
            }
        }
    }

    /// Where the paper looks different since the last time this was asked.
    pub fn take_changed(&mut self) -> Option<IRect> {
        self.changed.take()
    }

    /// Everything that was touched.
    pub fn bounds(&self) -> IRect {
        let all = self.parts.keys().map(|k| {
            let size = PART * CELL;
            IRect::new(k.0 * size, k.1 * size, (k.0 + 1) * size, (k.1 + 1) * size)
        });
        all.fold(IRect::new(0, 0, 0, 0), |a, r| a.union(&r))
    }

    /// Brings `out`, which began as a copy of `src`, up to date in one area.
    /// Only what is selected changes. Returns the ids of the tiles that are
    /// not in it any more.
    pub fn render(&self, src: &Image, out: &mut Image, area: IRect, selected: Option<&Mask>) -> Vec<u64> {
        let area = selected.map_or(area, |m| m.rect.intersect(&area));
        if area.is_empty() || self.is_empty() {
            return Vec::new();
        }
        out.replace_tiles(area, |key, old| self.tile(src, key, old, area, selected))
    }

    /// One tile, if it is different now.
    fn tile(
        &self,
        src: &Image,
        key: TileKey,
        old: Option<&Arc<Tile>>,
        area: IRect,
        selected: Option<&Mask>,
    ) -> Option<Arc<Tile>> {
        let tr = tile_rect(key);
        let r = tr.intersect(&area);
        let nodes = IRect::new(
            r.x0.div_euclid(CELL) - 1,
            r.y0.div_euclid(CELL) - 1,
            r.x1.div_euclid(CELL) + 2,
            r.y1.div_euclid(CELL) + 2,
        );
        let mut way = Vec::new();
        if !self.read(nodes, &mut way) && r == tr {
            return Some(src.tile(key).cloned().unwrap_or_else(|| Arc::new(Tile::solid([0; 4]))));
        }
        let before = old.map(|t| t.px());
        let mut paint = Patch::new(src);
        // Nothing is copied before something is different.
        let mut px: Option<Vec<Px>> = None;
        let mut block = [[0; 4]; (BLOCK * BLOCK) as usize];
        for y in (tr.y0..tr.y1).step_by(BLOCK as usize) {
            for x in (tr.x0..tr.x1).step_by(BLOCK as usize) {
                let b = IRect::new(x, y, x + BLOCK, y + BLOCK).intersect(&r);
                if b.is_empty() {
                    continue;
                }
                let n = b.width() as usize;
                self.block(&mut paint, &way, nodes, b, selected, &mut block);
                for (y, new) in (b.y0..b.y1).zip(block.chunks_exact(n)) {
                    let at = ((y - tr.y0) * TILE + b.x0 - tr.x0) as usize;
                    let same = match (&px, &before) {
                        (Some(px), _) => px[at..at + n] == *new,
                        (None, Some(b)) => b[at..at + n] == *new,
                        (None, None) => new.iter().all(|p| *p == [0; 4]),
                    };
                    if !same {
                        let start = || before.as_ref().map_or_else(|| vec![[0; 4]; TILE_LEN], |b| b.to_vec());
                        px.get_or_insert_with(start)[at..at + n].copy_from_slice(new);
                    }
                }
            }
        }
        px.map(|px| Arc::new(Tile::new(px)))
    }

    /// What is in `b`, a part of a tile, row by row.
    fn block(&self, paint: &mut Patch, way: &[Point], nodes: IRect, b: IRect, sel: Option<&Mask>, out: &mut [Px]) {
        // The known places around it.
        let w = nodes.width() as usize;
        let place = |v: i32| (v as f32 + 0.5) / CELL as f32;
        let first = |v: i32| place(v).floor() as i32;
        let (x0, x1) = ((first(b.x0) - nodes.x0) as usize, (first(b.x1 - 1) - nodes.x0) as usize + 2);
        let (y0, y1) = ((first(b.y0) - nodes.y0) as usize, (first(b.y1 - 1) - nodes.y0) as usize + 2);
        let (mut low, mut high) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32));
        for row in way.chunks_exact(w).take(y1).skip(y0) {
            for d in &row[x0..x1] {
                low = (low.0.min(d.0), low.1.min(d.1));
                high = (high.0.max(d.0), high.1.max(d.1));
            }
        }
        let n = b.width() as usize;
        let out = &mut out[..b.area()];
        if low.0.min(low.1) > -STILL && high.0.max(high.1) < STILL {
            return paint.copy(b, out);
        }
        let from = IRect::new(
            b.x0 + low.0.floor() as i32 - 2,
            b.y0 + low.1.floor() as i32 - 2,
            b.x1 + high.0.ceil() as i32 + 3,
            b.y1 + high.1.ceil() as i32 + 3,
        );
        if !paint.src.may_have_paint(from) {
            return out.fill([0; 4]);
        }
        paint.load(from);
        if let Some(p) = paint.plain() {
            return out.fill(p);
        }
        const N: usize = BLOCK as usize;
        // The rows of known places, with what is between them in that direction.
        let mut wide = [([0.0f32; N], [0.0f32; N]); N / CELL as usize + 2];
        let (mut left, mut part) = ([0usize; N], [0.0f32; N]);
        for (x, (l, p)) in (b.x0..b.x1).zip(left.iter_mut().zip(&mut part)) {
            (*l, *p) = ((first(x) - nodes.x0) as usize, place(x) - place(x).floor());
        }
        for (row, (ox, oy)) in way.chunks_exact(w).take(y1).skip(y0).zip(&mut wide) {
            for i in 0..n {
                let [a, b] = *row[left[i]..].first_chunk().unwrap();
                ox[i] = a.0 + (b.0 - a.0) * part[i];
                oy[i] = a.1 + (b.1 - a.1) * part[i];
            }
        }
        let pw = from.width() as usize;
        let mut mask = [255u8; N];
        for (y, row) in (b.y0..b.y1).zip(out.chunks_exact_mut(n)) {
            let own = (y - from.y0) as usize * pw + (b.x0 - from.x0) as usize;
            let own = &paint.px[own..own + n];
            if let Some(m) = sel {
                mask.fill(0);
                if let Some((at, part)) = m.row(b.x0, y, n) {
                    mask[at..at + part.len()].copy_from_slice(part);
                }
            }
            let ay = place(y) - place(y).floor();
            let k = (first(y) - nodes.y0) as usize - y0;
            let [top, bottom] = wide[k..].first_chunk().unwrap();
            let (mut sx, mut sy, mut still) = ([0.0f32; N], [0.0f32; N], [false; N]);
            for i in 0..N {
                let (dx, dy) = (top.0[i] + (bottom.0[i] - top.0[i]) * ay, top.1[i] + (bottom.1[i] - top.1[i]) * ay);
                still[i] = (dx.abs() < STILL) & (dy.abs() < STILL);
                sx[i] = (b.x0 + i as i32) as f32 + dx - from.x0 as f32;
                sy[i] = y as f32 + dy - from.y0 as f32;
            }
            for (i, d) in row.iter_mut().enumerate() {
                if mask[i] == 0 || still[i] {
                    *d = own[i];
                    continue;
                }
                let new = crisp(&paint.px, pw, sx[i], sy[i]);
                *d = match mask[i] {
                    255 => new,
                    m => {
                        let (own, m) = (own[i], m as f32 / 255.0);
                        std::array::from_fn(|i| (own[i] as f32 + (new[i] as f32 - own[i] as f32) * m).round() as u8)
                    }
                };
            }
        }
    }

    /// The whole drawing. None if nothing in it was touched.
    pub fn apply(&self, src: &Image, clip: IRect, selected: Option<&Mask>) -> Option<Image> {
        let area = self.bounds().intersect(&clip);
        let mut out = src.clone();
        _ = self.render(src, &mut out, area, selected);
        (!self.is_empty() && !src.is_blank()).then_some(out)
    }
}

/// The parts that a rectangle of places touches, and what of it is in each.
fn parts_in(r: IRect) -> impl Iterator<Item = ((i32, i32), IRect)> {
    let of = |v: i32| v.div_euclid(PART);
    let (x0, x1, y0, y1) = (of(r.x0), of(r.x1 - 1), of(r.y0), of(r.y1 - 1));
    (y0..=y1).flat_map(move |y| (x0..=x1).map(move |x| (x, y))).map(move |(x, y)| {
        let own = IRect::new(x * PART, y * PART, (x + 1) * PART, (y + 1) * PART);
        ((x, y), own.intersect(&r))
    })
}

/// A colour between pixels, sharper than the mean of the nearest four. There
/// must be two more pixels on all sides of it.
fn crisp(px: &[Px], w: usize, x: f32, y: f32) -> Px {
    let (ix, iy) = (x as usize, y as usize);
    let (ax, ay) = (x - ix as f32, y - iy as f32);
    let at = (iy - 1) * w + ix - 1;
    let row = |j: usize| -> &[Px; 4] { px[at + j * w..].first_chunk().unwrap() };
    let rows = [row(0), row(1), row(2), row(3)];
    // Between the lines, and inside of areas, all of them are the same.
    let first = bits(rows[0][0]);
    if rows.iter().fold(0, |o, r| r.iter().fold(o, |o, p| o | (bits(*p) ^ first))) == 0 {
        return rows[0][0];
    }
    let weights = |t: f32| {
        let (t2, t3) = (t * t, t * t * t);
        [-0.5 * t3 + t2 - 0.5 * t, 1.5 * t3 - 2.5 * t2 + 1.0, -1.5 * t3 + 2.0 * t2 + 0.5 * t, 0.5 * t3 - 0.5 * t2]
    };
    let (wx, wy) = (weights(ax), weights(ay));
    let float = |p: Px| four(p, |c| c as f32);
    let mut sum = [0.0f32; 4];
    for (row, wy) in rows.iter().zip(wy) {
        let [a, b, c, d] = [float(row[0]), float(row[1]), float(row[2]), float(row[3])];
        for i in 0..4 {
            sum[i] += (a[i] * wx[0] + b[i] * wx[1] + c[i] * wx[2] + d[i] * wx[3]) * wy;
        }
    }
    // It must not be brighter than what is around it.
    let near = [float(rows[1][1]), float(rows[1][2]), float(rows[2][1]), float(rows[2][2])];
    let one = |i: usize| {
        let (a, b, c, d) = (near[0][i], near[1][i], near[2][i], near[3][i]);
        let (low, high) = (a.min(b).min(c.min(d)), a.max(b).max(c.max(d)));
        (sum[i].max(low).min(high) + 0.5) as i32 as u8
    };
    let [r, g, b, a] = [one(0), one(1), one(2), one(3)];
    [r.min(a), g.min(a), b.min(a), a]
}

/// The same pushes on a layer that lies differently.
pub fn seen_from(list: &[Shove], m: &Affine) -> Vec<Shove> {
    let k = m.det().abs().sqrt();
    let on = |p: Point| m.apply(p.0, p.1);
    list.iter().map(|s| Shove { from: on(s.from), to: on(s.to), radius: s.radius * k, ..*s }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: IRect = IRect::new(0, 0, 640, 480);

    /// An upright line, four pixels wide.
    fn line() -> Image {
        let r = IRect::new(198, 0, 202, 480);
        Image::from_pixels(r, &vec![[10, 20, 30, 255]; r.area()])
    }

    /// Where the line is in a row, how wide, and how dark at its darkest.
    fn row(i: &Image, y: i32) -> (f32, f32, u8) {
        let px = i.read_rect(IRect::new(0, y, 640, y + 1));
        let sum: f32 = px.iter().map(|p| p[3] as f32 / 255.0).sum();
        let at: f32 = px.iter().enumerate().map(|(x, p)| (x as f32 + 0.5) * p[3] as f32 / 255.0).sum();
        (at / sum, sum, px.iter().map(|p| p[3]).max().unwrap())
    }

    fn push(list: &[Shove]) -> Push {
        let mut p = Push::default();
        list.iter().for_each(|s| p.shove(s));
        p
    }

    fn shove(from: Point, to: Point, radius: f32) -> Shove {
        Shove { from, to, radius, strength: 1.0 }
    }

    /// How it was done before, a pixel at a time.
    fn plain(p: &Push, src: &Image, x: i32, y: i32, selected: Option<&Mask>) -> Px {
        let way = |x: i32, y: i32| {
            let part = p.parts.get(&(x.div_euclid(PART), y.div_euclid(PART)));
            part.map_or((0.0, 0.0), |p| p[(y.rem_euclid(PART) * PART + x.rem_euclid(PART)) as usize])
        };
        let (fx, fy) = ((x as f32 + 0.5) / CELL as f32, (y as f32 + 0.5) / CELL as f32);
        let (ix, iy) = (fx.floor() as i32, fy.floor() as i32);
        let (ax, ay) = (fx - fx.floor(), fy - fy.floor());
        let l = |of: fn(Point) -> f32| {
            let at = |i, j| of(way(ix + i, iy + j));
            let (top, low) = (at(0, 0) + (at(1, 0) - at(0, 0)) * ax, at(0, 1) + (at(1, 1) - at(0, 1)) * ax);
            top + (low - top) * ay
        };
        let (dx, dy) = (l(|p| p.0), l(|p| p.1));
        let own = src.get(x, y);
        if dx.abs() < STILL && dy.abs() < STILL {
            return own;
        }
        let (sx, sy) = (x as f64 + dx as f64, y as f64 + dy as f64);
        let (bx, by) = (sx.floor() as i32, sy.floor() as i32);
        let weights = |t: f64| {
            let (t2, t3) = (t * t, t * t * t);
            [-0.5 * t3 + t2 - 0.5 * t, 1.5 * t3 - 2.5 * t2 + 1.0, -1.5 * t3 + 2.0 * t2 + 0.5 * t, 0.5 * t3 - 0.5 * t2]
        };
        let (wx, wy) = (weights(sx - sx.floor()), weights(sy - sy.floor()));
        let new: [f64; 4] = std::array::from_fn(|c| {
            let at = |i: i32, j: i32| src.get(bx + i, by + j)[c] as f64;
            let near = [at(0, 0), at(1, 0), at(0, 1), at(1, 1)];
            let sum: f64 = (0..16).map(|k| at(k % 4 - 1, k / 4 - 1) * wx[k as usize % 4] * wy[k as usize / 4]).sum();
            sum.clamp(near.into_iter().fold(255.0, f64::min), near.into_iter().fold(0.0, f64::max)).round()
        });
        let m = selected.map_or(255, |m| m.get(x, y)) as f64 / 255.0;
        std::array::from_fn(|c| (own[c] as f64 + (new[c].min(new[3]) - own[c] as f64) * m).round() as u8)
    }

    #[test]
    fn blocks_give_the_same_as_one_pixel_at_a_time() {
        // Lines, a flat area, a soft one, and a lot of nothing.
        let r = IRect::new(-60, -40, 420, 340);
        let px: Vec<Px> = (0..r.area() as i32)
            .map(|i| match (i % r.width(), i / r.width()) {
                (x, y) if (x + y / 2) % 90 < 5 => [10, 20, 30, 255],
                (x, y) if x > 300 && y > 200 => [90, 0, 40, 120],
                (x, y) if x < 100 && y > 250 => [0, (x / 2) as u8, x as u8, (x + 20) as u8],
                _ => [0; 4],
            })
            .collect();
        let src = Image::from_pixels(r, &px);
        let mask = Mask::polygon(IRect::new(0, 0, 400, 300), &[(20.0, 10.0), (390.0, 40.0), (200.0, 290.0)]);
        let all = [
            shove((100.0, 100.0), (170.0, 130.0), 70.0),
            shove((300.0, 200.0), (260.0, 260.0), 90.0),
            shove((60.0, 260.0), (-20.0, 200.0), 60.0),
            shove((150.0, 40.0), (150.0, 90.0), 20.0),
        ];
        for selected in [None, Some(&mask)] {
            let (mut p, mut out) = (Push::default(), src.clone());
            for s in &all {
                p.shove(s);
                let area = p.take_changed().unwrap().intersect(&r);
                p.render(&src, &mut out, area, selected);
            }
            let mut off = 0;
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    let (new, old) = (out.get(x, y), plain(&p, &src, x, y, selected));
                    let far = (0..4).map(|c| new[c].abs_diff(old[c])).max().unwrap();
                    assert!(far <= 2, "{x} {y}: {new:?} and not {old:?}");
                    off += (far > 0) as usize;
                }
            }
            assert!(off < r.area() / 100, "{off}");
        }
    }

    #[test]
    fn tiles_that_stay_the_same_are_kept() {
        let src = line();
        let mut out = src.clone();
        let mut p = push(&[shove((200.0, 240.0), (230.0, 240.0), 80.0)]);
        let area = p.take_changed().unwrap();
        let gone = p.render(&src, &mut out, area, None);
        assert_eq!(gone, [src.tile((1, 1)).unwrap().id(), src.tile((1, 2)).unwrap().id()]);
        assert_eq!(out.tile((1, 0)).unwrap().id(), src.tile((1, 0)).unwrap().id());
        assert!(p.render(&src, &mut out, area, None).is_empty(), "and nothing is new the second time");
    }

    #[test]
    fn the_line_goes_where_it_is_pushed() {
        let p = push(&[shove((200.0, 240.0), (230.0, 240.0), 80.0)]);
        let out = p.apply(&line(), CLIP, None).unwrap();
        let (x, _, dark) = row(&out, 240);
        assert!((x - 230.0).abs() < 1.5, "{x}");
        assert_eq!(dark, 255);
        assert_eq!(row(&out, 100), row(&line(), 100), "and nowhere else");
        let (x, ..) = row(&out, 200);
        assert!(x > 205.0 && x < 228.0, "it bends in between: {x}");
    }

    #[test]
    fn many_little_pushes_do_not_blur() {
        // To and fro a hundred times, and back to where it was.
        let mut list = Vec::new();
        for _ in 0..50 {
            list.push(shove((200.0, 240.0), (203.3, 240.0), 90.0));
            list.push(shove((203.3, 240.0), (200.0, 240.0), 90.0));
        }
        let out = push(&list).apply(&line(), CLIP, None).unwrap();
        let (x, wide, dark) = row(&out, 240);
        assert!((x - 200.0).abs() < 0.3 && (wide - 4.0).abs() < 0.3 && dark > 250, "{x} {wide} {dark}");
    }

    #[test]
    fn half_the_strength_goes_half_the_way() {
        let p = push(&[Shove { strength: 0.5, ..shove((200.0, 240.0), (220.0, 240.0), 100.0) }]);
        let (x, ..) = row(&p.apply(&line(), CLIP, None).unwrap(), 240);
        assert!(x > 207.0 && x < 213.0, "{x}");
    }

    #[test]
    fn pieces_give_the_same_as_the_whole() {
        let src = line();
        let mut p = Push::default();
        let mut live = src.clone();
        for i in 0..10 {
            let x = 180.0 + 6.0 * i as f32;
            p.shove(&shove((x, 200.0), (x + 6.0, 203.0), 60.0));
            let area = p.take_changed().unwrap().intersect(&CLIP);
            p.render(&src, &mut live, area, None);
        }
        assert!(p.take_changed().is_none());
        let whole = p.apply(&src, CLIP, None).unwrap();
        assert_eq!(live.read_rect(CLIP), whole.read_rect(CLIP));
    }

    #[test]
    fn only_what_is_selected_moves() {
        let p = push(&[shove((200.0, 240.0), (230.0, 240.0), 80.0)]);
        let out = p.apply(&line(), CLIP, Some(&Mask::full(IRect::new(0, 0, 640, 230)))).unwrap();
        assert_eq!(row(&out, 240), row(&line(), 240));
        assert!(row(&out, 225).0 > 210.0);
    }

    #[test]
    fn nothing_is_nothing() {
        let mut p = push(&[shove((10.0, 10.0), (10.0, 10.0), 50.0)]);
        assert!(p.is_empty() && p.take_changed().is_none() && p.apply(&line(), CLIP, None).is_none());
        p.shove(&shove((f32::NAN, 0.0), (1.0, 0.0), 50.0));
        assert!(p.is_empty());
        let s = [shove((10.0, 0.0), (20.0, 0.0), 5.0)];
        let m = Affine::scale(2.0, 2.0).then(&Affine::translate(1.0, 0.0));
        assert_eq!(seen_from(&s, &m), [shove((21.0, 0.0), (41.0, 0.0), 10.0)]);
    }
}

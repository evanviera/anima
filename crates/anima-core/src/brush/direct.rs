//! Brushes that cannot be described by a coverage mask: smudging, and
//! pictures used as a brush tip. Their dabs change the drawing one after the
//! other, each seeing what the one before has done.
//!
//! Tiles are kept in floating point for the length of the stroke, so that
//! hundreds of overlapping dabs do not add up rounding errors.

use super::shelf::Shelf;
use super::stamp::{sample_picture, Placement, Stamp};
use super::stroke::blended;
use super::{Brush, StrokeMode, StrokeParams, Tip};
use crate::geom::IRect;
use crate::image::{tile_rect, tiles_in, Image, Px, Tile, TileKey, TILE, TILE_LEN};
use crate::paint::{four, nearest, to_floats};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Premultiplied, 0..=1.
type Color = [f32; 4];

/// Dabs of at least so many pixels are shared out among threads.
const PARALLEL: usize = 60_000;
/// Less paint than this cannot be seen, however often it is added.
const NOTHING: f32 = 1e-5;

#[derive(Default)]
pub(super) struct Direct {
    tiles: HashMap<TileKey, Soft>,
    /// Paint on the finger, for the pixels around the middle of the dab.
    carried: Option<(IRect, Vec<Color>)>,
}

/// A tile that is being worked on.
struct Soft {
    px: Vec<Color>,
    /// The same as it was handed over last, and where it is different by now,
    /// within the tile.
    done: Vec<Px>,
    dirty: IRect,
}

const NONE: IRect = IRect::new(0, 0, 0, 0);

impl Soft {
    fn new(tile: Option<&Arc<Tile>>) -> Soft {
        let done = tile.map_or_else(|| vec![[0; 4]; TILE_LEN], |t| t.px().to_vec());
        let mut px = vec![[0.0; 4]; TILE_LEN];
        if tile.is_some() {
            to_floats(&done, px.as_flattened_mut());
        }
        Soft { px, done, dirty: NONE }
    }

    /// The tile as it is now, if something was done to it.
    fn take(&mut self) -> Option<Tile> {
        let r = std::mem::replace(&mut self.dirty, NONE);
        if r.is_empty() {
            return None;
        }
        for y in r.y0..r.y1 {
            let (a, b) = ((y * TILE + r.x0) as usize, (y * TILE + r.x1) as usize);
            nearest(&self.px[a..b], &mut self.done[a..b]);
        }
        Some(Tile::new(self.done.clone()))
    }
}

#[inline(always)]
fn mix(a: Color, b: Color, t: f32) -> Color {
    let one = |i: usize| a[i] + (b[i] - a[i]) * t;
    [one(0), one(1), one(2), one(3)]
}

/// How far from the middle a dab of this brush can reach.
fn reach(brush: &Brush) -> i32 {
    let half = match brush.shape.tip {
        Tip::Round { .. } => 0.5,
        // As far as the corner of a square.
        Tip::Sampled(_) => std::f32::consts::FRAC_1_SQRT_2,
    };
    (brush.shape.size * half).ceil() as i32 + 3
}

/// How much of the pixels in one row may be changed.
fn limit(params: &StrokeParams, x: i32, y: i32, row: &mut [f32]) {
    if let Some(sel) = &params.selection {
        match sel.row(x, y, row.len()) {
            Some((at, part)) => {
                row[..at].fill(0.0);
                row[at + part.len()..].fill(0.0);
                row[at..].iter_mut().zip(part).for_each(|(m, s)| *m *= *s as f32 * (1.0 / 255.0));
            }
            None => row.fill(0.0),
        }
    }
}

/// Everything about a dab that is the same for all of its rows.
struct Dab<'a> {
    params: &'a StrokeParams,
    stamp: &'a Stamp,
    /// The middle of the dab on the canvas.
    at: (i32, i32),
    /// What is carried along, around the middle.
    area: IRect,
    keep: f32,
}

impl Dab<'_> {
    /// Works on one row of tiles. `carried` are the rows of paint on the finger
    /// that are over it, beginning with the one at `top`.
    fn band(&self, tiles: &mut [(TileKey, Option<Soft>)], base: &Image, top: i32, carried: &mut [Color]) {
        let w = self.area.width() as usize;
        for (key, soft) in tiles {
            let tr = tile_rect(*key);
            // The part of the tile that is under the finger, seen from the
            // middle of the dab.
            let r = tr.translate(-self.at.0, -self.at.1).intersect(&self.area);
            let at = |x: i32, y: i32| (y - top) as usize * w + (x - self.area.x0) as usize;
            if soft.is_none() {
                match base.tile(*key) {
                    Some(t) => *soft = Some(Soft::new(Some(t))),
                    None => {
                        // Paint only comes here if there is some on the finger.
                        let rows = |y: i32| at(r.x0, y)..at(r.x1, y);
                        let some = |y| carried[rows(y)].iter().any(|c| c[3] > NOTHING);
                        if !(r.y0..r.y1).any(some) {
                            (r.y0..r.y1).for_each(|y| carried[rows(y)].fill([0.0; 4]));
                            continue;
                        }
                        *soft = Some(Soft::new(None));
                    }
                }
            }
            let soft = soft.as_mut().expect("it has just been made");
            let mut touched = NONE;
            for y in r.y0..r.y1 {
                // Outside of the circle no dab ever gets to see it.
                let half = ((self.area.y1 as f32).powi(2) - (y as f32 + 0.5).powi(2)).max(0.0).sqrt() as i32 + 1;
                let (x0, x1) = (r.x0.max(-half), r.x1.min(half));
                if x0 >= x1 {
                    continue;
                }
                let n = (x1 - x0) as usize;
                let from = ((y + self.at.1 - tr.y0) * TILE + x0 + self.at.0 - tr.x0) as usize;
                let here = &mut soft.px[from..from + n];
                let there = at(x0, y);
                let carried = &mut carried[there..there + n];
                let mut cover = [0.0f32; TILE as usize];
                let (a, b) = self.cover(x0, y, &mut cover[..n]);
                let (keep, lock) = (self.keep, self.params.lock_alpha);
                let hold = |h: &mut [Color], c: &mut [Color]| {
                    h.iter().zip(c).for_each(|(h, c)| *c = mix(*h, *c, keep));
                };
                hold(&mut here[..a], &mut carried[..a]);
                hold(&mut here[b..], &mut carried[b..]);
                for ((h, c), m) in here[a..b].iter_mut().zip(&mut carried[a..b]).zip(&cover[a..b]) {
                    let old = *h;
                    *c = mix(old, *c, keep);
                    let p = mix(old, *c, *m);
                    // With the transparency locked only the colour may move.
                    *h = match lock {
                        true if p[3] > 1e-4 => four(p, |c| c / p[3] * old[3]),
                        true => old,
                        false => p,
                    };
                }
                if a < b {
                    let (x, y) = (x0 + self.at.0 - tr.x0, y + self.at.1 - tr.y0);
                    touched = touched.union(&IRect::new(x + a as i32, y, x + b as i32, y + 1));
                }
            }
            soft.dirty = soft.dirty.union(&touched);
        }
    }

    /// How much of a row is covered, and from where to where there is anything.
    fn cover(&self, x: i32, y: i32, out: &mut [f32]) -> (usize, usize) {
        let (s, clip) = (self.stamp, &self.params.clip);
        let r = IRect::new(x, y, x + out.len() as i32, y + 1).intersect(&s.rect);
        let r = r.intersect(&clip.translate(-self.at.0, -self.at.1));
        if r.is_empty() {
            return (0, 0);
        }
        let from = ((y - s.rect.y0) * s.rect.width() + r.x0 - s.rect.x0) as usize;
        let (a, b) = ((r.x0 - x) as usize, (r.x1 - x) as usize);
        out[a..b].copy_from_slice(&s.data[from..from + b - a]);
        limit(self.params, x + self.at.0, y + self.at.1, out);
        let is = |v: &f32| *v > 0.0;
        match (out[a..b].iter().position(is), out[a..b].iter().rposition(is)) {
            (Some(p), Some(q)) => (a + p, a + q + 1),
            _ => (0, 0),
        }
    }
}

impl Direct {
    /// The tiles under a part of the canvas, taken out to be worked on, one row
    /// of them after the other.
    fn rows(&mut self, r: IRect) -> Vec<Vec<(TileKey, Option<Soft>)>> {
        let mut out: Vec<Vec<(TileKey, Option<Soft>)>> = Vec::new();
        for key in tiles_in(r) {
            let one = (key, self.tiles.remove(&key));
            match out.last_mut().filter(|l| l[0].0 .1 == key.1) {
                Some(l) => l.push(one),
                None => out.push(vec![one]),
            }
        }
        out
    }

    fn put_back(&mut self, rows: Vec<Vec<(TileKey, Option<Soft>)>>) {
        self.tiles.extend(rows.into_iter().flatten().filter_map(|(k, s)| Some((k, s?))));
    }

    /// Drags the paint under the brush along. `strength` is how much of it
    /// stays on the finger from one dab to the next.
    pub fn smudge(&mut self, base: &Image, brush: &Brush, params: &StrokeParams, place: &Placement, strength: f32) {
        let (at, local) = place.split();
        let stamp = Shelf::of(&brush.shape.tip, brush.antialias).get(&local);
        // The same area around the middle for all dabs of the stroke.
        let half = reach(brush);
        let area = IRect::new(-half, -half, half, half);
        let w = area.width() as usize;
        let mut rows = self.rows(area.translate(at.0, at.1));
        let (first, mut carried) = match self.carried.take() {
            Some((_, c)) => (false, c),
            None => (true, vec![[0.0; 4]; area.area()]),
        };
        // To begin with it takes what is there.
        let keep = if first { 0.0 } else { strength.clamp(0.0, 1.0) };
        let dab = Dab { params, stamp: &stamp, at, area, keep };
        let mut bands = Vec::with_capacity(rows.len());
        let mut rest = &mut carried[..];
        for row in &mut rows {
            let r = tile_rect(row[0].0).translate(0, -at.1).intersect(&IRect::new(-half, -half, i32::MAX / 2, half));
            let (top, tail) = rest.split_at_mut(r.height() as usize * w);
            rest = tail;
            bands.push((row, r.y0, top));
        }
        let go = |(row, top, carried): (&mut Vec<_>, i32, &mut [Color])| dab.band(row, base, top, carried);
        if area.area() >= PARALLEL {
            bands.into_par_iter().for_each(go);
        } else {
            bands.into_iter().for_each(go);
        }
        self.put_back(rows);
        self.carried = Some((area, carried));
    }

    /// Stamps the brush's picture in its own colours.
    pub fn picture(&mut self, base: &Image, brush: &Brush, params: &StrokeParams, place: &Placement, amount: f32) {
        let Some(picture) = &brush.picture else { return };
        let (r, px) = sample_picture(picture, place);
        let r2 = r.intersect(&params.clip);
        if r2.is_empty() {
            return;
        }
        let rw = r.width() as usize;
        let mode = match params.mode {
            StrokeMode::Color | StrokeMode::Behind if params.lock_alpha => StrokeMode::Recolor,
            m => m,
        };
        let mut rows = self.rows(r2);
        let one = |(key, soft): &mut (TileKey, Option<Soft>)| {
            let soft = soft.get_or_insert_with(|| Soft::new(base.tile(*key)));
            let tr = tile_rect(*key);
            let c = tr.intersect(&r2);
            let n = c.width() as usize;
            let mut amounts = [0.0; TILE as usize];
            for y in c.y0..c.y1 {
                amounts[..n].fill(amount.clamp(0.0, 1.0));
                limit(params, c.x0, y, &mut amounts[..n]);
                let to = ((y - tr.y0) * TILE + c.x0 - tr.x0) as usize;
                let from = (y - r.y0) as usize * rw + (c.x0 - r.x0) as usize;
                for ((d, s), k) in soft.px[to..to + n].iter_mut().zip(&px[from..from + n]).zip(&amounts) {
                    let a = match params.hard {
                        true if s[3] < 0.5 || *k < 0.5 => 0.0,
                        true => 1.0,
                        false => s[3] * k,
                    };
                    if a > 0.0 {
                        let rgb = [s[0] / s[3], s[1] / s[3], s[2] / s[3]];
                        *d = match blended(brush.blend, mode, *d, rgb, a) {
                            Some(p) => p,
                            None => params.paint_f(*d, rgb, a, mode),
                        };
                    }
                }
            }
            soft.dirty = soft.dirty.union(&c.translate(-tr.x0, -tr.y0));
        };
        if r2.area() >= PARALLEL {
            rows.par_iter_mut().flatten().for_each(one);
        } else {
            rows.iter_mut().flatten().for_each(one);
        }
        self.put_back(rows);
    }

    /// Hands over the tiles that changed since the last call.
    pub fn take(&mut self) -> Vec<(TileKey, Tile)> {
        let mut dirty: Vec<_> = self.tiles.iter_mut().filter(|(_, s)| !s.dirty.is_empty()).collect();
        dirty.sort_by_key(|(k, _)| (k.1, k.0));
        dirty.into_par_iter().filter_map(|(k, s)| Some((*k, s.take()?))).collect()
    }
}

//! Brushes that cannot be described by a coverage mask: smudging, and
//! pictures used as a brush tip. Their dabs change the drawing one after the
//! other, each seeing what the one before has done.
//!
//! Tiles are kept in floating point for the length of the stroke, so that
//! hundreds of overlapping dabs do not add up rounding errors.

use super::stamp::{sample_picture, stamp, Placement};
use super::{Brush, StrokeMode, StrokeParams};
use crate::color::to_u8;
use crate::geom::IRect;
use crate::image::{tile_rect, tiles_in, Image, Tile, TileKey, TILE, TILE_LEN};
use rayon::prelude::*;
use std::collections::{BTreeSet, HashMap};

/// Premultiplied, 0..=1.
type Color = [f32; 4];

/// Rows are handed to other threads from this many pixels on.
const PARALLEL: usize = 60_000;

#[derive(Default)]
pub(super) struct Direct {
    tiles: HashMap<TileKey, Vec<Color>>,
    dirty: BTreeSet<TileKey>,
    /// Paint on the finger, for the pixels around the middle of the dab.
    carried: Option<(IRect, Vec<Color>)>,
}

#[inline]
fn mix(a: Color, b: Color, t: f32) -> Color {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn each_row<T: Send>(data: &mut [T], w: usize, f: impl Fn(usize, &mut [T]) + Sync) {
    if data.len() >= PARALLEL {
        data.par_chunks_mut(w).with_min_len(16).enumerate().for_each(|(y, row)| f(y, row));
    } else {
        data.chunks_mut(w).enumerate().for_each(|(y, row)| f(y, row));
    }
}

impl Direct {
    fn tile(&mut self, base: &Image, key: TileKey) -> &mut Vec<Color> {
        self.tiles.entry(key).or_insert_with(|| match base.tile(key) {
            Some(t) => t.px().iter().map(|p| p.map(|c| c as f32 * (1.0 / 255.0))).collect(),
            None => vec![[0.0; 4]; TILE_LEN],
        })
    }

    fn read(&mut self, base: &Image, r: IRect) -> Vec<Color> {
        let w = r.width() as usize;
        let mut out = vec![[0.0; 4]; r.area()];
        for key in tiles_in(r) {
            if !self.tiles.contains_key(&key) && base.tile(key).is_none() {
                continue;
            }
            let tr = tile_rect(key);
            let c = tr.intersect(&r);
            let n = c.width() as usize;
            let tile = self.tile(base, key);
            for y in c.y0..c.y1 {
                let s = ((y - tr.y0) * TILE + c.x0 - tr.x0) as usize;
                let d = (y - r.y0) as usize * w + (c.x0 - r.x0) as usize;
                out[d..d + n].copy_from_slice(&tile[s..s + n]);
            }
        }
        out
    }

    fn write(&mut self, base: &Image, r: IRect, px: &[Color], clip: IRect) {
        let w = r.width() as usize;
        let r2 = r.intersect(&clip);
        for key in tiles_in(r2) {
            let tr = tile_rect(key);
            let c = tr.intersect(&r2);
            let n = c.width() as usize;
            let tile = self.tile(base, key);
            for y in c.y0..c.y1 {
                let d = ((y - tr.y0) * TILE + c.x0 - tr.x0) as usize;
                let s = (y - r.y0) as usize * w + (c.x0 - r.x0) as usize;
                tile[d..d + n].copy_from_slice(&px[s..s + n]);
            }
            self.dirty.insert(key);
        }
    }

    /// How much of the pixels in one row may be changed.
    fn limit(params: &StrokeParams, r: IRect, y: usize, row: &mut [f32]) {
        if let Some(sel) = &params.selection {
            match sel.row(r.x0, r.y0 + y as i32, row.len()) {
                Some((at, part)) => {
                    row[..at].fill(0.0);
                    row[at + part.len()..].fill(0.0);
                    row[at..].iter_mut().zip(part).for_each(|(m, s)| *m *= *s as f32 * (1.0 / 255.0));
                }
                None => row.fill(0.0),
            }
        }
    }

    /// Drags the paint under the brush along. `strength` is how much of it
    /// stays on the finger from one dab to the next.
    pub fn smudge(&mut self, base: &Image, brush: &Brush, params: &StrokeParams, place: &Placement, strength: f32) {
        let (ox, oy) = (place.cx.floor() as i32, place.cy.floor() as i32);
        let local = Placement { cx: place.cx - ox as f32, cy: place.cy - oy as f32, ..*place };
        let mut s = stamp(&brush.shape.tip, &local, brush.antialias, false);
        // The same area around the middle for all dabs of the stroke.
        let half = (brush.shape.size * 0.75).ceil() as i32 + 3;
        let area = IRect::new(-half, -half, half, half);
        let w = area.width() as usize;
        let here = self.read(base, area.translate(ox, oy));
        let Some((_, carried)) = &mut self.carried else {
            self.carried = Some((area, here));
            return;
        };
        let sr = s.rect.intersect(&area);
        if sr.is_empty() {
            return;
        }
        let sw = s.rect.width() as usize;
        let on_canvas = s.rect.translate(ox, oy);
        s.data.chunks_mut(sw).enumerate().for_each(|(y, row)| Self::limit(params, on_canvas, y, row));
        let keep = strength.clamp(0.0, 1.0);
        each_row(carried, w, |y, row| {
            let from = y * w;
            row.iter_mut().zip(&here[from..from + w]).for_each(|(c, h)| *c = mix(*h, *c, keep));
        });
        let (rw, carried) = (sr.width() as usize, &*carried);
        let mut out = vec![[0.0; 4]; sr.area()];
        each_row(&mut out, rw, |y, row| {
            let y = y as i32 + sr.y0;
            let from = (y - area.y0) as usize * w + (sr.x0 - area.x0) as usize;
            let m = &s.data[(y - s.rect.y0) as usize * sw + (sr.x0 - s.rect.x0) as usize..];
            for (x, o) in row.iter_mut().enumerate() {
                let (old, new) = (here[from + x], carried[from + x]);
                let p = mix(old, new, m[x]);
                // With the transparency locked only the colour may move.
                *o = match params.lock_alpha {
                    true if p[3] > 1e-4 => p.map(|c| c / p[3] * old[3]),
                    true => old,
                    false => p,
                };
            }
        });
        self.write(base, sr.translate(ox, oy), &out, params.clip);
    }

    /// Stamps the brush's picture in its own colours.
    pub fn picture(&mut self, base: &Image, brush: &Brush, params: &StrokeParams, place: &Placement, amount: f32) {
        let Some(picture) = &brush.picture else { return };
        let (r, px) = sample_picture(picture, place);
        let r2 = r.intersect(&params.clip);
        if r2.is_empty() {
            return;
        }
        let (w, rw) = (r2.width() as usize, r.width() as usize);
        let mut out = self.read(base, r2);
        each_row(&mut out, w, |y, row| {
            let mut amounts = vec![amount.clamp(0.0, 1.0); w];
            Self::limit(params, r2, y, &mut amounts);
            let from = (y as i32 + r2.y0 - r.y0) as usize * rw + (r2.x0 - r.x0) as usize;
            for ((d, s), k) in row.iter_mut().zip(&px[from..from + w]).zip(&amounts) {
                let a = match params.hard {
                    true if s[3] < 0.5 || *k < 0.5 => 0.0,
                    true => 1.0,
                    false => s[3] * k,
                };
                if a > 0.0 {
                    let rgb = [s[0] / s[3], s[1] / s[3], s[2] / s[3]];
                    let mode = match params.mode {
                        StrokeMode::Color | StrokeMode::Behind if params.lock_alpha => StrokeMode::Recolor,
                        m => m,
                    };
                    *d = params.paint_f(*d, rgb, a, mode);
                }
            }
        });
        self.write(base, r2, &out, params.clip);
    }

    /// Hands over the tiles that changed since the last call.
    pub fn take(&mut self) -> Vec<(TileKey, Tile)> {
        let dirty: Vec<_> = std::mem::take(&mut self.dirty).into_iter().collect();
        let tiles = &self.tiles;
        dirty.into_par_iter().map(|k| (k, Tile::new(tiles[&k].iter().map(|p| p.map(to_u8)).collect()))).collect()
    }
}

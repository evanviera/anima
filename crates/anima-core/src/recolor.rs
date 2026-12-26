//! Tells the colours of a drawing apart, to take one of them away or to give it
//! another. Where two colours meet, the pixels in between are blends. These are
//! taken apart as well, so that no fringe of the old colour stays behind.

use crate::color::{to_u8, Rgb};
use crate::image::{tile_rect, Image, Look, Px, Tile, TileKey, TILE_US};
use crate::mask::Mask;
use rayon::prelude::*;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// What happens to a colour.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum To {
    Keep,
    Gone,
    Color([u8; 3]),
}

/// Blends of two colours.
#[derive(Debug)]
struct Pair {
    ends: (usize, usize),
    from: Rgb,
    way: Rgb,
    /// 1 / length².
    k: f32,
    /// This close to an end it counts as the pure colour.
    end: f32,
}

#[derive(Debug)]
pub struct Recolor {
    known: Vec<(Rgb, To)>,
    pairs: Vec<Pair>,
    tolerance: f32,
    /// Colours that are not known go as well, unless they are dark.
    only_dark: bool,
    key: u64,
}

fn rgb(c: [u8; 3]) -> Rgb {
    c.map(|v| v as f32 / 255.0)
}

fn distance(a: Rgb, b: Rgb) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn brightness(c: Rgb) -> f32 {
    c[0].max(c[1]).max(c[2])
}

impl Recolor {
    /// `known` has all colours that matter, also those that stay: a blend is
    /// always one of two known colours. `tolerance` is how far a pixel may be
    /// from them, with black and white being 1.7 apart.
    pub fn new(known: &[([u8; 3], To)], tolerance: f32) -> Recolor {
        let mut h = DefaultHasher::new();
        (known, tolerance.to_bits()).hash(&mut h);
        let key = h.finish();
        let known: Vec<(Rgb, To)> = known.iter().map(|(c, to)| (rgb(*c), *to)).collect();
        let mut pairs = Vec::new();
        for i in 0..known.len() {
            for j in i + 1..known.len() {
                let (from, to) = (known[i].0, known[j].0);
                let len = distance(from, to);
                if len > 0.0 {
                    let way = [to[0] - from[0], to[1] - from[1], to[2] - from[2]];
                    pairs.push(Pair {
                        ends: (i, j),
                        from,
                        way,
                        k: 1.0 / len.powi(2),
                        end: (tolerance * 0.5 / len).min(0.3),
                    });
                }
            }
        }
        Recolor { known, pairs, tolerance, only_dark: false, key }
    }

    /// Takes the rough lines out of a drawing: those of one colour, or if there
    /// is none everything but the dark lines.
    pub fn rough(image: &Image, color: Option<[u8; 3]>, tolerance: f32) -> Recolor {
        let found = colors_in([image], 24).into_iter().map(|f| f.color);
        let Some(rough) = color else {
            let dark = |c: [u8; 3]| brightness(rgb(c)) <= tolerance * 2.5;
            let list: Vec<_> = found.map(|c| (c, if dark(c) { To::Keep } else { To::Gone })).collect();
            let r = Recolor::new(&list, tolerance);
            return Recolor { only_dark: true, key: !r.key, ..r };
        };
        let near = |c: [u8; 3]| distance(rgb(c), rgb(rough)) <= tolerance;
        let others = found.filter(|c| *c != rough).map(|c| (c, if near(c) { To::Gone } else { To::Keep }));
        Recolor::new(&std::iter::once((rough, To::Gone)).chain(others).collect::<Vec<_>>(), tolerance)
    }

    /// The same for everything that does the same.
    pub fn key(&self) -> u64 {
        self.key
    }

    pub fn does_nothing(&self) -> bool {
        !self.only_dark && self.known.iter().all(|k| k.1 == To::Keep)
    }

    /// What becomes of a premultiplied pixel.
    pub(crate) fn px_f(&self, p: [f32; 4]) -> [f32; 4] {
        let alpha = p[3];
        if alpha <= 0.0 {
            return p;
        }
        let c = [p[0] / alpha, p[1] / alpha, p[2] / alpha].map(|v| v.min(1.0));
        // Thin paint does not know its colour that well.
        let slack = 0.9 / (alpha * 255.0);
        let mut pure = (f32::MAX, 0);
        for (i, k) in self.known.iter().enumerate() {
            let d = distance(k.0, c);
            if d < pure.0 {
                pure = (d, i);
            }
        }
        // Two colours, and how much of the second.
        let (i, j, t) = if pure.0 <= self.tolerance.min(0.05) + slack {
            (pure.1, pure.1, 0.0)
        } else {
            let mut best = (pure.0, pure.1, pure.1, 0.0);
            for p in &self.pairs {
                let v = [c[0] - p.from[0], c[1] - p.from[1], c[2] - p.from[2]];
                let t = ((v[0] * p.way[0] + v[1] * p.way[1] + v[2] * p.way[2]) * p.k).clamp(0.0, 1.0);
                let d = distance(v, p.way.map(|w| w * t));
                if d < best.0 {
                    best = (d, p.ends.0, p.ends.1, ((t - p.end) / (1.0 - 2.0 * p.end)).clamp(0.0, 1.0));
                }
            }
            if best.0 > self.tolerance + slack {
                if !self.only_dark {
                    return p;
                }
                let dark = self.tolerance * 2.5;
                let keep = 1.0 - ((brightness(c) - dark) / 0.15).clamp(0.0, 1.0);
                return p.map(|v| v * keep);
            }
            (best.1, best.2, best.3)
        };
        let (a, b) = (self.known[i], self.known[j]);
        let used = |to: To, share: f32| to == To::Keep || share == 0.0;
        if used(a.1, 1.0 - t) && used(b.1, t) {
            return p;
        }
        let mut out = [0.0; 4];
        let mut rest = c;
        for ((old, to), share) in [(a, 1.0 - t), (b, t)] {
            for (r, o) in rest.iter_mut().zip(old) {
                *r -= o * share;
            }
            let new = match to {
                To::Keep => old,
                To::Color(c) => rgb(c),
                To::Gone => continue,
            };
            for (o, n) in out.iter_mut().zip(new) {
                *o += n * share;
            }
            out[3] += share;
        }
        // Small differences, as those of a textured brush, stay.
        let full = out[3];
        for (o, r) in out.iter_mut().zip(rest) {
            *o = (*o + r * full).clamp(0.0, full);
        }
        out.map(|v| v * alpha)
    }

    pub fn px(&self, p: Px) -> Px {
        if p[3] == 0 {
            return p;
        }
        self.px_f(p.map(|c| c as f32 / 255.0)).map(to_u8)
    }

    /// Changes a pixel only by some amount.
    pub(crate) fn fade_f(&self, p: [f32; 4], amount: f32) -> [f32; 4] {
        let to = self.px_f(p);
        std::array::from_fn(|i| p[i] + (to[i] - p[i]) * amount)
    }

    /// None if nothing changes.
    pub fn tile(&self, key: TileKey, tile: &Tile, mask: Option<&Mask>) -> Option<Tile> {
        let r = tile_rect(key);
        if mask.is_some_and(|m| m.bounds().intersect(&r).is_empty()) {
            return None;
        }
        if let (Look::Solid(p), None) = (tile.look(), mask) {
            let to = self.px(p);
            return (to != p).then(|| Tile::solid(to));
        }
        let mut px = tile.px().to_vec();
        let mut changed = false;
        // Neighbours are mostly alike.
        let mut last = ([0; 4], [0; 4]);
        for (i, p) in px.iter_mut().enumerate() {
            if p[3] == 0 {
                continue;
            }
            if last.0 != *p {
                last = (*p, self.px(*p));
            }
            if last.0 == last.1 {
                continue;
            }
            let (x, y) = (r.x0 + (i % TILE_US) as i32, r.y0 + (i / TILE_US) as i32);
            match mask.map_or(255, |m| m.get(x, y)) {
                0 => continue,
                255 => *p = last.1,
                a => {
                    let mix = |a: u8, b: u8, k: f32| (a as f32 + (b as f32 - a as f32) * k + 0.5) as u8;
                    *p = std::array::from_fn(|c| mix(last.0[c], last.1[c], a as f32 / 255.0));
                }
            }
            changed = true;
        }
        changed.then(|| Tile::new(px))
    }

    /// None if nothing changes.
    pub fn image(&self, image: &Image, mask: Option<&Mask>) -> Option<Image> {
        let tiles: Vec<_> = image.tiles().collect();
        let new: Vec<_> = tiles.into_par_iter().filter_map(|(k, t)| Some((k, self.tile(k, t, mask)?))).collect();
        if new.is_empty() {
            return None;
        }
        let mut out = image.clone();
        for (k, t) in new {
            out.set_tile(k, Some(Arc::new(t)));
        }
        Some(out)
    }
}

/// A colour used in a drawing.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Found {
    pub color: [u8; 3],
    /// Of all the paint.
    pub share: f32,
}

/// Counts colours, 32 steps for each channel. Every step also remembers the
/// exact colour that most of its pixels have.
#[derive(Clone, Copy, Default)]
struct Bin {
    score: u32,
    color: [u8; 3],
    votes: u32,
}

impl Bin {
    fn add(&mut self, color: [u8; 3], n: u32) {
        self.score += n;
        self.vote(color, n);
    }
    fn vote(&mut self, color: [u8; 3], n: u32) {
        if self.color == color {
            self.votes += n;
        } else if self.votes >= n {
            self.votes -= n;
        } else {
            (self.color, self.votes) = (color, n - self.votes);
        }
    }
}

fn count(bins: &mut [Bin], tile: &Tile) {
    let px = tile.px();
    let straight = |p: Px| {
        let a = p[3] as u32;
        [p[0], p[1], p[2]].map(|c| ((c as u32 * 255 + a / 2) / a).min(255) as u8)
    };
    let mut row = [None; TILE_US];
    for line in px.chunks_exact(TILE_US) {
        let mut left = None;
        for (p, above) in line.iter().zip(&mut row) {
            // Thin paint says little about its colour.
            let c = (p[3] >= 128).then(|| straight(*p));
            if let Some(c) = c {
                let like = |o: &Option<[u8; 3]>| o.is_some_and(|o| (0..3).all(|i| o[i].abs_diff(c[i]) <= 3));
                // A colour covers some ground, a blend is only a thin edge.
                let n = if like(&left) && like(above) { 12 } else { 1 };
                let at = c.iter().fold(0, |at, v| at << 5 | (*v >> 3) as usize);
                bins[at].add(c, n);
            }
            (left, *above) = (c, c);
        }
    }
}

/// The colours that drawings are made of, the most used first and no more than
/// `limit`.
pub fn colors_in<'a>(images: impl IntoIterator<Item = &'a Image>, limit: usize) -> Vec<Found> {
    const BINS: usize = 1 << 15;
    /// Closer than this counts as the same.
    const SAME: f32 = 0.045;
    /// Less than this is no colour of its own.
    const LEAST: f32 = 0.002;
    let tiles: Vec<&Tile> = images.into_iter().flat_map(|i| i.tiles().map(|(_, t)| t.as_ref())).collect();
    let part = tiles.len().div_ceil(rayon::current_num_threads()).max(8);
    let bins = tiles
        .par_chunks(part)
        .map(|tiles| {
            let mut bins = vec![Bin::default(); BINS];
            tiles.iter().for_each(|t| count(&mut bins, t));
            bins
        })
        .reduce_with(|mut a, b| {
            for (a, b) in a.iter_mut().zip(b).filter(|(_, b)| b.score > 0) {
                a.score = a.score.saturating_add(b.score);
                a.vote(b.color, b.votes);
            }
            a
        })
        .unwrap_or_default();
    let mut bins: Vec<Bin> = bins.into_iter().filter(|b| b.score > 0).collect();
    bins.sort_by_key(|b| (std::cmp::Reverse(b.score), b.color));
    let all = bins.iter().map(|b| b.score as f32).sum::<f32>();
    let mut out: Vec<Found> = Vec::new();
    for b in bins {
        let share = b.score as f32 / all;
        if let Some(o) = out.iter_mut().find(|o| distance(rgb(o.color), rgb(b.color)) <= SAME) {
            o.share += share;
        } else if out.len() < limit * 4 {
            out.push(Found { color: b.color, share });
        }
    }
    out.retain(|f| f.share >= LEAST);
    out.sort_by(|a, b| b.share.total_cmp(&a.share));
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brush::{Path, Shape};
    use crate::geom::IRect;
    use crate::{Brush, Stroke, StrokeMode, StrokeParams};

    const CLIP: IRect = IRect { x0: 0, y0: 0, x1: 256, y1: 256 };
    const BLACK: [u8; 3] = [20, 20, 24];
    const BLUE: [u8; 3] = [80, 110, 220];
    const RED: [u8; 3] = [220, 60, 50];

    fn line(image: &Image, color: [u8; 3], a: (f32, f32), b: (f32, f32), size: f32) -> Image {
        let brush = Brush { smoothing: 0.0, ..Brush::new("b", "", Shape::round(size, 0.6, 0.1)) };
        let path =
            Path::line((0..=60).map(|i| i as f32 / 60.0).map(|t| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)));
        Stroke::replay(&path, &brush, StrokeParams::new(rgb(color), CLIP), &Arc::new(image.clone())).unwrap()
    }

    /// Blue construction under a black line, and a red one beside it.
    fn sketch() -> (Image, Image, Image) {
        let blue = line(&Image::new(), BLUE, (20.0, 100.0), (230.0, 100.0), 14.0);
        let black = |i: &Image| line(i, BLACK, (120.0, 20.0), (130.0, 230.0), 9.0);
        let red = |i: &Image| line(i, RED, (20.0, 200.0), (230.0, 210.0), 9.0);
        (black(&red(&blue)), black(&red(&Image::new())), black(&Image::new()))
    }

    fn worst(a: &Image, b: &Image) -> i32 {
        let diff = |x, y| (0..4).map(|c| (a.get(x, y)[c] as i32 - b.get(x, y)[c] as i32).abs()).max().unwrap();
        (0..256).flat_map(|y| (0..256).map(move |x| (x, y))).map(|(x, y)| diff(x, y)).max().unwrap()
    }

    #[test]
    fn finds_the_colours() {
        let (all, ..) = sketch();
        let found = colors_in([&all], 10);
        let mut colors: Vec<[u8; 3]> = found.iter().map(|f| f.color).collect();
        colors.truncate(3);
        colors.sort();
        assert_eq!(colors, [BLACK, BLUE, RED], "{found:?}");
        assert!(found.iter().skip(3).all(|f| f.share < 0.02), "{found:?}");
        assert!(colors_in([&Image::new()], 10).is_empty());
    }

    #[test]
    fn rough_lines_go_without_a_trace() {
        let (all, clean, black) = sketch();
        let r = Recolor::rough(&all, Some(BLUE), 0.15);
        let i = r.image(&all, None).unwrap();
        assert!(worst(&i, &clean) < 60, "{}", worst(&i, &clean));
        assert_eq!(i.get(40, 100)[3], 0);
        assert_eq!(i.get(124, 100), all.get(124, 100), "the line on top stays");
        assert!(r.image(&i, None).is_none(), "nothing left to do");
        // Everything but black.
        let i = Recolor::rough(&all, None, 0.15).image(&all, None).unwrap();
        assert!(worst(&i, &black) < 60, "{}", worst(&i, &black));
        assert_eq!(i.get(40, 201)[3], 0);
    }

    #[test]
    fn swaps_several_colours_at_once() {
        let (all, ..) = sketch();
        let (green, pink) = ([40, 160, 60], [250, 150, 200]);
        let r = Recolor::new(&[(BLUE, To::Color(green)), (RED, To::Color(BLUE)), (BLACK, To::Color(pink))], 0.15);
        let i = r.image(&all, None).unwrap();
        let blue = line(&Image::new(), green, (20.0, 100.0), (230.0, 100.0), 14.0);
        let red = line(&blue, BLUE, (20.0, 200.0), (230.0, 210.0), 9.0);
        let want = line(&red, pink, (120.0, 20.0), (130.0, 230.0), 9.0);
        assert!(worst(&i, &want) < 40, "{}", worst(&i, &want));
        assert!((0..256).all(|x| i.get(x, 100)[3] == all.get(x, 100)[3]), "the outline stays as it is");
    }

    #[test]
    fn only_inside_the_mask() {
        let (all, ..) = sketch();
        let r = Recolor::rough(&all, Some(BLUE), 0.15);
        let i = r.image(&all, Some(&Mask::full(IRect::new(0, 0, 60, 256)))).unwrap();
        assert_eq!(i.get(40, 100)[3], 0);
        assert_eq!(i.get(80, 100), all.get(80, 100));
        assert!(r.image(&all, Some(&Mask::full(IRect::new(0, 0, 60, 60)))).is_none());
    }

    #[test]
    fn unknown_colours_stay() {
        let r = Recolor::new(&[(BLUE, To::Gone)], 0.15);
        assert_eq!(r.px([200, 170, 140, 255]), [200, 170, 140, 255]);
        assert_eq!(r.px([80, 110, 220, 255]), [0; 4]);
        assert_eq!(r.px([40, 55, 110, 128])[3], 0, "half transparent blue");
        assert!(Recolor::new(&[(BLUE, To::Keep)], 0.15).does_nothing());
    }

    #[test]
    fn erases_only_one_colour() {
        let (all, clean, _) = sketch();
        let all = Arc::new(all);
        let brush = Brush { smoothing: 0.0, ..Brush::new("b", "", Shape::round(60.0, 1.0, 0.1)) };
        let only = Some(Arc::new(Recolor::rough(&all, Some(BLUE), 0.15)));
        let params = StrokeParams { mode: StrokeMode::Erase, only, ..StrokeParams::new([0.0; 3], CLIP) };
        let path = Path::line((0..=50).map(|i| (20.0 + i as f32 * 4.2, 100.0)));
        let i = Stroke::replay(&path, &brush, params, &all).unwrap();
        assert!(worst(&i, &clean) < 60, "{}", worst(&i, &clean));
    }
}

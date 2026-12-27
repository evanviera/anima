//! Pushing paint into place, as one would with a finger in wet clay.
//!
//! What is kept is not the paint but the way it went: for every place of the
//! paper, where the paint comes from that is there now. The drawing is made
//! anew from the original each time, so that lines stay as crisp after a
//! hundred little pushes as after one.

use crate::color::to_u8;
use crate::geom::{Affine, IRect};
use crate::image::{tile_rect, Image, TILE};
use crate::mask::Mask;
use rayon::prelude::*;
use std::collections::HashMap;

type Point = (f32, f32);

/// The way is known at every second pixel. In between it is even.
const CELL: i32 = 2;
/// So many of these places are stored together, in each direction.
const PART: i32 = 64;
const PART_LEN: usize = (PART * PART) as usize;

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
    parts: HashMap<(i32, i32), Vec<Point>>,
    changed: Option<IRect>,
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
        let old = self.read(around);
        let w = around.width();
        let was = |x: f32, y: f32| -> Point {
            let (x, y) = (x / cell - around.x0 as f32, y / cell - around.y0 as f32);
            let (ix, iy) = (x as i32, y as i32);
            let (ax, ay) = (x - ix as f32, y - iy as f32);
            let k = (iy * w + ix) as usize;
            let (a, b, c, d) = (old[k], old[k + 1], old[k + w as usize], old[k + w as usize + 1]);
            let l = |a: f32, b: f32, c: f32, d: f32| {
                let (top, low) = (a + (b - a) * ax, c + (d - c) * ax);
                top + (low - top) * ay
            };
            (l(a.0, b.0, c.0, d.0), l(a.1, b.1, c.1, d.1))
        };
        let mut new = vec![(0.0, 0.0); nodes.area()];
        let row = |(j, row): (usize, &mut [Point])| {
            for (i, d) in row.iter_mut().enumerate() {
                let (x, y) = ((nodes.x0 + i as i32) as f32 * cell, (nodes.y0 + j as i32) as f32 * cell);
                let r = ((x - at.0).powi(2) + (y - at.1).powi(2)) / (radius * radius);
                let k = if r < 1.0 { (1.0 - r) * (1.0 - r) * strength } else { 0.0 };
                let (sx, sy) = (step.0 * k, step.1 * k);
                let o = was(x - sx, y - sy);
                *d = (o.0 - sx, o.1 - sy);
            }
        };
        let wide = nodes.width() as usize;
        if nodes.area() > 20_000 {
            new.par_chunks_mut(wide).with_min_len(8).enumerate().for_each(row);
        } else {
            new.chunks_mut(wide).enumerate().for_each(row);
        }
        self.write(nodes, &new);
        let c = CELL;
        let r = IRect::new(nodes.x0 * c - c, nodes.y0 * c - c, nodes.x1 * c + c, nodes.y1 * c + c);
        self.changed = Some(self.changed.map_or(r, |o| o.union(&r)));
    }

    fn read(&self, r: IRect) -> Vec<Point> {
        let mut out = vec![(0.0, 0.0); r.area()];
        let w = r.width() as usize;
        for (key, c) in parts_in(r) {
            let Some(p) = self.parts.get(&key) else { continue };
            for y in c.y0..c.y1 {
                let s = ((y - key.1 * PART) * PART + c.x0 - key.0 * PART) as usize;
                let d = (y - r.y0) as usize * w + (c.x0 - r.x0) as usize;
                let n = c.width() as usize;
                out[d..d + n].copy_from_slice(&p[s..s + n]);
            }
        }
        out
    }

    fn write(&mut self, r: IRect, new: &[Point]) {
        let w = r.width() as usize;
        for (key, c) in parts_in(r) {
            let p = self.parts.entry(key).or_insert_with(|| vec![(0.0, 0.0); PART_LEN]);
            for y in c.y0..c.y1 {
                let d = ((y - key.1 * PART) * PART + c.x0 - key.0 * PART) as usize;
                let s = (y - r.y0) as usize * w + (c.x0 - r.x0) as usize;
                let n = c.width() as usize;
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
    /// Only what is selected changes.
    pub fn render(&self, src: &Image, out: &mut Image, area: IRect, selected: Option<&Mask>) {
        if area.is_empty() || self.is_empty() {
            return;
        }
        let area = selected.map_or(area, |m| m.bounds().intersect(&area));
        out.update_tiles(area, |key, px| {
            let r = tile_rect(key).intersect(&area);
            if r.is_empty() {
                return;
            }
            let nodes = IRect::new(
                r.x0.div_euclid(CELL) - 1,
                r.y0.div_euclid(CELL) - 1,
                r.x1.div_euclid(CELL) + 2,
                r.y1.div_euclid(CELL) + 2,
            );
            let way = self.read(nodes);
            let w = nodes.width();
            let (mut low, mut high) = ((0.0f32, 0.0f32), (0.0f32, 0.0f32));
            for d in &way {
                low = (low.0.min(d.0), low.1.min(d.1));
                high = (high.0.max(d.0), high.1.max(d.1));
            }
            let still = low == (0.0, 0.0) && high == (0.0, 0.0);
            let from = IRect::new(
                r.x0 + low.0.floor() as i32 - 2,
                r.y0 + low.1.floor() as i32 - 2,
                r.x1 + high.0.ceil() as i32 + 3,
                r.y1 + high.1.ceil() as i32 + 3,
            );
            let paint = src.read_rect(from);
            let pw = from.width();
            let empty = !still && paint.iter().all(|p| p[3] == 0);
            for y in r.y0..r.y1 {
                for x in r.x0..r.x1 {
                    let own = paint[((y - from.y0) * pw + x - from.x0) as usize];
                    let d = &mut px[((y.rem_euclid(TILE)) * TILE + x.rem_euclid(TILE)) as usize];
                    if still || empty {
                        *d = own;
                        continue;
                    }
                    // The middle of the pixel, among the known places.
                    let (fx, fy) = ((x as f32 + 0.5) / CELL as f32, (y as f32 + 0.5) / CELL as f32);
                    let (ix, iy) = (fx.floor(), fy.floor());
                    let (ax, ay) = (fx - ix, fy - iy);
                    let k = ((iy as i32 - nodes.y0) * w + ix as i32 - nodes.x0) as usize;
                    let w = w as usize;
                    let (a, b, c, e) = (way[k], way[k + 1], way[k + w], way[k + w + 1]);
                    let l = |a: f32, b: f32, c: f32, d: f32| {
                        let (top, low) = (a + (b - a) * ax, c + (d - c) * ax);
                        top + (low - top) * ay
                    };
                    let off = (l(a.0, b.0, c.0, e.0), l(a.1, b.1, c.1, e.1));
                    let new = if off.0.abs() < 0.004 && off.1.abs() < 0.004 {
                        own
                    } else {
                        let (sx, sy) = (x as f32 + off.0 - from.x0 as f32, y as f32 + off.1 - from.y0 as f32);
                        crisp(&paint, pw as usize, sx, sy)
                    };
                    *d = match selected.map_or(255, |m| m.get(x, y)) {
                        255 => new,
                        0 => own,
                        m => {
                            let m = m as f32 / 255.0;
                            std::array::from_fn(|i| (own[i] as f32 + (new[i] as f32 - own[i] as f32) * m).round() as u8)
                        }
                    };
                }
            }
        });
    }

    /// The whole drawing. None if nothing in it was touched.
    pub fn apply(&self, src: &Image, clip: IRect, selected: Option<&Mask>) -> Option<Image> {
        let area = self.bounds().intersect(&clip);
        let mut out = src.clone();
        self.render(src, &mut out, area, selected);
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

/// A colour between pixels, sharper than the mean of the nearest four.
fn crisp(px: &[[u8; 4]], w: usize, x: f32, y: f32) -> [u8; 4] {
    let (fx, fy) = (x.floor(), y.floor());
    let (ax, ay) = (x - fx, y - fy);
    let h = px.len() / w;
    let (ix, iy) = (fx as isize - 1, fy as isize - 1);
    // Between the lines, and inside of areas, all of them are the same.
    if ix >= 0 && iy >= 0 && ix as usize + 4 <= w && iy as usize + 4 <= h {
        let at = iy as usize * w + ix as usize;
        let first = u32::from_ne_bytes(px[at]);
        let same = |j: usize| px[at + j * w..at + j * w + 4].iter().all(|p| u32::from_ne_bytes(*p) == first);
        if (0..4).all(same) {
            return px[at];
        }
    }
    let weights = |t: f32| {
        let (t2, t3) = (t * t, t * t * t);
        [-0.5 * t3 + t2 - 0.5 * t, 1.5 * t3 - 2.5 * t2 + 1.0, -1.5 * t3 + 2.0 * t2 + 0.5 * t, 0.5 * t3 - 0.5 * t2]
    };
    let (wx, wy) = (weights(ax), weights(ay));
    let mut sum = [0.0f32; 4];
    // It must not be brighter than what is around it.
    let (mut low, mut high) = ([255.0f32; 4], [0.0f32; 4]);
    for (j, wy) in wy.iter().enumerate() {
        let y = (iy + j as isize).clamp(0, h as isize - 1) as usize;
        for (i, wx) in wx.iter().enumerate() {
            let x = (ix + i as isize).clamp(0, w as isize - 1) as usize;
            let p = px[y * w + x].map(|c| c as f32);
            let inner = (1..3).contains(&i) && (1..3).contains(&j);
            for c in 0..4 {
                sum[c] += p[c] * wx * wy;
                if inner {
                    (low[c], high[c]) = (low[c].min(p[c]), high[c].max(p[c]));
                }
            }
        }
    }
    let mut out: [u8; 4] = std::array::from_fn(|c| to_u8(sum[c].clamp(low[c], high[c]) / 255.0));
    for c in 0..3 {
        out[c] = out[c].min(out[3]);
    }
    out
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

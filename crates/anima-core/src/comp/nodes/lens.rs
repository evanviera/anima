//! Blurs, and what a lens does to a picture.

use super::color::{from_linear, luma, to_linear};
use super::Ctx;
use crate::geom::{Affine, IRect};
use crate::pic::{self, blend_at, blur_reach, sample, warp, Pic, CLEAR};
use rayon::prelude::*;

/// Furthest corner of a rectangle from a point.
fn furthest(r: IRect, p: (f32, f32)) -> f32 {
    let dx = (r.x0 as f32 - p.0).abs().max((r.x1 as f32 - p.0).abs());
    let dy = (r.y0 as f32 - p.1).abs().max((r.y1 as f32 - p.1).abs());
    dx.hypot(dy)
}

pub fn blur_needs(c: &Ctx) -> IRect {
    let size = c.px("size");
    match c.choice("type") {
        0 => c.rect.inflate(blur_reach(size / 2.0)),
        1 => {
            let (dx, dy) = c.direction("angle");
            let more = |d: f32| (d * size).abs().ceil() as i32 / 2 + 3;
            let (x, y) = (more(dx), more(dy));
            let r = c.rect;
            IRect::new(r.x0 - x, r.y0 - y, r.x1 + x, r.y1 + y)
        }
        _ => {
            let k = zoom_per_pixel(c) / 2.0;
            c.rect.inflate((furthest(c.rect, c.point("x", "y")) * k).min(1e6) as i32 + 3)
        }
    }
}

/// Length of the zoom blur for every pixel away from its centre.
fn zoom_per_pixel(c: &Ctx) -> f32 {
    let (w, h) = c.frame_size();
    (c.px("size") / (w.hypot(h) / 2.0)).min(1.8)
}

pub fn blur(c: &Ctx, src: &Pic) -> Pic {
    let size = c.px("size");
    if size < 0.1 {
        return src.cropped(c.rect);
    }
    match c.choice("type") {
        0 => pic::blur(src, size / 2.0, size / 2.0).cropped(c.rect),
        1 => {
            let (dx, dy) = c.direction("angle");
            along(src, c.rect, size, |x, y, t| (x + dx * size * t, y + dy * size * t))
        }
        _ => {
            let (cx, cy) = c.point("x", "y");
            let k = zoom_per_pixel(c);
            let longest = furthest(src.rect, (cx, cy)) * k;
            along(src, c.rect, longest, |x, y, t| {
                let s = (k * t).exp();
                (cx + (x - cx) * s, cy + (y - cy) * s)
            })
        }
    }
}

/// Averages along a path; `place` gives the point for t from -0.5 to 0.5.
/// First few steps close together, then a few of those far apart: a hundred
/// samples for the price of twenty.
fn along(src: &Pic, rect: IRect, length: f32, place: impl Fn(f32, f32, f32) -> (f32, f32) + Sync) -> Pic {
    let n = length.ceil().clamp(2.0, 900.0);
    let near = n.sqrt().ceil() as i32;
    let far = (n / near as f32).ceil() as i32;
    let pass = |src: &Pic, rect: IRect, count: i32, step: f32| {
        Pic::from_fn(rect, |x, y| {
            let mut sum = CLEAR;
            for i in 0..count {
                let t = (i as f32 - (count - 1) as f32 / 2.0) * step;
                let (sx, sy) = place(x as f32 + 0.5, y as f32 + 0.5, t);
                let p = blend_at(src, sx, sy);
                (0..4).for_each(|c| sum[c] += p[c]);
            }
            sum.map(|v| v / count as f32)
        })
    };
    let step = 1.0 / (near * far) as f32;
    let first = pass(src, src.rect, near, step);
    pass(&first, rect, far, step * near as f32)
}

/// How far the disc reaches to the left and right in each of its rows, and
/// how much the row counts.
fn disc(radius: f32, blades: usize, turn: f32) -> Vec<(i32, f32, f32, f32)> {
    let n = radius.ceil() as i32;
    let mut rows = Vec::new();
    for dy in -n..=n {
        let y = dy as f32;
        let (left, right) = if blades == 0 {
            let y = y.abs().min(radius);
            let half = (radius * radius - y * y).max(0.0).sqrt();
            (half, half)
        } else {
            let corner = |i: usize| {
                let a = turn + i as f32 * std::f32::consts::TAU / blades as f32;
                (radius * a.cos(), radius * a.sin())
            };
            let (mut lo, mut hi) = (f32::MAX, f32::MIN);
            for i in 0..blades {
                let (a, b) = (corner(i), corner((i + 1) % blades));
                if (a.1 <= y) != (b.1 <= y) {
                    let x = a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0);
                    (lo, hi) = (lo.min(x), hi.max(x));
                }
            }
            if lo > hi {
                continue;
            }
            (-lo, hi)
        };
        let weight = (radius + 0.5 - y.abs()).clamp(0.0, 1.0);
        rows.push((dy, left, right, weight));
    }
    rows
}

/// Light, weight and opacity.
struct Lit {
    rect: IRect,
    px: Vec<[f32; 5]>,
}

impl Lit {
    fn half(&self) -> Lit {
        let r = self.rect;
        let rect =
            IRect::new(r.x0.div_euclid(2), r.y0.div_euclid(2), (r.x1 + 1).div_euclid(2), (r.y1 + 1).div_euclid(2));
        let (w, from) = (rect.width() as usize, r.width() as usize);
        let mut px = vec![[0f32; 5]; w * rect.height() as usize];
        px.par_chunks_mut(w.max(1)).enumerate().for_each(|(row, out)| {
            let y = (rect.y0 + row as i32) * 2;
            for (i, o) in out.iter_mut().enumerate() {
                let x = (rect.x0 + i as i32) * 2;
                for (x, y) in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)] {
                    if r.contains(x, y) {
                        let p = &self.px[(y - r.y0) as usize * from + (x - r.x0) as usize];
                        (0..5).for_each(|c| o[c] += p[c] * 0.25);
                    }
                }
            }
        });
        Lit { rect, px }
    }
}

pub fn lens_blur(c: &Ctx, src: &Pic) -> Pic {
    let radius = c.px("size") / 2.0;
    if radius < 0.3 {
        return src.cropped(c.rect);
    }
    let blades = [0, 6, 5][c.choice("shape").min(2)];
    let boost = c.part("lights") * 12.0;
    // Light adds up in linear light, not in the numbers of the picture. Lights
    // are counted several times so that they show as discs.
    let mut lit = Lit { rect: src.rect, px: vec![[0.0; 5]; src.px.len()] };
    lit.px.par_iter_mut().zip(&src.px).filter(|(_, p)| p[3] > 0.0).for_each(|(l, p)| {
        let v = pic::straight(*p).map(to_linear);
        let k = p[3] * (1.0 + boost * luma(v).powi(3));
        *l = [v[0] * k, v[1] * k, v[2] * k, k, p[3]];
    });
    // Large discs are worked out at half the size, and again.
    let (mut r, mut k) = (radius, 1.0f32);
    while r > 14.0 {
        lit = lit.half();
        (r, k) = (r / 2.0, k * 2.0);
    }
    let rows = disc(r, blades, c.number("turn").to_radians());

    // Running sums make each row of the disc cost the same however wide it is.
    let s = lit.rect;
    let w = s.width() as usize;
    let mut sums = vec![[0f64; 5]; (w + 1) * s.height() as usize];
    sums.par_chunks_mut(w + 1).zip(lit.px.par_chunks(w.max(1))).for_each(|(row, line)| {
        let mut sum = [0f64; 5];
        for (p, at) in line.iter().zip(&mut row[1..]) {
            (0..5).for_each(|c| sum[c] += p[c] as f64);
            *at = sum;
        }
    });
    let rect = if k == 1.0 {
        c.rect
    } else {
        let d = |v: i32, up: i32| (v as f32 / k).floor() as i32 + up;
        IRect::new(d(c.rect.x0, -3), d(c.rect.y0, -3), d(c.rect.x1, 4), d(c.rect.y1, 4))
    };
    let total: f32 = rows.iter().map(|r| r.3 * (r.1 + r.2 + 1.0)).sum();
    let mut out = Pic::new(rect);
    out.rows(|y, row| {
        let mut acc = vec![[0f32; 5]; row.len()];
        for &(dy, left, right, weight) in &rows {
            let from = y + dy;
            if from < s.y0 || from >= s.y1 || weight <= 0.0 {
                continue;
            }
            let line = &sums[(from - s.y0) as usize * (w + 1)..][..w + 1];
            let at = |x: f32| -> [f64; 5] {
                let x = x.clamp(0.0, w as f32);
                let i = (x as usize).min(w.saturating_sub(1));
                let t = (x - i as f32) as f64;
                std::array::from_fn(|c| line[i][c] + (line[(i + 1).min(w)][c] - line[i][c]) * t)
            };
            for (i, a) in acc.iter_mut().enumerate() {
                let x = (rect.x0 - s.x0) as f32 + i as f32;
                let (lo, hi) = (at(x - left), at(x + 1.0 + right));
                (0..5).for_each(|c| a[c] += (hi[c] - lo[c]) as f32 * weight);
            }
        }
        for (p, a) in row.iter_mut().zip(&acc) {
            if a[3] > 1e-6 {
                let alpha = (a[4] / total).min(1.0);
                let v = [a[0], a[1], a[2]].map(|v| from_linear((v / a[3]).clamp(0.0, 1.0)));
                *p = pic::with_alpha(v, alpha);
            }
        }
    });
    if k == 1.0 {
        out
    } else {
        warp(&out, &Affine::scale(k, k), c.rect)
    }
}

/// How much further out a pixel looks for its colour, at distance `r` from
/// the middle (1 is the corner).
fn bent(c: &Ctx, r: f32) -> f32 {
    1.0 + 0.35 * c.part("bend") * r * r
}

pub fn lens_needs(c: &Ctx) -> IRect {
    let (w, h) = c.frame_size();
    let half = w.hypot(h) / 2.0;
    let far = furthest(c.rect, (w / 2.0, h / 2.0));
    let r = far / half;
    c.rect.inflate((far * (bent(c, r) - 1.0).max(0.0) + c.px("fringe") * r * r).min(1e6) as i32 + 3)
}

pub fn lens(c: &Ctx, src: &Pic) -> Pic {
    let (w, h) = c.frame_size();
    let (cx, cy) = (w / 2.0, h / 2.0);
    let half = w.hypot(h) / 2.0;
    let fringe = c.px("fringe") / half;
    let bend = c.number("bend") != 0.0;
    let mut out = if bend || fringe > 0.0 {
        Pic::from_fn(c.rect, |x, y| {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let r = dx.hypot(dy) / half;
            let k = bent(c, r);
            let at = |k: f32| sample(src, cx + dx * k, cy + dy * k);
            let mid = at(k);
            if fringe <= 0.0 {
                return mid;
            }
            // Red a little larger, blue a little smaller than the rest.
            let (red, blue) = (at(k - fringe * r), at(k + fringe * r));
            [red[0], mid[1], blue[2], red[3].max(mid[3]).max(blue[3])]
        })
    } else {
        src.cropped(c.rect)
    };
    let dark = c.part("dark");
    if dark > 0.0 {
        let (open, soft) = (c.part("open"), c.part("soft"));
        out.rows(|y, row| {
            for (i, p) in row.iter_mut().enumerate() {
                let (dx, dy) = ((c.rect.x0 + i as i32) as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let t = ((dx.hypot(dy) / half - open) / soft + 0.5).clamp(0.0, 1.0);
                let k = 1.0 - dark * t * t * (3.0 - 2.0 * t);
                *p = [p[0] * k, p[1] * k, p[2] * k, p[3]];
            }
        });
    }
    out
}

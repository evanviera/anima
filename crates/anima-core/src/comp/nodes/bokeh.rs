//! Out of focus: every point of light turns into a disc, or whatever shape the
//! opening of the lens has.

use super::color::{from_linear, luma, to_linear};
use super::Ctx;
use crate::geom::{Affine, IRect};
use crate::pic::{self, warp, Pic};
use rayon::prelude::*;
use std::f32::consts::{PI, TAU};

/// The shape of the opening.
pub struct Iris {
    /// Its place in the list of shapes.
    pub shape: usize,
    /// In radians.
    pub turn: f32,
    /// From straight blades at 0 to a circle at 1.
    pub round: f32,
    /// Height as part of the width.
    pub stretch: f32,
    /// How much brighter the discs are along their edge.
    pub rim: f32,
}

/// A part of a row of the disc: which row, how far it goes to the left and to
/// the right, and how much it counts.
type Span = (i32, f32, f32, f32);

impl Iris {
    pub fn simple(shape: usize) -> Iris {
        Iris { shape, turn: 0.0, round: 0.0, stretch: 1.0, rim: 0.0 }
    }

    /// Half the width and half the height. Neither is more than `radius`.
    fn half(&self, radius: f32) -> (f32, f32) {
        (radius / self.stretch.max(1.0), radius * self.stretch.min(1.0))
    }

    fn spans(&self, radius: f32) -> Vec<Span> {
        let mut out = self.filled(radius, 1.0);
        if self.shape == 5 {
            out.extend(self.filled(radius * 0.6, -1.0));
        }
        if self.rim > 0.0 {
            // The outermost part counts several times.
            let k = 3.0 * self.rim;
            out.extend(self.filled(radius, k));
            out.extend(self.filled(radius * 0.84, -k));
        }
        out
    }

    /// The whole shape, without a hole.
    fn filled(&self, radius: f32, weight: f32) -> Vec<Span> {
        let (rx, ry) = self.half(radius);
        let blades = [0, 6, 5, 7, 8].get(self.shape).copied();
        if matches!(blades, Some(0)) || self.shape == 5 {
            let n = ry.ceil() as i32;
            return (-n..=n)
                .map(|dy| {
                    let y = (dy as f32).abs().min(ry) / ry.max(1e-6);
                    let half = rx * (1.0 - y * y).max(0.0).sqrt();
                    (dy, half, half, weight * (ry + 0.5 - (dy as f32).abs()).clamp(0.0, 1.0))
                })
                .collect();
        }
        // All others as a line around them. A pixel collects what is around it,
        // which turns the shape upside down: hearts and stars are drawn so.
        let turned = |(x, y): (f32, f32)| {
            let (s, c) = self.turn.sin_cos();
            ((x * c - y * s) * rx, (x * s + y * c) * ry)
        };
        let line: Vec<(f32, f32)> = match (blades, self.shape) {
            (Some(n), _) => {
                const STEPS: usize = 8;
                let step = TAU / n as f32;
                let at = |a: f32| (a.cos(), a.sin());
                (0..n * STEPS)
                    .map(|i| {
                        let (blade, t) = ((i / STEPS) as f32 * step, (i % STEPS) as f32 / STEPS as f32);
                        let (a, b, arc) = (at(blade), at(blade + step), at(blade + step * t));
                        let flat = (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t);
                        (flat.0 + (arc.0 - flat.0) * self.round, flat.1 + (arc.1 - flat.1) * self.round)
                    })
                    .map(turned)
                    .collect()
            }
            (_, 6) => (0..64)
                .map(|i| {
                    let t = i as f32 / 64.0 * TAU;
                    let y = 13.0 * t.cos() - 5.0 * (2.0 * t).cos() - 2.0 * (3.0 * t).cos() - (4.0 * t).cos();
                    (t.sin().powi(3) * 16.0 / 17.0, (y + 2.5) / 17.0)
                })
                .map(turned)
                .collect(),
            _ => (0..10)
                .map(|i| {
                    let (a, r) = (i as f32 * PI / 5.0 + PI / 2.0, if i % 2 == 0 { 1.0 } else { 0.45 });
                    (r * a.cos(), r * a.sin())
                })
                .map(turned)
                .collect(),
        };
        let (top, bottom) = line.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
        let mut out = Vec::new();
        for dy in top.floor() as i32..=bottom.ceil() as i32 {
            let y = dy as f32;
            let part = ((y + 0.5).min(bottom) - (y - 0.5).max(top)).clamp(0.0, 1.0);
            // Right at the ends there is no width to be found.
            let y = y.clamp(top + 0.01, (bottom - 0.01).max(top + 0.01));
            let mut cuts: Vec<f32> = (0..line.len())
                .filter_map(|i| {
                    let (a, b) = (line[i], line[(i + 1) % line.len()]);
                    ((a.1 <= y) != (b.1 <= y)).then_some(a.0 + (y - a.1) / (b.1 - a.1) * (b.0 - a.0))
                })
                .collect();
            cuts.sort_by(f32::total_cmp);
            out.extend(cuts.chunks_exact(2).map(|c| (dy, -c[0], c[1], weight * part)));
        }
        out
    }
}

/// Light and how much it counts, then opacity and how much that counts.
type Sum = [f32; 6];

struct Lit {
    rect: IRect,
    px: Vec<Sum>,
}

impl Lit {
    /// `lights` makes bright pixels stand out: they are counted several times so
    /// that they show as discs. Light adds up in linear light, not in the
    /// numbers of the picture.
    fn new(src: &Pic, lights: f32) -> Lit {
        let boost = lights * 12.0;
        let px = src.px.par_iter().map(|p| {
            let v = pic::light(*p).map(to_linear);
            let k = p[3] * (1.0 + boost * luma(v).min(1.0).powi(3));
            [v[0] * k, v[1] * k, v[2] * k, k, p[3], 1.0]
        });
        Lit { rect: src.rect, px: px.collect() }
    }

    /// At half the size, with as much of every pixel as `part` says.
    fn half(&self, part: impl Fn(usize) -> f32 + Sync) -> Lit {
        let r = self.rect;
        let rect =
            IRect::new(r.x0.div_euclid(2), r.y0.div_euclid(2), (r.x1 + 1).div_euclid(2), (r.y1 + 1).div_euclid(2));
        let (w, from) = (rect.width() as usize, r.width() as usize);
        let mut px = vec![[0f32; 6]; w * rect.height() as usize];
        px.par_chunks_mut(w.max(1)).enumerate().for_each(|(row, out)| {
            let y = (rect.y0 + row as i32) * 2;
            for (i, o) in out.iter_mut().enumerate() {
                let x = (rect.x0 + i as i32) * 2;
                for (x, y) in [(x, y), (x + 1, y), (x, y + 1), (x + 1, y + 1)] {
                    if r.contains(x, y) {
                        let at = (y - r.y0) as usize * from + (x - r.x0) as usize;
                        let k = part(at) * 0.25;
                        (0..6).for_each(|c| o[c] += self.px[at][c] * k);
                    }
                }
            }
        });
        Lit { rect, px }
    }

    /// Turns every pixel into a disc. The result is smaller than the picture by
    /// the number that comes with it, since large discs need no more. `part`
    /// says how much of a pixel is taken, and `sums` is memory to work in.
    fn discs(
        &self,
        part: impl Fn(usize) -> f32 + Sync,
        iris: &Iris,
        radius: f32,
        rect: IRect,
        sums: &mut Vec<[f64; 6]>,
    ) -> (Lit, f32) {
        let mut small: Option<Lit> = None;
        let (mut r, mut k) = (radius, 1.0f32);
        while r > 14.0 {
            small = Some(match &small {
                None => self.half(&part),
                Some(l) => l.half(|_| 1.0),
            });
            (r, k) = (r / 2.0, k * 2.0);
        }
        let whole = small.is_none();
        let lit = small.as_ref().unwrap_or(self);
        let rows = iris.spans(r);

        // Running sums make each row of the disc cost the same however wide it is.
        let s = lit.rect;
        let w = s.width() as usize;
        sums.resize((w + 1) * s.height() as usize, [0.0; 6]);
        sums.par_chunks_mut(w + 1).zip(lit.px.par_chunks(w.max(1))).enumerate().for_each(|(y, (row, line))| {
            let mut sum = [0f64; 6];
            row[0] = sum;
            for (x, (p, at)) in line.iter().zip(&mut row[1..]).enumerate() {
                let k = if whole { part(y * w + x) } else { 1.0 };
                (0..6).for_each(|c| sum[c] += (p[c] * k) as f64);
                *at = sum;
            }
        });
        let area = if k == 1.0 {
            rect
        } else {
            let d = |v: i32, up: i32| (v as f32 / k).floor() as i32 + up;
            IRect::new(d(rect.x0, -3), d(rect.y0, -3), d(rect.x1, 4), d(rect.y1, 4))
        };
        let total: f32 = rows.iter().map(|r| r.3 * (r.1 + r.2 + 1.0)).sum();
        let wide = area.width() as usize;
        let mut px = vec![[0f32; 6]; wide * area.height() as usize];
        px.par_chunks_mut(wide.max(1)).enumerate().for_each(|(row, acc)| {
            for &(dy, left, right, weight) in &rows {
                let from = area.y0 + row as i32 + dy;
                if from < s.y0 || from >= s.y1 || weight == 0.0 {
                    continue;
                }
                let line = &sums[(from - s.y0) as usize * (w + 1)..][..w + 1];
                let at = |x: f32| -> [f64; 6] {
                    let x = x.clamp(0.0, w as f32);
                    let i = (x as usize).min(w.saturating_sub(1));
                    let t = (x - i as f32) as f64;
                    std::array::from_fn(|c| line[i][c] + (line[(i + 1).min(w)][c] - line[i][c]) * t)
                };
                let weight = weight / total;
                for (i, a) in acc.iter_mut().enumerate() {
                    let x = (area.x0 - s.x0) as f32 + i as f32;
                    let (lo, hi) = (at(x - left), at(x + 1.0 + right));
                    (0..6).for_each(|c| a[c] += (hi[c] - lo[c]) as f32 * weight);
                }
            }
        });
        (Lit { rect: area, px }, k)
    }
}

/// What a sum of light looks like.
fn seen(a: &Sum, alpha: f32) -> [f32; 4] {
    if a[3] <= 1e-6 {
        return pic::CLEAR;
    }
    let v = [a[0], a[1], a[2]].map(|v| from_linear((v / a[3]).max(0.0)));
    pic::with_alpha(v, alpha.clamp(0.0, 1.0))
}

/// Turns every pixel into a disc. `lights` makes bright ones stand out.
pub fn spread(src: &Pic, iris: &Iris, radius: f32, lights: f32, rect: IRect) -> Pic {
    if radius < 0.3 || src.rect.is_empty() {
        return src.cropped(rect);
    }
    let (lit, k) = Lit::new(src, lights).discs(|_| 1.0, iris, radius, rect, &mut Vec::new());
    let px = lit.px.par_iter().map(|a| seen(a, a[4])).collect();
    let out = Pic { rect: lit.rect, px };
    if k == 1.0 {
        out
    } else {
        warp(&out, &Affine::scale(k, k), rect)
    }
}

pub fn lens_blur(c: &Ctx, src: &Pic) -> Pic {
    let iris = Iris {
        shape: c.choice("shape"),
        turn: c.number("turn").to_radians(),
        round: c.part("round"),
        stretch: c.part("stretch"),
        rim: c.part("rim"),
    };
    spread(src, &iris, c.px("size") / 2.0, c.part("lights"), c.rect)
}

/// How far out of focus each place of `area` is, up to 1. Below zero for what is
/// nearer than what is sharp.
fn away(c: &Ctx, depth: Option<&Pic>, area: IRect) -> Vec<f32> {
    let (cx, cy) = c.point("x", "y");
    let (dx, dy) = c.direction("turn");
    let h = c.frame_size().1;
    let (kind, focus, sharp, fall) = (c.choice("type"), c.part("focus"), c.part("sharp") / 2.0, c.part("fall"));
    let at = |x: i32, y: i32| {
        let (px, py) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
        let far = match (kind, depth) {
            (0, _) => (py * dx - px * dy).abs() / h,
            (1, _) => px.hypot(py) / h,
            (_, Some(d)) => focus - depth_at(d, x, y),
            _ => 0.0,
        };
        let t = ((far.abs() - sharp) / fall).clamp(0.0, 1.0);
        t * t * (3.0 - 2.0 * t) * far.signum()
    };
    let wide = area.width().max(1) as usize;
    let mut out = vec![0f32; wide * area.height() as usize];
    out.par_chunks_mut(wide).enumerate().for_each(|(y, row)| {
        row.iter_mut().enumerate().for_each(|(x, v)| *v = at(area.x0 + x as i32, area.y0 + y as i32));
    });
    out
}

/// Brightness of the depth picture. Where there is nothing it is as far away as
/// black. The smooth edge between near and far would be a distance where there
/// is nothing: it goes with what is near.
fn depth_at(d: &Pic, x: i32, y: i32) -> f32 {
    let at = |x, y| {
        let p = d.at(x, y);
        luma([p[0], p[1], p[2]])
    };
    let v = at(x, y);
    let (mut low, mut high) = (v, v);
    for (x, y) in (y - 1..y + 2).flat_map(|y| (x - 1..x + 2).map(move |x| (x, y))) {
        let v = at(x, y);
        (low, high) = (low.min(v), high.max(v));
    }
    if v > low + 0.004 {
        high
    } else {
        v
    }
}

/// Sizes that are worked out, as parts of the largest. What lies between is
/// mixed from the two next to it.
const SIZES: [f32; 6] = [0.0, 0.12, 0.26, 0.46, 0.7, 1.0];

/// How much of something this far out of focus has size number `i` or a larger one.
fn at_least(i: usize, away: f32) -> f32 {
    match i {
        0 => 1.0,
        6.. => 0.0,
        _ => ((away - SIZES[i - 1]) / (SIZES[i] - SIZES[i - 1])).clamp(0.0, 1.0),
    }
}

pub fn focus(c: &Ctx, src: &Pic, depth: Option<&Pic>) -> Pic {
    let radius = c.px("size") / 2.0;
    if radius < 0.3 || c.rect.is_empty() {
        return src.cropped(c.rect);
    }
    let src = src.cropped(c.rect.inflate(radius.ceil() as i32 + 2));
    let away = away(c, depth, src.rect);
    let iris = Iris::simple(c.choice("shape"));
    let wide = src.width();
    let (left, top) = ((c.rect.x0 - src.rect.x0) as usize, (c.rect.y0 - src.rect.y0) as usize);
    let (w, h) = (c.rect.width() as usize, c.rect.height() as usize);
    // Place in `src` of the first pixel of a row that is asked for.
    let first = |row: usize| (row + top) * wide + left;
    let light = Lit::new(&src, c.part("lights"));
    let mut memory = Vec::new();
    let mut add = |sum: &mut Vec<Sum>, i: usize, part: &(dyn Fn(usize) -> f32 + Sync)| {
        let (lit, k) = light.discs(part, &iris, radius * SIZES[i], c.rect, &mut memory);
        let from = lit.rect;
        let fw = from.width() as usize;
        sum.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
            if k == 1.0 {
                let from = &lit.px[row * fw..][..w];
                line.iter_mut().zip(from).for_each(|(a, b)| (0..6).for_each(|c| a[c] += b[c]));
                return;
            }
            let place = |v: i32, zero: i32| {
                let v = (v as f32 + 0.5) / k - 0.5 - zero as f32;
                (v as usize, v.fract())
            };
            let (y, ty) = place(c.rect.y0 + row as i32, from.y0);
            for (i, a) in line.iter_mut().enumerate() {
                let (x, tx) = place(c.rect.x0 + i as i32, from.x0);
                let at = y * fw + x;
                let (p, q, r, s) = (&lit.px[at], &lit.px[at + 1], &lit.px[at + fw], &lit.px[at + fw + 1]);
                for c in 0..6 {
                    let (t, b) = (p[c] + (q[c] - p[c]) * tx, r[c] + (s[c] - r[c]) * tx);
                    a[c] += t + (b - t) * ty;
                }
            }
        });
    };

    // From sharp to blurred. What is sharper than a place spreads over it as far
    // as its own blur goes. What is more blurred lies behind and goes no further
    // than the blur of the place itself, or sharp things would have a halo.
    let mut out = src.cropped(c.rect);
    let mut last = out.clone();
    let back = |at: usize| away[at] >= 0.0;
    let mut sharper = vec![[0f32; 6]; w * h];
    sharper.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
        for (x, a) in line.iter_mut().enumerate() {
            let at = first(row) + x;
            let k = if back(at) { 1.0 - at_least(1, away[at]) } else { 0.0 };
            *a = light.px[at].map(|v| v * k);
        }
    });
    let mut sum = vec![[0f32; 6]; w * h];
    for i in 1..SIZES.len() {
        sum.par_chunks_mut(w).zip(sharper.par_chunks(w)).for_each(|(a, b)| a.copy_from_slice(b));
        add(&mut sum, i, &|at| if back(at) { at_least(i, away[at]) } else { 0.0 });
        let next = Pic { rect: c.rect, px: sum.par_iter().map(|a| seen(a, a[4] / a[5].max(1e-6))).collect() };
        out.px.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
            for (x, p) in line.iter_mut().enumerate() {
                let (k, at) = (away[first(row) + x], row * w + x);
                if k > SIZES[i - 1] {
                    *p = pic::mix(last.px[at], next.px[at], at_least(i, k));
                }
            }
        });
        last = next;
        if i + 1 < SIZES.len() {
            add(&mut sharper, i, &|at| if back(at) { at_least(i, away[at]) - at_least(i + 1, away[at]) } else { 0.0 });
        }
    }
    let nearest = away.par_iter().copied().reduce(|| 0.0, f32::min);
    if nearest >= 0.0 {
        return out;
    }

    // What is nearer lies over everything with its whole blur. Through its soft
    // edge comes what is around it.
    let size = (1..SIZES.len()).find(|i| SIZES[*i] >= -nearest).unwrap_or(SIZES.len() - 1);
    sum.par_iter_mut().for_each(|a| *a = [0.0; 6]);
    add(&mut sum, size, &|at| back(at) as u8 as f32);
    let mut near = vec![[0f32; 6]; w * h];
    for i in 1..SIZES.len() {
        add(&mut near, i, &|at| {
            let k = -away[at];
            // The little that is hardly out of focus goes with the smallest size.
            let from = if i == 1 { (k > 0.0) as u8 as f32 } else { at_least(i, k) };
            from - at_least(i + 1, k)
        });
    }
    out.px.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
        for (x, p) in line.iter_mut().enumerate() {
            let (a, behind) = (&near[row * w + x], &sum[row * w + x]);
            let over = a[5].clamp(0.0, 1.0);
            // Deep inside it nothing is known of what lies behind.
            let mut rest = 1.0 - over;
            if !back(first(row) + x) {
                *p = seen(behind, behind[4] / behind[5].max(1e-6));
                rest *= (behind[5] * 8.0).clamp(0.0, 1.0);
            }
            if over > 0.0 {
                *p = pic::mix(*p, seen(a, a[4] / a[5]), over / (over + rest));
            }
        }
    });
    out
}

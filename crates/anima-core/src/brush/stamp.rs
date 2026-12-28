//! Rasterises a single brush dab into a coverage buffer.

use super::tip::{Picture, TipBitmap};
use super::Tip;
use crate::geom::IRect;
use rayon::prelude::*;
use std::f32::consts::TAU;

/// Exact placement of a dab.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Placement {
    pub cx: f32,
    pub cy: f32,
    pub size: f32,
    /// Radians, clockwise on screen (y down).
    pub angle: f32,
    pub roundness: f32,
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Placement {
    /// The whole pixel it is at, and the rest. Larger dabs snap to steps too
    /// small to see, so that stamps get used again.
    pub fn split(&self) -> ((i32, i32), Placement) {
        let mut p = *self;
        let (ox, oy) = (p.cx.floor(), p.cy.floor());
        p.cx -= ox;
        p.cy -= oy;
        if p.is_large() {
            p.cx = (p.cx * 4.0).round() / 4.0;
            p.cy = (p.cy * 4.0).round() / 4.0;
            p.size = (p.size * 8.0).round() / 8.0;
            p.angle = (p.angle.rem_euclid(TAU) * 180.0).round() / 180.0;
            p.roundness = (p.roundness * 100.0).round() / 100.0;
        }
        ((ox as i32, oy as i32), p)
    }

    /// Whether it is worth keeping the stamp.
    pub fn is_large(&self) -> bool {
        self.size >= 12.0
    }

    /// The same only for stamps that are the same.
    pub fn key(&self) -> [u32; 6] {
        let [x, y, size, angle, round] = [self.cx, self.cy, self.size, self.angle, self.roundness].map(f32::to_bits);
        [x, y, size, angle, round, self.flip_x as u32 | (self.flip_y as u32) << 1]
    }
}

pub(crate) struct Stamp {
    /// Pixel bounds relative to the placement origin.
    pub rect: IRect,
    pub data: Vec<f32>,
}

pub(crate) fn stamp(tip: &Tip, p: &Placement, antialias: bool, noise: bool) -> Stamp {
    let mut p = *p;
    let size = p.size.max(if antialias { 0.1 } else { 1.0 });
    p.size = size;
    if !antialias {
        // Odd sizes centre on a pixel, even sizes on a corner, so a fixed
        // brush always produces the exact same pixel pattern.
        p.size = size.round();
        let half = if p.size as i32 % 2 == 1 { 0.5 } else { 0.0 };
        p.cx = (p.cx - half).round() + half;
        p.cy = (p.cy - half).round() + half;
    }
    let mut s = match tip {
        Tip::Round { hardness } => round(&p, *hardness, antialias),
        Tip::Sampled(t) => sampled(&p, t),
    };
    if !antialias {
        // Faint tips, and small ones of fine lines, still leave something.
        let cut = 0.5 * s.data.iter().fold(0.0, |a: f32, v| a.max(*v)).min(1.0);
        s.data.iter_mut().for_each(|v| *v = if *v >= cut && *v > 0.0 { 1.0 } else { 0.0 });
    } else if noise {
        let w = s.rect.width().max(1);
        for (i, v) in s.data.iter_mut().enumerate() {
            let (x, y) = (s.rect.x0 + i as i32 % w, s.rect.y0 + i as i32 / w);
            *v = (*v + (hash(x, y) - 0.5) * 4.0 * *v * (1.0 - *v)).clamp(0.0, 1.0);
        }
    }
    s
}

fn hash(x: i32, y: i32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B1) ^ (y as u32).wrapping_mul(0x85EB_CA77);
    h = (h ^ (h >> 15)).wrapping_mul(0x2C1B_3C6D);
    (h ^ (h >> 13)) as f32 / u32::MAX as f32
}

/// Runs `row(y, pixels)` over the stamp, in parallel for big dabs.
fn fill_rows(rect: IRect, row: impl Fn(i32, &mut [f32]) + Sync) -> Stamp {
    let w = rect.width() as usize;
    let mut data = vec![0f32; rect.area()];
    if w > 0 {
        if data.len() > 40_000 {
            data.par_chunks_mut(w).with_min_len(16).enumerate().for_each(|(i, r)| row(rect.y0 + i as i32, r));
        } else {
            data.chunks_mut(w).enumerate().for_each(|(i, r)| row(rect.y0 + i as i32, r));
        }
    }
    Stamp { rect, data }
}

fn bounds(cx: f32, cy: f32, hx: f32, hy: f32) -> IRect {
    IRect::new((cx - hx).floor() as i32, (cy - hy).floor() as i32, (cx + hx).ceil() as i32, (cy + hy).ceil() as i32)
}

fn round(p: &Placement, hardness: f32, antialias: bool) -> Stamp {
    // Hairlines: below one pixel, keep the footprint and fade instead.
    let (r, gain) = if p.size < 1.0 { (0.5, p.size) } else { (p.size * 0.5, 1.0) };
    let ratio = p.roundness.clamp(0.02, 1.0).max(0.5 / r).min(1.0);
    let (sin, cos) = p.angle.sin_cos();
    let (hx, hy) = ((r * cos).hypot(r * ratio * sin) + 1.0, (r * sin).hypot(r * ratio * cos) + 1.0);
    let rect = bounds(p.cx, p.cy, hx, hy);

    if !antialias {
        let rr = (r - 0.08).max(0.45);
        return fill_rows(rect, |y, row| {
            let dy = y as f32 + 0.5 - p.cy;
            for (i, v) in row.iter_mut().enumerate() {
                let dx = (rect.x0 + i as i32) as f32 + 0.5 - p.cx;
                let (u, w) = (dx * cos + dy * sin, (dy * cos - dx * sin) / ratio);
                *v = if u * u + w * w <= rr * rr { 1.0 } else { 0.0 };
            }
        });
    }

    let outer = r + 0.5;
    let inner = (r * hardness.clamp(0.0, 1.0)).min(r - 0.5).max(0.0);
    let width = (outer - inner).max(1.0);
    let soft = width > 1.5;
    let inv = 1.0 / width;
    let inv_ratio = 1.0 / ratio;
    fill_rows(rect, |y, row| {
        let dy = y as f32 + 0.5 - p.cy;
        for (i, v) in row.iter_mut().enumerate() {
            let dx = (rect.x0 + i as i32) as f32 + 0.5 - p.cx;
            let u = dx * cos + dy * sin;
            let w = (dy * cos - dx * sin) * inv_ratio;
            let d = (u * u + w * w).sqrt();
            // Distance to the ellipse outline in real pixels: the implicit
            // distance divided by its gradient.
            let g = (u * u + (w * inv_ratio) * (w * inv_ratio)).sqrt() / d.max(1e-6);
            let d = r + (d - r) / g.max(1.0);
            let t = ((outer - d) * inv).clamp(0.0, 1.0);
            *v = gain * if soft { t * t * (3.0 - 2.0 * t) } else { t };
        }
    })
}

fn sampled(p: &Placement, tip: &TipBitmap) -> Stamp {
    let (tw, th) = (tip.width() as f32, tip.height() as f32);
    let scale = p.size / tw.max(th);
    let ratio = p.roundness.clamp(0.02, 1.0);
    let (level, step) = tip.level(scale * ratio.max(0.25));
    let (sin, cos) = p.angle.sin_cos();
    let (hw, hh) = (tw * scale * 0.5, th * scale * 0.5 * ratio);
    let hx = (hw * cos).abs() + (hh * sin).abs() + 1.0;
    let hy = (hw * sin).abs() + (hh * cos).abs() + 1.0;
    let rect = bounds(p.cx, p.cy, hx, hy);

    // Screen offset -> texel position in the chosen mip level.
    let kx = if p.flip_x { -1.0 } else { 1.0 } / (scale * step);
    let ky = if p.flip_y { -1.0 } else { 1.0 } / (scale * ratio * step);
    let (ox, oy) = (tw / step * 0.5 - 0.5, th / step * 0.5 - 0.5);
    let (lw, lh) = (level.w as i32, level.h as i32);
    let at = |x: i32, y: i32| -> f32 {
        if (x as u32) < lw as u32 && (y as u32) < lh as u32 {
            level.data[(y * lw + x) as usize] as f32
        } else {
            0.0
        }
    };
    fill_rows(rect, |y, row| {
        let dy = y as f32 + 0.5 - p.cy;
        let dx = rect.x0 as f32 + 0.5 - p.cx;
        let mut tx = (dx * cos + dy * sin) * kx + ox;
        let mut ty = (dy * cos - dx * sin) * ky + oy;
        let (sx, sy) = (cos * kx, -sin * ky);
        for v in row.iter_mut() {
            let (fx, fy) = (tx.floor(), ty.floor());
            let (ix, iy) = (fx as i32, fy as i32);
            if ix >= -1 && iy >= -1 && ix < lw && iy < lh {
                let (ax, ay) = (tx - fx, ty - fy);
                let top = at(ix, iy) * (1.0 - ax) + at(ix + 1, iy) * ax;
                let bot = at(ix, iy + 1) * (1.0 - ax) + at(ix + 1, iy + 1) * ax;
                *v = (top + (bot - top) * ay) * (1.0 / 255.0);
            }
            tx += sx;
            ty += sy;
        }
    })
}

/// The picture as placed on the canvas: its area there, and premultiplied
/// colours.
pub(crate) fn sample_picture(pic: &Picture, p: &Placement) -> (IRect, Vec<[f32; 4]>) {
    let (tw, th) = (pic.width() as f32, pic.height() as f32);
    let scale = p.size.max(0.5) / tw.max(th);
    let ratio = p.roundness.clamp(0.02, 1.0);
    let ((lw, lh, px), step) = pic.level(scale * ratio.max(0.25));
    let (sin, cos) = p.angle.sin_cos();
    let (mut cx, mut cy) = (p.cx, p.cy);
    if scale == 1.0 && ratio == 1.0 && sin == 0.0 {
        // At its own size it stays as sharp as it was.
        cx = (cx - tw * 0.5).round() + tw * 0.5;
        cy = (cy - th * 0.5).round() + th * 0.5;
    }
    let (hw, hh) = (tw * scale * 0.5, th * scale * 0.5 * ratio);
    let rect = bounds(cx, cy, (hw * cos).abs() + (hh * sin).abs() + 1.0, (hw * sin).abs() + (hh * cos).abs() + 1.0);
    let kx = if p.flip_x { -1.0 } else { 1.0 } / (scale * step);
    let ky = if p.flip_y { -1.0 } else { 1.0 } / (scale * ratio * step);
    let (ox, oy) = (tw / step * 0.5 - 0.5, th / step * 0.5 - 0.5);
    let (w, h) = (*lw as i32, *lh as i32);
    let at = |x: i32, y: i32| -> [f32; 4] {
        if x >= 0 && y >= 0 && x < w && y < h {
            px[(y * w + x) as usize].map(|c| c as f32 * (1.0 / 255.0))
        } else {
            [0.0; 4]
        }
    };
    let rw = rect.width() as usize;
    let mut out = vec![[0f32; 4]; rect.area()];
    let row = |i: usize, row: &mut [[f32; 4]]| {
        let dy = (rect.y0 + i as i32) as f32 + 0.5 - cy;
        for (j, v) in row.iter_mut().enumerate() {
            let dx = (rect.x0 + j as i32) as f32 + 0.5 - cx;
            let (tx, ty) = ((dx * cos + dy * sin) * kx + ox, (dy * cos - dx * sin) * ky + oy);
            let (fx, fy) = (tx.floor(), ty.floor());
            let (ix, iy) = (fx as i32, fy as i32);
            if ix < -1 || iy < -1 || ix >= w || iy >= h {
                continue;
            }
            let (ax, ay) = (tx - fx, ty - fy);
            let (a, b, c, d) = (at(ix, iy), at(ix + 1, iy), at(ix, iy + 1), at(ix + 1, iy + 1));
            *v = std::array::from_fn(|k| {
                let (top, low) = (a[k] + (b[k] - a[k]) * ax, c[k] + (d[k] - c[k]) * ax);
                top + (low - top) * ay
            });
        }
    };
    if out.len() > 40_000 {
        out.par_chunks_mut(rw).with_min_len(16).enumerate().for_each(|(i, r)| row(i, r));
    } else {
        out.chunks_mut(rw).enumerate().for_each(|(i, r)| row(i, r));
    }
    (rect, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn place(size: f32) -> Placement {
        Placement { cx: 0.0, cy: 0.0, size, angle: 0.0, roundness: 1.0, flip_x: false, flip_y: false }
    }
    fn mass(s: &Stamp) -> f32 {
        s.data.iter().sum()
    }

    #[test]
    fn hard_round_area_matches_circle() {
        for size in [4.0f32, 15.0, 120.0] {
            let s = stamp(&Tip::Round { hardness: 1.0 }, &place(size), true, false);
            let want = std::f32::consts::PI * size * size / 4.0;
            assert!((mass(&s) - want).abs() / want < 0.03, "{size}: {} vs {want}", mass(&s));
        }
    }

    #[test]
    fn ellipse_is_rotated() {
        let p = Placement { angle: std::f32::consts::FRAC_PI_2, roundness: 0.25, ..place(40.0) };
        let s = stamp(&Tip::Round { hardness: 1.0 }, &p, true, false);
        assert!(s.rect.height() > 3 * s.rect.width(), "{:?}", s.rect);
    }

    #[test]
    fn aliased_dabs_are_binary_and_stable() {
        for size in 1..12 {
            let a = stamp(&Tip::Round { hardness: 1.0 }, &Placement { cx: 0.2, ..place(size as f32) }, false, false);
            let b = stamp(&Tip::Round { hardness: 1.0 }, &Placement { cx: 0.3, ..place(size as f32) }, false, false);
            assert!(a.data.iter().all(|v| *v == 0.0 || *v == 1.0));
            assert!(mass(&a) >= 1.0);
            assert_eq!(mass(&a), mass(&b));
        }
        assert_eq!(mass(&stamp(&Tip::Round { hardness: 1.0 }, &place(1.0), false, false)), 1.0);
    }

    #[test]
    fn sampled_tip_keeps_its_mass_when_scaled() {
        let tip = Tip::Sampled(Arc::new(TipBitmap::new(65, 40, vec![255; 65 * 40])));
        for size in [10.0f32, 65.0, 200.0] {
            let s = stamp(&tip, &Placement { cx: 3.3, cy: 1.7, angle: 0.4, ..place(size) }, true, false);
            let want = size * size * 40.0 / 65.0;
            assert!((mass(&s) - want).abs() / want < 0.06, "{size}: {} vs {want}", mass(&s));
        }
    }
}

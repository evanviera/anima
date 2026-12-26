//! Moving, bending and thickening, and grain.

use super::color::luma;
use super::{noise, Ctx};
use crate::geom::Affine;
use crate::pic::{sample, straight, warp, with_alpha, Pic, CLEAR};
use rayon::prelude::*;

pub fn transform(c: &Ctx) -> Affine {
    let (cx, cy) = c.point("cx", "cy");
    let k = c.part("size");
    let flip = if c.is_on("flip") { -1.0 } else { 1.0 };
    Affine::translate(-cx, -cy)
        .then(&Affine::scale(k * c.part("stretch") * flip, k))
        .then(&match c.number("turn") {
            0.0 => Affine::IDENTITY,
            t => Affine::rotate(t.to_radians()),
        })
        .then(&Affine::translate(cx + c.px("x"), cy + c.px("y")))
}

pub fn moved(c: &Ctx, src: &Pic) -> Pic {
    warp(src, &transform(c), c.rect)
}

/// For every pixel the squared distance to the nearest one that is `set`, and
/// where in its row and column that is (Felzenszwalb and Huttenlocher).
fn distances(w: usize, h: usize, set: impl Fn(usize) -> bool + Sync) -> Vec<(f32, u32)> {
    const FAR: f32 = 1e12;
    // Up and down first, column by column, stored as rows.
    let mut columns = vec![(FAR, u32::MAX); w * h];
    columns.par_chunks_mut(h).enumerate().for_each(|(x, col)| {
        let mut last = None;
        for y in 0..h {
            if set(y * w + x) {
                last = Some(y);
            }
            if let Some(l) = last {
                col[y] = (((y - l) as f32).powi(2), l as u32);
            }
        }
        last = None;
        for y in (0..h).rev() {
            if set(y * w + x) {
                last = Some(y);
            }
            if let Some(l) = last {
                let d = ((l - y) as f32).powi(2);
                if d < col[y].0 {
                    col[y] = (d, l as u32);
                }
            }
        }
    });
    // Then across: the lowest of many parabolas.
    let mut out = vec![(FAR, u32::MAX); w * h];
    out.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
        let f = |x: usize| columns[x * h + y];
        let mut hull: Vec<(usize, f32)> = Vec::new();
        for x in (0..w).filter(|x| f(*x).1 != u32::MAX) {
            let cross = |v: usize| {
                let (a, b) = (f(x).0 + (x * x) as f32, f(v).0 + (v * v) as f32);
                (a - b) / (2.0 * (x - v) as f32)
            };
            while hull.last().is_some_and(|(v, from)| cross(*v) <= *from) {
                hull.pop();
            }
            let from = hull.last().map_or(f32::MIN, |(v, _)| cross(*v));
            hull.push((x, from));
        }
        if hull.is_empty() {
            return;
        }
        let mut k = 0;
        for (x, d) in row.iter_mut().enumerate() {
            while k + 1 < hull.len() && hull[k + 1].1 < x as f32 {
                k += 1;
            }
            let v = hull[k].0;
            let (dy, y) = f(v);
            *d = ((x as f32 - v as f32).powi(2) + dy, y * w as u32 + v as u32);
        }
    });
    out
}

pub fn grow(c: &Ctx, src: &Pic) -> Pic {
    let (size, soft) = (c.px("size"), c.px("soft"));
    let (w, h) = (src.width(), src.rect.height() as usize);
    if (size.abs() < 0.01 && soft < 0.01) || w == 0 || h == 0 {
        return src.cropped(c.rect);
    }
    let grow = size >= 0.0;
    // Distance to the painted pixels, or for shrinking to the bare ones.
    let near = distances(w, h, |i| (src.px[i][3] >= 0.5) == grow);
    // One pixel of transition for a hard edge.
    let ramp = |d: f32, edge: f32| ((edge - d) / (soft + 1.0) + 0.5).clamp(0.0, 1.0);
    let index =
        |x: i32, y: i32| src.rect.contains(x, y).then(|| (y - src.rect.y0) as usize * w + (x - src.rect.x0) as usize);
    // The edge of a pixel that is only partly painted lies further in.
    let reach = |i: usize| {
        let (d, at) = near[i];
        if at == u32::MAX {
            return (f32::MAX, None);
        }
        let a = src.px[at as usize][3];
        let part = if grow { 1.0 - a } else { a };
        (d.sqrt() + part - 0.5, Some(at as usize))
    };
    Pic::from_fn(c.rect, |x, y| {
        let Some(i) = index(x, y) else { return CLEAR };
        let p = src.px[i];
        let (d, at) = reach(i);
        if grow {
            let a = ramp(d, size).max(p[3]);
            if a <= 0.0 {
                return CLEAR;
            }
            match at {
                Some(at) if p[3] < 1.0 => {
                    // Paint keeps its colour, what is new takes the nearest.
                    let new = straight(src.px[at]);
                    let old = straight(p);
                    let k = p[3] / a;
                    with_alpha(std::array::from_fn(|c| new[c] + (old[c] - new[c]) * k), a)
                }
                _ => p,
            }
        } else {
            let keep = 1.0 - ramp(d, -size);
            p.map(|v| v * keep)
        }
    })
}

pub fn distort(c: &Ctx, src: &Pic) -> Pic {
    let (amount, scale) = (c.px("amount"), c.scene.scale);
    if amount < 0.01 {
        return src.cropped(c.rect);
    }
    let size = c.number("size");
    let kind = c.choice("type");
    let seed = (c.number("seed").round() as u32).wrapping_mul(131);
    let t = c.scene.seconds() * c.part("speed");
    // Every step of the wobble is a new noise.
    let step = (c.scene.frame / c.number("hold").round().max(1.0) as u32) as f32 * 7.31 + 0.5;
    Pic::from_fn(c.rect, |x, y| {
        let (px, py) = ((x as f32 + 0.5) / scale, (y as f32 + 0.5) / scale);
        let (u, v) = (px / size, py / size);
        let (dx, dy) = match kind {
            // Rises, and moves things sideways more than up and down.
            0 => {
                let n = |s| noise::clouds(u * 1.4, v * 0.8 + t * 1.6, t * 0.9, 3.0, seed + s);
                (n(0) * 1.8, n(9) * 0.7)
            }
            // Long waves with crests across, never quite regular.
            1 => {
                let bend = noise::smooth(u * 0.4, v * 0.6, t * 0.35, seed) * 2.5;
                let wave = |k: f32, s: f32| (std::f32::consts::TAU * (v * k + t * s) + bend * 2.0).sin();
                (wave(1.0, 0.6) * 0.7 + wave(2.3, 0.9) * 0.3, wave(0.8, 0.45) * 0.35)
            }
            _ => {
                let n = |s| noise::clouds(u, v, step, 2.0, seed + s) * 1.6;
                (n(0), n(9))
            }
        };
        sample(src, x as f32 + 0.5 + dx * amount, y as f32 + 0.5 + dy * amount)
    })
}

pub fn grain(c: &Ctx, src: &Pic) -> Pic {
    let size = c.number("size");
    let scale = c.scene.scale;
    // Seen smaller, grain evens out.
    let amount = c.part("amount") * 0.6 * (size * scale).min(1.0);
    let colour = c.part("colour");
    let seed = (c.number("seed").round() as u32).wrapping_mul(97);
    let step = (c.scene.frame / c.number("hold").round().max(1.0) as u32) as i32;
    let value = |x: f32, y: f32, s: u32| {
        let (fx, fy) = (x.floor(), y.floor());
        let (ix, iy) = (fx as i32, fy as i32);
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        let (u, v) = (ease(x - fx), ease(y - fy));
        let at = |dx: i32, dy: i32| noise::hash(ix + dx, iy + dy, step, seed + s) - 0.5;
        let top = at(0, 0) + (at(1, 0) - at(0, 0)) * u;
        let low = at(0, 1) + (at(1, 1) - at(0, 1)) * u;
        top + (low - top) * v
    };
    let mut out = src.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate().filter(|(_, p)| p[3] > 0.0) {
            let (x, y) = (((x0 + i as i32) as f32 + 0.5) / scale / size, (y as f32 + 0.5) / scale / size);
            let v = straight(*p);
            let l = luma(v);
            // Deep black and bare white have the least.
            let k = amount * (0.35 + 2.6 * l * (1.0 - l));
            let grey = value(x, y, 0);
            let v = std::array::from_fn(|c| {
                let own = if colour > 0.0 { value(x + 31.0, y, 1 + c as u32) } else { 0.0 };
                (v[c] + (grey + (own - grey) * colour) * 2.0 * k).clamp(0.0, 1.0)
            });
            *p = with_alpha(v, p[3]);
        }
    });
    out
}

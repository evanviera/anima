//! Moving, bending and thickening, and grain.

use super::color::luma;
use super::{noise, Ctx};
use crate::geom::{Affine, IRect};
use crate::pic::{blend_at, blur, blur_reach, light, sample, shine, straight, warp, with_alpha, Pic, CLEAR};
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
pub fn distances(w: usize, h: usize, set: impl Fn(usize) -> bool + Sync) -> Vec<(f32, u32)> {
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

/// How much is inside of an edge, `d` away from the shape. A hard edge has one
/// pixel of transition.
pub fn ramp_to(d: f32, edge: f32, soft: f32) -> f32 {
    ((edge - d) / (soft + 1.0) + 0.5).clamp(0.0, 1.0)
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
    let ramp = |d: f32, edge: f32| ramp_to(d, edge, soft);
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
                    let new = light(src.px[at]);
                    let old = light(p);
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

/// Over how many pixels the map is compared with itself, to see how it slopes.
fn stride(c: &Ctx) -> f32 {
    (c.px("soft") / 2.0).max(1.0)
}
pub fn map_needs(c: &Ctx) -> IRect {
    c.rect.inflate(blur_reach(c.px("soft") / 2.0) + stride(c) as i32 + 2)
}
pub fn displace_needs(c: &Ctx) -> IRect {
    let by = |key: &str| (c.px(key).abs().min(1e6).ceil() as i32) + 3;
    let (dx, dy, r) = (by("x"), by("y"), c.rect);
    IRect::new(r.x0 - dx, r.y0 - dy, r.x1 + dx, r.y1 + dy)
}

pub fn displace(c: &Ctx, src: &Pic, map: Option<&Pic>) -> Pic {
    let Some(map) = map else { return src.cropped(c.rect) };
    let (x_by, y_by, kind) = (c.px("x"), c.px("y"), c.choice("by"));
    let sigma = c.px("soft") / 2.0;
    let soft = (sigma > 0.05).then(|| blur(map, sigma, sigma));
    let map = soft.as_ref().unwrap_or(map);
    let d = stride(c);
    let grey = |x: f32, y: f32| {
        let p = blend_at(map, x, y);
        // Where the map has nothing it moves nothing.
        luma([p[0], p[1], p[2]]) + (1.0 - p[3]) * 0.5
    };
    Pic::from_fn(c.rect, |x, y| {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let (u, v) = match kind {
            // Like glass: where the map slopes, light is bent.
            0 => (grey(fx + d, fy) - grey(fx - d, fy), grey(fx, fy + d) - grey(fx, fy - d)),
            1 => {
                let v = grey(fx, fy) * 2.0 - 1.0;
                (v, v)
            }
            _ => {
                let p = map.at(x, y);
                let more = (1.0 - p[3]) * 0.5;
                ((p[0] + more) * 2.0 - 1.0, (p[1] + more) * 2.0 - 1.0)
            }
        };
        let (u, v) = (u.clamp(-1.0, 1.0) * x_by, v.clamp(-1.0, 1.0) * y_by);
        if u.abs() + v.abs() < 0.004 {
            return src.at(x, y);
        }
        sample(src, fx - u, fy - v)
    })
}

/// Takes places in the frame, 0..=1, to where the corners put them, and back.
struct Corners([f32; 9]);

impl Corners {
    /// From the corners: top left, top right, bottom right, bottom left. None
    /// if they do not span a face.
    fn back(p: [(f32, f32); 4]) -> Option<Corners> {
        let turn = |a: (f32, f32), b: (f32, f32), c: (f32, f32)| (b.0 - a.0) * (c.1 - b.1) - (b.1 - a.1) * (c.0 - b.0);
        let turns = [0, 1, 2, 3].map(|i| turn(p[i], p[(i + 1) % 4], p[(i + 2) % 4]));
        // Bent inwards or folded over there is no such view.
        if !(turns.iter().all(|t| *t > 1e-3) || turns.iter().all(|t| *t < -1e-3)) {
            return None;
        }
        let [a, b, c, d] = p;
        let (sx, sy) = (a.0 - b.0 + c.0 - d.0, a.1 - b.1 + c.1 - d.1);
        let (x1, y1, x2, y2) = (b.0 - c.0, b.1 - c.1, d.0 - c.0, d.1 - c.1);
        let det = x1 * y2 - x2 * y1;
        let (g, h) = ((sx * y2 - x2 * sy) / det, (x1 * sy - sx * y1) / det);
        let m =
            [b.0 - a.0 + g * b.0, d.0 - a.0 + h * d.0, a.0, b.1 - a.1 + g * b.1, d.1 - a.1 + h * d.1, a.1, g, h, 1.0];
        let minor = |a: usize, b: usize, c: usize, d: usize| m[a] * m[d] - m[b] * m[c];
        // The way back, but for a factor that does not matter.
        let back = [
            minor(4, 5, 7, 8),
            -minor(1, 2, 7, 8),
            minor(1, 2, 4, 5),
            -minor(3, 5, 6, 8),
            minor(0, 2, 6, 8),
            -minor(0, 2, 3, 5),
            minor(3, 4, 6, 7),
            -minor(0, 1, 6, 7),
            minor(0, 1, 3, 4),
        ];
        Some(Corners(back))
    }
    fn at(&self, x: f32, y: f32) -> (f32, f32) {
        let m = &self.0;
        let w = m[6] * x + m[7] * y + m[8];
        ((m[0] * x + m[1] * y + m[2]) / w, (m[3] * x + m[4] * y + m[5]) / w)
    }
}

pub fn corner_pin(c: &Ctx, src: &Pic) -> Pic {
    let (w, h) = c.frame_size();
    let p = [c.point("x1", "y1"), c.point("x2", "y2"), c.point("x3", "y3"), c.point("x4", "y4")];
    if p == [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)] {
        return src.cropped(c.rect);
    }
    let Some(back) = Corners::back(p) else { return Pic::new(c.rect) };
    // Which side of each edge is inside.
    let way = {
        let (a, b, d) = (p[0], p[1], p[3]);
        ((b.0 - a.0) * (d.1 - a.1) - (b.1 - a.1) * (d.0 - a.0)).signum()
    };
    let edges: [_; 4] = std::array::from_fn(|i| {
        let (a, b) = (p[i], p[(i + 1) % 4]);
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let long = dx.hypot(dy).max(1e-6);
        (a, (-dy / long * way, dx / long * way))
    });
    Pic::from_fn(c.rect, |x, y| {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let inside = |(a, n): &((f32, f32), (f32, f32))| (fx - a.0) * n.0 + (fy - a.1) * n.1;
        let cover = (edges.iter().map(inside).fold(f32::MAX, f32::min) + 0.5).clamp(0.0, 1.0);
        if cover <= 0.0 {
            return CLEAR;
        }
        let from = |x: f32, y: f32| {
            let (u, v) = back.at(x, y);
            (u.clamp(0.0, 1.0) * w, v.clamp(0.0, 1.0) * h)
        };
        let (at, right, down) = (from(fx, fy), from(fx + 1.0, fy), from(fx, fy + 1.0));
        let far = |b: (f32, f32)| (b.0 - at.0).hypot(b.1 - at.1);
        // Further away, one pixel is made of many.
        let n = (far(right).max(far(down)) / 1.3).ceil().clamp(1.0, 8.0) as i32;
        if n == 1 {
            return sample(src, at.0, at.1).map(|v| v * cover);
        }
        let mut sum = CLEAR;
        for i in 0..n * n {
            let part = |i: i32| (i as f32 + 0.5) / n as f32 - 0.5;
            let at = from(fx + part(i % n), fy + part(i / n));
            let p = blend_at(src, at.0, at.1);
            (0..4).for_each(|c| sum[c] += p[c]);
        }
        sum.map(|v| v / (n * n) as f32 * cover)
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
            let (v, shine) = (straight(*p), shine(*p));
            let l = luma(v);
            // Deep black and bare white have the least.
            let k = amount * (0.35 + 2.6 * l * (1.0 - l));
            let grey = value(x, y, 0);
            let v = std::array::from_fn(|c| {
                let own = if colour > 0.0 { value(x + 31.0, y, 1 + c as u32) } else { 0.0 };
                (v[c] + (grey + (own - grey) * colour) * 2.0 * k).clamp(0.0, 1.0) * shine
            });
            *p = with_alpha(v, p[3]);
        }
    });
    out
}

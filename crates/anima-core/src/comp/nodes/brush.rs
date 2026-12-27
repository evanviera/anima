//! A picture as if it had been painted: even patches with clear edges, and the
//! marks of a brush along the shapes.

use super::color::luma;
use super::noise::hash;
use super::Ctx;
use crate::geom::IRect;
use crate::pic::{blur, blur_reach, straight, with_alpha, Pic, CLEAR};

/// Where to look around a place for the most even patch.
const AROUND: usize = 8;
const OUT: f32 = 0.62;
const PATCH: f32 = 0.30;

pub fn needs(c: &Ctx) -> IRect {
    let r = c.px("size");
    c.rect.inflate((r * OUT) as i32 + blur_reach(r * PATCH) + (r * 0.8) as i32 + 4)
}

pub fn painterly(c: &Ctx, src: &Pic) -> Pic {
    let r = c.px("size");
    if r < 0.5 || c.rect.is_empty() {
        return src.cropped(c.rect);
    }
    // Averages of round patches, and of the squares: both together say how
    // even a patch is.
    let sigma = r * PATCH;
    let mean = blur(src, sigma, sigma);
    let square = blur(&src.clone().map(|p| p.map(|v| v * v)), sigma, sigma);
    let uneven = |x: i32, y: i32| {
        let (m, s) = (mean.at(x, y), square.at(x, y));
        (0..4).map(|i| (s[i] - m[i] * m[i]).max(0.0)).sum::<f32>()
    };
    let ways: [(i32, i32); AROUND] = std::array::from_fn(|i| {
        let (s, co) = ((i as f32 + 0.5) / AROUND as f32 * std::f32::consts::TAU).sin_cos();
        ((co * r * OUT).round() as i32, (s * r * OUT).round() as i32)
    });
    let edges = 1.0 + c.part("edges") * 5.0;
    let patches = Pic::from_fn(c.rect.inflate((r * 0.8) as i32 + 3), |x, y| {
        let (mut sum, mut total) = (CLEAR, 0.0);
        let mut add = |dx: i32, dy: i32, k: f32| {
            // The most even patch counts by far the most.
            let k = k / (uneven(x + dx, y + dy) * 600.0 + 0.02).powf(edges);
            let p = mean.at(x + dx, y + dy);
            (0..4).for_each(|i| sum[i] += p[i] * k);
            total += k;
        };
        ways.iter().for_each(|(dx, dy)| add(*dx, *dy, 1.0));
        add(0, 0, 0.6);
        sum.map(|v| v / total)
    });

    let marks = c.part("marks");
    if marks <= 0.0 {
        return patches.cropped(c.rect);
    }
    // Marks follow the shapes: across the way the brightness changes.
    let hold = c.number("hold").round() as u32;
    let step = c.scene.frame.checked_div(hold).unwrap_or(0) as i32;
    let seed = (c.number("seed").round() as u32).wrapping_mul(73);
    let light = |x: i32, y: i32| {
        let p = mean.at(x, y);
        luma([p[0], p[1], p[2]]) + p[3] * 0.5
    };
    let bristle = (r * 0.16).max(0.7);
    let hairs = |x: f32, y: f32| {
        let (x, y) = (x / bristle, y / bristle);
        let (fx, fy) = (x.floor(), y.floor());
        let at = |dx: i32, dy: i32| hash(fx as i32 + dx, fy as i32 + dy, step, seed);
        let (u, v) = (x - fx, y - fy);
        let (top, low) = (at(0, 0) + (at(1, 0) - at(0, 0)) * u, at(0, 1) + (at(1, 1) - at(0, 1)) * u);
        top + (low - top) * v
    };
    let far = ((r * 0.35) as i32).max(1);
    Pic::from_fn(c.rect, |x, y| {
        let p = patches.at(x, y);
        if p[3] <= 0.0 {
            return p;
        }
        let gx = light(x + far, y) - light(x - far, y);
        let gy = light(x, y + far) - light(x, y - far);
        let g = gx.hypot(gy);
        // Even places are painted at a slant.
        let slant = (0.86, -0.5);
        let k = (g * 25.0).min(1.0);
        let (mut dx, mut dy) = if g > 1e-5 { (-gy / g, gx / g) } else { slant };
        if dx * slant.0 + dy * slant.1 < 0.0 {
            (dx, dy) = (-dx, -dy);
        }
        (dx, dy) = (slant.0 + (dx - slant.0) * k, slant.1 + (dy - slant.1) * k);
        let n = dx.hypot(dy).max(1e-3);
        (dx, dy) = (dx / n * bristle * 1.2, dy / n * bristle * 1.2);
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let sum: f32 = (-4..=4).map(|i| hairs(fx + dx * i as f32, fy + dy * i as f32)).sum();
        let mark = (sum / 9.0 - 0.5) * 2.6 * marks;
        // Paint lies thicker here and thinner there.
        let v = straight(p);
        let l = luma(v);
        let by = 1.0 + mark * (0.35 + 0.25 * (1.0 - l));
        with_alpha(v.map(|v| (v * by).clamp(0.0, 1.0)), p[3])
    })
}

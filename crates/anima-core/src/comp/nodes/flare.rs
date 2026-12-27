//! What bright light does in a lens and in the air: stars, streaks,
//! reflections and rays.

use super::bokeh::{spread, Iris};
use super::light::{bright, screen};
use super::{noise, Ctx};
use crate::geom::{Affine, IRect};
use crate::pic::{blend_at, warp, Pic, CLEAR};
use rayon::prelude::*;

/// Both need the whole frame: a light can be anywhere in it.
pub fn needs(c: &Ctx) -> IRect {
    c.rect.union(&c.scene.rect())
}

/// The bright parts within the frame. Outside of it the colours at its edge
/// go on, which would be lights that nobody has drawn.
fn lights(c: &Ctx, pic: &Pic, own: Option<&Pic>) -> Pic {
    let from = c.part("from");
    own.unwrap_or(pic).cropped(c.scene.rect()).map(|p| {
        let k = bright(p, from);
        p.map(|v| v * k)
    })
}

/// Adds the light to the picture, or shows it alone.
fn show(c: &Ctx, pic: &Pic, light: impl Fn(i32, i32) -> [f32; 3] + Sync, tint: [f32; 3]) -> Pic {
    let k = c.part("strength");
    let mut out = if c.choice("show") == 0 { pic.cropped(c.rect) } else { Pic::new(c.rect) };
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate() {
            let l = light(x0 + i as i32, y);
            if l != [0.0; 3] {
                *p = screen(*p, std::array::from_fn(|c| (l[c] * tint[c] * k).clamp(0.0, 1.0)));
            }
        }
    });
    out
}

pub fn glare(c: &Ctx, pic: &Pic, own: Option<&Pic>) -> Pic {
    let bright = lights(c, pic, own);
    if bright.content().is_empty() || c.number("strength") <= 0.0 {
        return show(c, pic, |_, _| [0.0; 3], [0.0; 3]);
    }
    let rgb = |p: [f32; 4]| [p[0], p[1], p[2]];
    match c.choice("type") {
        0 => {
            let light = streaks(c, &bright, c.number("rays").round().max(1.0) as usize);
            show(c, pic, |x, y| rgb(light.at(x, y)), c.colour("colour"))
        }
        1 => {
            let light = streaks(c, &bright, 2);
            show(c, pic, |x, y| rgb(light.at(x, y)), c.colour("streak"))
        }
        _ => {
            let light = reflections(c, &bright);
            show(c, pic, |x, y| rgb(light.at(x, y)), c.colour("colour"))
        }
    }
}

/// Light that runs out from every bright pixel in `rays` directions. On the way
/// it gets weaker and narrower, so that small lights have short, fine rays and
/// large ones long rays.
fn streaks(c: &Ctx, bright: &Pic, rays: usize) -> Pic {
    let length = c.px("length");
    if length < 0.5 {
        return Pic::new(c.rect);
    }
    let (w, h) = c.frame_size();
    let size = w.hypot(h);
    // How much light it takes to be about as bright as can be.
    let gain = 90.0 / size;
    let shift = c.part("shift");
    // A twentieth is left at the end. Red goes further than blue.
    let fall = [1.0 + 0.6 * shift, 1.0, 1.0 - 0.5 * shift].map(|k| (-3.0 / (length * k).max(1.0)).exp());
    // How much narrower it gets with each pixel, on both sides.
    let taper = (0.012 * size / length).min(0.5);
    let turn = c.number("turn").to_radians();
    let ray = |i: usize| {
        // Turned so that the ray goes straight down: then each row is made
        // from the one above it.
        let angle = std::f32::consts::FRAC_PI_2 - turn - i as f32 * std::f32::consts::TAU / rays as f32;
        let m = Affine::rotate(angle);
        let area = m.map_rect(&bright.rect.union(&c.rect)).inflate(1);
        let mut ray = warp(bright, &m, area);
        let wide = ray.width();
        let mut run = vec![[0f32; 3]; wide + 2];
        let mut next = run.clone();
        for row in ray.px.chunks_mut(wide.max(1)) {
            for (i, p) in row.iter_mut().enumerate() {
                let (a, b, d) = (run[i], run[i + 1], run[i + 2]);
                let v: [f32; 3] = std::array::from_fn(|c| {
                    let least = a[c].min(b[c]).min(d[c]);
                    (b[c] + (least - b[c]) * taper) * fall[c] + p[c]
                });
                next[i + 1] = v;
                // Without the light itself, which is in the picture already.
                let v: [f32; 3] = std::array::from_fn(|c| 1.0 - (-(v[c] - p[c]).max(0.0) * gain).exp());
                *p = [v[0], v[1], v[2], 1.0];
            }
            std::mem::swap(&mut run, &mut next);
        }
        warp(&ray, &Affine::rotate(-angle), c.rect)
    };
    let add = |a: Pic, b: Pic| a.with(&b, |a, b| screen(a, [b[0], b[1], b[2]]));
    (0..rays).into_par_iter().map(ray).reduce_with(add).unwrap_or_else(|| Pic::new(c.rect))
}

/// Place on the line from the light through the middle of the picture, where 1
/// is the light itself, then size, colour and strength.
type Ghost = (f32, f32, [f32; 3], f32);
const GHOSTS: [Ghost; 8] = [
    (-1.35, 1.5, [0.45, 0.6, 1.0], 0.3),
    (-0.9, 0.55, [0.55, 1.0, 0.75], 0.5),
    (-0.62, 0.3, [1.0, 0.75, 0.4], 0.8),
    (-0.4, 0.95, [1.0, 0.6, 0.35], 0.35),
    (-0.2, 0.22, [0.7, 0.85, 1.0], 0.8),
    (0.22, 0.4, [0.6, 1.0, 0.9], 0.4),
    (0.45, 0.2, [1.0, 0.55, 0.5], 0.7),
    (0.68, 0.65, [0.75, 0.65, 1.0], 0.3),
];

/// Light that is thrown back and forth between the glasses of a lens.
fn reflections(c: &Ctx, bright: &Pic) -> Pic {
    let (w, h) = c.frame_size();
    let (cx, cy) = (w / 2.0, h / 2.0);
    // As much light as this makes a clear disc.
    let enough = w * h * 1.5e-4;
    let shift = 0.05 * c.part("shift");
    let iris = Iris { round: 0.35, rim: 0.35, turn: c.number("turn").to_radians(), ..Iris::simple(1) };
    let mut out = Pic::new(c.rect);
    for (place, size, colour, strength) in GHOSTS {
        // The picture is made smaller by this much afterwards.
        let radius = c.px("disc") / 2.0 * size / place.abs();
        let reach = bright.rect.inflate(radius.ceil() as i32 + 2);
        let discs = spread(bright, &iris, radius, 0.0, reach);
        let whole = std::f32::consts::PI * radius.max(0.6).powi(2) / enough;
        let ghost = Pic::from_fn(c.rect, |x, y| {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let at = |k: f32| blend_at(&discs, cx + dx * k / place, cy + dy * k / place);
            let p = if shift > 0.0 {
                let (r, g, b) = (at(1.0 - shift), at(1.0), at(1.0 + shift));
                [r[0], g[1], b[2]]
            } else {
                let p = at(1.0);
                [p[0], p[1], p[2]]
            };
            if p == [0.0; 3] {
                return CLEAR;
            }
            let v: [f32; 3] = std::array::from_fn(|c| colour[c] * strength * (1.0 - (-p[c] * whole).exp()));
            [v[0], v[1], v[2], 1.0]
        });
        out = out.with(&ghost, |a, b| screen(a, [b[0], b[1], b[2]]));
    }
    out
}

/// Whether the rays change by themselves.
pub fn shimmers(c: &Ctx) -> bool {
    c.number("shimmer") > 0.0 && c.number("speed") > 0.0
}

pub fn rays(c: &Ctx, pic: &Pic, own: Option<&Pic>) -> Pic {
    let mut light = lights(c, pic, own);
    let length = c.part("length");
    if light.content().is_empty() || length <= 0.0 || c.number("strength") <= 0.0 {
        return show(c, pic, |_, _| [0.0; 3], [0.0; 3]);
    }
    // The opacity says from here on where the picture is, so that a light
    // outside of it does not make its rays weaker.
    light = light.map(|p| [p[0], p[1], p[2], 1.0]);
    // Rays are soft: a smaller picture will do.
    let mut k = 1.0;
    while light.rect.width().max(light.rect.height()) > 1200 {
        light = light.half();
        k *= 2.0;
    }
    let (sx, sy) = c.point("x", "y");
    let (sx, sy) = (sx / k, sy / k);
    let r = c.rect;
    let down = |v: i32, up: i32| (v as f32 / k).floor() as i32 + up;
    let rect = IRect::new(down(r.x0, -1), down(r.y0, -1), down(r.x1, 2), down(r.y1, 2));
    let all = rect.union(&light.rect);

    // Each pixel looks towards the light, in steps that get shorter and count
    // less. Steps of steps give the same as very many single ones.
    let end = 1.0 - 0.97 * length;
    let far = [(all.x0, all.y0), (all.x1, all.y0), (all.x0, all.y1), (all.x1, all.y1)];
    let far = far.iter().map(|p| (p.0 as f32 - sx).hypot(p.1 as f32 - sy)).fold(0.0, f32::max);
    let n = (far * (1.0 - end)).clamp(16.0, 1500.0);
    let near = n.sqrt().ceil() as i32;
    let many = (n / near as f32).ceil() as i32;
    let step = 1.0 / (near * many) as f32;
    let pass = |src: &Pic, rect: IRect, count: i32, step: f32| {
        let taps: Vec<(f32, f32)> =
            (0..count).map(|i| i as f32 * step).map(|t| (end.powf(t), (-1.6 * t).exp())).collect();
        Pic::from_fn(rect, |x, y| {
            let (dx, dy) = (x as f32 + 0.5 - sx, y as f32 + 0.5 - sy);
            let mut sum = CLEAR;
            for (k, weight) in &taps {
                let p = blend_at(src, sx + dx * k, sy + dy * k);
                (0..4).for_each(|c| sum[c] += p[c] * weight);
            }
            sum
        })
    };
    let first = pass(&light, all, near, step);
    let soft = pass(&first, rect, many, step * near as f32);

    let (shimmer, time) = (c.part("shimmer"), c.scene.seconds() * c.part("speed"));
    let soft = Pic::from_fn(rect, |x, y| {
        let p = soft.at(x, y);
        if p[3] <= 1e-6 || p[0].max(p[1]).max(p[2]) <= 0.0 {
            return CLEAR;
        }
        let mut k = 1.0;
        if shimmer > 0.0 {
            // On a circle around the light, so that there is no seam.
            let (dx, dy) = (x as f32 + 0.5 - sx, y as f32 + 0.5 - sy);
            let far = dx.hypot(dy).max(1.0);
            let n = noise::clouds(dx / far * 9.0, dy / far * 9.0, time * 0.35 + 0.5, 3.0, 77);
            k = 1.0 - shimmer * (0.5 + 1.6 * n).clamp(0.0, 1.0);
        }
        let v = [p[0], p[1], p[2]].map(|v| (1.0 - (-3.0 * v / p[3]).exp()) * k);
        [v[0], v[1], v[2], 1.0]
    });
    show(
        c,
        pic,
        |x, y| {
            let p = blend_at(&soft, (x as f32 + 0.5) / k, (y as f32 + 0.5) / k);
            [p[0], p[1], p[2]]
        },
        c.colour("colour"),
    )
}

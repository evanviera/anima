//! Nodes that shade and light.

use super::color::luma;
use super::{tinted, Ctx};
use crate::blend::{over, BlendMode};
use crate::geom::{Affine, IRect};
use crate::pic::{blend_at, blur, blur_reach, shine, straight, warp, with_alpha, Pic};

/// Lets light add up without ever getting brighter than white. What was so
/// before stays as it is.
pub fn screen(p: [f32; 4], l: [f32; 3]) -> [f32; 4] {
    let a = l[0].max(l[1]).max(l[2]).min(1.0);
    let s = |a: f32, b: f32| if a < 1.0 { a + b.min(1.0) * (1.0 - a) } else { a };
    [s(p[0], l[0]), s(p[1], l[1]), s(p[2], l[2]), s(p[3], a)]
}

pub fn tone(c: &Ctx, pic: &Pic, dark: Option<&Pic>, light: Option<&Pic>) -> Pic {
    let soft = |shape: Option<&Pic>, key: &str| {
        let sigma = c.px(key) / 2.0;
        shape.map(|s| blur(s, sigma, sigma))
    };
    let (dark, light) = (soft(dark, "tone_soft"), soft(light, "light_soft"));
    let (dark_colour, dark_k) = (c.colour("tone"), c.part("tone_strength"));
    let (light_colour, light_k) = (c.colour("light"), c.part("light_strength"));
    let invert = c.is_on("invert");
    let mut out = pic.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate() {
            let x = x0 + i as i32;
            if let Some(s) = &dark {
                let k = s.at(x, y)[3];
                let k = if invert { 1.0 - k } else { k };
                *p = tinted(*p, dark_colour, k * dark_k, BlendMode::Multiply);
            }
            if let Some(s) = &light {
                *p = tinted(*p, light_colour, s.at(x, y)[3] * light_k, BlendMode::Screen);
            }
        }
    });
    out
}

pub fn rim(c: &Ctx, pic: &Pic) -> Pic {
    let (width, sigma) = (c.px("width"), c.px("soft") / 2.0);
    let (dx, dy) = c.direction("angle");
    let round = c.is_on("round");
    let (colour, mode) = (c.colour("colour"), c.blend("mode"));
    // The shape itself, pushed away from the light or worn off all around.
    let shape = if round { blur(pic, width / 2.0, width / 2.0) } else { blur(pic, sigma, sigma) };
    let mut out = pic.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate().filter(|(_, p)| p[3] > 0.0) {
            let (x, y) = (x0 + i as i32, y);
            let left = if round {
                // A straight edge is half gone right at the edge.
                2.0 * (1.0 - shape.at(x, y)[3])
            } else {
                1.0 - blend_at(&shape, x as f32 + 0.5 + dx * width, y as f32 + 0.5 + dy * width)[3]
            };
            *p = tinted(*p, colour, left.clamp(0.0, 1.0), mode);
        }
    });
    out
}

pub fn shadow_needs(c: &Ctx) -> IRect {
    let r = c.rect.union(&c.scene.rect());
    // The feet may be anywhere in here. More than this much past the frame a
    // shadow is hardly ever missed.
    r.inflate(r.width().max(r.height()) / 8)
}

pub fn shadow(c: &Ctx, pic: &Pic) -> Pic {
    let body = pic.content();
    let show_picture = c.choice("show") == 0;
    let mut out = if show_picture { pic.cropped(c.rect) } else { Pic::new(c.rect) };
    let height = c.part("height");
    let ground = if c.is_on("feet") { body.y1 as f32 } else { c.part("ground") * c.frame_size().1 };
    let lean = c.number("lean").to_radians().tan();
    let (ox, oy) = (c.px("x"), c.px("y"));
    if body.is_empty() || height == 0.0 {
        return out;
    }
    let m = Affine { a: 1.0, b: 0.0, c: -lean, d: height, e: ox + ground * lean, f: ground + oy - ground * height };
    let sigma = c.px("soft") / 2.0;
    let area = c.rect.inflate(blur_reach(sigma)).intersect(&m.map_rect(&body).inflate(blur_reach(sigma) + 3));
    let mut cast = warp(pic, &m, area);
    let fade = c.part("fade");
    if fade > 0.0 {
        let tall = (ground - body.y0 as f32).abs().max(1.0);
        cast.rows(|y, row| {
            let up = (ground + oy - y as f32) / height / tall;
            let k = 1.0 - fade * up.clamp(0.0, 1.0);
            row.iter_mut().for_each(|p| *p = p.map(|v| v * k));
        });
    }
    let cast = blur(&cast, sigma, sigma);
    let (colour, k) = (c.colour("colour"), c.part("strength"));
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate() {
            let s = cast.at(x0 + i as i32, y)[3] * k;
            if s > 0.0 {
                *p = over(with_alpha(colour, s), *p, BlendMode::Normal, false);
            }
        }
    });
    out
}

/// How much a pixel counts as a light, if those are brighter than `from`.
#[inline]
pub fn bright(p: [f32; 4], from: f32) -> f32 {
    if p[3] <= 0.0 {
        return 0.0;
    }
    let v = straight(p);
    // A lamp is one in any colour.
    let l = luma(v).max(0.8 * v[0].max(v[1]).max(v[2])) * shine(p);
    let t = ((l - from) / 0.15 + 0.5).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

pub fn glow(c: &Ctx, pic: &Pic) -> Pic {
    let sigma = c.px("size") / 2.0;
    let tint = c.colour("colour");
    if c.choice("type") == 1 {
        let soft = blur(pic, sigma, sigma);
        return pic.cropped(c.rect).with(&soft, |p, b| {
            let lit = screen(p, std::array::from_fn(|i| b[i] * tint[i]));
            // Partly washed out by the haze, partly brighter from it.
            std::array::from_fn(|i| 0.35 * p[i] + 0.45 * lit[i] + 0.2 * b[i])
        });
    }
    let from = c.part("from");
    let halo = c.choice("type") == 2;
    let bright = pic.clone().map(|p| {
        let k = bright(p, from);
        if halo {
            // Only red gets through the film and back, whatever colour the
            // light has, with a little of the others close to it.
            let l = 1.4 * luma([p[0], p[1], p[2]]) * k;
            let l = if l > 1.0 { l.min(shine(p)) } else { l };
            return [l * tint[0], l * tint[1] * 0.34, l * tint[2] * 0.12, p[3] * k];
        }
        [p[0] * tint[0] * k, p[1] * tint[1] * k, p[2] * tint[2] * k, p[3] * k]
    });
    // Strong close by, and reaching far: three sizes together.
    let parts = [0.18, 0.45, 1.0].map(|k| blur(&bright, sigma * k, sigma * k));
    let mut out = pic.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate() {
            let x = x0 + i as i32;
            let (a, b, d) = (parts[0].at(x, y), parts[1].at(x, y), parts[2].at(x, y));
            let light = std::array::from_fn(|i| (0.5 * a[i] + 0.5 * b[i] + 0.6 * d[i]).min(1.0));
            *p = screen(*p, light);
        }
    });
    out
}

pub fn wrap(c: &Ctx, pic: &Pic, back: Option<&Pic>) -> Pic {
    let Some(back) = back else { return pic.cropped(c.rect) };
    let sigma = c.px("size") / 2.0;
    let k = c.part("strength") * 2.0;
    let (light, edge) = (blur(back, sigma, sigma), blur(pic, sigma, sigma));
    let together = c.is_on("together");
    let mut out = pic.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate() {
            let x = x0 + i as i32;
            if p[3] > 0.0 {
                let near = (k * (1.0 - edge.at(x, y)[3])).clamp(0.0, 1.0);
                let l = light.at(x, y);
                *p = tinted(*p, straight(l), l[3] * near, BlendMode::Screen);
            }
            if together {
                *p = over(back.at(x, y), *p, BlendMode::Normal, false);
            }
        }
    });
    out
}

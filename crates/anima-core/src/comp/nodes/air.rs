//! Air between the camera and what is far away.

use super::color::luma;
use super::noise::clouds;
use super::Ctx;
use crate::pic::{self, straight, with_alpha, Pic};

pub fn drifts(c: &Ctx) -> bool {
    c.part("uneven") > 0.0 && (c.number("drift") != 0.0 || c.number("change") != 0.0)
}

pub fn haze(c: &Ctx, src: &Pic, depth: Option<&Pic>) -> Pic {
    let kind = c.choice("type");
    let colour = c.colour("colour");
    let (from, to) = (c.part("from"), c.part("to"));
    let (thick, uneven) = (c.part("amount"), c.part("uneven"));
    let h = c.frame_size().1;
    let size = c.px("size").max(1.0);
    let t = c.scene.seconds();
    let along = c.px("drift") * t / size;
    let change = c.part("change") * t * 0.5 + 0.37;
    let seed = c.number("seed").round() as u32 + 400;
    let light = c.part("light");
    let mut out = src.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate().filter(|(_, p)| p[3] > 0.0) {
            let x = x0 + i as i32;
            // 0 is here, 1 is as far away as there is.
            let far = match (kind, depth) {
                (1, _) => (y as f32 + 0.5) / h,
                (2, Some(d)) => {
                    let d = d.at(x, y);
                    1.0 - luma([d[0], d[1], d[2]])
                }
                _ => 1.0,
            };
            let k = if kind == 0 {
                1.0
            } else {
                let k = (far - from) / (to - from).abs().max(0.001) * (to - from).signum();
                k.clamp(0.0, 1.0)
            };
            let mut k = thick * k * k.sqrt();
            if k <= 0.0 {
                continue;
            }
            if uneven > 0.0 {
                // Banks of it lie flat.
                let (u, v) = ((x as f32 + 0.5) / size - along, (y as f32 + 0.5) / size * 2.4);
                let n = clouds(u, v, change, 4.0, seed) * 1.7;
                k *= (1.0 + uneven * (n * 1.4 - 0.25)).max(0.0);
            }
            let k = k.min(1.0);
            let v = straight(*p);
            // Bright things shine through.
            let through = 1.0 - light * luma(v) * luma(v);
            let k = k * through;
            let own = pic::light(*p);
            *p = with_alpha(std::array::from_fn(|i| own[i] + (colour[i] - own[i]) * k), p[3]);
        }
    });
    out
}

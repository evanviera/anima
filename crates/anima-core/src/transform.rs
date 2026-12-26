//! Affine resampling of drawings.

use crate::color::to_u8;
use crate::geom::{Affine, IRect};
use crate::image::{tile_rect, Image, TILE};

/// Transforms `src` by `m`, keeping only what lands inside `clip`. Whole-pixel
/// moves are lossless; everything else is bilinear, supersampled when shrinking.
pub fn transform(src: &Image, m: &Affine, clip: IRect) -> Image {
    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
    let is_move = *m == Affine::translate(m.e, m.f);
    if is_move && whole(m.e) && whole(m.f) {
        return src.translated(m.e.round() as i32, m.f.round() as i32);
    }
    let mut out = Image::new();
    let bounds = src.content_bounds();
    let Some(inv) = m.invert() else { return out };
    if bounds.is_empty() {
        return out;
    }
    let src_rect = bounds.inflate(1);
    let (w, h) = (src_rect.width(), src_rect.height());
    let px = src.read_rect(src_rect);
    let at = |x: i32, y: i32| -> [f32; 4] {
        if x >= 0 && y >= 0 && x < w && y < h {
            px[(y * w + x) as usize].map(|c| c as f32)
        } else {
            [0.0; 4]
        }
    };
    let sample = |x: f32, y: f32| -> [f32; 4] {
        let (x, y) = (x - src_rect.x0 as f32 - 0.5, y - src_rect.y0 as f32 - 0.5);
        let (fx, fy) = (x.floor(), y.floor());
        let (ax, ay, ix, iy) = (x - fx, y - fy, fx as i32, fy as i32);
        if ix < -1 || iy < -1 || ix >= w || iy >= h {
            return [0.0; 4];
        }
        let (a, b, c, d) = (at(ix, iy), at(ix + 1, iy), at(ix, iy + 1), at(ix + 1, iy + 1));
        std::array::from_fn(|i| {
            let top = a[i] + (b[i] - a[i]) * ax;
            let bot = c[i] + (d[i] - c[i]) * ax;
            top + (bot - top) * ay
        })
    };
    let shrink = inv.a.hypot(inv.b).max(inv.c.hypot(inv.d));
    let taps = shrink.ceil().clamp(1.0, 6.0) as i32;
    let norm = 1.0 / (255.0 * (taps * taps) as f32);

    out.update_tiles(m.map_rect(&bounds).inflate(1).intersect(&clip), |key, out| {
        let r = tile_rect(key);
        for (i, p) in out.iter_mut().enumerate() {
            let (x, y) = (r.x0 + i as i32 % TILE, r.y0 + i as i32 / TILE);
            let mut sum = [0f32; 4];
            for j in 0..taps {
                for k in 0..taps {
                    let ox = (k as f32 + 0.5) / taps as f32;
                    let oy = (j as f32 + 0.5) / taps as f32;
                    let (sx, sy) = inv.apply(x as f32 + ox, y as f32 + oy);
                    let s = sample(sx, sy);
                    (0..4).for_each(|c| sum[c] += s[c]);
                }
            }
            *p = sum.map(|v| to_u8(v * norm));
        }
    });
    out
}

/// Pastes `top` over `low` with normal blending.
pub fn paste(low: &Image, top: &Image) -> Image {
    let mut out = low.clone();
    for (key, t) in top.tiles() {
        if out.tile(key).is_none() {
            out.set_tile(key, Some(t.clone()));
        } else {
            out.update_tiles(tile_rect(key), |_, px| {
                for (d, s) in px.iter_mut().zip(t.px().iter()) {
                    let k = 255 - s[3] as u32;
                    *d = std::array::from_fn(|i| (s[i] as u32 + (d[i] as u32 * k + 127) / 255).min(255) as u8);
                }
            });
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: IRect = IRect::new(-500, -500, 500, 500);

    fn block() -> Image {
        let r = IRect::new(10, 20, 50, 40);
        Image::from_pixels(r, &vec![[200, 100, 0, 255]; r.area()])
    }
    fn mass(i: &Image) -> f64 {
        i.read_rect(CLIP).iter().map(|p| p[3] as f64 / 255.0).sum()
    }

    #[test]
    fn moves_are_lossless() {
        let out = transform(&block(), &Affine::translate(-30.0, 7.0), CLIP);
        assert_eq!(out.content_bounds(), IRect::new(-20, 27, 20, 47));
        assert_eq!(out.get(0, 30), [200, 100, 0, 255]);
    }

    #[test]
    fn area_follows_the_determinant() {
        let c = Affine::translate(-30.0, -30.0);
        for (m, k) in [
            (c.then(&Affine::rotate(0.6)), 1.0),
            (c.then(&Affine::scale(2.0, 3.0)), 6.0),
            (c.then(&Affine::scale(0.3, 0.3)), 0.09),
            (c.then(&Affine::scale(-1.0, 1.0)), 1.0),
        ] {
            let got = mass(&transform(&block(), &m, CLIP)) / 800.0;
            assert!((got - k).abs() < 0.03 * k.max(1.0), "{got} vs {k}");
        }
        assert!(transform(&block(), &Affine::scale(0.0, 1.0), CLIP).is_blank());
    }

    #[test]
    fn paste_is_over() {
        let top = Image::from_pixels(IRect::new(10, 20, 11, 21), &[[0, 0, 128, 128]]);
        let out = paste(&block(), &top);
        assert_eq!(out.get(10, 20), [100, 50, 128, 255]);
        assert_eq!(out.get(11, 20), [200, 100, 0, 255]);
    }
}

//! Small colour helpers. Everything is sRGB, blended in gamma space like
//! Photoshop and TVPaint do by default.

use crate::image::Px;

/// Straight (non-premultiplied) RGB in 0..=1.
pub type Rgb = [f32; 3];

#[inline]
pub fn to_u8(v: f32) -> u8 {
    (v * 255.0 + 0.5) as u8 // `as` saturates
}

pub fn premultiply(p: Px) -> Px {
    let a = p[3] as u32;
    let m = |c: u8| ((c as u32 * a + 127) / 255) as u8;
    [m(p[0]), m(p[1]), m(p[2]), p[3]]
}

pub fn unpremultiply(p: Px) -> Px {
    match p[3] as u32 {
        0 => [0; 4],
        255 => p,
        a => {
            let m = |c: u8| ((c as u32 * 255 + a / 2) / a).min(255) as u8;
            [m(p[0]), m(p[1]), m(p[2]), p[3]]
        }
    }
}

pub fn rgb_to_hsv([r, g, b]: Rgb) -> [f32; 3] {
    let max = r.max(g).max(b);
    let d = max - r.min(g).min(b);
    let h = if d <= 0.0 {
        0.0
    } else if max == r {
        ((g - b) / d).rem_euclid(6.0)
    } else if max == g {
        (b - r) / d + 2.0
    } else {
        (r - g) / d + 4.0
    };
    [h / 6.0, if max > 0.0 { d / max } else { 0.0 }, max]
}

/// Greys have no hue and black has no saturation: those stay as in `old`.
pub fn rgb_to_hsv_near(rgb: Rgb, old: [f32; 3]) -> [f32; 3] {
    let [h, s, v] = rgb_to_hsv(rgb);
    [if s > 0.0 { h } else { old[0] }, if v > 0.0 { s } else { old[1] }, v]
}

pub fn hsv_to_rgb([h, s, v]: [f32; 3]) -> Rgb {
    let h = h.rem_euclid(1.0) * 6.0;
    let f = |n: f32| {
        let k = (n + h).rem_euclid(6.0);
        v - v * s * k.min(4.0 - k).clamp(0.0, 1.0)
    };
    [f(5.0), f(3.0), f(1.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hsv_round_trips() {
        for c in [[1.0, 0.0, 0.0], [0.2, 0.7, 0.4], [0.1, 0.1, 0.9], [0.5, 0.5, 0.5]] {
            let back = hsv_to_rgb(rgb_to_hsv(c));
            for i in 0..3 {
                assert!((back[i] - c[i]).abs() < 1e-4, "{c:?} -> {back:?}");
            }
        }
    }

    #[test]
    fn premultiply_opaque_is_lossless() {
        assert_eq!(unpremultiply(premultiply([12, 200, 7, 255])), [12, 200, 7, 255]);
        assert_eq!(unpremultiply([0, 0, 0, 0]), [0; 4]);
    }
}

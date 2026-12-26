//! Layer blend modes. `shaders/composite.wgsl` in the app mirrors this file;
//! a GPU test there checks the two stay in agreement.

use crate::image::Px;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum BlendMode {
    #[default]
    Normal,
    Multiply,
    Screen,
    Overlay,
    Darken,
    Lighten,
    ColorDodge,
    ColorBurn,
    HardLight,
    SoftLight,
    Difference,
    Exclusion,
    Add,
    Subtract,
    LinearBurn,
}

impl BlendMode {
    pub const ALL: [BlendMode; 15] = [
        BlendMode::Normal,
        BlendMode::Multiply,
        BlendMode::Screen,
        BlendMode::Overlay,
        BlendMode::Darken,
        BlendMode::Lighten,
        BlendMode::ColorDodge,
        BlendMode::ColorBurn,
        BlendMode::HardLight,
        BlendMode::SoftLight,
        BlendMode::Difference,
        BlendMode::Exclusion,
        BlendMode::Add,
        BlendMode::Subtract,
        BlendMode::LinearBurn,
    ];

    pub fn label(self) -> &'static str {
        match self {
            BlendMode::Normal => "Normal",
            BlendMode::Multiply => "Multiply",
            BlendMode::Screen => "Screen",
            BlendMode::Overlay => "Overlay",
            BlendMode::Darken => "Darken",
            BlendMode::Lighten => "Lighten",
            BlendMode::ColorDodge => "Color Dodge",
            BlendMode::ColorBurn => "Color Burn",
            BlendMode::HardLight => "Hard Light",
            BlendMode::SoftLight => "Soft Light",
            BlendMode::Difference => "Difference",
            BlendMode::Exclusion => "Exclusion",
            BlendMode::Add => "Add",
            BlendMode::Subtract => "Subtract",
            BlendMode::LinearBurn => "Linear Burn",
        }
    }

    /// Stable index shared with the shader.
    pub fn index(self) -> u32 {
        Self::ALL.iter().position(|m| *m == self).unwrap() as u32
    }

    /// Blend function on straight colour channels: backdrop `b`, source `s`.
    #[inline]
    pub fn channel(self, b: f32, s: f32) -> f32 {
        match self {
            BlendMode::Normal => s,
            BlendMode::Multiply => b * s,
            BlendMode::Screen => b + s - b * s,
            BlendMode::Overlay => hard_light(s, b),
            BlendMode::Darken => b.min(s),
            BlendMode::Lighten => b.max(s),
            BlendMode::ColorDodge => {
                if b <= 0.0 {
                    0.0
                } else if s >= 1.0 {
                    1.0
                } else {
                    (b / (1.0 - s)).min(1.0)
                }
            }
            BlendMode::ColorBurn => {
                if b >= 1.0 {
                    1.0
                } else if s <= 0.0 {
                    0.0
                } else {
                    1.0 - ((1.0 - b) / s).min(1.0)
                }
            }
            BlendMode::HardLight => hard_light(b, s),
            BlendMode::SoftLight => {
                if s <= 0.5 {
                    b - (1.0 - 2.0 * s) * b * (1.0 - b)
                } else {
                    let d = if b <= 0.25 { ((16.0 * b - 12.0) * b + 4.0) * b } else { b.sqrt() };
                    b + (2.0 * s - 1.0) * (d - b)
                }
            }
            BlendMode::Difference => (b - s).abs(),
            BlendMode::Exclusion => b + s - 2.0 * b * s,
            BlendMode::Add => (b + s).min(1.0),
            BlendMode::Subtract => (b - s).max(0.0),
            BlendMode::LinearBurn => (b + s - 1.0).max(0.0),
        }
    }
}

fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        2.0 * b * s
    } else {
        let s = 2.0 * s - 1.0;
        b + s - b * s
    }
}

/// Composites premultiplied `src` over premultiplied `dst`.
#[inline]
pub fn over(dst: [f32; 4], src: [f32; 4], mode: BlendMode) -> [f32; 4] {
    let (sa, da) = (src[3], dst[3]);
    let mut out = [0.0; 4];
    out[3] = sa + da - sa * da;
    if mode == BlendMode::Normal || sa <= 0.0 || da <= 0.0 {
        for i in 0..3 {
            out[i] = src[i] + dst[i] * (1.0 - sa);
        }
        return out;
    }
    for i in 0..3 {
        let b = (dst[i] / da).min(1.0);
        let s = (src[i] / sa).min(1.0);
        out[i] = src[i] * (1.0 - da) + dst[i] * (1.0 - sa) + sa * da * mode.channel(b, s);
    }
    out
}

/// Composites a row of 8-bit source pixels onto a float accumulator.
pub fn over_row(dst: &mut [[f32; 4]], src: &[Px], opacity: f32, mode: BlendMode) {
    let k = opacity / 255.0;
    if mode == BlendMode::Normal {
        for (d, s) in dst.iter_mut().zip(src) {
            let s = s.map(|c| c as f32 * k);
            let keep = 1.0 - s[3];
            *d = std::array::from_fn(|i| s[i] + d[i] * keep);
        }
        return;
    }
    for (d, s) in dst.iter_mut().zip(src) {
        if s[3] != 0 {
            *d = over(*d, s.map(|c| c as f32 * k), mode);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_over_opaque() {
        let out = over([0.0, 0.0, 1.0, 1.0], [0.5, 0.0, 0.0, 0.5], BlendMode::Normal);
        assert_eq!(out, [0.5, 0.0, 0.5, 1.0]);
    }

    #[test]
    fn every_mode_is_bounded_and_ignores_transparent_source() {
        for mode in BlendMode::ALL {
            assert_eq!(BlendMode::ALL[mode.index() as usize], mode);
            for b in 0..=10 {
                for s in 0..=10 {
                    let v = mode.channel(b as f32 / 10.0, s as f32 / 10.0);
                    assert!((-1e-6..=1.000001).contains(&v), "{mode:?} {b} {s} = {v}");
                }
            }
            let d = [0.2, 0.3, 0.4, 0.8];
            assert_eq!(over(d, [0.0; 4], mode), d, "{mode:?}");
        }
    }

    #[test]
    fn multiply_over_white_is_source() {
        let out = over([1.0; 4], [0.25, 0.5, 0.75, 1.0], BlendMode::Multiply);
        assert_eq!(out, [0.25, 0.5, 0.75, 1.0]);
    }
}

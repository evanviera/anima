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
    VividLight,
    LinearLight,
    PinLight,
    HardMix,
    Divide,
    GrainExtract,
    GrainMerge,
    DarkerColor,
    LighterColor,
    Hue,
    Saturation,
    Color,
    Luminosity,
    /// Removes what is below.
    Erase,
    /// Folders only: contents blend straight into whatever is below.
    PassThrough,
}

impl BlendMode {
    /// Every mode a paint layer can use, in [`index`](Self::index) order.
    pub const ALL: [BlendMode; 29] = [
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
        BlendMode::VividLight,
        BlendMode::LinearLight,
        BlendMode::PinLight,
        BlendMode::HardMix,
        BlendMode::Divide,
        BlendMode::GrainExtract,
        BlendMode::GrainMerge,
        BlendMode::DarkerColor,
        BlendMode::LighterColor,
        BlendMode::Hue,
        BlendMode::Saturation,
        BlendMode::Color,
        BlendMode::Luminosity,
        BlendMode::Erase,
    ];

    /// The same modes the way menus group them.
    pub const GROUPS: [&'static [BlendMode]; 7] = [
        &[BlendMode::Normal, BlendMode::Erase],
        &[BlendMode::Darken, BlendMode::Multiply, BlendMode::ColorBurn, BlendMode::LinearBurn, BlendMode::DarkerColor],
        &[BlendMode::Lighten, BlendMode::Screen, BlendMode::ColorDodge, BlendMode::Add, BlendMode::LighterColor],
        &[
            BlendMode::Overlay,
            BlendMode::SoftLight,
            BlendMode::HardLight,
            BlendMode::VividLight,
            BlendMode::LinearLight,
            BlendMode::PinLight,
            BlendMode::HardMix,
        ],
        &[BlendMode::Difference, BlendMode::Exclusion, BlendMode::Subtract, BlendMode::Divide],
        &[BlendMode::GrainExtract, BlendMode::GrainMerge],
        &[BlendMode::Hue, BlendMode::Saturation, BlendMode::Color, BlendMode::Luminosity],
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
            BlendMode::VividLight => "Vivid Light",
            BlendMode::LinearLight => "Linear Light",
            BlendMode::PinLight => "Pin Light",
            BlendMode::HardMix => "Hard Mix",
            BlendMode::Divide => "Divide",
            BlendMode::GrainExtract => "Grain Extract",
            BlendMode::GrainMerge => "Grain Merge",
            BlendMode::DarkerColor => "Darker Color",
            BlendMode::LighterColor => "Lighter Color",
            BlendMode::Hue => "Hue",
            BlendMode::Saturation => "Saturation",
            BlendMode::Color => "Color",
            BlendMode::Luminosity => "Luminosity",
            BlendMode::Erase => "Erase",
            BlendMode::PassThrough => "Pass Through",
        }
    }

    /// Stable index shared with the shader.
    pub fn index(self) -> u32 {
        self as u32
    }

    /// Blend function on straight colours: backdrop `b`, source `s`.
    #[inline]
    pub fn mix(self, b: [f32; 3], s: [f32; 3]) -> [f32; 3] {
        match self {
            BlendMode::DarkerColor if lum(s) < lum(b) => s,
            BlendMode::DarkerColor => b,
            BlendMode::LighterColor if lum(s) > lum(b) => s,
            BlendMode::LighterColor => b,
            BlendMode::Hue => set_lum(set_sat(s, sat(b)), lum(b)),
            BlendMode::Saturation => set_lum(set_sat(b, sat(s)), lum(b)),
            BlendMode::Color => set_lum(s, lum(b)),
            BlendMode::Luminosity => set_lum(b, lum(s)),
            _ => std::array::from_fn(|i| self.channel(b[i], s[i])),
        }
    }

    /// The separable modes, one channel at a time.
    #[inline]
    fn channel(self, b: f32, s: f32) -> f32 {
        match self {
            BlendMode::Multiply => b * s,
            BlendMode::Screen => b + s - b * s,
            BlendMode::Overlay => hard_light(s, b),
            BlendMode::Darken => b.min(s),
            BlendMode::Lighten => b.max(s),
            BlendMode::ColorDodge => dodge(b, s),
            BlendMode::ColorBurn => burn(b, s),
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
            BlendMode::VividLight if s <= 0.5 => burn(b, 2.0 * s),
            BlendMode::VividLight => dodge(b, 2.0 * s - 1.0),
            BlendMode::LinearLight => (b + 2.0 * s - 1.0).clamp(0.0, 1.0),
            BlendMode::PinLight if s <= 0.5 => b.min(2.0 * s),
            BlendMode::PinLight => b.max(2.0 * s - 1.0),
            BlendMode::HardMix if b + s > 0.9999 => 1.0,
            BlendMode::HardMix => 0.0,
            BlendMode::Divide if b <= 0.0 => 0.0,
            BlendMode::Divide if b >= s => 1.0,
            BlendMode::Divide => b / s,
            BlendMode::GrainExtract => (b - s + HALF).clamp(0.0, 1.0),
            BlendMode::GrainMerge => (b + s - HALF).clamp(0.0, 1.0),
            _ => s,
        }
    }
}

/// Mid grey as an 8-bit value, so that grain at 128 changes nothing.
const HALF: f32 = 128.0 / 255.0;

fn dodge(b: f32, s: f32) -> f32 {
    if b <= 0.0 {
        0.0
    } else if s >= 1.0 {
        1.0
    } else {
        (b / (1.0 - s)).min(1.0)
    }
}

fn burn(b: f32, s: f32) -> f32 {
    if b >= 1.0 {
        1.0
    } else if s <= 0.0 {
        0.0
    } else {
        1.0 - ((1.0 - b) / s).min(1.0)
    }
}

fn lum(c: [f32; 3]) -> f32 {
    0.3 * c[0] + 0.59 * c[1] + 0.11 * c[2]
}

fn sat(c: [f32; 3]) -> f32 {
    c[0].max(c[1]).max(c[2]) - c[0].min(c[1]).min(c[2])
}

fn set_lum(c: [f32; 3], l: f32) -> [f32; 3] {
    let d = l - lum(c);
    let c = c.map(|v| v + d);
    let (n, x) = (c[0].min(c[1]).min(c[2]), c[0].max(c[1]).max(c[2]));
    if n < 0.0 {
        c.map(|v| l + (v - l) * l / (l - n))
    } else if x > 1.0 {
        c.map(|v| l + (v - l) * (1.0 - l) / (x - l))
    } else {
        c
    }
}

fn set_sat(c: [f32; 3], s: f32) -> [f32; 3] {
    let n = c[0].min(c[1]).min(c[2]);
    let range = sat(c);
    if range <= 0.0 {
        return [0.0; 3];
    }
    c.map(|v| (v - n) * s / range)
}

fn hard_light(b: f32, s: f32) -> f32 {
    if s <= 0.5 {
        2.0 * b * s
    } else {
        let s = 2.0 * s - 1.0;
        b + s - b * s
    }
}

/// Composites premultiplied `src` onto premultiplied `dst`. With `atop` the
/// source only shows where there already is something, which is what clipping
/// a layer to the one below means.
#[inline]
pub fn over(dst: [f32; 4], src: [f32; 4], mode: BlendMode, atop: bool) -> [f32; 4] {
    let (sa, da) = (src[3], dst[3]);
    if mode == BlendMode::Erase {
        return dst.map(|d| d * (1.0 - sa));
    }
    let bare = if atop { 0.0 } else { 1.0 - da };
    let mut out = [0.0; 4];
    out[3] = if atop { da } else { sa + da - sa * da };
    if mode == BlendMode::Normal || sa <= 0.0 || da <= 0.0 {
        let k = if atop { da } else { 1.0 };
        for i in 0..3 {
            out[i] = src[i] * k + dst[i] * (1.0 - sa);
        }
        return out;
    }
    // Modes know colours up to white. What is brighter is mixed as if it were
    // just white, and is as much brighter afterwards.
    let most = |p: [f32; 4]| p[0].max(p[1]).max(p[2]).max(p[3]);
    let (most_b, most_s) = (most(dst), most(src));
    let b: [f32; 3] = std::array::from_fn(|i| dst[i] / most_b);
    let s: [f32; 3] = std::array::from_fn(|i| src[i] / most_s);
    let k = sa * da * (most_b / da).max(most_s / sa);
    let m = mode.mix(b, s);
    for i in 0..3 {
        out[i] = src[i] * bare + dst[i] * (1.0 - sa) + k * m[i];
    }
    out
}

/// Composites a row of 8-bit source pixels onto a float accumulator.
pub fn over_row(dst: &mut [[f32; 4]], src: &[Px], opacity: f32, mode: BlendMode, atop: bool) {
    let k = opacity / 255.0;
    if mode == BlendMode::Normal && !atop {
        for (d, s) in dst.iter_mut().zip(src) {
            let s = s.map(|c| c as f32 * k);
            let keep = 1.0 - s[3];
            *d = std::array::from_fn(|i| s[i] + d[i] * keep);
        }
        return;
    }
    for (d, s) in dst.iter_mut().zip(src) {
        if s[3] != 0 {
            *d = over(*d, s.map(|c| c as f32 * k), mode, atop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normal_over_opaque() {
        let out = over([0.0, 0.0, 1.0, 1.0], [0.5, 0.0, 0.0, 0.5], BlendMode::Normal, false);
        assert_eq!(out, [0.5, 0.0, 0.5, 1.0]);
    }

    #[test]
    fn every_mode_is_bounded_and_ignores_transparent_source() {
        for mode in BlendMode::ALL {
            assert_eq!(BlendMode::ALL[mode.index() as usize], mode);
            for i in 0..11 * 11 * 11 {
                let v = [i % 11, i / 11 % 11, i / 121].map(|v| v as f32 / 10.0);
                for c in mode.mix(v, [v[2], v[0], v[1]]).into_iter().chain(mode.mix(v, [v[1]; 3])) {
                    assert!((-1e-5..=1.00001).contains(&c), "{mode:?} {v:?} = {c}");
                }
            }
            let d = [0.2, 0.3, 0.4, 0.8];
            assert_eq!(over(d, [0.0; 4], mode, false), d, "{mode:?}");
        }
    }

    #[test]
    fn multiply_over_white_is_source() {
        let out = over([1.0; 4], [0.25, 0.5, 0.75, 1.0], BlendMode::Multiply, false);
        assert_eq!(out, [0.25, 0.5, 0.75, 1.0]);
    }

    #[test]
    fn colour_modes_swap_the_right_component() {
        let (b, s) = ([0.8, 0.4, 0.2], [0.1, 0.3, 0.9]);
        assert!((lum(BlendMode::Color.mix(b, s)) - lum(b)).abs() < 1e-5);
        assert!((lum(BlendMode::Luminosity.mix(b, s)) - lum(s)).abs() < 1e-5);
        assert_eq!(BlendMode::Saturation.mix(b, [0.5; 3]).map(|c| (c - lum(b)).abs() < 1e-5), [true; 3]);
        assert_eq!(BlendMode::DarkerColor.mix(b, s), s);
        assert_eq!(BlendMode::LighterColor.mix(b, s), b);
    }

    #[test]
    fn atop_never_grows_the_shape_and_erase_removes() {
        let half = [0.25, 0.0, 0.0, 0.5];
        for mode in BlendMode::ALL {
            if mode != BlendMode::Erase {
                assert_eq!(over(half, [0.0, 0.5, 0.0, 0.5], mode, true)[3], 0.5, "{mode:?}");
                assert_eq!(over([0.0; 4], [0.0, 1.0, 0.0, 1.0], mode, true), [0.0; 4], "{mode:?}");
            }
        }
        assert_eq!(over(half, [0.0, 0.0, 0.0, 1.0], BlendMode::Erase, false), [0.0; 4]);
    }
}

//! Brush presets. The parameter set follows Photoshop's brush panel, so
//! imported `.abr` presets map onto it one to one.

mod direct;
mod presets;
mod shelf;
mod stamp;
mod stroke;
mod tip;

pub use presets::builtin;
pub use stroke::{steadied, InputSample, Path, Stroke, StrokeMode, StrokeParams};
pub use tip::{Pattern, Picture, TipBitmap};

use crate::geom::IRect;
use crate::image::Image;
use serde::{Deserialize, Serialize};
use std::sync::Arc;

/// What drives a dynamic parameter.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Control {
    #[default]
    Off,
    Fade,
    Pressure,
    Tilt,
    /// Stylus wheel. Kept for round-tripping; behaves like `Off`.
    Wheel,
    InitialDirection,
    Direction,
    InitialRotation,
    Rotation,
}

impl Control {
    /// Order used by Photoshop's `bVTy` field.
    pub const ALL: [Control; 9] = [
        Control::Off,
        Control::Fade,
        Control::Pressure,
        Control::Tilt,
        Control::Wheel,
        Control::InitialDirection,
        Control::Direction,
        Control::InitialRotation,
        Control::Rotation,
    ];
    pub fn label(self) -> &'static str {
        match self {
            Control::Off => "Off",
            Control::Fade => "Fade",
            Control::Pressure => "Pen pressure",
            Control::Tilt => "Pen tilt",
            Control::Wheel => "Stylus wheel",
            Control::InitialDirection => "Initial direction",
            Control::Direction => "Direction",
            Control::InitialRotation => "Initial rotation",
            Control::Rotation => "Rotation",
        }
    }
}

/// A parameter that varies from dab to dab.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Dynamic {
    pub control: Control,
    /// Number of dabs over which `Control::Fade` runs out.
    pub fade: u32,
    /// Random variation, 0..=1.
    pub jitter: f32,
    /// Value reached when the control is at zero, 0..=1.
    pub min: f32,
}

impl Dynamic {
    pub const OFF: Dynamic = Dynamic { control: Control::Off, fade: 25, jitter: 0.0, min: 0.0 };
    pub const fn pressure(min: f32) -> Self {
        Dynamic { control: Control::Pressure, min, ..Self::OFF }
    }
    pub const fn control(control: Control) -> Self {
        Dynamic { control, ..Self::OFF }
    }
    pub const fn with_jitter(self, jitter: f32) -> Self {
        Dynamic { jitter, ..self }
    }
}

impl Default for Dynamic {
    fn default() -> Self {
        Self::OFF
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum Tip {
    Round { hardness: f32 },
    Sampled(Arc<TipBitmap>),
}

/// The dab shape before any dynamics are applied.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Shape {
    pub tip: Tip,
    /// Diameter in pixels.
    pub size: f32,
    /// Degrees, counter-clockwise as shown in Photoshop.
    pub angle: f32,
    /// 0..=1, 1 is circular.
    pub roundness: f32,
    /// Distance between dabs as a fraction of the diameter.
    pub spacing: f32,
    pub flip_x: bool,
    pub flip_y: bool,
}

impl Shape {
    pub fn round(size: f32, hardness: f32, spacing: f32) -> Self {
        Shape { tip: Tip::Round { hardness }, size, angle: 0.0, roundness: 1.0, spacing, flip_x: false, flip_y: false }
    }
    pub fn sampled(tip: Arc<TipBitmap>, size: f32, spacing: f32) -> Self {
        Shape { tip: Tip::Sampled(tip), ..Self::round(size, 1.0, spacing) }
    }
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct ShapeDynamics {
    pub size: Dynamic,
    pub angle: Dynamic,
    pub roundness: Dynamic,
    pub flip_x: bool,
    pub flip_y: bool,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize)]
pub struct Scatter {
    /// `jitter` is the scatter distance in brush diameters (may exceed 1).
    pub amount: Dynamic,
    pub both_axes: bool,
    pub count: u32,
    pub count_dynamics: Dynamic,
}

/// How a texture or dual brush is combined with the dab mask.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum MaskBlend {
    #[default]
    Multiply,
    Subtract,
    Darken,
    Overlay,
    ColorDodge,
    ColorBurn,
    LinearBurn,
    HardMix,
    LinearHeight,
    Height,
}

impl MaskBlend {
    /// `m` is the brush mask, `t` the texture, `depth` the effect strength.
    #[inline]
    pub fn apply(self, m: f32, t: f32, depth: f32) -> f32 {
        if m <= 0.0 {
            return 0.0;
        }
        let r = match self {
            MaskBlend::Multiply => m * t,
            MaskBlend::Subtract => m - t,
            MaskBlend::Darken => m.min(t),
            MaskBlend::Overlay => {
                if m < 0.5 {
                    2.0 * m * t
                } else {
                    1.0 - 2.0 * (1.0 - m) * (1.0 - t)
                }
            }
            MaskBlend::ColorDodge => m / (1.0 - t).max(1e-4),
            MaskBlend::ColorBurn => 1.0 - (1.0 - m) / t.max(1e-4),
            MaskBlend::LinearBurn => m + t - 1.0,
            MaskBlend::HardMix => 3.0 * m - 2.0 * (1.0 - t),
            MaskBlend::LinearHeight => m * (2.0 * m + t - 1.0),
            MaskBlend::Height => 2.0 * m + t - 1.0,
        };
        m + (r.clamp(0.0, 1.0) - m) * depth
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Texture {
    pub pattern: Arc<Pattern>,
    pub scale: f32,
    pub invert: bool,
    /// -150..=150 / -50..=100, as in Photoshop.
    pub brightness: f32,
    pub contrast: f32,
    pub mode: MaskBlend,
    pub depth: f32,
    pub depth_dynamics: Dynamic,
    /// Apply per dab instead of to the finished stroke.
    pub each_tip: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DualBrush {
    pub shape: Shape,
    pub scatter: Option<Scatter>,
    pub mode: MaskBlend,
}

#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct ColorDynamics {
    /// Mix towards the background colour.
    pub fg_bg: Dynamic,
    pub hue: f32,
    pub saturation: f32,
    pub brightness: f32,
    /// -1..=1 shift of saturation.
    pub purity: f32,
    pub per_tip: bool,
}

/// How overlapping dabs of one stroke combine.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Buildup {
    /// Coverage adds up towards the stroke opacity, like Photoshop.
    #[default]
    Accumulate,
    /// The densest dab wins. Keeps ink edges perfectly anti-aliased.
    Max,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Brush {
    pub name: String,
    pub group: String,
    pub shape: Shape,
    pub dynamics: ShapeDynamics,
    pub scatter: Option<Scatter>,
    pub texture: Option<Texture>,
    pub dual: Option<DualBrush>,
    pub color: Option<ColorDynamics>,
    pub opacity: f32,
    pub flow: f32,
    pub opacity_dynamics: Dynamic,
    pub flow_dynamics: Dynamic,
    pub buildup: Buildup,
    /// Hard pixel edges when false: for pencil tests and flood-fill-safe line.
    pub antialias: bool,
    pub noise: bool,
    pub wet_edges: bool,
    /// Keep depositing paint while the pen rests.
    pub airbrush: bool,
    /// Stroke stabiliser strength, 0..=1.
    pub smoothing: f32,
    /// For brushes made from a drawing: its colours. The tip has its shape.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<Arc<Picture>>,
    /// Paint with the picture's colours instead of the current one.
    #[serde(default)]
    pub own_colors: bool,
}

impl Brush {
    pub fn new(name: &str, group: &str, shape: Shape) -> Self {
        Brush {
            name: name.into(),
            group: group.into(),
            shape,
            dynamics: ShapeDynamics::default(),
            scatter: None,
            texture: None,
            dual: None,
            color: None,
            opacity: 1.0,
            flow: 1.0,
            opacity_dynamics: Dynamic::OFF,
            flow_dynamics: Dynamic::OFF,
            buildup: Buildup::Accumulate,
            antialias: true,
            noise: false,
            wet_edges: false,
            airbrush: false,
            smoothing: 0.1,
            picture: None,
            own_colors: false,
        }
    }

    /// A brush that looks like (part of) a drawing. None if there is nothing.
    pub fn from_drawing(name: &str, image: &Image) -> Option<Self> {
        let r = image.content_bounds();
        if r.is_empty() {
            return None;
        }
        let picture = Picture::new(r.width() as usize, r.height() as usize, image.read_rect(r)).within(2048);
        let tip = TipBitmap::new(picture.width(), picture.height(), picture.px().iter().map(|p| p[3]).collect());
        // Dabs follow each other as closely as for other brushes, unless the
        // picture has colours of its own: then each one should be readable.
        let colored = picture.is_colored();
        let spacing = if colored { 1.0 } else { 0.1 };
        let shape = Shape::sampled(Arc::new(tip), r.width().max(r.height()) as f32, spacing);
        let smoothing = 0.0;
        Some(Brush { picture: Some(Arc::new(picture)), own_colors: colored, smoothing, ..Self::new(name, "", shape) })
    }

    /// The same tip for painting with hard edges: nothing about it leaves less
    /// paint in some places than in others.
    pub(crate) fn pencil(&self) -> Self {
        Brush {
            opacity: 1.0,
            flow: 1.0,
            opacity_dynamics: Dynamic::OFF,
            flow_dynamics: Dynamic::OFF,
            // Adding up would close the grain of a texture.
            buildup: Buildup::Max,
            antialias: false,
            noise: false,
            wet_edges: false,
            ..self.clone()
        }
    }

    pub(crate) fn stamps_picture(&self) -> bool {
        self.own_colors && self.picture.is_some()
    }

    /// A finger for smudging.
    pub fn smudge() -> Self {
        let mut b = Self::new("Smudge", "", Shape::round(40.0, 0.4, 0.06));
        b.flow = 0.6;
        b.flow_dynamics = Dynamic::pressure(0.5);
        b
    }

    /// Changes the size, keeping the dual brush in proportion.
    pub fn set_size(&mut self, size: f32) {
        let size = size.clamp(0.5, 5000.0);
        if let Some(d) = &mut self.dual {
            d.shape.size *= size / self.shape.size.max(0.01);
        }
        self.shape.size = size;
    }

    /// Paints a sample S-stroke with a pressure ramp, for brush pickers.
    pub fn preview(&self, w: u32, h: u32) -> Image {
        let mut b = self.clone();
        let max = h as f32 * 0.55;
        if b.shape.size > max {
            b.set_size(max);
        } else if b.shape.size < 3.0 {
            b.set_size(3.0);
        }
        b.smoothing = 0.0;
        let clip = IRect::from_size(w, h);
        let params = StrokeParams { seed: 7, ..StrokeParams::new([0.0; 3], clip) };
        let base = Arc::new(Image::new());
        let mut out = Image::new();
        let mut stroke = Stroke::new(&b, params, base);
        let margin = (b.shape.size * 0.6).max(6.0);
        const N: usize = 40;
        for i in 0..=N {
            let t = i as f32 / N as f32;
            stroke.push(InputSample {
                x: margin + t * (w as f32 - 2.0 * margin),
                y: h as f32 * 0.5 - (t * std::f32::consts::TAU).sin() * (h as f32 * 0.5 - margin).max(0.0) * 0.8,
                pressure: (t * std::f32::consts::PI).sin().powf(0.8) * 0.95 + 0.05,
                pen: true,
                time: i as f64 * 0.008,
                ..Default::default()
            });
        }
        stroke.finish();
        stroke.render(&mut out);
        out
    }
}

/// Small deterministic generator (xorshift64*), so strokes are reproducible.
#[derive(Clone, Debug)]
pub(crate) struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }
    /// 0..1
    pub fn unit(&mut self) -> f32 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 40) as f32 / (1u64 << 24) as f32
    }
    /// -1..1
    pub fn signed(&mut self) -> f32 {
        self.unit() * 2.0 - 1.0
    }
}

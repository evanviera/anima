//! Brush presets. The parameter set follows Photoshop's brush panel, so
//! imported `.abr` presets map onto it one to one.

mod direct;
mod presets;
mod shelf;
mod stamp;
pub(crate) mod stand_in;
mod stroke;
mod tip;

pub use presets::builtin;
pub use stroke::{steadied, InputSample, Path, Stroke, StrokeMode, StrokeParams};
pub use tip::{Pattern, Picture, TipBitmap};

use crate::blend::BlendMode;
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

/// At full depth the paint fills a texture this many times over.
const REACH: f32 = 10.0;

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
    /// Softer than Photoshop's: the depth fades the texture in and out.
    LinearHeight,
    Height,
    /// As in Photoshop: the depth is how far the paint reaches down into the
    /// texture, so little of it leaves the most grain. White is the deepest.
    PsLinearHeight,
    PsHeight,
}

impl MaskBlend {
    pub const ALL: [MaskBlend; 12] = [
        MaskBlend::Multiply,
        MaskBlend::Subtract,
        MaskBlend::Darken,
        MaskBlend::Overlay,
        MaskBlend::ColorDodge,
        MaskBlend::ColorBurn,
        MaskBlend::LinearBurn,
        MaskBlend::HardMix,
        MaskBlend::PsLinearHeight,
        MaskBlend::PsHeight,
        MaskBlend::LinearHeight,
        MaskBlend::Height,
    ];

    pub fn label(self) -> &'static str {
        match self {
            MaskBlend::Multiply => "Multiply",
            MaskBlend::Subtract => "Subtract",
            MaskBlend::Darken => "Darken",
            MaskBlend::Overlay => "Overlay",
            MaskBlend::ColorDodge => "Color Dodge",
            MaskBlend::ColorBurn => "Color Burn",
            MaskBlend::LinearBurn => "Linear Burn",
            MaskBlend::HardMix => "Hard Mix",
            MaskBlend::PsLinearHeight => "Linear Height",
            MaskBlend::PsHeight => "Height",
            MaskBlend::LinearHeight => "Soft Linear Height",
            MaskBlend::Height => "Soft Height",
        }
    }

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
            MaskBlend::PsLinearHeight | MaskBlend::PsHeight => {
                let paint = REACH * depth * m;
                let height = paint - t;
                let r = if self == MaskBlend::PsHeight { height } else { height.max(paint * (1.0 - t)) };
                return r.clamp(0.0, 1.0);
            }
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
    /// Mirror each mark of it at random.
    #[serde(default)]
    pub flip: bool,
}

/// How the pen is held, whatever the hand does. A mouse, which knows nothing
/// of this, takes all of it. A pen only what is meant to override it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pose {
    /// 0..=1
    pub pressure: f32,
    /// -1..=1 each, as in [`InputSample::tilt`].
    pub tilt: (f32, f32),
    /// Radians.
    pub rotation: f32,
    pub override_pressure: bool,
    pub override_tilt: (bool, bool),
    pub override_rotation: bool,
}

impl Default for Pose {
    fn default() -> Self {
        Pose {
            pressure: 1.0,
            tilt: (0.0, 0.0),
            rotation: 0.0,
            override_pressure: false,
            override_tilt: (false, false),
            override_rotation: false,
        }
    }
}

impl Pose {
    pub(crate) fn hold(&self, s: InputSample) -> InputSample {
        let pick = |over: bool, pose: f32, pen: f32| if over || !s.pen { pose } else { pen };
        InputSample {
            pressure: pick(self.override_pressure, self.pressure, s.pressure),
            tilt: (
                pick(self.override_tilt.0, self.tilt.0, s.tilt.0),
                pick(self.override_tilt.1, self.tilt.1, s.tilt.1),
            ),
            rotation: pick(self.override_rotation, self.rotation, s.rotation),
            pen: true,
            ..s
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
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

impl ColorDynamics {
    /// Whether it does anything at all.
    pub fn varies(&self) -> bool {
        let amounts = [self.fg_bg.jitter, self.hue, self.saturation, self.brightness, self.purity];
        self.fg_bg.control != Control::Off || amounts.iter().any(|v| *v != 0.0)
    }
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
    /// How the paint mixes with what is there. Only for plain painting: the
    /// other [`StrokeMode`]s have ways of their own.
    #[serde(default)]
    pub blend: BlendMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pose: Option<Pose>,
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
            blend: BlendMode::Normal,
            pose: None,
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

    fn varies_color(&self) -> bool {
        self.color.is_some_and(|c| c.varies())
    }

    /// Whether a preview shows more than where there is paint.
    pub fn is_colorful(&self) -> bool {
        self.varies_color() || self.stamps_picture()
    }

    /// Paints a sample S-stroke with a pressure ramp, for brush pickers. It is
    /// black, unless the brush varies its colour.
    pub fn preview(&self, w: u32, h: u32) -> Image {
        let mut b = self.clone();
        let max = h as f32 * 0.55;
        if b.shape.size > max {
            b.set_size(max);
        } else if b.shape.size < 3.0 {
            b.set_size(3.0);
        }
        b.smoothing = 0.0;
        // There is nothing below that it could mix with.
        b.blend = BlendMode::Normal;
        let clip = IRect::from_size(w, h);
        // Neither black nor grey has a hue that could change.
        let (color, background) =
            if self.varies_color() { ([0.9, 0.36, 0.16], [0.2, 0.5, 0.92]) } else { ([0.0; 3], [1.0; 3]) };
        let params = StrokeParams { seed: 7, background, ..StrokeParams::new(color, clip) };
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

//! What each node does. A node gets its pictures with at least the area it
//! asked for in [`needs`] and fills `ctx.rect`.

mod air;
mod bokeh;
mod brush;
mod camera;
mod color;
mod flare;
mod ink;
mod lens;
mod light;
mod noise;
mod shape;
mod source;
mod stock;
mod time;
mod worn;

pub use color::{curve_at, gradient_at};
pub use time::{gather, times, Moment, Times};

use super::eval::{go_on, hash_affine, Scene};
use super::{jumps, Kind, Node, Value};
use crate::blend::{over, BlendMode};
use crate::geom::IRect;
use crate::keyed::Keyed;
use crate::pic::{blur, blur_reach, Pic};
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

type Inputs<'a> = &'a [Option<Arc<Pic>>];

pub struct Ctx<'a> {
    pub node: &'a Node,
    pub scene: &'a Scene<'a>,
    /// What to work out, in pixels of the result.
    pub rect: IRect,
    /// The part of that which can end up in the picture.
    pub seen: IRect,
}

impl Ctx<'_> {
    fn number(&self, key: &str) -> f32 {
        let i = self.node.kind.spec().params.iter().position(|p| p.key == key).expect("it is in the list");
        self.value_at(i)
    }
    fn value_at(&self, i: usize) -> f32 {
        let Some(Value::Number(k)) = self.node.values.get(i) else { return 0.0 };
        let frame = self.scene.frame as i32;
        if jumps(&self.node.kind.spec().params[i].what) {
            // From one key to the next without anything between.
            return last_key(k, frame).round();
        }
        k.near(frame, self.scene.off)
    }
    /// Percent as 0..=1.
    pub fn part(&self, key: &str) -> f32 {
        self.number(key) / 100.0
    }
    /// Pixels of the project as pixels of the result.
    fn px(&self, key: &str) -> f32 {
        self.number(key) * self.scene.scale
    }
    fn is_on(&self, key: &str) -> bool {
        self.number(key) >= 0.5
    }
    fn choice(&self, key: &str) -> usize {
        self.number(key) as usize
    }
    fn blend(&self, key: &str) -> BlendMode {
        BlendMode::ALL.get(self.choice(key)).copied().unwrap_or_default()
    }
    fn colour(&self, key: &str) -> [f32; 3] {
        match self.node.value(key) {
            Some(Value::Colour(k)) => k.at(self.scene.frame as i32),
            _ => [0.0; 3],
        }
    }
    /// A direction from an angle in degrees.
    fn direction(&self, key: &str) -> (f32, f32) {
        let (s, c) = self.number(key).to_radians().sin_cos();
        (c, s)
    }
    /// Size of the frame in the result.
    fn frame_size(&self) -> (f32, f32) {
        let (w, h) = self.scene.size();
        (w as f32, h as f32)
    }
    /// A point given in percent of the frame.
    fn point(&self, x: &str, y: &str) -> (f32, f32) {
        let (w, h) = self.frame_size();
        (self.part(x) * w, self.part(y) * h)
    }

    /// Everything the person set, as it is at this frame.
    pub fn hash_values(&self, h: &mut DefaultHasher) {
        let frame = self.scene.frame as i32;
        for (i, v) in self.node.values.iter().enumerate() {
            match v {
                Value::Number(_) => self.value_at(i).to_bits().hash(h),
                Value::Colour(k) => k.at(frame).map(f32::to_bits).hash(h),
                Value::Source(s) => s.hash(h),
                Value::Pictures(p) => p.iter().for_each(|f| f.id.hash(h)),
                Value::Curves(c) => {
                    for line in c.iter() {
                        line.len().hash(h);
                        line.iter().for_each(|p| (p.0.to_bits(), p.1.to_bits()).hash(h));
                    }
                }
                Value::Gradient(g) => g.iter().for_each(|s| (s.0.to_bits(), s.1.map(f32::to_bits)).hash(h)),
                Value::Palette(p) => p.hash(h),
            }
        }
    }
}

fn last_key(k: &Keyed<f32>, frame: i32) -> f32 {
    let before = k.keys().iter().rev().find(|k| k.frame <= frame).or(k.keys().first());
    before.map_or(k.value, |k| k.value)
}

/// The part of an input that is needed to fill `c.rect`.
pub fn needs(c: &Ctx, input: usize) -> IRect {
    let r = c.rect;
    if r.is_empty() {
        return r;
    }
    let more = |by: f32| r.inflate(by.min(1e6).ceil() as i32);
    match c.node.kind {
        Kind::Mask if input == 1 => r.inflate(blur_reach(c.px("soft") / 2.0)),
        Kind::Tone if input == 1 => r.inflate(blur_reach(c.px("tone_soft") / 2.0)),
        Kind::Tone if input == 2 => r.inflate(blur_reach(c.px("light_soft") / 2.0)),
        Kind::Glare | Kind::Rays => flare::needs(c),
        Kind::Focus if input < 2 => more(c.px("size") / 2.0 + 9.0),
        Kind::Displace if input == 1 => shape::map_needs(c),
        _ if input > 0 && c.node.kind != Kind::LightWrap => r,
        Kind::Rim => more(c.px("width") + blur_reach(c.px("soft").max(c.px("width")) / 2.0) as f32 + 2.0),
        Kind::Shadow => light::shadow_needs(c),
        Kind::Glow => r.inflate(blur_reach(c.px("size") / 2.0)),
        Kind::LightWrap => r.inflate(blur_reach(c.px("size") / 2.0)),
        Kind::Blur => lens::blur_needs(c),
        Kind::LensBlur => more(c.px("size") / 2.0 + 9.0),
        Kind::Sharpen => lens::sharpen_needs(c),
        Kind::Lens => lens::lens_needs(c),
        Kind::Fringes => lens::fringes_needs(c),
        Kind::Shake => camera::shake_needs(c),
        Kind::Transform => shape::transform(c).invert().map_or(IRect::new(0, 0, 0, 0), |m| m.map_rect(&r).inflate(6)),
        Kind::Grow => more(c.px("size").abs() + c.px("soft") + 2.0),
        Kind::Distort => more(c.px("amount") + 2.0),
        Kind::Displace => shape::displace_needs(c),
        Kind::CornerPin => c.scene.rect().inflate(4),
        Kind::FilmGrain => stock::needs(c),
        Kind::Posterise => ink::posterise_needs(c),
        Kind::Outline => ink::outline_needs(c),
        Kind::Painterly => brush::needs(c),
        Kind::OldFilm => worn::old_film_needs(c),
        Kind::OldScreen => worn::old_screen_needs(c),
        _ => r,
    }
}

/// The part of an input that can end up in the picture, if `c.seen` of the
/// result can.
pub fn seen(c: &Ctx, input: usize) -> IRect {
    match c.node.kind {
        Kind::Transform if input == 0 => {
            shape::transform(c).invert().map_or(IRect::new(0, 0, 0, 0), |m| m.map_rect(&c.seen))
        }
        Kind::CornerPin if input == 0 => c.scene.rect(),
        _ => c.seen,
    }
}

/// Differs from frame to frame if the result does although nobody set
/// anything.
pub fn stamp(c: &Ctx) -> u64 {
    let step = |hold: &str| c.scene.frame as u64 / c.number(hold).round().max(1.0) as u64;
    let mut h = DefaultHasher::new();
    match c.node.kind {
        Kind::Layers => {
            let Some(Value::Source(s)) = c.node.value("source") else { return 0 };
            return c.scene.layers_stamp(s, c.is_on("paper"), c.is_on("camera"));
        }
        Kind::Picture => {
            source::file_at(c).map(|f| f.id).hash(&mut h);
            if c.is_on("camera") {
                hash_affine(&c.scene.camera(1.0), &mut h);
            }
        }
        Kind::Noise => {
            if c.number("change") != 0.0 || c.number("drift_x") != 0.0 || c.number("drift_y") != 0.0 {
                c.scene.frame.hash(&mut h);
            }
            if c.is_on("camera") {
                hash_affine(&c.scene.camera(1.0), &mut h);
            }
        }
        Kind::Shape if c.is_on("camera") => hash_affine(&c.scene.camera(1.0), &mut h),
        Kind::Rays if flare::shimmers(c) => c.scene.frame.hash(&mut h),
        Kind::Shake if camera::shakes(c) => step("hold").hash(&mut h),
        Kind::Distort if c.choice("type") == 2 => step("hold").hash(&mut h),
        Kind::Distort if c.number("speed") != 0.0 => c.scene.frame.hash(&mut h),
        Kind::Grain | Kind::FilmGrain => step("hold").hash(&mut h),
        // Scratches and what goes on in a tape move all the time.
        Kind::OldFilm | Kind::OldScreen => c.scene.frame.hash(&mut h),
        Kind::Outline if c.number("rough") > 0.0 => step("hold").hash(&mut h),
        Kind::Painterly if c.number("marks") > 0.0 && c.number("hold") >= 1.0 => step("hold").hash(&mut h),
        Kind::Haze if air::drifts(c) => c.scene.frame.hash(&mut h),
        _ => {}
    }
    h.finish()
}

pub fn run(c: &Ctx, inputs: Inputs) -> Pic {
    let first = || inputs.first().cloned().flatten();
    match c.node.kind {
        Kind::Layers => {
            let Some(Value::Source(s)) = c.node.value("source") else { return Pic::new(c.rect) };
            return c.scene.layers(s, c.is_on("paper"), c.is_on("camera"), c.rect, c.seen);
        }
        Kind::Picture => return go_on(source::picture(c), c.seen, None),
        Kind::Colour => return source::colour(c),
        Kind::Noise => return source::clouds(c),
        Kind::Shape => return source::shape(c),
        Kind::Mix => return mix(c, inputs),
        _ => {}
    }
    let Some(pic) = first() else {
        return match (c.node.kind, inputs.get(1).cloned().flatten()) {
            (Kind::LightWrap, Some(back)) if c.is_on("together") => back.cropped(c.rect),
            // The light of a layer by itself.
            (Kind::Glare, Some(own)) => flare::glare(c, &Pic::new(c.rect), Some(&own)),
            (Kind::Rays, Some(own)) => flare::rays(c, &Pic::new(c.rect), Some(&own)),
            _ => Pic::new(c.rect),
        };
    };
    // Dots, steps and brush strokes are print and paint: nothing shines there.
    // Nor does it in a map or in what comes off a screen.
    let print = matches!(
        c.node.kind,
        Kind::Halftone | Kind::Posterise | Kind::Painterly | Kind::Outline | Kind::OldFilm | Kind::OldScreen
    );
    let pic = if print { Arc::new(pic.limited().into_owned()) } else { pic };
    let map = inputs.get(1).cloned().flatten();
    let map = map.as_deref().map(Pic::limited);
    let map = map.as_deref();
    match c.node.kind {
        Kind::Mask => mask(c, &pic, map),
        Kind::Lamps => color::lamps(c, &pic),
        Kind::Adjust => color::adjust(c, &pic),
        Kind::Levels => color::levels(c, &pic),
        Kind::Curves => color::curves(c, &pic),
        Kind::Balance => color::balance(c, &pic),
        Kind::GradientMap => color::gradient_map(c, &pic),
        Kind::Flat => color::flat(c, &pic),
        Kind::Lut => color::lut(c, &pic),
        Kind::SelectColour => color::select(c, &pic),
        Kind::ReplaceColour => color::replace(c, &pic),
        Kind::Tone => light::tone(c, &pic, inputs[1].as_deref(), inputs[2].as_deref()),
        Kind::Rim => light::rim(c, &pic),
        Kind::Shadow => light::shadow(c, &pic),
        Kind::Glow => light::glow(c, &pic),
        Kind::Glare => flare::glare(c, &pic, inputs[1].as_deref()),
        Kind::Rays => flare::rays(c, &pic, inputs[1].as_deref()),
        Kind::LightWrap => light::wrap(c, &pic, inputs[1].as_deref()),
        Kind::Blur => lens::blur(c, &pic),
        Kind::LensBlur => bokeh::lens_blur(c, &pic),
        Kind::Focus => bokeh::focus(c, &pic, map),
        Kind::Sharpen => lens::sharpen(c, &pic),
        Kind::Lens => lens::lens(c, &pic),
        Kind::Fringes => lens::fringes(c, &pic),
        Kind::Vignette => lens::vignette(c, &pic),
        Kind::Shake => camera::shake(c, &pic),
        Kind::Letterbox => camera::letterbox(c, &pic),
        Kind::Transform => shape::moved(c, &pic),
        Kind::Grow => shape::grow(c, &pic),
        Kind::Distort => shape::distort(c, &pic),
        Kind::Displace => shape::displace(c, &pic, map),
        Kind::CornerPin => shape::corner_pin(c, &pic),
        // Without anything that moves there is nothing to gather.
        Kind::MotionBlur => match inputs.get(2).cloned().flatten() {
            Some(all) => all.cropped(c.rect),
            None => pic.cropped(c.rect),
        },
        Kind::Echo => time::echo(c, &pic, inputs.get(2).cloned().flatten().as_deref()),
        Kind::Grain => shape::grain(c, &pic),
        Kind::FilmGrain => stock::film_grain(c, &pic),
        Kind::Haze => air::haze(c, &pic, map),
        Kind::Halftone => ink::halftone(c, &pic),
        Kind::Posterise => ink::posterise(c, &pic),
        Kind::Outline => ink::outline(c, &pic),
        Kind::Painterly => brush::painterly(c, &pic),
        Kind::OldFilm => worn::old_film(c, &pic),
        Kind::OldScreen => worn::old_screen(c, &pic),
        // The output and anything that only passes on.
        _ => pic.cropped(c.rect),
    }
}

fn mix(c: &Ctx, inputs: Inputs) -> Pic {
    let low = inputs[0].as_ref().map_or_else(|| Pic::new(c.rect), |p| p.cropped(c.rect));
    let Some(top) = &inputs[1] else { return low };
    let (mode, k, inside) = (c.blend("mode"), c.part("strength"), c.is_on("inside"));
    let mask = inputs[2].as_deref();
    let mut out = low;
    let rect = c.rect;
    out.rows(|y, row| {
        for (i, d) in row.iter_mut().enumerate() {
            let x = rect.x0 + i as i32;
            let s = top.at(x, y);
            let k = k * mask.map_or(1.0, |m| m.at(x, y)[3]);
            if s[3] * k > 0.0 {
                *d = over(*d, s.map(|v| v * k), mode, inside);
            }
        }
    });
    out
}

fn mask(c: &Ctx, pic: &Pic, shape: Option<&Pic>) -> Pic {
    let (invert, strength) = (c.is_on("invert"), c.part("strength"));
    let bright = c.choice("by") == 1;
    // Without a shape there is nothing to see through.
    let nothing = Pic::new(c.rect);
    let sigma = c.px("soft") / 2.0;
    let soft = shape.filter(|_| sigma > 0.05).map(|s| blur(s, sigma, sigma));
    let shape = soft.as_ref().or(shape).unwrap_or(&nothing);
    let mut out = pic.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate() {
            let s = shape.at(x0 + i as i32, y);
            // Brightness of what is painted: nothing counts as black.
            let v = if bright { color::luma([s[0], s[1], s[2]]) } else { s[3] };
            let v = 1.0 - strength * (1.0 - if invert { 1.0 - v } else { v });
            *p = p.map(|c| c * v);
        }
    });
    out
}

/// Blends a colour into a pixel where it is painted, as much as `a` says.
fn tinted(d: [f32; 4], colour: [f32; 3], a: f32, mode: BlendMode) -> [f32; 4] {
    if a <= 0.0 || d[3] <= 0.0 {
        return d;
    }
    over(d, [colour[0] * a, colour[1] * a, colour[2] * a, a], mode, true)
}

/// A colour with another brightness. What gets too bright turns pale instead
/// of changing its hue.
fn luma_scaled(v: [f32; 3], to: f32) -> [f32; 3] {
    let l = color::luma(v);
    let v = if l > 1e-4 { v.map(|v| v * to / l) } else { [to; 3] };
    let most = v[0].max(v[1]).max(v[2]);
    if most <= 1.0 {
        return v;
    }
    let k = ((1.0 - to) / (most - to).max(1e-6)).clamp(0.0, 1.0);
    v.map(|v| (to + (v - to) * k).clamp(0.0, 1.0))
}

//! Gradients: colours that go over into each other between two points.

use crate::brush::{StrokeMode, StrokeParams};
use crate::color::Rgb;
use crate::geom::IRect;
use crate::image::{tile_rect, tiles_in, Image, Tile, TILE, TILE_LEN};
use crate::mask::Mask;
use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;
use std::sync::Arc;

/// How a gradient spreads out from its line.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    #[default]
    Linear,
    Radial,
    /// Once around the first point.
    Angle,
    /// The same to both sides of the first point.
    Reflected,
    Diamond,
}

impl Style {
    pub const ALL: [Style; 5] = [Style::Linear, Style::Radial, Style::Angle, Style::Reflected, Style::Diamond];

    pub fn label(self) -> &'static str {
        match self {
            Style::Linear => "Linear",
            Style::Radial => "Radial",
            Style::Angle => "Angle",
            Style::Reflected => "Reflected",
            Style::Diamond => "Diamond",
        }
    }
}

/// The colour of a stop. The first two are those of the moment.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Hue {
    Front,
    Back,
    Own(Rgb),
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stop {
    /// 0..=1 along the gradient.
    pub at: f32,
    pub color: Hue,
    pub opacity: f32,
    /// Where between this stop and the next one both are equally strong.
    #[serde(default = "half")]
    pub mid: f32,
}

fn half() -> f32 {
    0.5
}

impl Stop {
    pub fn new(at: f32, color: Hue, opacity: f32) -> Stop {
        Stop { at, color, opacity, mid: 0.5 }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Ramp {
    /// In their order, never empty.
    pub stops: Vec<Stop>,
    /// Colours mix as the eye sees them. Otherwise by their numbers, which can
    /// get grey or dark in the middle.
    pub smooth: bool,
}

impl Default for Ramp {
    fn default() -> Self {
        Ramp::new(&[(0.0, Hue::Front, 1.0), (1.0, Hue::Back, 1.0)])
    }
}

/// Straight colour and opacity.
pub type Shade = [f32; 4];

impl Ramp {
    pub fn new(stops: &[(f32, Hue, f32)]) -> Ramp {
        Ramp { stops: stops.iter().map(|s| Stop::new(s.0, s.1, s.2)).collect(), smooth: true }
    }

    pub fn presets() -> Vec<(&'static str, Ramp)> {
        use Hue::{Back, Front, Own};
        let own = |list: &[(f32, u32)]| {
            let rgb = |c: u32| [16, 8, 0].map(|s| (c >> s & 255) as f32 / 255.0);
            Ramp::new(&list.iter().map(|(at, c)| (*at, Own(rgb(*c)), 1.0)).collect::<Vec<_>>())
        };
        let (black, white) = (Own([0.0; 3]), Own([1.0; 3]));
        vec![
            ("Foreground to background", Ramp::default()),
            ("Foreground to transparent", Ramp::new(&[(0.0, Front, 1.0), (1.0, Front, 0.0)])),
            ("Background to transparent", Ramp::new(&[(0.0, Back, 1.0), (1.0, Back, 0.0)])),
            ("A band of the foreground", Ramp::new(&[(0.0, Front, 0.0), (0.5, Front, 1.0), (1.0, Front, 0.0)])),
            ("Shadow", Ramp::new(&[(0.0, black, 0.6), (1.0, black, 0.0)])),
            ("Light", Ramp::new(&[(0.0, white, 0.8), (1.0, white, 0.0)])),
            ("Black to white", Ramp::new(&[(0.0, black, 1.0), (1.0, white, 1.0)])),
            ("Day sky", own(&[(0.0, 0x2C6FB7), (0.6, 0x8FC1E8), (1.0, 0xE9F4F7)])),
            ("Sunset", own(&[(0.0, 0x2B2A5A), (0.4, 0x9C4668), (0.72, 0xF08A4B), (1.0, 0xFFD98A)])),
            ("Dusk", own(&[(0.0, 0x141B3C), (0.55, 0x4A4E86), (1.0, 0xD9A5B3)])),
            ("Night", own(&[(0.0, 0x05070F), (0.6, 0x10203E), (1.0, 0x2E4A6E)])),
            ("Sea", own(&[(0.0, 0x9BE0D8), (0.45, 0x2A8FA8), (1.0, 0x0B2F4F)])),
            ("Forest", own(&[(0.0, 0xD7E39B), (0.45, 0x5B8F4A), (1.0, 0x16332B)])),
            ("Fire", own(&[(0.0, 0xFFF3B0), (0.35, 0xFFB02E), (0.7, 0xE2461F), (1.0, 0x4A0D12)])),
            ("Gold", own(&[(0.0, 0x6B4413), (0.35, 0xE2B24A), (0.5, 0xFFF2B8), (0.65, 0xD9A03C), (1.0, 0x5E3A10)])),
            (
                "Rainbow",
                own(&[
                    (0.0, 0xE8413A),
                    (0.2, 0xF6A12F),
                    (0.38, 0xF7E34A),
                    (0.56, 0x4DB860),
                    (0.76, 0x3B8FD9),
                    (1.0, 0x8A4FBF),
                ]),
            ),
        ]
    }

    /// The colour at a place, with the colours of the moment.
    pub fn at(&self, t: f32, front: Rgb, back: Rgb) -> Shade {
        let color = |s: &Stop| match s.color {
            Hue::Front => front,
            Hue::Back => back,
            Hue::Own(c) => c,
        };
        let shade = |s: &Stop| {
            let [r, g, b] = color(s);
            [r, g, b, s.opacity]
        };
        match self.stops.iter().position(|s| s.at > t) {
            None => self.stops.last().map_or([0.0; 4], shade),
            Some(0) => shade(&self.stops[0]),
            Some(i) => {
                let (a, b) = (&self.stops[i - 1], &self.stops[i]);
                let x = ((t - a.at) / (b.at - a.at).max(1e-6)).clamp(0.0, 1.0);
                let mid = a.mid.clamp(0.02, 0.98);
                let x = if mid == 0.5 { x } else { x.powf(0.5f32.ln() / mid.ln()) };
                let [r, g, b2] = if self.smooth { mix_seen(color(a), color(b), x) } else { mix(color(a), color(b), x) };
                [r, g, b2, a.opacity + (b.opacity - a.opacity) * x]
            }
        }
    }

    pub fn is_opaque(&self) -> bool {
        self.stops.iter().all(|s| s.opacity >= 1.0)
    }

    /// Adds a stop that changes nothing yet and returns its number.
    pub fn insert(&mut self, at: f32, front: Rgb, back: Rgb) -> usize {
        let [r, g, b, a] = self.at(at, front, back);
        let i = self.stops.iter().position(|s| s.at > at).unwrap_or(self.stops.len());
        self.stops.insert(i, Stop::new(at, Hue::Own([r, g, b]), a));
        i
    }

    /// Moves a stop, but not past its neighbours.
    pub fn place(&mut self, i: usize, at: f32) {
        let low = if i > 0 { self.stops[i - 1].at } else { 0.0 };
        let high = self.stops.get(i + 1).map_or(1.0, |s| s.at);
        self.stops[i].at = at.clamp(low, high.max(low));
    }
}

fn mix(a: Rgb, b: Rgb, t: f32) -> Rgb {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Mixes in Oklab, where equal steps look equally large.
fn mix_seen(a: Rgb, b: Rgb, t: f32) -> Rgb {
    if a == b {
        return a;
    }
    from_oklab(mix(to_oklab(a), to_oklab(b), t)).map(|c| c.clamp(0.0, 1.0))
}

fn to_oklab(c: Rgb) -> Rgb {
    let [r, g, b] = c.map(|c| if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) });
    let l = (0.412_221_46 * r + 0.536_332_55 * g + 0.051_445_995 * b).cbrt();
    let m = (0.211_903_5 * r + 0.680_699_5 * g + 0.107_396_96 * b).cbrt();
    let s = (0.088_302_46 * r + 0.281_718_85 * g + 0.629_978_7 * b).cbrt();
    [
        0.210_454_26 * l + 0.793_617_8 * m - 0.004_072_047 * s,
        1.977_998_5 * l - 2.428_592_2 * m + 0.450_593_7 * s,
        0.025_904_037 * l + 0.782_771_77 * m - 0.808_675_77 * s,
    ]
}

fn from_oklab([l, a, b]: Rgb) -> Rgb {
    let cube = |v: f32| v * v * v;
    let x = cube(l + 0.396_337_78 * a + 0.215_803_76 * b);
    let y = cube(l - 0.105_561_346 * a - 0.063_854_17 * b);
    let z = cube(l - 0.089_484_18 * a - 1.291_485_5 * b);
    let line = [
        4.076_741_7 * x - 3.307_711_6 * y + 0.230_969_94 * z,
        -1.268_438 * x + 2.609_757_4 * y - 0.341_319_4 * z,
        -0.004_196_086_3 * x - 0.703_418_6 * y + 1.707_614_7 * z,
    ];
    line.map(|c| if c <= 0.003_130_8 { c * 12.92 } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 })
}

/// A gradient in its place.
#[derive(Clone, Debug)]
pub struct Gradient {
    pub style: Style,
    pub from: (f32, f32),
    pub to: (f32, f32),
    pub ramp: Ramp,
    pub reverse: bool,
    pub opacity: f32,
    /// Hides the steps between colours that are very close. The pattern stays
    /// in its place, so that it does not flicker from drawing to drawing.
    pub dither: bool,
}

/// Steps in the table of colours.
const STEPS: usize = 2048;

/// The colours of a ramp, looked up faster than they are mixed.
struct Table(Vec<Shade>);

impl Table {
    fn get(&self, t: f32) -> Shade {
        let x = t.clamp(0.0, 1.0) * STEPS as f32;
        let (i, k) = (x as usize, x.fract());
        let (a, b) = (self.0[i], self.0[(i + 1).min(STEPS)]);
        std::array::from_fn(|c| a[c] + (b[c] - a[c]) * k)
    }
}

impl Gradient {
    fn len(&self) -> f32 {
        (self.to.0 - self.from.0).hypot(self.to.1 - self.from.1)
    }

    /// How far along a place is: 0 at the first point, 1 at the second.
    fn way(&self, x: f32, y: f32) -> f32 {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let (px, py) = (x - self.from.0, y - self.from.1);
        let square = (dx * dx + dy * dy).max(1e-6);
        let (along, across) = ((px * dx + py * dy) / square, (py * dx - px * dy) / square);
        match self.style {
            Style::Linear => along,
            Style::Reflected => along.abs(),
            Style::Radial => along.hypot(across),
            Style::Diamond => along.abs() + across.abs(),
            Style::Angle => (across.atan2(along) / TAU).rem_euclid(1.0),
        }
    }

    /// What of the paper it reaches at least, if it ends in nothing.
    pub fn reach(&self) -> IRect {
        let (a, b, r) = (self.from, self.to, self.len());
        let (x, y) = match self.style {
            Style::Linear => ((a.0.min(b.0), a.0.max(b.0)), (a.1.min(b.1), a.1.max(b.1))),
            _ => ((a.0 - r, a.0 + r), (a.1 - r, a.1 + r)),
        };
        IRect::new(x.0.floor() as i32, y.0.floor() as i32, x.1.ceil() as i32, y.1.ceil() as i32)
    }

    /// Paints it on a drawing, on the part of `area` that is in the mask. None
    /// if that changes nothing.
    pub fn paint(&self, image: &Image, area: IRect, inside: Option<&Mask>, p: &StrokeParams) -> Option<Image> {
        if self.len() < 0.5 {
            return None;
        }
        let mode = if p.mode == StrokeMode::Smudge { StrokeMode::Color } else { p.mode };
        let masks: Vec<&Mask> = p.selection.as_deref().into_iter().chain(inside).collect();
        let mut area = masks.iter().fold(area.intersect(&p.clip), |a, m| a.intersect(&m.rect));
        if !matches!(mode, StrokeMode::Color | StrokeMode::Behind) {
            // The others only change paint that is there.
            area = area.intersect(&image.tile_bounds());
        }
        // Erasing goes by opacity. With colours that have all of it, it fades.
        let fades = mode == StrokeMode::Erase && self.ramp.is_opaque();
        let color = |i: usize| {
            let t = i as f32 / STEPS as f32;
            let t = if self.reverse { 1.0 - t } else { t };
            let [r, g, b, a] = if fades { [0.0, 0.0, 0.0, 1.0 - t] } else { self.ramp.at(t, p.color, p.background) };
            [r, g, b, a * self.opacity]
        };
        let table = Table((0..=STEPS).map(color).collect());
        let keys: Vec<_> = tiles_in(area).collect();
        let done: Vec<_> = keys
            .into_par_iter()
            .filter_map(|key| {
                let tr = tile_rect(key);
                let r = tr.intersect(&area);
                let mut px = image.tile(key).map_or_else(|| vec![[0u8; 4]; TILE_LEN], |t| t.px().to_vec());
                let mut changed = false;
                for y in r.y0..r.y1 {
                    let row = ((y - tr.y0) * TILE - tr.x0) as isize;
                    for x in r.x0..r.x1 {
                        let part = masks.iter().fold(1.0, |k, m| k * m.get(x, y) as f32 / 255.0);
                        if part <= 0.0 {
                            continue;
                        }
                        let t = self.way(x as f32 + 0.5, y as f32 + 0.5);
                        let mut c = table.get(t);
                        if self.style == Style::Angle {
                            c = self.soft_seam(&table, c, t, x, y);
                        }
                        let a = c[3] * part;
                        if a <= 0.0 {
                            continue;
                        }
                        let d = &mut px[(row + x as isize) as usize];
                        let v = mode.apply_f(d.map(|v| v as f32 / 255.0), [c[0], c[1], c[2]], a);
                        // Past its ends it is even.
                        let n = if self.dither && t > 0.0 && t < 1.0 { noise(x, y) } else { 0.5 };
                        let v = v.map(|v| (v * 255.0 + n) as u8);
                        changed |= v != *d;
                        *d = v;
                    }
                }
                changed.then(|| (key, Arc::new(Tile::new(px))))
            })
            .collect();
        if done.is_empty() {
            return None;
        }
        let mut out = image.clone();
        done.into_iter().for_each(|(key, t)| out.set_tile(key, Some(t)));
        Some(out)
    }

    /// Where the end of a turn meets its beginning, the edge gets smooth.
    fn soft_seam(&self, table: &Table, c: Shade, t: f32, x: i32, y: i32) -> Shade {
        let far = (x as f32 + 0.5 - self.from.0).hypot(y as f32 + 0.5 - self.from.1);
        let off = |t: f32| (t * TAU).sin() * far;
        let (k, other) = match t {
            t if t < 0.25 => (0.5 - off(t), 1.0),
            t if t > 0.75 => (0.5 + off(t), 0.0),
            _ => return c,
        };
        if k <= 0.0 {
            return c;
        }
        let o = table.get(other);
        std::array::from_fn(|i| c[i] + (o[i] - c[i]) * k.min(0.5))
    }
}

/// 0..1, evenly spread among neighbouring pixels.
fn noise(x: i32, y: i32) -> f32 {
    let v = 0.067_110_56 * x as f64 + 0.005_837_15 * y as f64;
    ((52.982_918_9 * v.rem_euclid(1.0)).rem_euclid(1.0) as f32).min(0.999)
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: IRect = IRect::new(0, 0, 400, 200);

    fn gradient(style: Style, from: (f32, f32), to: (f32, f32)) -> Gradient {
        Gradient { style, from, to, ramp: Ramp::default(), reverse: false, opacity: 1.0, dither: false }
    }

    fn params(mode: StrokeMode) -> StrokeParams {
        StrokeParams { mode, background: [1.0; 3], ..StrokeParams::new([0.0; 3], IRect::new(-500, -500, 900, 700)) }
    }

    fn paint(g: &Gradient) -> Image {
        g.paint(&Image::new(), AREA, None, &params(StrokeMode::Color)).unwrap()
    }

    #[test]
    fn oklab_goes_there_and_back() {
        for c in [[0.0; 3], [1.0; 3], [1.0, 0.0, 0.0], [0.1, 0.7, 0.3], [0.02, 0.01, 0.9]] {
            let back = from_oklab(to_oklab(c));
            assert!((0..3).all(|i| (back[i] - c[i]).abs() < 2e-3), "{c:?} {back:?}");
        }
    }

    #[test]
    fn it_goes_from_one_colour_to_the_other() {
        let mut g = gradient(Style::Linear, (100.0, 50.0), (300.0, 50.0));
        g.ramp.smooth = false;
        let i = paint(&g);
        assert_eq!((i.get(20, 100), i.get(380, 100)), ([0, 0, 0, 255], [255; 4]), "even past the ends");
        let mid = i.get(200, 10)[0];
        assert!((126..=130).contains(&mid) && i.get(200, 190)[0] == mid, "{mid}");
        assert!(i.get(-1, 5)[3] == 0 && i.get(400, 5)[3] == 0, "only where it should be");
        let r = Gradient { reverse: true, ..g };
        assert_eq!(paint(&r).get(20, 100), [255; 4]);
    }

    #[test]
    fn every_style_begins_at_the_first_point() {
        for style in Style::ALL {
            let i = paint(&gradient(style, (200.0, 100.0), (260.0, 100.0)));
            let v = |x: i32, y: i32| i.get(x, y)[0];
            assert!(style == Style::Angle || v(200, 100) < 12, "{style:?}");
            match style {
                Style::Linear => assert!(v(140, 100) == 0 && v(270, 20) == 255),
                Style::Reflected => assert!(v(130, 100) == 255 && v(200, 10) < 12),
                Style::Radial => assert!(v(200, 30) == 255 && v(130, 100) == 255 && v(242, 142) > 240),
                Style::Diamond => assert!(v(235, 135) == 255 && v(200, 50) < 255),
                Style::Angle => assert!(v(260, 102) < 40 && v(260, 97) > 220 && v(140, 100).abs_diff(128) < 50),
            }
        }
    }

    #[test]
    fn a_smooth_mix_stays_vivid() {
        let two = |smooth| Ramp { smooth, ..Ramp::default() }.at(0.5, [0.0, 0.0, 1.0], [1.0, 1.0, 0.0]);
        assert_eq!(two(false), [0.5, 0.5, 0.5, 1.0], "grey");
        let [r, g, b, _] = two(true);
        assert!(g > r.min(b) + 0.1, "{r} {g} {b}");
        let mut late = Ramp { smooth: false, ..Ramp::default() };
        late.stops[0].mid = 0.8;
        assert!((late.at(0.8, [0.0; 3], [1.0; 3])[0] - 0.5).abs() < 0.01);
    }

    #[test]
    fn dithering_has_no_steps_and_does_not_move() {
        let mut g = gradient(Style::Linear, (0.0, 0.0), (400.0, 0.0));
        g.ramp = Ramp::new(&[(0.0, Hue::Own([0.4; 3]), 1.0), (1.0, Hue::Own([0.42; 3]), 1.0)]);
        g.dither = true;
        let i = paint(&g);
        // The mean of a small part is between two steps, too.
        let mean = |x0: i32| {
            let part = i.read_rect(IRect::new(x0, 0, x0 + 10, 200));
            part.iter().map(|p| p[0] as f32).sum::<f32>() / part.len() as f32
        };
        for x in (0..390).step_by(10) {
            let want = 255.0 * (0.4 + 0.02 * (x as f32 + 5.0) / 400.0);
            assert!((mean(x) - want).abs() < 0.12, "{x}: {} {want}", mean(x));
        }
        assert!(paint(&g).read_rect(AREA) == i.read_rect(AREA));
        g.ramp = Ramp::new(&[(0.0, Hue::Front, 1.0), (1.0, Hue::Front, 0.0)]);
        let p = StrokeParams { color: [0.9, 0.5, 0.2], ..params(StrokeMode::Color) };
        let i = g.paint(&Image::new(), AREA, None, &p).unwrap();
        assert!(i.read_rect(AREA).iter().all(|p| p[..3].iter().all(|c| *c <= p[3])), "still premultiplied");
    }

    #[test]
    fn it_keeps_to_selections_and_to_paint() {
        let g = gradient(Style::Linear, (100.0, 0.0), (300.0, 0.0));
        let mask = Mask::full(IRect::new(150, 50, 250, 100));
        let i = g.paint(&Image::new(), AREA, Some(&mask), &params(StrokeMode::Color)).unwrap();
        assert!(i.content_bounds() == mask.rect);
        // Erasing fades out what is there, recolouring keeps its shape.
        let e = g.paint(&i, AREA, None, &params(StrokeMode::Erase)).unwrap();
        assert!(e.get(155, 60)[3] < 90 && e.get(245, 60)[3] > 170, "{:?} {:?}", e.get(155, 60), e.get(245, 60));
        let red = StrokeParams { color: [1.0, 0.0, 0.0], ..params(StrokeMode::Recolor) };
        let r = g.paint(&i, AREA, None, &red).unwrap();
        assert!(r.content_bounds() == mask.rect && r.get(152, 60)[0] == 255);
        assert!(g.paint(&Image::new(), AREA, None, &params(StrokeMode::Erase)).is_none());
        assert!(gradient(Style::Radial, (5.0, 5.0), (5.0, 5.0))
            .paint(&i, AREA, None, &params(StrokeMode::Color))
            .is_none());
    }

    #[test]
    fn stops_can_be_added_and_moved() {
        for (name, mut r) in Ramp::presets() {
            assert!(r.stops.is_sorted_by(|a, b| a.at <= b.at), "{name}");
            let before: Vec<Shade> = (0..=20).map(|i| r.at(i as f32 / 20.0, [0.2; 3], [0.9; 3])).collect();
            let i = r.insert(0.3, [0.2; 3], [0.9; 3]);
            for (k, b) in before.iter().enumerate() {
                let now = r.at(k as f32 / 20.0, [0.2; 3], [0.9; 3]);
                assert!((0..4).all(|c| (now[c] - b[c]).abs() < 0.02), "{name} {k}: {b:?} {now:?}");
            }
            r.place(i, 5.0);
            assert!(r.stops.is_sorted_by(|a, b| a.at <= b.at), "{name}");
        }
    }
}

//! Gradients: colours that go over into each other between two points.

use crate::brush::{StrokeMode, StrokeParams};
use crate::color::Rgb;
use crate::geom::IRect;
use crate::image::{tile_rect, tiles_in, Image, Tile, TILE, TILE_LEN, TILE_US};
use crate::mask::Mask;
use crate::paint;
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

/// The colours of a ramp, looked up faster than they are mixed: each with the
/// way to the next one.
struct Table(Box<[(Shade, Shade); STEPS + 1]>);

impl Table {
    fn new(color: impl Fn(f32) -> Shade) -> Table {
        let all: Vec<Shade> = (0..=STEPS).map(|i| color(i as f32 / STEPS as f32)).collect();
        let next = |i: usize| all[(i + 1).min(STEPS)];
        let all: Vec<_> = (0..=STEPS).map(|i| (all[i], std::array::from_fn(|c| next(i)[c] - all[i][c]))).collect();
        Table(all.try_into().expect("there is one for every step"))
    }

    /// `i` steps and a part `k` of the next one along.
    #[inline(always)]
    fn at(&self, i: i32, k: f32) -> Shade {
        let (a, way) = &self.0[(i as usize).min(STEPS)];
        let one = |c: usize| a[c] + way[c] * k;
        [one(0), one(1), one(2), one(3)]
    }

    fn get(&self, t: f32) -> Shade {
        let x = t.clamp(0.0, 1.0) * STEPS as f32;
        self.at(x as i32, x.fract())
    }

    fn row(&self, t: &[f32], out: &mut [Shade]) {
        let (mut at, mut part) = ([0i32; TILE_US], [0f32; TILE_US]);
        for ((t, i), k) in t.iter().zip(&mut at).zip(&mut part) {
            let x = t.clamp(0.0, 1.0) * STEPS as f32;
            *i = x as i32;
            *k = x - *i as f32;
        }
        out.iter_mut().zip(&at).zip(&part).for_each(|((o, i), k)| *o = self.at(*i, *k));
    }

    fn is_opaque(&self) -> bool {
        self.0.iter().all(|s| s.0[3] == 1.0)
    }
}

/// One row of a tile, and what is known about its pixels.
struct Row {
    /// How far along the gradient they are.
    t: [f32; TILE_US],
    /// How far they are from the line where a turn ends and begins.
    seam: [f32; TILE_US],
    noise: [f32; TILE_US],
    part: [f32; TILE_US],
}

impl Row {
    fn new() -> Row {
        Row { t: [0.0; TILE_US], seam: [f32::MAX; TILE_US], noise: [0.5; TILE_US], part: [1.0; TILE_US] }
    }
}

/// What a tile gets.
#[derive(Clone, Copy)]
enum Even {
    /// The same colour all over.
    Yes(Shade),
    No,
}

impl Gradient {
    fn len(&self) -> f32 {
        (self.to.0 - self.from.0).hypot(self.to.1 - self.from.1)
    }

    /// How far along the middles of the pixels in a row are: 0 at the first
    /// point, 1 at the second.
    fn ways(&self, x: i32, y: i32, row: &mut Row) {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let square = (dx * dx + dy * dy).max(1e-6);
        let py = y as f32 + 0.5 - self.from.1;
        // Written so that computers do many of them at once.
        macro_rules! each {
            ($way:expr) => {
                for (i, t) in row.t.iter_mut().enumerate() {
                    let px = (x + i as i32) as f32 + 0.5 - self.from.0;
                    let (along, across) = ((px * dx + py * dy) / square, (py * dx - px * dy) / square);
                    *t = $way(along, across);
                }
            };
        }
        match self.style {
            Style::Linear => each!(|a: f32, _| a),
            Style::Reflected => each!(|a: f32, _| a.abs()),
            Style::Radial => each!(|a: f32, b: f32| (a * a + b * b).sqrt()),
            Style::Diamond => each!(|a: f32, b: f32| a.abs() + b.abs()),
            Style::Angle => {
                each!(turn);
                let long = square.sqrt();
                for (i, s) in row.seam.iter_mut().enumerate() {
                    let px = (x + i as i32) as f32 + 0.5 - self.from.0;
                    let far = (py * dx - px * dy).abs() / long;
                    // On the other side there is none.
                    *s = if px * dx + py * dy > 0.0 { far } else { f32::MAX };
                }
            }
        }
    }

    /// Whether a part of the paper lies past one of the ends.
    fn even(&self, r: &IRect, table: &Table) -> Even {
        let (dx, dy) = (self.to.0 - self.from.0, self.to.1 - self.from.1);
        let square = (dx * dx + dy * dy).max(1e-6);
        let (x0, x1) = (r.x0 as f32 - self.from.0, r.x1 as f32 - self.from.0);
        let (y0, y1) = (r.y0 as f32 - self.from.1, r.y1 as f32 - self.from.1);
        let along = [(x0, y0), (x1, y0), (x0, y1), (x1, y1)].map(|(x, y)| (x * dx + y * dy) / square);
        let (low, high) = along.iter().fold((f32::MAX, f32::MIN), |(l, h), a| (l.min(*a), h.max(*a)));
        // Not closer to an end than numbers can be wrong.
        const SURE: f32 = 1e-3;
        // The closest place to the first point.
        let near = (0f32.clamp(x0, x1).hypot(0f32.clamp(y0, y1))) / square.sqrt();
        let past = match self.style {
            Style::Linear if high < -SURE => return Even::Yes(table.get(0.0)),
            Style::Linear => low,
            Style::Reflected => low.max(-high),
            Style::Radial | Style::Diamond => near,
            Style::Angle => 0.0,
        };
        if past > 1.0 + SURE {
            Even::Yes(table.get(1.0))
        } else {
            Even::No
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
        let table = Table::new(|t| {
            let t = if self.reverse { 1.0 - t } else { t };
            let [r, g, b, a] = if fades { [0.0, 0.0, 0.0, 1.0 - t] } else { self.ramp.at(t, p.color, p.background) };
            [r, g, b, a * self.opacity]
        });
        let covers = mode == StrokeMode::Color && masks.is_empty() && table.is_opaque();
        let keys: Vec<_> = tiles_in(area).collect();
        let done: Vec<_> = keys
            .into_par_iter()
            .filter_map(|key| {
                let tr = tile_rect(key);
                let r = tr.intersect(&area);
                let old = image.tile(key);
                if old.is_none() && !matches!(mode, StrokeMode::Color | StrokeMode::Behind) {
                    return None;
                }
                let was = old.map_or(Some([0; 4]), |t| t.color());
                let even = self.even(&r, &table);
                if let Even::Yes(c) = even {
                    let rgb = [c[0], c[1], c[2]];
                    if c[3] <= 0.0 {
                        return None;
                    }
                    if let Some(d) = was.filter(|_| r == tr && masks.is_empty()) {
                        // All pixels become the same.
                        let new = mode.apply(d, rgb, c[3]);
                        return (new != d).then(|| (key, Arc::new(Tile::solid(new))));
                    }
                }
                let before = old.map(|t| t.px());
                let mut px = before.as_ref().map_or_else(|| vec![[0u8; 4]; TILE_LEN], |t| t.to_vec());
                let (mut now, mut new) = (Row::new(), [[0.0; 4]; TILE_US]);
                let n = r.width() as usize;
                for y in r.y0..r.y1 {
                    if !masks.is_empty() && !shares(&masks, r.x0, y, &mut now.part[..n]) {
                        continue;
                    }
                    let from = ((y - tr.y0) * TILE + r.x0 - tr.x0) as usize;
                    let px = &mut px[from..from + n];
                    if let Even::Yes(c) = even {
                        now.part[..n].iter_mut().for_each(|p| *p *= c[3]);
                        paint::run(mode, px, [c[0], c[1], c[2]], &now.part[..n]);
                        now.part.fill(1.0);
                        continue;
                    }
                    self.ways(r.x0, y, &mut now);
                    if self.dither {
                        noises(r.x0, y, &mut now.noise);
                        // Past its ends it is even.
                        for (n, t) in now.noise.iter_mut().zip(&now.t) {
                            *n = if *t > 0.0 && *t < 1.0 { *n } else { 0.5 };
                        }
                    }
                    let (new, up) = (&mut new[..n], &now.noise[..n]);
                    table.row(&now.t, new);
                    if self.style == Style::Angle {
                        soften(&table, &now, new);
                    }
                    if covers {
                        paint::fresh(px, new, up);
                        continue;
                    }
                    if !masks.is_empty() {
                        new.iter_mut().zip(&now.part).for_each(|(c, p)| c[3] *= p);
                    }
                    paint::shades(mode, px, new, up);
                }
                let same = before.map_or_else(|| px.iter().all(|p| *p == [0; 4]), |b| b[..] == px[..]);
                (!same).then(|| (key, Arc::new(Tile::new(px))))
            })
            .collect();
        if done.is_empty() {
            return None;
        }
        let mut out = image.clone();
        done.into_iter().for_each(|(key, t)| out.set_tile(key, Some(t)));
        Some(out)
    }
}

/// Where the end of a turn meets its beginning, the edge gets smooth.
fn soften(table: &Table, row: &Row, new: &mut [Shade]) {
    for ((c, seam), t) in new.iter_mut().zip(&row.seam).zip(&row.t).filter(|p| *p.0 .1 < 0.5) {
        let other = table.get(if *t < 0.5 { 1.0 } else { 0.0 });
        *c = std::array::from_fn(|i| c[i] + (other[i] - c[i]) * (0.5 - seam));
    }
}

/// The angle of a place, 0 to 1 once around.
#[inline(always)]
fn turn(along: f32, across: f32) -> f32 {
    let (x, y) = (along.abs(), across.abs());
    let (low, high) = (x.min(y), x.max(y).max(1e-30));
    let (r, s) = (low / high, (low / high) * (low / high));
    // The arc tangent up to an eighth of a turn, right to seven digits.
    const WAY: [f32; 8] = [
        -0.004_054_554,
        0.021_862_91,
        -0.055_912_256,
        0.096_421_92,
        -0.139_086_28,
        0.199_465_65,
        -0.333_298_6,
        0.999_999_34,
    ];
    let a = r * WAY.iter().fold(0.0, |p, w| p * s + w);
    let a = if y > x { TAU / 4.0 - a } else { a };
    let a = if along < 0.0 { TAU / 2.0 - a } else { a };
    let t = a / TAU;
    // Just below 0 is not 1 but nearly.
    if across < 0.0 {
        (1.0 - t).min(1.0 - f32::EPSILON)
    } else {
        t
    }
}

/// How much of each pixel in a row is in all of the masks. False if none is.
fn shares(masks: &[&Mask], x: i32, y: i32, out: &mut [f32]) -> bool {
    out.fill(1.0);
    for m in masks {
        let Some((at, part)) = m.row(x, y, out.len()) else { return false };
        out[..at].fill(0.0);
        out[at + part.len()..].fill(0.0);
        out[at..].iter_mut().zip(part).for_each(|(k, m)| *k = *k * *m as f32 / 255.0);
    }
    out.iter().any(|k| *k > 0.0)
}

/// 0..1, evenly spread among neighbouring pixels.
pub(crate) fn noises(x: i32, y: i32, out: &mut [f32]) {
    let down = 0.005_837_15 * y as f64;
    // Numbers of this size have no room for a fraction, so adding it rounds.
    // Computers do that for several at once, which goes for few other ways.
    const LARGE: f64 = 6_755_399_441_055_744.0;
    let rest = |v: f64| {
        let r = v - ((v + LARGE) - LARGE);
        r + if r < 0.0 { 1.0 } else { 0.0 }
    };
    for (i, n) in out.iter_mut().enumerate() {
        let v = 0.067_110_56 * (x + i as i32) as f64 + down;
        *n = (rest(52.982_918_9 * rest(v)) as f32).min(0.999);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::Px;

    const AREA: IRect = IRect::new(0, 0, 400, 200);

    /// How far along a place is, one at a time.
    fn way(g: &Gradient, x: f32, y: f32) -> f32 {
        let (dx, dy) = (g.to.0 - g.from.0, g.to.1 - g.from.1);
        let (px, py) = (x - g.from.0, y - g.from.1);
        let square = (dx * dx + dy * dy).max(1e-6);
        let (along, across) = ((px * dx + py * dy) / square, (py * dx - px * dy) / square);
        match g.style {
            Style::Linear => along,
            Style::Reflected => along.abs(),
            Style::Radial => along.hypot(across),
            Style::Diamond => along.abs() + across.abs(),
            Style::Angle => (across.atan2(along) / TAU).rem_euclid(1.0),
        }
    }

    fn noise(x: i32, y: i32) -> f32 {
        let v = 0.067_110_56 * x as f64 + 0.005_837_15 * y as f64;
        ((52.982_918_9 * v.rem_euclid(1.0)).rem_euclid(1.0) as f32).min(0.999)
    }

    /// How it was done before, a pixel at a time.
    fn plain(g: &Gradient, image: &Image, area: IRect, masks: &[&Mask], p: &StrokeParams) -> Vec<Px> {
        let fades = p.mode == StrokeMode::Erase && g.ramp.is_opaque();
        let shade = |i: usize| {
            let t = i as f32 / STEPS as f32;
            let t = if g.reverse { 1.0 - t } else { t };
            let [r, gr, b, a] = if fades { [0.0, 0.0, 0.0, 1.0 - t] } else { g.ramp.at(t, p.color, p.background) };
            [r, gr, b, a * g.opacity]
        };
        let table: Vec<Shade> = (0..=STEPS).map(shade).collect();
        let get = |t: f32| -> Shade {
            let x = t.clamp(0.0, 1.0) * STEPS as f32;
            let (i, k) = (x as usize, x.fract());
            let (a, b) = (table[i], table[(i + 1).min(STEPS)]);
            std::array::from_fn(|c| a[c] + (b[c] - a[c]) * k)
        };
        let soft = |c: Shade, t: f32, x: i32, y: i32| {
            let far = (x as f32 + 0.5 - g.from.0).hypot(y as f32 + 0.5 - g.from.1);
            let off = |t: f32| (t * TAU).sin() * far;
            let (k, other) = match t {
                t if t < 0.25 => (0.5 - off(t), 1.0),
                t if t > 0.75 => (0.5 + off(t), 0.0),
                _ => return c,
            };
            if k <= 0.0 {
                return c;
            }
            let o = get(other);
            std::array::from_fn(|i| c[i] + (o[i] - c[i]) * k.min(0.5))
        };
        let one = |x: i32, y: i32| {
            let d = image.get(x, y);
            let part = masks.iter().fold(1.0, |k, m| k * m.get(x, y) as f32 / 255.0);
            let t = way(g, x as f32 + 0.5, y as f32 + 0.5);
            let mut c = get(t);
            if g.style == Style::Angle {
                c = soft(c, t, x, y);
            }
            let a = c[3] * part;
            if a <= 0.0 {
                return d;
            }
            let v = p.mode.apply_f(d.map(|v| v as f32 / 255.0), [c[0], c[1], c[2]], a);
            let n = if g.dither && t > 0.0 && t < 1.0 { noise(x, y) } else { 0.5 };
            v.map(|v| (v * 255.0 + n) as u8)
        };
        (area.y0..area.y1).flat_map(|y| (area.x0..area.x1).map(move |x| (x, y))).map(|(x, y)| one(x, y)).collect()
    }

    #[test]
    fn whole_rows_give_the_same_as_one_pixel_at_a_time() {
        let mut rng = crate::brush::Rng::new(11);
        let area = IRect::new(-140, -30, 420, 300);
        let mut px: Vec<Px> = vec![[0; 4]; area.area()];
        // Some of all there is: nothing, one colour, and colours of all kinds.
        for (i, p) in px.iter_mut().enumerate() {
            let x = i as i32 % area.width();
            *p = match x {
                0..130 => [0; 4],
                130..300 => [40, 80, 120, 160],
                _ => {
                    let a = (rng.unit() * 255.0) as u8;
                    [a / 3, a / 2, a, a]
                }
            };
        }
        let base = Image::from_pixels(area, &px);
        let mask = Mask::polygon(area, &[(-100.0, 0.0), (400.0, 20.0), (150.0, 290.0)]);
        let ramps = [
            Ramp::default(),
            Ramp::new(&[(0.0, Hue::Front, 1.0), (1.0, Hue::Front, 0.0)]),
            Ramp::new(&[(0.2, Hue::Front, 0.3), (0.5, Hue::Back, 1.0), (0.8, Hue::Own([0.1, 0.9, 0.4]), 0.6)]),
        ];
        let mut n = 0;
        for style in Style::ALL {
            for mode in StrokeMode::ALL.into_iter().filter(|m| *m != StrokeMode::Smudge) {
                for ramp in &ramps {
                    n += 1;
                    let mut at = || (rng.unit() * 420.0 - 40.0, rng.unit() * 280.0);
                    let (from, to) = (at(), at());
                    let g = Gradient {
                        style,
                        from,
                        to,
                        ramp: ramp.clone(),
                        reverse: n % 3 == 0,
                        opacity: if n % 4 == 0 { 0.6 } else { 1.0 },
                        dither: n % 5 != 0,
                    };
                    let p = StrokeParams { color: [0.9, 0.2, 0.4], ..params(mode) };
                    let masks: &[&Mask] = if n % 2 == 0 { &[&mask] } else { &[] };
                    let new = g.paint(&base, area, masks.first().copied(), &p).unwrap_or_else(|| base.clone());
                    let (new, old) = (new.read_rect(area), plain(&g, &base, area, masks, &p));
                    let far = |(a, b): (&Px, &Px)| (0..4).map(|c| a[c].abs_diff(b[c])).max().unwrap();
                    let off = new.iter().zip(&old).map(far).filter(|d| *d > 0).count();
                    // What is right between two steps may go to the other one.
                    let most = new.iter().zip(&old).map(far).max().unwrap();
                    let few = area.area() / 100;
                    assert!(off <= few && most <= 1, "{style:?} {mode:?} {n}: {off} pixels, by {most}");
                }
            }
        }
    }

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

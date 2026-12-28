//! Turns pen samples into pixels.
//!
//! ```text
//! samples -> stabiliser -> smooth curve -> dabs -> coverage mask -> tiles
//! ```
//!
//! Coverage accumulates in 32-bit float per-stroke masks and is composited
//! onto the *original* pixels each time, so low-flow strokes stay free of
//! 8-bit banding and stroke opacity never compounds. Only tiles touched since
//! the last [`Stroke::render`] are recomputed, in parallel.

use super::direct::Direct;
use super::shelf::Shelf;
use super::stamp::{grain, Placement};
use super::*;
use crate::between::{self, Color, Ends, Seen};
use crate::blend::{over, BlendMode};
use crate::color::{hsv_to_rgb, rgb_to_hsv, to_u8, Rgb};
use crate::image::{tile_rect, tiles_in, Px, Tile, TileKey, TILE, TILE_LEN, TILE_US};
use crate::mask::Mask;
use crate::paint::{self, four};
use crate::recolor::Recolor;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap};
use std::f32::consts::{PI, TAU};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct InputSample {
    pub x: f32,
    pub y: f32,
    /// 0..=1
    pub pressure: f32,
    /// Lean of the pen, each -1..=1 (0,0 is upright).
    pub tilt: (f32, f32),
    /// Barrel rotation in radians.
    pub rotation: f32,
    /// False for a mouse: pen-driven dynamics are then ignored.
    pub pen: bool,
    /// Seconds, monotonic.
    pub time: f64,
}

impl InputSample {
    pub(crate) fn lerp(&self, o: &InputSample, t: f32) -> InputSample {
        let l = |a: f32, b: f32| a + (b - a) * t;
        InputSample {
            x: l(self.x, o.x),
            y: l(self.y, o.y),
            pressure: l(self.pressure, o.pressure),
            tilt: (l(self.tilt.0, o.tilt.0), l(self.tilt.1, o.tilt.1)),
            rotation: o.rotation,
            pen: o.pen,
            time: self.time + (o.time - self.time) * t as f64,
        }
    }
    fn dist(&self, o: &InputSample) -> f32 {
        (self.x - o.x).hypot(self.y - o.y)
    }
}

/// TVPaint-style drawing modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum StrokeMode {
    #[default]
    Color,
    /// Paint underneath what is already there.
    Behind,
    Erase,
    /// Change colour without changing the silhouette.
    Recolor,
    /// Multiply into existing paint.
    Shade,
    /// Screen onto existing paint.
    Light,
    /// Drag the paint that is there along.
    Smudge,
    /// Go from the colour under the start of the stroke to the one under its
    /// end. See [`crate::between`].
    Blend,
}

impl StrokeMode {
    pub const ALL: [StrokeMode; 8] = [
        StrokeMode::Color,
        StrokeMode::Behind,
        StrokeMode::Erase,
        StrokeMode::Recolor,
        StrokeMode::Shade,
        StrokeMode::Light,
        StrokeMode::Smudge,
        StrokeMode::Blend,
    ];
    pub fn label(self) -> &'static str {
        match self {
            StrokeMode::Color => "Color",
            StrokeMode::Behind => "Behind",
            StrokeMode::Erase => "Erase",
            StrokeMode::Recolor => "Recolor",
            StrokeMode::Shade => "Shade",
            StrokeMode::Light => "Light",
            StrokeMode::Smudge => "Smudge",
            StrokeMode::Blend => "Blend",
        }
    }

    /// The same for paint of one colour that does not come from a stroke: there
    /// is nothing that it could take from the picture then.
    pub fn of_one_color(self) -> StrokeMode {
        match self {
            StrokeMode::Smudge | StrokeMode::Blend => StrokeMode::Color,
            m => m,
        }
    }

    /// Applies paint of `rgb` with coverage `a` to a premultiplied pixel.
    #[inline]
    pub fn apply(self, dst: Px, rgb: Rgb, a: f32) -> Px {
        const K: f32 = 1.0 / 255.0;
        four(self.apply_f(four(dst, |c| c as f32 * K), rgb, a), to_u8)
    }

    #[inline]
    pub(crate) fn apply_f(self, d: [f32; 4], rgb: Rgb, a: f32) -> [f32; 4] {
        match self {
            StrokeMode::Color => {
                let k = 1.0 - a;
                [rgb[0] * a + d[0] * k, rgb[1] * a + d[1] * k, rgb[2] * a + d[2] * k, a + d[3] * k]
            }
            StrokeMode::Behind => {
                let k = a * (1.0 - d[3]);
                [d[0] + rgb[0] * k, d[1] + rgb[1] * k, d[2] + rgb[2] * k, d[3] + k]
            }
            StrokeMode::Erase => four(d, |c| c * (1.0 - a)),
            StrokeMode::Recolor => {
                let m = |c: f32, s: f32| c + (s * d[3] - c) * a;
                [m(d[0], rgb[0]), m(d[1], rgb[1]), m(d[2], rgb[2]), d[3]]
            }
            StrokeMode::Shade | StrokeMode::Light => {
                let mode = if self == StrokeMode::Shade { BlendMode::Multiply } else { BlendMode::Screen };
                // Atop keeps the silhouette: only colour may change.
                over(d, [rgb[0] * a, rgb[1] * a, rgb[2] * a, a], mode, true)
            }
            StrokeMode::Smudge | StrokeMode::Blend => d, // see `direct` and `between`
        }
    }
}

#[derive(Clone, Debug)]
pub struct StrokeParams {
    pub color: Rgb,
    pub background: Rgb,
    pub mode: StrokeMode,
    /// Nothing outside is ever touched (usually the canvas).
    pub clip: IRect,
    pub selection: Option<Arc<Mask>>,
    /// Leave the silhouette of the drawing as it is.
    pub lock_alpha: bool,
    /// Erasing only takes these colours.
    pub only: Option<Arc<Recolor>>,
    /// Every pixel is painted fully or not at all, whatever the brush.
    pub hard: bool,
    /// Where a stroke that blends takes its colours from. Without this it is
    /// the drawing that is painted on.
    pub seen: Option<Seen>,
    pub seed: u64,
}

/// What the pen did during a stroke, to do it again elsewhere.
#[derive(Clone, Debug, Default)]
pub struct Path {
    inputs: Vec<Input>,
    /// It has been cleaned up already, so the stabiliser leaves it alone.
    exact: bool,
}

#[derive(Clone, Copy, Debug)]
enum Input {
    Move(InputSample),
    /// The pen rested until this time.
    Rest(f64),
}

impl Path {
    /// A straight line, as if drawn with a mouse.
    pub fn line(points: impl IntoIterator<Item = (f32, f32)>) -> Path {
        let at = |(i, (x, y)): (usize, (f32, f32))| {
            Input::Move(InputSample { x, y, pressure: 1.0, time: i as f64 * 0.01, ..Default::default() })
        };
        Path { inputs: points.into_iter().enumerate().map(at).collect(), exact: false }
    }

    /// Goes through all of these, whatever the smoothing of the brush.
    pub fn exact(samples: impl IntoIterator<Item = InputSample>) -> Path {
        Path { inputs: samples.into_iter().map(Input::Move).collect(), exact: true }
    }
}

/// Where the line of a brush with this much smoothing goes for a pen that went
/// here.
pub fn steadied(pen: &[InputSample], smoothing: f32) -> Vec<InputSample> {
    let tau = slowness(smoothing);
    let Some(first) = pen.first().filter(|_| tau > 0.0) else { return pen.to_vec() };
    let (mut now, mut out) = (*first, vec![*first]);
    for w in pen.windows(2) {
        // While the pen rests the line catches up.
        let steps = ((w[1].time - w[0].time) / 0.016).ceil().clamp(1.0, 120.0) as usize;
        for i in 1..=steps {
            let to = if i == steps { w[1] } else { InputSample { time: w[1].time, ..w[0] } };
            let dt = ((w[1].time - w[0].time) / steps as f64).clamp(0.001, 0.05) as f32;
            now = now.lerp(&to, 1.0 - (-dt / tau).exp());
            out.push(now);
        }
    }
    out.extend(pen.last());
    out
}

/// Seconds the line trails the pen by.
fn slowness(smoothing: f32) -> f32 {
    let s = smoothing.clamp(0.0, 1.0);
    s * s * 0.25
}

impl StrokeParams {
    pub fn new(color: Rgb, clip: IRect) -> Self {
        Self {
            color,
            background: [1.0; 3],
            mode: StrokeMode::Color,
            clip,
            selection: None,
            lock_alpha: false,
            only: None,
            hard: false,
            seen: None,
            seed: 1,
        }
    }

    /// Paints on a premultiplied pixel with coverage `a`.
    #[inline]
    pub fn paint(&self, d: Px, rgb: Rgb, a: f32) -> Px {
        match &self.only {
            Some(_) if d[3] == 0 => d,
            Some(_) => four(self.paint_f(four(d, |c| c as f32 / 255.0), rgb, a, self.mode), to_u8),
            None => self.mode.apply(d, rgb, a),
        }
    }

    #[inline]
    pub(super) fn paint_f(&self, d: [f32; 4], rgb: Rgb, a: f32, mode: StrokeMode) -> [f32; 4] {
        match &self.only {
            Some(only) if mode == StrokeMode::Erase => only.fade_f(d, a),
            _ => mode.apply_f(d, rgb, a),
        }
    }
}

/// Paint that mixes with what is there, as a layer with this mode would. None
/// if it is laid on in the plain way.
#[inline]
pub(super) fn blended(blend: BlendMode, mode: StrokeMode, d: [f32; 4], rgb: Rgb, a: f32) -> Option<[f32; 4]> {
    if blend == BlendMode::Normal || !matches!(mode, StrokeMode::Color | StrokeMode::Recolor) {
        return None;
    }
    Some(over(d, [rgb[0] * a, rgb[1] * a, rgb[2] * a, a], blend, mode == StrokeMode::Recolor))
}

/// Smallest distance between dabs, in pixels.
const MIN_STEP: f32 = 0.4;
/// Stamps are rasterised in batches of at most this many pixels.
const BATCH_PIXELS: usize = 24_000_000;

struct Dab {
    place: Placement,
    flow: f32,
    /// Opacity of this dab as a part of that of the brush.
    ceiling: f32,
    depth: f32,
    color: Rgb,
    way: Way,
}

/// How far along the path pixels are. That goes on within a dab, so that all
/// dabs over a pixel agree about it, also those that were scattered.
#[derive(Clone, Copy)]
struct Way {
    /// A place on the path, and how long the path is up to there.
    at: (f32, f32),
    len: f32,
    /// How much that changes with each step in x and y. Where the path turns
    /// sharply this is less, up to nothing.
    slope: (f32, f32),
}

/// After this many pixels it is known where a path is going.
const SURE: f32 = 4.0;

/// Coverage of one tile.
struct MaskTile {
    a: Vec<f32>,
    /// Present only when the brush varies its colour.
    rgb: Option<Vec<Rgb>>,
    /// How far along the path each pixel is, for strokes that blend.
    way: Option<Vec<f32>>,
}

/// What a tip keeps for each pixel besides the coverage.
#[derive(Clone, Copy, PartialEq)]
enum Keeps {
    Nothing,
    Color,
    Way,
}

/// Walks the stroke path and drops dabs for one tip (main or dual).
struct Emitter {
    shape: Shape,
    dynamics: ShapeDynamics,
    scatter: Option<Scatter>,
    rng: Rng,
    until_next: f32,
    count: u32,
    dir: (f32, f32),
    start: Option<(f32, f32)>, // initial direction, initial rotation
    /// How long the path is up to the dab that is being placed.
    way: f32,
    /// Where the path has been going lately, weighted by length, and the weight.
    course: ((f32, f32), f32),
    needs_direction: bool,
    is_dual: bool,
    pending: Vec<Dab>,
    tiles: HashMap<TileKey, MaskTile>,
}

/// What a stroke that goes from one colour of the picture to another one knows.
struct Blending {
    seen: Seen,
    /// The size of the spots that the colours come from.
    reach: f32,
    from: Option<((f32, f32), Color)>,
    to: Option<((f32, f32), Color)>,
    /// How long the path was, and the colours, when it was last painted.
    shown: Option<(f32, Ends)>,
}

impl Blending {
    fn new(params: &StrokeParams, base: &Arc<Image>, size: f32) -> Self {
        let seen = params.seen.clone().unwrap_or_else(|| Seen::drawing(base));
        Blending { seen, reach: (size * 0.08).clamp(1.5, 8.0), from: None, to: None, shown: None }
    }

    /// The pen is here now.
    fn pen(&mut self, at: (f32, f32)) {
        if self.to.is_none_or(|t| t.0 != at) {
            self.to = Some((at, self.seen.at(at, self.reach)));
            self.from = self.from.or(self.to);
        }
    }

    /// Takes over what will be painted next. Tells whether all of the stroke
    /// looks different then.
    fn update(&mut self, len: f32) -> bool {
        let (Some(from), Some(to)) = (self.from, self.to) else { return false };
        let new = (len, Ends(from.1, to.1));
        let old = self.shown.replace(new);
        old.is_some_and(|old| old.1 != new.1 || (old.0 != new.0 && !new.1.is_even()))
    }

    /// Paints a row of pixels that begins at a place.
    fn row(&self, at: (i32, i32), px: &mut [Px], way: &[f32], cover: &[f32], lock: bool) {
        let Some((len, ends)) = &self.shown else { return };
        let mut t = [0.0; TILE_US];
        let t = &mut t[..px.len()];
        let k = if *len > 0.0 { 1.0 / len } else { 0.0 };
        t.iter_mut().zip(way).for_each(|(t, w)| *t = (w * k).clamp(0.0, 1.0));
        between::lay(ends, at, px, t, cover, lock, ends.has_steps(*len));
    }
}

struct Paint<'a> {
    brush: &'a Brush,
    params: &'a StrokeParams,
    stroke_color: Rgb,
}

/// A stroke in progress.
pub struct Stroke {
    brush: Brush,
    params: StrokeParams,
    base: Arc<Image>,
    stroke_color: Rgb,
    /// With hard edges: from which coverage on there is paint.
    cut: f32,
    raw: Option<InputSample>,
    smooth: Option<InputSample>,
    tau: f32,
    prev: Option<InputSample>,
    mid: InputSample,
    main: Emitter,
    dual: Option<Emitter>,
    texture: Option<PreparedTexture>,
    written: HashMap<TileKey, u64>,
    retired: Vec<u64>,
    finished: bool,
    path: Path,
    direct: Option<Direct>,
    blending: Option<Blending>,
}

impl Stroke {
    /// `base` is the drawing as it was before the stroke.
    pub fn new(brush: &Brush, params: StrokeParams, base: Arc<Image>) -> Self {
        let mut brush = if params.hard { brush.pencil() } else { brush.clone() };
        let blends = params.mode == StrokeMode::Blend;
        if blends {
            // The only colours are those of the picture.
            (brush.color, brush.blend, brush.own_colors) = (None, BlendMode::Normal, false);
        }
        let mut rng = Rng::new(params.seed);
        let stroke_color = match &brush.color {
            Some(c) if !c.per_tip => jitter_color(c, &params, 1.0, &mut rng),
            _ => params.color,
        };
        let needs_direction =
            |d: &ShapeDynamics| matches!(d.angle.control, Control::Direction | Control::InitialDirection);
        let main = Emitter::new(
            brush.shape.clone(),
            brush.dynamics,
            brush.scatter,
            params.seed ^ 0x51,
            needs_direction(&brush.dynamics),
        );
        let dual = brush.dual.as_ref().map(|d| Emitter {
            is_dual: true,
            ..Emitter::new(
                d.shape.clone(),
                ShapeDynamics { flip_x: d.flip, flip_y: d.flip, ..Default::default() },
                d.scatter,
                params.seed ^ 0xD0,
                false,
            )
        });
        let texture = brush.texture.as_ref().map(PreparedTexture::new);
        let cut = if params.hard { densest(&brush, texture.as_ref()) * 0.5 } else { 0.0 };
        Stroke {
            stroke_color,
            cut,
            raw: None,
            smooth: None,
            tau: slowness(brush.smoothing),
            prev: None,
            mid: InputSample::default(),
            main,
            dual,
            texture,
            written: HashMap::new(),
            retired: Vec::new(),
            finished: false,
            path: Path::default(),
            direct: (params.mode == StrokeMode::Smudge || brush.stamps_picture()).then(Direct::default),
            blending: blends.then(|| Blending::new(&params, &base, brush.shape.size)),
            brush,
            params,
            base,
        }
    }

    pub fn mode(&self) -> StrokeMode {
        self.params.mode
    }

    /// Draws a recorded stroke onto another drawing. None if nothing changes.
    pub fn replay(path: &Path, brush: &Brush, params: StrokeParams, base: &Arc<Image>) -> Option<Image> {
        let mut stroke = Stroke::new(brush, params, base.clone());
        if path.exact {
            stroke.tau = 0.0;
        }
        for i in &path.inputs {
            match i {
                Input::Move(s) => stroke.push(*s),
                Input::Rest(time) => stroke.tick(*time),
            }
        }
        stroke.finish();
        let mut out = Image::clone(base);
        stroke.render(&mut out).map(|_| out)
    }

    /// What was drawn so far.
    pub fn take_path(&mut self) -> Path {
        std::mem::take(&mut self.path)
    }

    /// Adds a pen sample in canvas pixels.
    pub fn push(&mut self, s: InputSample) {
        self.path.inputs.push(Input::Move(s));
        self.add(s);
    }

    fn add(&mut self, s: InputSample) {
        if self.finished || !(s.x.is_finite() && s.y.is_finite()) {
            return;
        }
        let s = InputSample { pressure: s.pressure.clamp(0.0, 1.0), ..s };
        let s = self.brush.pose.map_or(s, |p| p.hold(s));
        let out = match (self.raw, self.smooth) {
            (Some(raw), Some(cur)) if self.tau > 0.0 => {
                let dt = (s.time - raw.time).clamp(0.001, 0.05) as f32;
                cur.lerp(&s, 1.0 - (-dt / self.tau).exp())
            }
            _ => s,
        };
        // Where it all begins counts, and only the last place after that.
        if let (Some(b), None) = (&mut self.blending, self.raw) {
            b.pen((s.x, s.y));
        }
        self.raw = Some(s);
        self.smooth = Some(out);
        self.curve_to(out);
    }

    /// Call once per frame while the pen is down, so the stabiliser catches up
    /// and airbrushes keep spraying when the pen rests.
    pub fn tick(&mut self, time: f64) {
        let Some(raw) = self.raw else { return };
        if self.finished || time - raw.time < 0.004 {
            return;
        }
        self.path.inputs.push(Input::Rest(time));
        let resting = self.smooth.is_some_and(|s| s.dist(&raw) < 0.25);
        if self.tau > 0.0 && !resting {
            self.add(InputSample { time, ..raw });
        } else if self.brush.airbrush && time - raw.time > 0.03 {
            self.raw = Some(InputSample { time, ..raw });
            self.each_emitter(|e, paint| {
                e.place(&raw, paint);
            });
        }
    }

    /// Ends the stroke, drawing through to the last pen position.
    pub fn finish(&mut self) {
        if self.finished {
            return;
        }
        if let (Some(raw), true) = (self.raw, self.tau > 0.0) {
            let mut time = raw.time;
            for _ in 0..200 {
                if self.smooth.is_none_or(|s| s.dist(&raw) < 0.5) {
                    break;
                }
                time += 0.016;
                self.add(InputSample { time, ..raw });
            }
            self.curve_to(raw);
        }
        if let Some(last) = self.prev {
            let from = self.mid;
            self.each_emitter(|e, paint| {
                e.walk(&from, &last, paint);
                if e.count == 0 {
                    e.place(&last, paint); // a tap
                }
            });
        }
        self.finished = true;
    }

    fn each_emitter(&mut self, mut f: impl FnMut(&mut Emitter, &Paint)) {
        let paint = Paint { brush: &self.brush, params: &self.params, stroke_color: self.stroke_color };
        f(&mut self.main, &paint);
        if let Some(d) = &mut self.dual {
            f(d, &paint);
        }
    }

    /// Extends the path with a quadratic through segment midpoints. The line
    /// is smooth at any speed and trails the pen by only half a segment.
    fn curve_to(&mut self, p: InputSample) {
        let Some(prev) = self.prev else {
            self.prev = Some(p);
            self.mid = p;
            self.each_emitter(|e, paint| {
                if !e.needs_direction {
                    e.until_next = e.place(&p, paint);
                }
            });
            return;
        };
        if prev.dist(&p) < 0.05 {
            if p.pressure > prev.pressure {
                self.prev = Some(InputSample { pressure: p.pressure, ..prev });
            }
            return;
        }
        let (from, to) = (self.mid, prev.lerp(&p, 0.5));
        let len = from.dist(&prev) + prev.dist(&to);
        let steps = (len / 3.0).ceil().clamp(1.0, 64.0) as usize;
        let mut last = from;
        for i in 1..=steps {
            let t = i as f32 / steps as f32;
            let q = from.lerp(&prev, t).lerp(&prev.lerp(&to, t), t);
            self.each_emitter(|e, paint| e.walk(&last, &q, paint));
            last = q;
        }
        self.mid = to;
        self.prev = Some(p);
    }

    /// Rasterises everything added since the last call into `out`, which must
    /// be the image that started out as `base`. Returns the changed area.
    pub fn render(&mut self, out: &mut Image) -> Option<IRect> {
        let clip = match &self.params.selection {
            Some(s) => self.params.clip.intersect(&s.rect),
            None => self.params.clip,
        };
        if let Some(direct) = &mut self.direct {
            let (brush, params) = (&self.brush, &self.params);
            for d in std::mem::take(&mut self.main.pending) {
                let amount = d.flow * d.ceiling * brush.opacity;
                if params.mode == StrokeMode::Smudge {
                    direct.smudge(&self.base, brush, params, &d.place, amount);
                } else {
                    direct.picture(&self.base, brush, params, &d.place, amount);
                }
            }
            let mut area = IRect::new(0, 0, 0, 0);
            for (key, tile) in direct.take() {
                self.retired.extend(self.written.insert(key, tile.id()));
                out.set_tile(key, Some(Arc::new(tile)));
                area = area.union(&tile_rect(key));
            }
            return (!area.is_empty()).then(|| area.intersect(&clip));
        }
        if self.blending.is_some() {
            if self.main.way < SURE && !self.finished {
                // Nobody sees that it waits: the paint is still like what it
                // lies on.
                return None;
            }
            self.main.settle();
        }
        let tex = self.texture.as_ref().filter(|t| t.src.each_tip);
        // The part of each tile where something was added.
        let mut dirty = BTreeMap::new();
        for e in [Some(&mut self.main), self.dual.as_mut()].into_iter().flatten() {
            let accumulate = self.brush.buildup == Buildup::Accumulate;
            let keeps = match &self.brush.color {
                _ if e.is_dual => Keeps::Nothing,
                _ if self.blending.is_some() => Keeps::Way,
                Some(c) if c.per_tip => Keeps::Color,
                _ => Keeps::Nothing,
            };
            e.rasterise(&self.brush, clip, accumulate, tex, keeps, &mut dirty);
        }
        if let (Some(b), Some(raw)) = (&mut self.blending, self.raw) {
            b.pen((raw.x, raw.y));
            if b.update(self.main.way) {
                dirty.extend(self.main.tiles.keys().map(|key| (*key, tile_rect(*key).intersect(&clip))));
            }
        }
        if dirty.is_empty() {
            return None;
        }

        let done: Vec<_> =
            dirty.into_par_iter().filter_map(|(key, r)| Some((key, self.composite(key, r, out)?))).collect();
        let mut area = IRect::new(0, 0, 0, 0);
        for (key, tile) in done {
            let id = tile.id();
            out.set_tile(key, Some(Arc::new(tile)));
            self.retired.extend(self.written.insert(key, id));
            area = area.union(&tile_rect(key));
        }
        (!area.is_empty()).then(|| area.intersect(&clip))
    }

    /// Ids of intermediate tiles that will never be shown again.
    pub fn take_retired(&mut self) -> Vec<u64> {
        std::mem::take(&mut self.retired)
    }

    /// Makes one part of a tile anew. The rest of it is as in `last`.
    fn composite(&self, key: TileKey, r: IRect, last: &Image) -> Option<Tile> {
        let mask = self.main.tiles.get(&key)?;
        let dual = match (&self.dual, &self.brush.dual) {
            (Some(e), Some(d)) => Some((e.tiles.get(&key), d.mode)),
            _ => None,
        };
        let tex = self.texture.as_ref().filter(|t| !t.src.each_tip);
        let tr = tile_rect(key);
        let base = self.base.tile(key).map(|t| t.px());
        let mut px = match last.tile(key) {
            Some(t) => t.px().to_vec(),
            None => vec![[0u8; 4]; TILE_LEN],
        };
        let (x0, n) = ((r.x0 - tr.x0) as usize, r.width() as usize);
        let mut cov = [0f32; TILE_US];
        for y in r.y0..r.y1 {
            let o = ((y - tr.y0) * TILE) as usize + x0;
            let cov = &mut cov[..n];
            let row = &mut px[o..o + n];
            match &base {
                Some(b) => row.copy_from_slice(&b[o..o + n]),
                None => row.fill([0; 4]),
            }
            cov.copy_from_slice(&mask.a[o..o + n]);
            if cov.iter().all(|c| *c <= 0.0) {
                continue;
            }
            match dual {
                Some((Some(t), mode)) => {
                    for (c, d) in cov.iter_mut().zip(&t.a[o..o + n]) {
                        *c = mode.apply(*c, *d, 1.0);
                    }
                }
                Some((None, mode)) => cov.iter_mut().for_each(|c| *c = mode.apply(*c, 0.0, 1.0)),
                None => {}
            }
            if let Some(t) = tex {
                t.apply_row(cov, r.x0, y, t.src.depth);
            }
            if self.brush.wet_edges {
                // Paint pools at the rim: half strength inside, denser edge.
                cov.iter_mut().for_each(|c| *c *= 1.6 - 1.1 * *c);
            }
            // Last, so that a faint brush has the same grain and the same rim
            // as a strong one.
            if self.brush.opacity < 1.0 {
                cov.iter_mut().for_each(|c| *c *= self.brush.opacity);
            }
            if self.params.hard {
                cov.iter_mut().for_each(|c| *c = if *c >= self.cut && *c > 0.0 { 1.0 } else { 0.0 });
            }
            if let Some(sel) = &self.params.selection {
                match sel.row(r.x0, y, n) {
                    Some((_, row)) if self.params.hard => {
                        cov.iter_mut().zip(row).filter(|(_, s)| **s < 128).for_each(|(c, _)| *c = 0.0)
                    }
                    Some((_, row)) => cov.iter_mut().zip(row).for_each(|(c, s)| *c *= *s as f32 * (1.0 / 255.0)),
                    None => continue,
                }
            }
            if let (Some(b), Some(way)) = (&self.blending, &mask.way) {
                b.row((r.x0, y), row, &way[o..o + n], cov, self.params.lock_alpha);
                continue;
            }
            let blend = self.brush.blend;
            if blend != BlendMode::Normal && matches!(self.params.mode, StrokeMode::Color | StrokeMode::Recolor) {
                for (i, (p, c)) in row.iter_mut().zip(cov.iter()).enumerate().filter(|(_, (_, c))| **c > 0.0) {
                    let rgb = mask.rgb.as_ref().map_or(self.stroke_color, |v| v[o + i]);
                    let d = four(*p, |v| v as f32 * (1.0 / 255.0));
                    if let Some(new) = blended(blend, self.params.mode, d, rgb, *c) {
                        *p = four(new, to_u8);
                    }
                }
                continue;
            }
            match &mask.rgb {
                Some(rgb) => {
                    for ((p, c), rgb) in row.iter_mut().zip(cov.iter()).zip(&rgb[o..o + n]) {
                        if *c > 0.0 {
                            *p = self.params.paint(*p, *rgb, *c);
                        }
                    }
                }
                None => {
                    let rgb = self.stroke_color;
                    if self.params.only.is_none() {
                        paint::run(self.params.mode, row, rgb, cov);
                        continue;
                    }
                    for (p, c) in row.iter_mut().zip(cov.iter()) {
                        if *c > 0.0 {
                            *p = self.params.paint(*p, rgb, *c);
                        }
                    }
                }
            }
        }
        Some(Tile::new(px))
    }
}

/// How much paint there is where a brush leaves most. A second tip or a
/// texture can take away some of it everywhere.
fn densest(brush: &Brush, texture: Option<&PreparedTexture>) -> f32 {
    let tip = brush.dual.as_ref().map_or(1.0, |d| d.mode.apply(1.0, 1.0, 1.0).max(d.mode.apply(1.0, 0.0, 1.0)));
    let paper = |t: &PreparedTexture| t.data.iter().map(|v| t.src.mode.apply(tip, *v, t.src.depth)).fold(0.0, f32::max);
    texture.map_or(tip, paper)
}

impl Emitter {
    fn new(shape: Shape, dynamics: ShapeDynamics, scatter: Option<Scatter>, seed: u64, needs_direction: bool) -> Self {
        Emitter {
            shape,
            dynamics,
            scatter,
            rng: Rng::new(seed),
            until_next: 0.0,
            count: 0,
            dir: (0.0, 0.0),
            start: None,
            way: 0.0,
            course: ((0.0, 0.0), 0.0),
            needs_direction,
            is_dual: false,
            pending: Vec::new(),
            tiles: HashMap::new(),
        }
    }

    /// Steps along a straight piece of path.
    fn walk(&mut self, a: &InputSample, b: &InputSample, paint: &Paint) {
        let len = a.dist(b);
        if len <= 1e-4 {
            return;
        }
        // Direction is averaged over a few pixels to hide input quantisation.
        let (dx, dy) = ((b.x - a.x) / len, (b.y - a.y) / len);
        let k = if self.dir == (0.0, 0.0) { 1.0 } else { 1.0 - (-len / 5.0).exp() };
        self.dir.0 += (dx - self.dir.0) * k;
        self.dir.1 += (dy - self.dir.1) * k;
        // The larger the brush, the more a wobble would show at its sides.
        let long = (self.shape.size * 0.25).max(5.0);
        let k = (-len / long).exp();
        let ((x, y), weight) = self.course;
        let new = long * (1.0 - k);
        self.course = ((x * k + dx * new, y * k + dy * new), weight * k + new);

        let (mut at, from) = (0.0, self.way);
        while self.until_next <= len - at {
            at += self.until_next;
            self.way = from + at;
            self.until_next = self.place(&a.lerp(b, at / len), paint);
        }
        self.until_next -= len - at;
        self.way = from + len;
    }

    fn slope(&self) -> (f32, f32) {
        let ((x, y), weight) = self.course;
        if weight > 0.0 {
            (x / weight, y / weight)
        } else {
            (0.0, 0.0)
        }
    }

    /// The first dabs go where the path turned out to go.
    fn settle(&mut self) {
        let sure = self.pending.iter().find(|d| d.way.len >= SURE).map_or(self.slope(), |d| d.way.slope);
        self.pending.iter_mut().filter(|d| d.way.len < SURE).for_each(|d| d.way.slope = sure);
    }

    /// Control value in 0..=1; anything the device cannot provide reads 1.
    fn control(&self, d: &Dynamic, s: &InputSample) -> f32 {
        match d.control {
            Control::Fade => 1.0 - (self.count as f32 / d.fade.max(1) as f32).min(1.0),
            Control::Pressure if s.pen => s.pressure,
            Control::Tilt if s.pen => s.tilt.0.hypot(s.tilt.1).min(1.0),
            Control::Rotation if s.pen => s.rotation.rem_euclid(TAU) / TAU,
            _ => 1.0,
        }
    }

    fn eval(&mut self, d: &Dynamic, s: &InputSample) -> f32 {
        let v = d.min + (1.0 - d.min) * self.control(d, s);
        if d.jitter > 0.0 {
            (v * (1.0 - d.jitter.min(1.0) * self.rng.unit())).max(d.min.min(v))
        } else {
            v
        }
    }

    fn angle(&mut self, d: &Dynamic, s: &InputSample) -> f32 {
        let dir = self.dir.1.atan2(self.dir.0);
        let (dir0, rot0) = *self.start.get_or_insert((dir, s.rotation));
        let a = match d.control {
            Control::Off | Control::Wheel => 0.0,
            Control::Direction => dir,
            Control::InitialDirection => dir0,
            Control::Rotation if s.pen => s.rotation,
            Control::InitialRotation if s.pen => rot0,
            Control::Tilt if s.pen => s.tilt.1.atan2(s.tilt.0),
            Control::Fade | Control::Pressure => TAU * (1.0 - self.control(d, s)),
            _ => 0.0,
        };
        if d.jitter > 0.0 {
            a + d.jitter * PI * self.rng.signed()
        } else {
            a
        }
    }

    /// Queues the dab(s) for one path position; returns the step to the next.
    fn place(&mut self, s: &InputSample, paint: &Paint) -> f32 {
        let (brush, dynm) = (paint.brush, self.dynamics);
        let Shape { size: full, spacing, angle: lean, roundness, flip_x, flip_y, .. } = self.shape;
        let size = full * self.eval(&dynm.size, s);
        let copies = match self.scatter {
            Some(sc) => {
                let k = self.eval(&sc.count_dynamics, s);
                (sc.count.clamp(1, 32) as f32 * k).round().max(1.0) as u32
            }
            None => 1,
        };
        let way = Way { at: (s.x, s.y), len: self.way, slope: self.slope() };
        for i in 0..copies {
            let size = if i == 0 { size } else { full * self.eval(&dynm.size, s) };
            let (mut cx, mut cy) = (s.x, s.y);
            if let Some(sc) = self.scatter {
                let control = Dynamic { jitter: 0.0, ..sc.amount };
                let reach = sc.amount.jitter * full * self.eval(&control, s);
                let len = self.dir.0.hypot(self.dir.1);
                let (tx, ty) = if len > 1e-3 { (self.dir.0 / len, self.dir.1 / len) } else { (1.0, 0.0) };
                let across = self.rng.signed() * reach;
                let along = if sc.both_axes { self.rng.signed() * reach } else { 0.0 };
                cx += tx * along - ty * across;
                cy += ty * along + tx * across;
            }
            let angle = self.angle(&dynm.angle, s) - lean.to_radians();
            let roundness = roundness * self.eval(&dynm.roundness, s);
            let flip = |base: bool, jitter: bool, rng: &mut Rng| base ^ (jitter && rng.unit() < 0.5);
            let color = match &brush.color {
                Some(c) if c.per_tip && !self.is_dual => {
                    let mix = self.eval(&Dynamic { jitter: 0.0, ..c.fg_bg }, s);
                    jitter_color(c, paint.params, mix, &mut self.rng)
                }
                _ => paint.stroke_color,
            };
            let depth = match &brush.texture {
                Some(t) => t.depth * self.eval(&t.depth_dynamics, s),
                None => 1.0,
            };
            let dab = Dab {
                place: Placement {
                    cx,
                    cy,
                    size,
                    angle,
                    roundness,
                    flip_x: flip(flip_x, dynm.flip_x, &mut self.rng),
                    flip_y: flip(flip_y, dynm.flip_y, &mut self.rng),
                },
                // The dual tip only shapes the mask; paint amount is the main tip's.
                flow: if self.is_dual { 1.0 } else { brush.flow * self.eval(&brush.flow_dynamics, s) },
                ceiling: if self.is_dual { 1.0 } else { self.eval(&brush.opacity_dynamics, s) },
                depth,
                color,
                way,
            };
            if dab.flow > 0.0 && dab.ceiling > 0.0 && dab.place.size > 0.0 {
                self.pending.push(dab);
            }
        }
        self.count += 1;
        (size * spacing).max(MIN_STEP)
    }

    fn rasterise(
        &mut self,
        brush: &Brush,
        clip: IRect,
        accumulate: bool,
        tex: Option<&PreparedTexture>,
        keeps: Keeps,
        dirty: &mut BTreeMap<TileKey, IRect>,
    ) {
        let mut dabs = std::mem::take(&mut self.pending);
        dabs.retain(|d| {
            let h = d.place.size * 0.75 + 2.0;
            let r = IRect::new(
                (d.place.cx - h) as i32,
                (d.place.cy - h) as i32,
                (d.place.cx + h) as i32 + 1,
                (d.place.cy + h) as i32 + 1,
            );
            !r.intersect(&clip).is_empty()
        });
        let mut rest = &dabs[..];
        while !rest.is_empty() {
            // Bounded batches keep peak memory flat with huge brushes.
            let mut px = 0;
            let n = rest
                .iter()
                .take_while(|d| {
                    let before = px;
                    px += (d.place.size * d.place.size) as usize;
                    before == 0 || px < BATCH_PIXELS
                })
                .count();
            let (batch, tail) = rest.split_at(n);
            rest = tail;
            self.rasterise_batch(batch, brush, clip, accumulate, tex, keeps, dirty);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn rasterise_batch(
        &mut self,
        dabs: &[Dab],
        brush: &Brush,
        clip: IRect,
        accumulate: bool,
        tex: Option<&PreparedTexture>,
        keeps: Keeps,
        dirty: &mut BTreeMap<TileKey, IRect>,
    ) {
        let is_dual = self.is_dual;
        let (at, places): (Vec<_>, Vec<_>) = dabs.iter().map(|d| d.place.split()).unzip();
        let shelf = Shelf::of(&self.shape.tip, brush.antialias);
        let stamps = shelf.all(&places);
        let noise = brush.noise && brush.antialias && !is_dual;

        // Bin by tile, then let every tile replay its own dabs in order.
        let mut bins: HashMap<TileKey, Vec<u32>> = HashMap::new();
        for (i, (o, s)) in at.iter().zip(&stamps).enumerate() {
            let r = s.rect.translate(o.0, o.1).intersect(&clip);
            for key in tiles_in(r) {
                bins.entry(key).or_default().push(i as u32);
                let part = r.intersect(&tile_rect(key));
                dirty.entry(key).and_modify(|d| *d = d.union(&part)).or_insert(part);
            }
        }
        let mut work: Vec<_> = bins
            .into_iter()
            .map(|(key, list)| {
                let tile = self.tiles.remove(&key).unwrap_or_else(|| MaskTile {
                    a: vec![0.0; TILE_LEN],
                    rgb: (keeps == Keeps::Color).then(|| vec![[0.0; 3]; TILE_LEN]),
                    way: (keeps == Keeps::Way).then(|| vec![0.0; TILE_LEN]),
                });
                (key, list, tile)
            })
            .collect();
        work.par_iter_mut().for_each(|(key, list, tile)| {
            let tr = tile_rect(*key);
            let mut scratch = [0f32; TILE_US];
            for i in list {
                let i = *i as usize;
                let (dab, s, o) = (&dabs[i], &stamps[i], at[i]);
                let sr = s.rect.translate(o.0, o.1);
                let r = sr.intersect(&tr);
                let n = r.width() as usize;
                for y in r.y0..r.y1 {
                    let so = (y - sr.y0) as usize * sr.width() as usize + (r.x0 - sr.x0) as usize;
                    let d = ((y - tr.y0) * TILE + r.x0 - tr.x0) as usize;
                    let mut m = &s.data[so..so + n];
                    let tex = tex.filter(|_| !is_dual);
                    if noise || tex.is_some() {
                        let row = &mut scratch[..n];
                        row.copy_from_slice(m);
                        if noise {
                            row.iter_mut().zip(r.x0..).for_each(|(v, x)| *v = grain(*v, x, y));
                        }
                        if let Some(t) = tex {
                            t.apply_row(row, r.x0, y, dab.depth);
                        }
                        m = row;
                    }
                    let a = &mut tile.a[d..d + n];
                    if let Some(rgb) = &mut tile.rgb {
                        for ((c, m), a) in rgb[d..d + n].iter_mut().zip(m).zip(a.iter()) {
                            let t = m * dab.flow;
                            if t > 0.0 {
                                let k = t.max(t / (*a + t)).min(1.0);
                                (0..3).for_each(|i| c[i] += (dab.color[i] - c[i]) * k);
                            }
                        }
                    }
                    if let Some(way) = &mut tile.way {
                        let Way { at: (px, py), len, slope: (gx, gy) } = dab.way;
                        let from = len + gx * (r.x0 as f32 + 0.5 - px) + gy * (y as f32 + 0.5 - py);
                        let row = way[d..d + n].iter_mut().zip(m).zip(a.iter()).enumerate();
                        for (i, ((w, m), a)) in row {
                            let t = m * dab.flow;
                            if t > 0.0 {
                                let k = t.max(t / (*a + t)).min(1.0);
                                *w += (from + gx * i as f32 - *w) * k;
                            }
                        }
                    }
                    let (flow, top) = (dab.flow, dab.ceiling);
                    if accumulate {
                        a.iter_mut().zip(m).for_each(|(a, m)| *a += (top - *a).max(0.0) * m * flow);
                    } else {
                        a.iter_mut().zip(m).for_each(|(a, m)| *a += (top * m - *a).max(0.0) * flow);
                    }
                }
            }
        });
        self.tiles.extend(work.into_iter().map(|(key, _, tile)| (key, tile)));
    }
}

fn jitter_color(c: &ColorDynamics, p: &StrokeParams, control: f32, rng: &mut Rng) -> Rgb {
    let mut rgb = p.color;
    let mix = ((1.0 - control) + c.fg_bg.jitter * rng.unit()).clamp(0.0, 1.0);
    for i in 0..3 {
        rgb[i] += (p.background[i] - rgb[i]) * mix;
    }
    let [mut h, mut s, mut v] = rgb_to_hsv(rgb);
    h += c.hue * 0.5 * rng.signed();
    // Grey has no hue that could come out, neither here nor below.
    let grey = s <= 0.0;
    s = (s + c.saturation * rng.signed()).clamp(0.0, 1.0);
    v = (v + c.brightness * rng.signed()).clamp(0.0, 1.0);
    s = match c.purity {
        _ if grey => 0.0,
        p if p >= 0.0 => s + (1.0 - s) * p,
        p => s * (1.0 + p.min(0.0)),
    };
    hsv_to_rgb([h, s.clamp(0.0, 1.0), v])
}

/// A pattern scaled and graded once at the start of the stroke.
struct PreparedTexture {
    src: Texture,
    w: usize,
    h: usize,
    data: Vec<f32>,
}

impl PreparedTexture {
    fn new(t: &Texture) -> Self {
        let p = &t.pattern;
        let scale = t.scale.clamp(0.01, 10.0);
        let w = ((p.w as f32 * scale).round() as usize).clamp(1, 4096);
        let h = ((p.h as f32 * scale).round() as usize).clamp(1, 4096);
        let (kx, ky) = (p.w as f32 / w as f32, p.h as f32 / h as f32);
        // Wrapped bilinear, averaging several taps when shrinking.
        let taps = kx.max(ky).ceil().clamp(1.0, 8.0) as usize;
        let at = |x: i64, y: i64| {
            p.data[y.rem_euclid(p.h as i64) as usize * p.w + x.rem_euclid(p.w as i64) as usize] as f32 / 255.0
        };
        let tap = |x: f32, y: f32| {
            let (x, y) = (x - 0.5, y - 0.5);
            let (fx, fy) = (x.floor(), y.floor());
            let (ax, ay, ix, iy) = (x - fx, y - fy, fx as i64, fy as i64);
            let top = at(ix, iy) * (1.0 - ax) + at(ix + 1, iy) * ax;
            let bot = at(ix, iy + 1) * (1.0 - ax) + at(ix + 1, iy + 1) * ax;
            top + (bot - top) * ay
        };
        let contrast = if t.contrast >= 0.0 { 1.0 + t.contrast / 25.0 } else { 1.0 + t.contrast / 50.0 };
        let mut data = vec![0f32; w * h];
        data.par_chunks_mut(w).enumerate().for_each(|(y, row)| {
            for (x, out) in row.iter_mut().enumerate() {
                let mut v = 0.0;
                for j in 0..taps {
                    for i in 0..taps {
                        let f = |a: usize, i: usize| a as f32 + (i as f32 + 0.5) / taps as f32;
                        v += tap(f(x, i) * kx, f(y, j) * ky);
                    }
                }
                v /= (taps * taps) as f32;
                v = ((v - 0.5) * contrast + 0.5 + t.brightness / 255.0).clamp(0.0, 1.0);
                *out = if t.invert { 1.0 - v } else { v };
            }
        });
        PreparedTexture { src: t.clone(), w, h, data }
    }

    /// Applies the texture, anchored to the canvas origin.
    fn apply_row(&self, cov: &mut [f32], x: i32, y: i32, depth: f32) {
        let row = y.rem_euclid(self.h as i32) as usize * self.w;
        let row = &self.data[row..row + self.w];
        let mut tx = x.rem_euclid(self.w as i32) as usize;
        for c in cov {
            *c = self.src.mode.apply(*c, row[tx], depth);
            tx += 1;
            if tx == self.w {
                tx = 0;
            }
        }
    }
}

#[cfg(test)]
mod direct_tests {
    use super::*;

    const CLIP: IRect = IRect::new(0, 0, 300, 200);

    fn bar(x0: i32, x1: i32, c: Px) -> Arc<Image> {
        let r = IRect::new(x0, 50, x1, 150);
        Arc::new(Image::from_pixels(r, &vec![c; r.area()]))
    }
    fn across(y: f32) -> Path {
        Path::line((0..=40).map(|i| (60.0 + i as f32 * 5.0, y)))
    }

    #[test]
    fn smudging_drags_paint_along() {
        let base = bar(40, 120, [200, 0, 0, 255]);
        let params = StrokeParams { mode: StrokeMode::Smudge, ..StrokeParams::new([0.0; 3], CLIP) };
        let brush = Brush { smoothing: 0.0, ..Brush::smudge() };
        let out = Stroke::replay(&across(100.0), &brush, params.clone(), &base).unwrap();
        let alpha: Vec<u8> = [110, 130, 160, 280].iter().map(|x| out.get(*x, 100)[3]).collect();
        assert!(alpha[0] > 200 && alpha[1] > alpha[2] && alpha[2] > 50 && alpha[3] == 0, "{alpha:?}");
        assert_eq!(out.get(130, 60), [0; 4], "only under the brush");
        let p = out.get(130, 100);
        assert!(p[1] == 0 && (p[0] as f32 / p[3] as f32 - 200.0 / 255.0).abs() < 0.03, "keeps its colour: {p:?}");
        // Plain areas do not change at all, however often they are gone over.
        let full = Arc::new(Image::from_pixels(CLIP, &vec![[90, 60, 30, 200]; CLIP.area()]));
        let out = Stroke::replay(&across(100.0), &brush, params.clone(), &full).unwrap();
        assert!(out.read_rect(CLIP) == full.read_rect(CLIP));
        let locked = StrokeParams { lock_alpha: true, ..params };
        let out = Stroke::replay(&across(100.0), &brush, locked, &base).unwrap();
        assert_eq!((out.get(110, 100), out.get(125, 100)), ([200, 0, 0, 255], [0; 4]));
    }

    #[test]
    fn a_drawing_becomes_a_brush() {
        let mut px = vec![[0u8, 90, 200, 255]; 400];
        px[..200].fill([250, 200, 0, 255]);
        let drawing = Image::from_pixels(IRect::new(50, 60, 70, 80), &px);
        let brush = Brush::from_drawing("flag", &drawing).unwrap();
        assert!(brush.own_colors);
        assert_eq!(brush.shape.size, 20.0);
        let base = Arc::new(Image::new());
        let params = StrokeParams::new([0.0; 3], CLIP);
        let one = Path::line([(100.0, 100.0)]);
        let out = Stroke::replay(&one, &brush, params.clone(), &base).unwrap();
        assert_eq!(out.read_rect(IRect::new(90, 90, 110, 110)), px, "exactly as it was drawn");
        let back: Brush = serde_json::from_str(&serde_json::to_string(&brush).unwrap()).unwrap();
        assert_eq!(back.picture.unwrap().px(), px);
        let plain = Brush { own_colors: false, ..brush };
        let red = StrokeParams { color: [1.0, 0.0, 0.0], ..params };
        assert_eq!(Stroke::replay(&one, &plain, red, &base).unwrap().get(100, 95), [255, 0, 0, 255]);
        assert!(Brush::from_drawing("nothing", &Image::new()).is_none());
    }

    #[test]
    fn a_recorded_stroke_can_be_drawn_again() {
        let mut brush = Brush::new("b", "", Shape::round(14.0, 0.3, 0.1));
        brush.smoothing = 0.7;
        brush.airbrush = true;
        brush.scatter = Some(Scatter {
            amount: Dynamic::OFF.with_jitter(0.8),
            both_axes: true,
            count: 2,
            count_dynamics: Dynamic::OFF,
        });
        let params = StrokeParams { seed: 99, ..StrokeParams::new([0.2, 0.4, 0.6], CLIP) };
        let base = bar(40, 120, [200, 0, 0, 255]);
        let mut stroke = Stroke::new(&brush, params.clone(), base.clone());
        let mut out = Image::clone(&base);
        for i in 0..60 {
            let t = i as f64 * 0.016;
            let x = 30.0 + i.min(40) as f32 * 5.0;
            if i < 40 {
                stroke.push(InputSample { x, y: 90.0 + (i as f32 * 0.4).sin() * 30.0, time: t, ..Default::default() });
            } else {
                stroke.tick(t);
            }
            stroke.render(&mut out);
        }
        stroke.finish();
        stroke.render(&mut out);
        let again = Stroke::replay(&stroke.take_path(), &brush, params, &base).unwrap();
        assert!(again.read_rect(CLIP) == out.read_rect(CLIP));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLIP: IRect = IRect::new(0, 0, 400, 300);

    fn sample(x: f32, y: f32, pressure: f32, i: usize) -> InputSample {
        InputSample { x, y, pressure, pen: true, time: i as f64 * 0.008, ..Default::default() }
    }

    fn line(b: &Brush, params: StrokeParams, base: Image, from: (f32, f32), to: (f32, f32)) -> Image {
        let mut out = base.clone();
        let mut s = Stroke::new(b, params, Arc::new(base));
        for i in 0..=30 {
            let t = i as f32 / 30.0;
            s.push(sample(from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t, 1.0, i));
            s.render(&mut out);
        }
        s.finish();
        s.render(&mut out);
        out
    }

    fn ink(size: f32) -> Brush {
        Brush { buildup: Buildup::Max, smoothing: 0.0, ..Brush::new("t", "", Shape::round(size, 1.0, 0.1)) }
    }

    #[test]
    fn solid_line_has_the_right_extent_and_colour() {
        let img =
            line(&ink(20.0), StrokeParams::new([1.0, 0.0, 0.0], CLIP), Image::new(), (50.0, 100.0), (300.0, 100.0));
        assert_eq!(img.get(150, 100), [255, 0, 0, 255]);
        let b = img.content_bounds();
        assert!((39..=40).contains(&b.x0) && (310..=311).contains(&b.x1), "{b:?}");
        assert!((89..=90).contains(&b.y0) && (110..=111).contains(&b.y1), "{b:?}");
    }

    #[test]
    fn stroke_opacity_does_not_compound() {
        let mut b = ink(20.0);
        b.opacity = 0.5;
        for buildup in [Buildup::Max, Buildup::Accumulate] {
            b.buildup = buildup;
            let img = line(&b, StrokeParams::new([0.0; 3], CLIP), Image::new(), (50.0, 100.0), (300.0, 100.0));
            assert_eq!(img.get(150, 100)[3], 128, "{buildup:?}");
        }
    }

    #[test]
    fn incremental_rendering_matches_one_shot() {
        let mut b = Brush::new("t", "", Shape::round(30.0, 0.3, 0.12));
        b.dynamics.size = Dynamic::pressure(0.1).with_jitter(0.4);
        b.flow = 0.4;
        let run = |every: usize| {
            let mut out = Image::new();
            let mut s = Stroke::new(&b, StrokeParams::new([0.1, 0.4, 0.8], CLIP), Arc::new(Image::new()));
            for i in 0..60 {
                let t = i as f32 / 60.0;
                s.push(sample(30.0 + 300.0 * t, 150.0 + (t * 9.0).sin() * 90.0, t, i));
                if i % every == 0 {
                    s.render(&mut out);
                }
            }
            s.finish();
            s.render(&mut out);
            out.read_rect(CLIP)
        };
        assert!(run(1) == run(1000));
    }

    #[test]
    fn clip_and_selection_are_respected() {
        let clip = IRect::new(0, 0, 200, 95);
        let mut p = StrokeParams::new([0.0; 3], clip);
        let img = line(&ink(20.0), p.clone(), Image::new(), (50.0, 90.0), (300.0, 90.0));
        assert_eq!(img.content_bounds().intersect(&clip), img.content_bounds());
        let mut sel = Mask::new(clip);
        for y in 0..95 {
            sel.data[y * 200 + 100..y * 200 + 120].fill(255);
        }
        p.selection = Some(Arc::new(sel));
        let img = line(&ink(20.0), p, Image::new(), (50.0, 90.0), (300.0, 90.0));
        let b = img.content_bounds();
        assert_eq!((b.x0, b.x1), (100, 120));
    }

    #[test]
    fn modes_behave() {
        let red = Image::from_pixels(IRect::new(0, 0, 100, 300), &vec![[255, 0, 0, 255]; 30000]);
        let run = |mode| {
            let p = StrokeParams { mode, ..StrokeParams::new([0.0, 0.0, 1.0], CLIP) };
            line(&ink(20.0), p, red.clone(), (50.0, 100.0), (300.0, 100.0))
        };
        let (inside, outside) = ((60, 100), (200, 100));
        let at = |i: &Image, p: (i32, i32)| i.get(p.0, p.1);
        let i = run(StrokeMode::Behind);
        assert_eq!((at(&i, inside), at(&i, outside)), ([255, 0, 0, 255], [0, 0, 255, 255]));
        let i = run(StrokeMode::Erase);
        assert_eq!((at(&i, inside), at(&i, outside)), ([0; 4], [0; 4]));
        let i = run(StrokeMode::Recolor);
        assert_eq!((at(&i, inside), at(&i, outside)), ([0, 0, 255, 255], [0; 4]));
        let i = run(StrokeMode::Shade);
        assert_eq!((at(&i, inside), at(&i, outside)), ([0, 0, 0, 255], [0; 4]));
        let i = run(StrokeMode::Light);
        assert_eq!((at(&i, inside), at(&i, outside)), ([255, 0, 255, 255], [0; 4]));
    }

    #[test]
    fn a_tap_leaves_a_dot_even_with_direction_control() {
        let mut b = ink(10.0);
        for control in [Control::Off, Control::Direction] {
            b.dynamics.angle.control = control;
            let mut out = Image::new();
            let mut s = Stroke::new(&b, StrokeParams::new([0.0; 3], CLIP), Arc::new(Image::new()));
            s.push(sample(50.0, 50.0, 1.0, 0));
            s.finish();
            s.render(&mut out);
            assert_eq!(out.get(50, 50)[3], 255, "{control:?}");
        }
    }

    #[test]
    fn stabiliser_still_reaches_the_pen() {
        let mut b = ink(6.0);
        b.smoothing = 1.0;
        let img = line(&b, StrokeParams::new([0.0; 3], CLIP), Image::new(), (20.0, 50.0), (350.0, 50.0));
        assert!(img.content_bounds().x1 >= 352, "{:?}", img.content_bounds());
    }

    #[test]
    fn aliased_brush_only_writes_full_pixels() {
        let mut b = ink(3.0);
        b.antialias = false;
        let img = line(&b, StrokeParams::new([0.0; 3], CLIP), Image::new(), (20.0, 50.0), (350.0, 211.0));
        assert!(img.read_rect(CLIP).iter().all(|p| p[3] == 0 || p[3] == 255));
        assert!(!img.is_blank());
    }

    #[test]
    fn textured_and_dual_brushes_reduce_coverage() {
        let checker: Vec<u8> = (0..64).map(|i| if (i % 8 / 4 + i / 8 / 4) % 2 == 0 { 255 } else { 0 }).collect();
        let pattern = Arc::new(Pattern { id: "c".into(), name: "c".into(), w: 8, h: 8, data: checker });
        let count = |b: &Brush| {
            let img = line(b, StrokeParams::new([0.0; 3], CLIP), Image::new(), (50.0, 100.0), (300.0, 100.0));
            img.read_rect(CLIP).iter().map(|p| p[3] as u64).sum::<u64>() as f64
        };
        let full = count(&ink(40.0));
        for each_tip in [false, true] {
            let mut b = ink(40.0);
            b.texture = Some(Texture {
                pattern: pattern.clone(),
                scale: 1.0,
                invert: false,
                brightness: 0.0,
                contrast: 0.0,
                mode: MaskBlend::Multiply,
                depth: 1.0,
                depth_dynamics: Dynamic::OFF,
                each_tip,
            });
            let r = count(&b) / full;
            assert!((0.45..0.55).contains(&r), "each_tip {each_tip}: {r}");
        }
        let mut b = ink(40.0);
        b.dual = Some(DualBrush {
            shape: Shape::round(10.0, 1.0, 2.0),
            scatter: None,
            mode: MaskBlend::Multiply,
            flip: false,
        });
        let r = count(&b) / full;
        assert!((0.05..0.5).contains(&r), "dual: {r}");
    }

    /// The colours in a row across the middle of a line that is drawn on
    /// nothing, where it is painted fully.
    fn colors(b: &Brush, color: Rgb) -> Vec<Px> {
        let img = line(b, StrokeParams::new(color, CLIP), Image::new(), (50.0, 100.0), (350.0, 100.0));
        img.read_rect(IRect::new(60, 100, 340, 101)).into_iter().filter(|p| p[3] == 255).collect()
    }

    fn different(px: &[Px]) -> usize {
        px.iter().collect::<std::collections::HashSet<_>>().len()
    }

    #[test]
    fn colour_dynamics_vary_each_mark() {
        const RED: Rgb = [0.8, 0.2, 0.2];
        let with = |c: ColorDynamics| Brush { color: Some(c), ..ink(20.0) };
        let tip = ColorDynamics { per_tip: true, ..Default::default() };
        assert_eq!(different(&colors(&with(tip), RED)), 1, "nothing to vary");
        for c in [
            ColorDynamics { hue: 0.5, ..tip },
            ColorDynamics { saturation: 0.5, ..tip },
            ColorDynamics { brightness: 0.5, ..tip },
            ColorDynamics { fg_bg: Dynamic::OFF.with_jitter(1.0), ..tip },
        ] {
            assert!(different(&colors(&with(c), RED)) > 5, "{c:?}");
            assert_eq!(different(&colors(&with(ColorDynamics { per_tip: false, ..c }), RED)), 1, "one for the stroke");
        }
        // From the colour to that of the background, which is white.
        let fade = Dynamic { fade: 50, ..Dynamic::control(Control::Fade) };
        let px = colors(&with(ColorDynamics { fg_bg: fade, ..tip }), RED);
        assert!(px[0][1] < 110 && px[px.len() - 1] == [255; 4], "{:?} {:?}", px[0], px[px.len() - 1]);
        // Purity makes colours clear or grey, and grey stays what it is.
        let pure = |purity, c| colors(&with(ColorDynamics { purity, ..tip }), c)[0];
        assert_eq!(pure(1.0, RED), [204, 0, 0, 255]);
        assert_eq!(pure(-1.0, RED), [204, 204, 204, 255]);
        assert_eq!(pure(1.0, [0.6; 3]), [153, 153, 153, 255]);
        let px = colors(&with(ColorDynamics { saturation: 1.0, hue: 1.0, ..tip }), [0.6; 3]);
        assert!(px.iter().all(|p| *p == [153, 153, 153, 255]), "it never had a colour");
    }

    #[test]
    fn photoshop_height_keeps_the_grain_at_little_depth() {
        let grain = |mode: MaskBlend, depth: f32| mode.apply(1.0, 0.1, depth) - mode.apply(1.0, 0.9, depth);
        // As in Adobe's own charcoal, which has a depth of 7 %.
        assert!(grain(MaskBlend::PsLinearHeight, 0.07) > 0.5);
        assert!(grain(MaskBlend::PsHeight, 0.07) > 0.5);
        // Much of it fills the paper.
        for mode in [MaskBlend::PsLinearHeight, MaskBlend::PsHeight] {
            assert_eq!((mode.apply(1.0, 0.9, 1.0), mode.apply(1.0, 0.0, 1.0)), (1.0, 1.0));
            assert_eq!(mode.apply(0.0, 0.0, 1.0), 0.0);
        }
        for mode in MaskBlend::ALL {
            let all = (0..=10).flat_map(|m| (0..=10).flat_map(move |t| (0..=10).map(move |d| (m, t, d))));
            assert!(all
                .map(|(m, t, d)| mode.apply(m as f32 / 10.0, t as f32 / 10.0, d as f32 / 10.0))
                .all(|v| (0.0..=1.0).contains(&v)));
        }
    }

    #[test]
    fn opacity_does_not_change_the_grain() {
        let ramp: Vec<u8> = (0..16).map(|i| i * 17).collect();
        let pattern = Arc::new(Pattern { id: "r".into(), name: "r".into(), w: 16, h: 1, data: ramp });
        let mut b = ink(40.0);
        b.texture = Some(Texture {
            pattern,
            scale: 1.0,
            invert: false,
            brightness: 0.0,
            contrast: 0.0,
            mode: MaskBlend::Subtract,
            depth: 1.0,
            depth_dynamics: Dynamic::OFF,
            each_tip: false,
        });
        for wet_edges in [false, true] {
            b.wet_edges = wet_edges;
            let row = |opacity: f32| {
                let b = Brush { opacity, ..b.clone() };
                let i = line(&b, StrokeParams::new([0.0; 3], CLIP), Image::new(), (50.0, 100.0), (300.0, 100.0));
                i.read_rect(IRect::new(100, 100, 116, 101)).iter().map(|p| p[3] as f32).collect::<Vec<_>>()
            };
            let (full, half) = (row(1.0), row(0.4));
            assert!(full.iter().zip(&half).all(|(a, b)| (a * 0.4 - b).abs() <= 1.0), "{full:?} {half:?}");
        }
    }

    #[test]
    fn noise_does_not_become_streaks() {
        let mut b = Brush::new("n", "", Shape::round(60.0, 0.0, 0.05));
        (b.noise, b.smoothing, b.flow) = (true, 0.0, 0.3);
        let i = line(&b, StrokeParams::new([0.0; 3], CLIP), Image::new(), (50.0, 100.0), (350.0, 100.0));
        // Along the soft rim, neighbours differ as much as across it.
        let at = |x: i32, y: i32| i.get(x, y)[3] as f32;
        let (mut along, mut across) = (0.0, 0.0);
        for (x, y) in (100..300).flat_map(|x| (80..88).map(move |y| (x, y))) {
            along += (at(x, y) - at(x + 1, y)).abs();
            across += (at(x, y) - at(x, y + 1)).abs();
        }
        assert!(along > across * 0.7 && along / 1600.0 > 4.0, "{along} {across}");
    }

    #[test]
    fn paint_modes_of_a_brush() {
        let base = Image::from_pixels(IRect::new(0, 0, 200, 300), &vec![[200, 100, 50, 255]; 200 * 300]);
        let b = Brush { blend: BlendMode::Multiply, ..ink(20.0) };
        let params = StrokeParams::new([0.5, 0.5, 0.5], CLIP);
        let out = line(&b, params.clone(), base.clone(), (50.0, 100.0), (350.0, 100.0));
        assert_eq!((out.get(150, 100), out.get(300, 100)), ([100, 50, 25, 255], [128, 128, 128, 255]));
        let varied = Brush { color: Some(ColorDynamics { per_tip: true, ..Default::default() }), ..b.clone() };
        let same = line(&varied, params.clone(), base.clone(), (50.0, 100.0), (350.0, 100.0));
        assert!(same.read_rect(CLIP) == out.read_rect(CLIP));
        // The transparency of the layer is locked.
        let locked = StrokeParams { mode: StrokeMode::Recolor, lock_alpha: true, ..params.clone() };
        let out = line(&b, locked, base.clone(), (50.0, 100.0), (350.0, 100.0));
        assert_eq!((out.get(150, 100), out.get(300, 100)), ([100, 50, 25, 255], [0; 4]));
        let erase = StrokeParams { mode: StrokeMode::Erase, ..params };
        assert_eq!(line(&b, erase, base, (50.0, 100.0), (350.0, 100.0)).get(150, 100), [0; 4]);
    }

    #[test]
    fn a_pose_stands_in_for_the_pen() {
        let mut b = ink(40.0);
        b.dynamics.size = Dynamic::pressure(0.0);
        let height = |b: &Brush, pen: bool| {
            let mut s = Stroke::new(b, StrokeParams::new([0.0; 3], CLIP), Arc::new(Image::new()));
            (0..=30).for_each(|i| s.push(InputSample { pen, ..sample(50.0 + i as f32 * 10.0, 100.0, 1.0, i) }));
            s.finish();
            let mut out = Image::new();
            s.render(&mut out);
            (0..200).filter(|y| out.get(200, *y)[3] > 127).count()
        };
        assert_eq!((height(&b, false), height(&b, true)), (40, 40));
        b.pose = Some(Pose { pressure: 0.5, ..Default::default() });
        assert_eq!((height(&b, false), height(&b, true)), (20, 40), "a pen knows better");
        b.pose = Some(Pose { pressure: 0.5, override_pressure: true, ..Default::default() });
        assert_eq!((height(&b, false), height(&b, true)), (20, 20));
    }

    #[test]
    fn the_second_tip_can_be_flipped() {
        // Paint only in the left half of the second tip.
        let half: Vec<u8> = (0..16 * 16).map(|i| if i % 16 < 8 { 255 } else { 0 }).collect();
        let mut b = ink(40.0);
        let shape = Shape::sampled(Arc::new(TipBitmap::new(16, 16, half)), 16.0, 4.0);
        let gaps = |flip: bool, b: &mut Brush| {
            b.dual = Some(DualBrush { shape: shape.clone(), scatter: None, mode: MaskBlend::Multiply, flip });
            let i = line(b, StrokeParams::new([0.0; 3], CLIP), Image::new(), (50.0, 100.0), (350.0, 100.0));
            let row: Vec<bool> = (0..400).map(|x| i.get(x, 100)[3] > 127).collect();
            let starts: Vec<usize> = (1..400).filter(|x| row[*x] && !row[x - 1]).collect();
            starts.windows(2).map(|w| w[1] - w[0]).collect::<std::collections::BTreeSet<_>>().len()
        };
        assert!(gaps(false, &mut b) <= 2 && gaps(true, &mut b) > 2);
    }
}

#[cfg(test)]
mod blend_tests {
    use super::*;

    const CLIP: IRect = IRect::new(0, 0, 640, 300);
    const RED: Px = [200, 20, 10, 255];
    const BLUE: Px = [10, 40, 220, 255];

    /// Red on the left, blue on the right, black in the middle and nothing in
    /// between.
    fn page() -> Arc<Image> {
        let of = |x: i32| match x {
            20..=140 => RED,
            300..=320 => [0, 0, 0, 255],
            460..=560 => BLUE,
            _ => [0; 4],
        };
        let px: Vec<Px> = (0..CLIP.area() as i32).map(|i| of(i % CLIP.width())).collect();
        Arc::new(Image::from_pixels(CLIP, &px))
    }

    fn params() -> StrokeParams {
        StrokeParams { mode: StrokeMode::Blend, ..StrokeParams::new([0.0, 1.0, 0.0], CLIP) }
    }

    fn solid(size: f32) -> Brush {
        Brush { buildup: Buildup::Max, smoothing: 0.0, ..Brush::new("t", "", Shape::round(size, 1.0, 0.1)) }
    }

    fn straight(x0: f32, x1: f32, y: f32) -> Path {
        Path::line((0..=80).map(|i| (x0 + (x1 - x0) * i as f32 / 80.0, y)))
    }

    fn close(a: Px, b: [f32; 4], by: f32) -> bool {
        (0..4).all(|i| (a[i] as f32 - b[i]).abs() <= by)
    }

    fn between(a: Px, b: Px, t: f32) -> [f32; 4] {
        std::array::from_fn(|i| a[i] as f32 + (b[i] as f32 - a[i] as f32) * t.clamp(0.0, 1.0))
    }

    #[test]
    fn it_goes_evenly_from_the_first_colour_to_the_last() {
        let out = Stroke::replay(&straight(100.0, 500.0, 150.0), &solid(60.0), params(), &page()).unwrap();
        for y in [125, 150, 175] {
            for x in 85..515 {
                let want = between(RED, BLUE, (x as f32 + 0.5 - 100.0) / 400.0);
                // Nothing is left of the black and the gaps on the way.
                assert!(close(out.get(x, y), want, 1.5), "{:?} at {x} {y}, not {want:?}", out.get(x, y));
            }
        }
        assert_eq!((out.get(85, 150), out.get(515, 150)), (RED, BLUE), "the ends are just like what they lie on");
        assert_eq!(out.get(310, 60), [0, 0, 0, 255], "only under the brush");
    }

    #[test]
    fn it_goes_by_the_length_of_the_path() {
        // To the right, down and back to the left, where the picture is red
        // again further down.
        let mut page = Image::clone(&page());
        let blue = Image::from_pixels(IRect::new(180, 230, 260, 290), &vec![BLUE; 80 * 60]);
        blue.tiles().for_each(|(k, t)| {
            let mut px = page.tile(k).map_or_else(|| vec![[0; 4]; TILE_LEN], |t| t.px().to_vec());
            px.iter_mut().zip(t.px().iter()).filter(|p| p.1[3] > 0).for_each(|(p, q)| *p = *q);
            page.set_tile(k, Some(Arc::new(Tile::new(px))));
        });
        let corners = [(100.0, 60.0), (420.0, 60.0), (420.0, 260.0), (220.0, 260.0)];
        let mut points = Vec::new();
        for w in corners.windows(2) {
            points.extend((0..40).map(|i| i as f32 / 40.0).map(|t| {
                let (a, b): ((f32, f32), (f32, f32)) = (w[0], w[1]);
                (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
            }));
        }
        points.push(corners[3]);
        let out = Stroke::replay(&Path::line(points), &solid(24.0), params(), &Arc::new(page)).unwrap();
        // 320 to the right, 200 down, 200 back.
        for (x, y, way) in [(180, 60, 80.0), (340, 60, 240.0), (420, 160, 420.0), (340, 260, 600.0), (240, 260, 700.0)]
        {
            let want = between(RED, BLUE, way / 720.0);
            assert!(close(out.get(x, y), want, 4.0), "{:?} at {x} {y}, not {want:?}", out.get(x, y));
        }
    }

    #[test]
    fn where_there_is_no_paint_it_fades() {
        // From blue to where there is nothing.
        let path = straight(500.0, 220.0, 150.0);
        let out = Stroke::replay(&path, &solid(40.0), params(), &page()).unwrap();
        for x in [470, 400, 310, 250] {
            let want = between(BLUE, [0; 4], (500.0 - x as f32) / 280.0);
            assert!(close(out.get(x, 150), want, 1.5), "{:?} at {x}, not {want:?}", out.get(x, 150));
        }
        assert_eq!(out.get(215, 150), [0; 4]);
        // The silhouette stays if it has to.
        let locked = StrokeParams { lock_alpha: true, ..params() };
        let out = Stroke::replay(&straight(100.0, 500.0, 150.0), &solid(40.0), locked, &page()).unwrap();
        assert_eq!((out.get(220, 150), out.get(400, 150)), ([0; 4], [0; 4]));
        assert!(close(out.get(310, 150), between(RED, BLUE, 210.5 / 400.0), 1.5), "{:?}", out.get(310, 150));
        // Where there is nothing at both ends, nothing is made.
        let blank = Arc::new(Image::new());
        assert!(Stroke::replay(&path, &solid(40.0), params(), &blank).is_none_or(|i| i.is_blank()));
    }

    #[test]
    fn one_colour_stays_one_colour() {
        for x in [125.0, 60.0] {
            let out = Stroke::replay(&straight(60.0, x, 150.0), &solid(30.0), params(), &page()).unwrap();
            assert!(out.read_rect(IRect::new(20, 0, 135, 300)).iter().all(|p| *p == RED), "red on red cannot be seen");
        }
        // All the way over the black to the same colour again.
        let one = |i: &Image, x: i32, c: Px| {
            let area = IRect::new(x, 0, x + 40, 300);
            crate::paint::through(
                i,
                &Mask::full(area),
                &StrokeParams::new([c[0], c[1], c[2]].map(|v| v as f32 / 255.0), CLIP),
            )
        };
        let page = Arc::new(one(&one(&page(), 60, RED), 480, RED));
        let out = Stroke::replay(&straight(80.0, 500.0, 150.0), &solid(30.0), params(), &page).unwrap();
        assert!(out.read_rect(IRect::new(80, 140, 500, 160)).iter().all(|p| *p == RED));
    }

    #[test]
    fn every_brush_gives_the_same_clean_colours() {
        let noisy = ColorDynamics { hue: 1.0, brightness: 0.5, saturation: 0.5, per_tip: true, ..Default::default() };
        let mut brushes = builtin();
        brushes.iter_mut().for_each(|b| b.set_size(50.0));
        let flag = Image::from_pixels(IRect::from_size(20, 20), &[[0, 255, 0, 255]; 400]);
        brushes.push(Brush::from_drawing("flag", &flag).unwrap());
        brushes.push(Brush { color: Some(noisy), ..solid(40.0) });
        brushes.push(Brush { blend: BlendMode::Multiply, ..solid(40.0) });
        // On paper of a colour of its own, so that one can tell how much of
        // each pixel is painted.
        let white = Arc::new(crate::paint::through(&page(), &Mask::full(CLIP), &StrokeParams::new([1.0; 3], CLIP)));
        for b in brushes {
            let params = StrokeParams { seen: Some(Seen::drawing(&page())), ..params() };
            let out = Stroke::replay(&straight(80.0, 520.0, 150.0), &b, params, &white).unwrap();
            let mut painted = 0;
            for x in 100..500 {
                let want = between(RED, BLUE, (x as f32 + 0.5 - 80.0) / 440.0);
                for y in 100..200 {
                    let is = out.get(x, y);
                    let part = (255.0 - is[1] as f32) / (255.0 - want[1]);
                    if part > 0.4 {
                        painted += 1;
                        let mixed = std::array::from_fn(|i| 255.0 + (want[i] - 255.0) * part);
                        assert!(close(is, mixed, 7.0), "{}: {is:?} at {x} {y}, not {mixed:?}", b.name);
                    }
                }
            }
            assert!(painted > 100 || b.opacity * b.flow < 0.5, "{}: only {painted}", b.name);
        }
    }

    #[test]
    fn it_is_the_same_while_it_is_drawn_and_later() {
        let mut b = solid(40.0);
        (b.smoothing, b.flow, b.shape) = (0.6, 0.6, Shape::round(40.0, 0.4, 0.1));
        b.dynamics.size = Dynamic::pressure(0.2);
        let base = page();
        let selection = Mask::polygon(CLIP, &[(70.0, 20.0), (600.0, 90.0), (500.0, 280.0), (90.0, 260.0)]);
        let params = StrokeParams { selection: Some(Arc::new(selection)), ..params() };
        let mut stroke = Stroke::new(&b, params.clone(), base.clone());
        let (mut out, mut gone) = (Image::clone(&base), Vec::new());
        let mut middle = Vec::new();
        for i in 0..=90 {
            let t = i as f32 / 90.0;
            let (x, y) = (100.0 + 410.0 * t, 150.0 + 60.0 * (t * 9.0).sin());
            stroke.push(InputSample {
                x,
                y,
                pressure: 0.4 + 0.6 * t,
                pen: true,
                time: i as f64 * 0.01,
                ..Default::default()
            });
            stroke.render(&mut out);
            gone.extend(stroke.take_retired());
            middle.push(out.get(180, 190));
        }
        let still = out.rev();
        assert!(stroke.render(&mut out).is_none() && out.rev() == still, "nothing to do while the pen rests");
        stroke.finish();
        stroke.render(&mut out);
        gone.extend(stroke.take_retired());
        assert!(out.tiles().all(|(_, t)| !gone.contains(&t.id())));
        middle.dedup();
        assert!(middle.len() > 20, "all of it changes while the pen moves");
        let again = Stroke::replay(&stroke.take_path(), &b, params, &base).unwrap();
        assert!(again.read_rect(CLIP) == out.read_rect(CLIP));
    }

    #[test]
    fn hard_edges_stay_hard() {
        let hard = StrokeParams { hard: true, ..params() };
        let out = Stroke::replay(&straight(100.0, 500.0, 150.3), &solid(17.0), hard, &page()).unwrap();
        assert!(out.read_rect(CLIP).iter().all(|p| p[3] == 0 || p[3] == 255));
        assert!(close(out.get(400, 150), between(RED, BLUE, 0.75), 2.0));
    }
}

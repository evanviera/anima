//! The 2D camera of a shot: what part of the paper the finished picture shows.
//!
//! Without keys and moves it shows exactly the canvas. Zooming out shows what
//! was painted past the canvas, and the paper colour where there is nothing.

use crate::geom::{Affine, IRect};
use crate::keyed::{Between, Ease, Keyed};
use crate::motion::{cubic, Beyond, Channel, Curve, Key, Motion};

/// Where the camera is at one moment.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Centre of the frame, in pixels from the centre of the canvas.
    pub x: f32,
    pub y: f32,
    /// 1 shows the whole canvas, 2 half of it in each direction.
    pub zoom: f32,
    /// Clockwise, in degrees. More than one turn is possible.
    pub turn: f32,
}

impl Default for Pose {
    fn default() -> Self {
        Pose { x: 0.0, y: 0.0, zoom: 1.0, turn: 0.0 }
    }
}

impl Pose {
    pub const ZOOM: std::ops::RangeInclusive<f32> = 0.05..=50.0;
    /// Furthest a camera can go, in pixels.
    pub const REACH: f32 = 20_000.0;

    /// Repairs numbers that would lead nowhere.
    pub fn sane(self) -> Pose {
        let or = |v: f32, d: f32| if v.is_finite() { v } else { d };
        Pose {
            x: or(self.x, 0.0).clamp(-Self::REACH, Self::REACH),
            y: or(self.y, 0.0).clamp(-Self::REACH, Self::REACH),
            zoom: or(self.zoom, 1.0).clamp(*Self::ZOOM.start(), *Self::ZOOM.end()),
            turn: or(self.turn, 0.0).clamp(-36_000.0, 36_000.0),
        }
    }

    /// The same on paper that is `k` times as large.
    pub(crate) fn larger(&self, k: f32) -> Pose {
        Pose { x: self.x * k, y: self.y * k, ..*self }
    }

    /// One value of it. The zoom goes by the name of a scale.
    pub fn get(&self, c: Channel) -> f32 {
        match c {
            Channel::X => self.x,
            Channel::Y => self.y,
            Channel::ScaleX => self.zoom,
            Channel::Turn => self.turn,
            c => c.still(),
        }
    }
    pub fn with(self, c: Channel, v: f32) -> Pose {
        match c {
            Channel::X => Pose { x: v, ..self },
            Channel::Y => Pose { y: v, ..self },
            Channel::ScaleX => Pose { zoom: v, ..self },
            Channel::Turn => Pose { turn: v, ..self },
            _ => self,
        }
    }

    /// Takes a point on the paper to where it is in the finished picture.
    ///
    /// `depth` is how much the paper moves with the camera: 1 is the plane
    /// that is being filmed, less is further away and moves less, 0 stays put.
    pub fn to_frame(&self, canvas: IRect, depth: f32) -> Affine {
        let (w, h) = (canvas.width() as f32, canvas.height() as f32);
        if *self == Pose::default() {
            return Affine::translate(-canvas.x0 as f32, -canvas.y0 as f32);
        }
        let zoom = if depth == 1.0 { self.zoom } else { self.zoom.powf(depth) };
        let (cx, cy) = (canvas.x0 as f32 + w / 2.0, canvas.y0 as f32 + h / 2.0);
        let turned = match self.turn {
            0.0 => Affine::IDENTITY,
            t => Affine::rotate(-t.to_radians()),
        };
        Affine::translate(-cx - self.x * depth, -cy - self.y * depth)
            .then(&turned)
            .then(&Affine::scale(zoom, zoom))
            .then(&Affine::translate(w / 2.0, h / 2.0))
    }

    /// Takes a point of the finished picture to the paper.
    pub fn to_paper(&self, canvas: IRect, depth: f32) -> Affine {
        self.to_frame(canvas, depth).invert().unwrap_or(Affine::IDENTITY)
    }

    /// Corners of the frame on the paper: top left, top right, bottom right,
    /// bottom left.
    pub fn corners(&self, canvas: IRect) -> [(f32, f32); 4] {
        let m = self.to_paper(canvas, 1.0);
        let (w, h) = (canvas.width() as f32, canvas.height() as f32);
        [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(|(x, y)| m.apply(x, y))
    }
}

impl Between for Pose {
    /// Zooms by equal factors in equal times, which is what looks even, and
    /// moves so that a zoom goes straight at its goal instead of curving.
    fn between(a: &Pose, b: &Pose, t: f32) -> Pose {
        let ratio = b.zoom / a.zoom;
        let zoom = a.zoom * ratio.powf(t);
        // The size of the frame on the paper goes from 1/a to 1/b.
        let moved = if hardly(ratio) { t } else { by_factors(1.0 / ratio, t) };
        let mix = |a: f32, b: f32, t: f32| a + (b - a) * t;
        Pose { x: mix(a.x, b.x, moved), y: mix(a.y, b.y, moved), zoom, turn: mix(a.turn, b.turn, t) }
    }
}

/// Whether a zoom by this factor is as good as none.
fn hardly(ratio: f32) -> bool {
    (ratio - 1.0).abs() < 1e-3
}

/// Where something is on its way from 0 to 1 that grows by equal factors in
/// equal times, `ratio` times in all.
fn by_factors(ratio: f32, t: f32) -> f32 {
    (ratio.powf(t) - 1.0) / (ratio - 1.0)
}

/// What part of a picture is seen over time. Every key holds a whole pose.
pub type View = Keyed<Pose>;

/// True for a view that shows the picture as it is, all the time.
pub fn untouched(v: &View) -> bool {
    !v.is_keyed() && v.value == Pose::default()
}

/// The camera of a shot.
#[derive(Clone, Debug, PartialEq)]
pub struct Camera(Way);

#[derive(Clone, Debug, PartialEq)]
enum Way {
    /// Its keys hold whole poses, and a zoom goes straight at its goal.
    Whole(View),
    /// Position, zoom and turn are curves with keys and handles of their own,
    /// since somebody has shaped them in the graph. At least one has a key.
    Curves(Box<Motion>),
}

impl Default for Camera {
    fn default() -> Camera {
        Camera::from(View::default())
    }
}

impl From<View> for Camera {
    fn from(v: View) -> Camera {
        Camera(Way::Whole(v))
    }
}

impl Camera {
    /// What can be a curve. The zoom takes the place of a scale.
    pub const CHANNELS: [Channel; 4] = [Channel::X, Channel::Y, Channel::ScaleX, Channel::Turn];

    /// One that stands still.
    pub fn new(pose: Pose) -> Camera {
        Camera::from(View::new(pose))
    }

    /// A camera that goes by these curves.
    pub fn from_curves(m: &Motion) -> Camera {
        let mut own = Motion::default();
        for c in Self::CHANNELS {
            let curve = own.curve_mut(c);
            *curve = m.curve(c).clone();
            curve.repair(|v| Pose::default().with(c, v).sane().get(c));
        }
        match own.is_keyed() {
            true => Camera(Way::Curves(Box::new(own))),
            false => Camera::new(there(&own, 0.0)),
        }
    }

    /// The whole poses it goes by, unless it goes by curves.
    pub fn whole(&self) -> Option<&View> {
        match &self.0 {
            Way::Whole(v) => Some(v),
            Way::Curves(_) => None,
        }
    }

    /// The curves it goes by, or those that come closest to how it goes from
    /// pose to pose.
    pub fn curves(&self) -> Motion {
        match &self.0 {
            Way::Whole(v) => curves_of(v),
            Way::Curves(m) => Motion::clone(m),
        }
    }

    /// Goes along when the paper gets `k` times as large.
    pub(crate) fn resize(&mut self, k: f32) {
        match &mut self.0 {
            Way::Whole(v) => *v = v.map(|p| p.larger(k)),
            Way::Curves(m) => m.larger(k),
        }
    }

    /// Shows the canvas as it is, all the time.
    pub fn is_untouched(&self) -> bool {
        self.whole().is_some_and(untouched)
    }
    pub fn is_keyed(&self) -> bool {
        self.whole().is_none_or(|v| v.is_keyed())
    }
    /// Whether it still moves before its first and after its last key.
    pub fn goes_on(&self) -> (bool, bool) {
        let Way::Curves(m) = &self.0 else { return (false, false) };
        let any = |how: fn(&Curve) -> Beyond| {
            Self::CHANNELS.into_iter().map(|c| m.curve(c)).any(|c| c.is_keyed() && how(c) != Beyond::Hold)
        };
        (any(|c| c.before), any(|c| c.after))
    }

    pub fn at(&self, frame: i32) -> Pose {
        match &self.0 {
            Way::Whole(v) => v.at(frame),
            Way::Curves(m) => there(m, frame as f32),
        }
    }
    /// Where it is a part of a frame before or after one, while a shutter is
    /// open. Cuts are made while it is shut.
    pub fn near(&self, frame: i32, off: f32) -> Pose {
        match &self.0 {
            Way::Whole(v) => v.near(frame, off),
            Way::Curves(m) => {
                let to = |p: Pose, c| p.with(c, m.curve(c).near(frame, off));
                Camera::CHANNELS.into_iter().fold(Pose::default(), to).sane()
            }
        }
    }
    /// Where it is at any moment, also between frames.
    pub fn at_time(&self, time: f32) -> Pose {
        match &self.0 {
            Way::Whole(v) => v.at_time(time),
            Way::Curves(m) => there(m, time),
        }
    }

    /// Frames with a key of any kind.
    pub fn key_frames(&self) -> Vec<i32> {
        match &self.0 {
            Way::Whole(v) => v.keys().iter().map(|k| k.frame).collect(),
            Way::Curves(m) => m.key_frames(&Self::CHANNELS),
        }
    }
    pub fn has_key(&self, frame: i32) -> bool {
        match &self.0 {
            Way::Whole(v) => v.key_at(frame).is_some(),
            Way::Curves(m) => m.has_key(frame),
        }
    }
    /// The keys before / after a frame.
    pub fn prev_key(&self, frame: i32) -> Option<i32> {
        self.key_frames().into_iter().rev().find(|f| *f < frame)
    }
    pub fn next_key(&self, frame: i32) -> Option<i32> {
        self.key_frames().into_iter().find(|f| *f > frame)
    }

    /// Moves the camera: for all time without keys, otherwise with a key at
    /// `frame`.
    pub fn set(&mut self, frame: i32, pose: Pose) {
        match &mut self.0 {
            Way::Whole(v) => v.set(frame, pose),
            Way::Curves(m) => put(m, frame, &pose, false),
        }
    }
    /// Puts a key at `frame`, on everything there is of a camera.
    pub fn add_key(&mut self, frame: i32, pose: Pose) {
        match &mut self.0 {
            Way::Whole(v) => v.add_key(frame, pose),
            Way::Curves(m) => put(m, frame, &pose, true),
        }
    }

    /// Takes the keys at a frame away. After the last one the camera stays
    /// where that was.
    pub fn remove_key(&mut self, frame: i32) {
        match &mut self.0 {
            Way::Whole(v) => drop(v.remove_key(frame)),
            Way::Curves(m) => {
                m.remove_key(frame);
                if !m.is_keyed() {
                    *self = Camera::new(there(m, 0.0));
                }
            }
        }
    }
    /// Takes all keys away, keeping what is there at `frame`.
    pub fn clear_keys(&mut self, frame: i32) {
        *self = Camera::new(self.at(frame));
    }
    /// Moves the keys at a frame to another one.
    pub fn move_key(&mut self, from: i32, to: i32) {
        match &mut self.0 {
            Way::Whole(v) => v.move_key(from, to),
            Way::Curves(m) if from != to => m.move_key(from, to),
            Way::Curves(_) => {}
        }
    }
    pub(crate) fn stretch(&mut self, k: f64) {
        match &mut self.0 {
            Way::Whole(v) => v.stretch(k),
            Way::Curves(m) => m.stretch(k),
        }
    }
    pub fn shift(&mut self, by: i32) {
        match &mut self.0 {
            Way::Whole(v) => v.shift(by),
            Way::Curves(m) => m.shift(by),
        }
    }

    /// How it goes on from the keys at a frame. None if they differ, or if
    /// there are none.
    pub fn ease_at(&self, frame: i32) -> Option<Ease> {
        match &self.0 {
            Way::Whole(v) => v.key_at(frame).map(|k| k.ease),
            Way::Curves(m) => m.ease_at(frame),
        }
    }
    pub fn set_ease(&mut self, frame: i32, ease: Ease) {
        match &mut self.0 {
            Way::Whole(v) => v.set_ease(frame, ease),
            Way::Curves(m) => m.set_ease(frame, ease),
        }
    }
}

/// The pose that curves lead to.
fn there(m: &Motion, time: f32) -> Pose {
    Camera::CHANNELS.into_iter().fold(Pose::default(), |p, c| p.with(c, m.curve(c).at(time))).sane()
}

/// Puts a pose on curves. Those that are there already keep their shape.
/// Without keys a curve only gets one if `all` do.
fn put(m: &mut Motion, frame: i32, pose: &Pose, all: bool) {
    let (now, pose) = (there(m, frame as f32), pose.sane());
    for c in Camera::CHANNELS {
        let (v, curve) = (pose.get(c), m.curve_mut(c));
        match (curve.is_keyed(), v == now.get(c)) {
            (true, true) => drop(curve.split(frame)),
            (true, false) => curve.set(frame, v),
            (false, _) if all => curve.add_key(frame, v),
            (false, _) => curve.value = v,
        }
    }
}

/// Whole poses as curves. Without a zoom they are the same. A zoom by equal
/// factors has no such curve, so handles are looked for that come close.
fn curves_of(v: &View) -> Motion {
    let mut out = Motion::default();
    let keys = v.keys();
    for c in Camera::CHANNELS {
        let mut list: Vec<Key> =
            keys.iter().map(|k| Key { ease: k.ease, ..Key::new(k.frame, k.value.get(c)) }).collect();
        for (i, w) in keys.windows(2).enumerate() {
            let (a, b, ease) = (&w[0], &w[1], w[0].ease);
            let (long, rise) = ((b.frame - a.frame) as f32, b.value.get(c) - a.value.get(c));
            let ratio = b.value.zoom / a.value.zoom;
            if !hardly(ratio) && c != Channel::Turn && rise != 0.0 && (ease.bends() || ease == Ease::Linear) {
                let ratio = if c == Channel::ScaleX { ratio } else { 1.0 / ratio };
                // How steep the easing is at its ends, and what comes of that.
                let ends =
                    [ease.apply(1e-3) * 1e3, (1.0 - ease.apply(1.0 - 1e-3)) * 1e3].map(|s| (s * 50.0).round() / 50.0);
                let steep = [ends[0] * ratio.ln() / (ratio - 1.0), ends[1] * ratio * ratio.ln() / (ratio - 1.0)];
                let far = reach(|t| by_factors(ratio, ease.apply(t)), steep);
                list[i].ease = Ease::Smooth;
                list[i].right = Some((far[0] * long, far[0] * steep[0] * rise));
                list[i + 1].left = Some((-far[1] * long, -far[1] * steep[1] * rise));
            } else if ease == Ease::Smooth {
                // It comes to rest at every key, as handles by themselves only
                // do at the first and the last one.
                list[i].right = (i > 0).then_some((long / 3.0, 0.0));
                list[i + 1].left = (i + 2 < keys.len()).then_some((-long / 3.0, 0.0));
            }
        }
        *out.curve_mut(c) = Curve::with_keys(v.value.get(c), list);
    }
    out
}

/// How long the two handles of a curve from 0 to 1 have to be to come closest
/// to `f`, if they are as steep as this.
fn reach(f: impl Fn(f32) -> f32, steep: [f32; 2]) -> [f32; 2] {
    let off = |r: [f32; 2]| {
        let miss = |t: f32| {
            let x = cubic([0.0, r[0], 1.0 - r[1], 1.0], t);
            cubic([0.0, r[0] * steep[0], 1.0 - r[1] * steep[1], 1.0], t) - f(x)
        };
        (1..16).map(|i| miss(i as f32 / 16.0).powi(2)).sum::<f32>()
    };
    let (mut best, mut step) = ([1.0 / 3.0; 2], 0.2);
    let mut least = off(best);
    while step > 2e-3 {
        let ways = [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, -1), (1, -1), (-1, 1)];
        let near = ways.map(|(a, b)| {
            let to = |v: f32, by: i32| (v + by as f32 * step).clamp(0.01, 1.0);
            [to(best[0], a), to(best[1], b)]
        });
        let next = near.into_iter().map(|r| (off(r), r)).min_by(|a, b| a.0.total_cmp(&b.0)).expect("eight ways");
        if next.0 < least {
            (least, best) = next;
        } else {
            step /= 2.0;
        }
    }
    best
}

/// Everything the camera sees in these frames, as a rectangle on the paper.
/// `depths` are those of the groups in use.
pub fn seen(c: &Camera, canvas: IRect, frames: std::ops::Range<u32>, depths: &[f32]) -> IRect {
    let frame = IRect::new(0, 0, canvas.width(), canvas.height());
    let frames = if c.is_keyed() { frames } else { frames.start..frames.start + 1 };
    let mut out = IRect::new(0, 0, 0, 0);
    for f in frames {
        let pose = c.at(f as i32);
        for d in depths.iter().chain(&[1.0]) {
            out = out.union(&pose.to_paper(canvas, *d).map_rect(&frame));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: IRect = IRect::new(0, 0, 1920, 1080);

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.05 && (a.1 - b.1).abs() < 0.05
    }

    #[test]
    fn an_untouched_camera_shows_the_canvas() {
        let c = Camera::default();
        assert!(c.is_untouched());
        assert_eq!(c.at(12).to_frame(CANVAS, 1.0), Affine::IDENTITY);
        assert_eq!(c.at(0).to_frame(CANVAS, 0.3), Affine::IDENTITY);
        assert_eq!(seen(&c, CANVAS, 0..100, &[0.5]), CANVAS);
    }

    #[test]
    fn the_frame_moves_zooms_and_turns() {
        let p = Pose { x: 100.0, y: -50.0, zoom: 2.0, turn: 0.0 };
        assert!(close(p.to_frame(CANVAS, 1.0).apply(1060.0, 490.0), (960.0, 540.0)), "its centre");
        assert!(close(p.corners(CANVAS)[0], (580.0, 220.0)));
        assert!(close(p.corners(CANVAS)[2], (1540.0, 760.0)));
        // Turning the camera clockwise turns the picture the other way.
        let p = Pose { turn: 90.0, ..Pose::default() };
        assert!(close(p.to_frame(CANVAS, 1.0).apply(960.0, 640.0), (1060.0, 540.0)));
        assert!(close(p.corners(CANVAS)[0], (1500.0, -420.0)));
        let m = Pose { x: 7.0, y: 9.0, zoom: 0.4, turn: 33.0 };
        let (x, y) = m.to_frame(CANVAS, 0.6).apply(12.0, 34.0);
        assert!(close(m.to_paper(CANVAS, 0.6).apply(x, y), (12.0, 34.0)));
    }

    #[test]
    fn what_is_far_away_moves_less() {
        let p = Pose { x: 200.0, ..Pose::default() };
        let x = |depth| p.to_frame(CANVAS, depth).apply(960.0, 540.0).0;
        assert_eq!((x(1.0), x(0.5), x(0.0), x(2.0)), (760.0, 860.0, 960.0, 560.0));
        let p = Pose { zoom: 4.0, ..Pose::default() };
        let size = |depth| p.to_frame(CANVAS, depth).a;
        assert!((size(1.0) - 4.0).abs() < 1e-4 && (size(0.5) - 2.0).abs() < 1e-4 && (size(0.0) - 1.0).abs() < 1e-4);
    }

    #[test]
    fn zooms_are_even_and_go_straight() {
        let a = Pose::default();
        let b = Pose { x: 300.0, y: 100.0, zoom: 4.0, turn: 0.0 };
        let mid = Pose::between(&a, &b, 0.5);
        assert!((mid.zoom - 2.0).abs() < 1e-5);
        // One point of the paper stays where it is all the way: the one the
        // zoom goes to.
        let fixed = (960.0 + 300.0 * 4.0 / 3.0, 540.0 + 100.0 * 4.0 / 3.0);
        let there = |p: &Pose| p.to_frame(CANVAS, 1.0).apply(fixed.0, fixed.1);
        for t in [0.0, 0.2, 0.5, 0.9, 1.0] {
            assert!(close(there(&Pose::between(&a, &b, t)), there(&a)), "at {t}");
        }
        assert_eq!(Pose::between(&a, &b, 0.0), a);
        // Hardly any zoom is the same as none.
        let c = Pose { x: 100.0, zoom: 1.002, ..a };
        assert!((Pose::between(&a, &c, 0.5).x - 50.0).abs() < 0.2);
    }

    #[test]
    fn seen_covers_the_whole_move() {
        let mut c = Camera::default();
        c.add_key(0, Pose::default());
        c.add_key(10, Pose { x: 1000.0, zoom: 0.5, ..Pose::default() });
        assert_eq!(seen(&c, CANVAS, 0..11, &[]), IRect::new(0, -540, 3880, 1620));
        assert_eq!(seen(&c, CANVAS, 0..1, &[]), CANVAS);
    }

    fn move_with(ease: Ease, zoom: f32) -> Camera {
        let mut c = Camera::default();
        c.add_key(0, Pose { x: 10.0, ..Pose::default() });
        c.add_key(24, Pose { x: 500.0, y: -80.0, zoom, turn: 30.0 });
        c.add_key(48, Pose { x: 40.0, ..Pose::default() });
        [0, 24].iter().for_each(|f| c.set_ease(*f, ease));
        c
    }

    /// The most two cameras differ in position, zoom and turn.
    fn apart(a: &Camera, b: &Camera) -> f32 {
        let far = |f: i32| {
            let (p, q) = (a.at_time(f as f32 / 4.0), b.at_time(f as f32 / 4.0));
            let far = |c: Channel, size: f32| (p.get(c) - q.get(c)).abs() / size;
            far(Channel::X, 490.0)
                .max(far(Channel::Y, 80.0))
                .max(far(Channel::ScaleX, 1.0))
                .max(far(Channel::Turn, 30.0))
        };
        (-20..220).map(far).fold(0.0, f32::max)
    }

    #[test]
    fn a_camera_goes_the_same_way_as_curves() {
        for ease in Ease::ALL {
            let c = move_with(ease, 1.0);
            let curves = Camera::from_curves(&c.curves());
            assert!(curves.whole().is_none() && apart(&c, &curves) < 2e-3, "{ease:?}: {}", apart(&c, &curves));
            assert_eq!(curves.key_frames(), [0, 24, 48]);
            assert_eq!((curves.ease_at(24), curves.ease_at(48)), (Some(ease), c.ease_at(48)));
        }
        // A zoom has no such curve, but handles come close.
        for (ease, zoom) in
            [(Ease::Smooth, 2.0), (Ease::Smooth, 0.4), (Ease::Linear, 2.0), (Ease::In, 1.6), (Ease::Out, 3.0)]
        {
            let c = move_with(ease, zoom);
            let curves = Camera::from_curves(&c.curves());
            assert!(apart(&c, &curves) < 0.02, "{ease:?} by {zoom}: {}", apart(&c, &curves));
        }
        let still = Camera::new(Pose { y: 7.0, zoom: 3.0, ..Pose::default() });
        assert_eq!(Camera::from_curves(&still.curves()), still);
        assert_eq!(Camera::from_curves(&Motion::default()), Camera::default());
    }

    #[test]
    fn every_value_can_have_keys_of_its_own() {
        let mut m = move_with(Ease::Smooth, 1.0).curves();
        m.curve_mut(Channel::X).set_ease(0, Ease::Linear);
        m.curve_mut(Channel::Turn).move_keys(&[24], -12, 0.0);
        m.curve_mut(Channel::Y).clear_keys(0);
        let mut c = Camera::from_curves(&m);
        assert_eq!(c.key_frames(), [0, 12, 24, 48]);
        assert_eq!((c.at(12).x, c.at(12).turn, c.at(24).y), (255.0, 30.0, 0.0));
        assert_eq!((c.ease_at(0), c.prev_key(24), c.next_key(24)), (None, Some(12), Some(48)));

        // A key for the whole camera does not change how it goes.
        let before = c.clone();
        c.add_key(6, c.at(6));
        assert!(c.has_key(6) && apart(&before, &c) < 2e-3);
        // What has no keys is moved for all time.
        let mut moved = before.clone();
        moved.set(30, Pose { x: 7.0, y: 5.0, ..moved.at(30) });
        assert_eq!((moved.at(30).x, moved.at(0).y, moved.at(40).y), (7.0, 5.0, 5.0));
        // Only what is moved gets another shape.
        c.set(30, Pose { x: 7.0, y: 5.0, ..c.at(30) });
        assert_eq!((c.at(30).x, c.at(0).y, c.at(40).y), (7.0, 0.0, 5.0));
        assert!((-20..220).all(|f| (c.at_time(f as f32 / 4.0).turn - before.at_time(f as f32 / 4.0).turn).abs() < 0.05));

        c.move_key(12, 14);
        c.shift(-2);
        assert_eq!(c.key_frames(), [-2, 4, 12, 22, 28, 46]);
        for f in c.key_frames() {
            c.remove_key(f);
        }
        assert!(!c.is_keyed() && c.whole().is_some());
    }

    #[test]
    fn curves_stay_within_what_a_camera_can_do() {
        let mut m = Motion::default();
        *m.curve_mut(Channel::ScaleX) = Curve::with_keys(1.0, [Key::new(0, 1.0), Key::new(10, -3.0)]);
        m.curve_mut(Channel::Opacity).add_key(5, 0.5);
        let c = Camera::from_curves(&m);
        assert_eq!((c.at(10).zoom, c.key_frames()), (*Pose::ZOOM.start(), vec![0, 10]));
        assert!(c.curves().curve(Channel::Opacity) == Motion::default().curve(Channel::Opacity));
        // It is seen wherever the curves lead.
        let mut m = Motion::default();
        *m.curve_mut(Channel::X) = Curve::with_keys(0.0, [Key::new(0, 0.0), Key::new(10, 100.0)]);
        m.curve_mut(Channel::X).after = Beyond::Offset;
        let c = Camera::from_curves(&m);
        assert_eq!((c.goes_on(), Camera::default().goes_on()), ((false, true), (false, false)));
        assert_eq!(seen(&c, CANVAS, 0..31, &[]), IRect::new(0, 0, 2220, 1080));
    }

    #[test]
    fn odd_numbers_are_repaired() {
        let p = Pose { x: f32::NAN, y: f32::INFINITY, zoom: 0.0, turn: f32::NAN }.sane();
        assert_eq!(p, Pose { x: 0.0, y: 0.0, zoom: 0.05, turn: 0.0 });
    }
}

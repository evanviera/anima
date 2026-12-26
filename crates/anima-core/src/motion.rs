//! Layers that move: position, scale, rotation and opacity over time, each as a
//! curve with keys that can be shaped by hand.

use crate::doc::Layer;
use crate::geom::{Affine, IRect};
use crate::image::Image;
use crate::keyed::Ease;
use std::sync::Arc;

/// What of a layer can change over time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Channel {
    X,
    Y,
    ScaleX,
    ScaleY,
    Turn,
    Opacity,
}

impl Channel {
    pub const ALL: [Channel; 6] =
        [Channel::X, Channel::Y, Channel::ScaleX, Channel::ScaleY, Channel::Turn, Channel::Opacity];
    /// Those that decide where a layer is, as opposed to how well it is seen.
    pub const PLACE: [Channel; 5] = [Channel::X, Channel::Y, Channel::ScaleX, Channel::ScaleY, Channel::Turn];

    pub fn label(self) -> &'static str {
        ["Position X", "Position Y", "Scale X", "Scale Y", "Rotation", "Opacity"][self as usize]
    }
    /// Its name in files and for programs.
    pub fn id(self) -> &'static str {
        ["x", "y", "scale_x", "scale_y", "rotation", "opacity"][self as usize]
    }
    pub fn from_id(id: &str) -> Option<Channel> {
        Self::ALL.into_iter().find(|c| c.id() == id)
    }

    /// The value that changes nothing.
    pub fn still(self) -> f32 {
        match self {
            Channel::ScaleX | Channel::ScaleY | Channel::Opacity => 1.0,
            _ => 0.0,
        }
    }

    /// The nearest value that makes sense.
    pub fn sane(self, v: f32) -> f32 {
        if !v.is_finite() {
            return self.still();
        }
        match self {
            Channel::X | Channel::Y => v.clamp(-100_000.0, 100_000.0),
            Channel::ScaleX | Channel::ScaleY => v.clamp(-100.0, 100.0),
            Channel::Turn => v.clamp(-360_000.0, 360_000.0),
            Channel::Opacity => v.clamp(0.0, 1.0),
        }
    }
}

/// A value at a frame. The handles say where the curve is heading there, as
/// (frames, value) from the key; without one it runs smoothly by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    pub frame: i32,
    pub value: f32,
    /// On the way to the next key. Only a smooth curve goes by the handles.
    pub ease: Ease,
    pub left: Option<(f32, f32)>,
    pub right: Option<(f32, f32)>,
}

impl Key {
    pub fn new(frame: i32, value: f32) -> Key {
        Key { frame, value, ease: Ease::Smooth, left: None, right: None }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

/// A value over time.
#[derive(Clone, Debug, PartialEq)]
pub struct Curve {
    /// Counts as long as there are no keys.
    pub value: f32,
    /// In order of time, one per frame at most.
    keys: Vec<Key>,
}

impl Curve {
    pub fn new(value: f32) -> Curve {
        Curve { value, keys: Vec::new() }
    }

    /// From stored keys in any order; of several on one frame the last counts.
    pub fn with_keys(value: f32, keys: impl IntoIterator<Item = Key>) -> Curve {
        let mut out = Curve::new(value);
        keys.into_iter().for_each(|k| out.insert(k));
        out
    }

    pub fn keys(&self) -> &[Key] {
        &self.keys
    }
    pub fn is_keyed(&self) -> bool {
        !self.keys.is_empty()
    }
    fn find(&self, frame: i32) -> Result<usize, usize> {
        self.keys.binary_search_by_key(&frame, |k| k.frame)
    }
    pub fn key_at(&self, frame: i32) -> Option<&Key> {
        self.find(frame).ok().map(|i| &self.keys[i])
    }
    /// The same value all the time.
    fn is_flat(&self) -> bool {
        let level = |k: &Key| [k.left, k.right].into_iter().flatten().all(|h| h.1 == 0.0);
        self.keys.iter().all(|k| k.value == self.keys[0].value && level(k))
    }

    /// How steep the curve runs through a key when left to itself: level where
    /// it turns and at its ends, and never so steep that it overshoots.
    fn slope(&self, i: usize) -> f32 {
        let k = &self.keys[i];
        let before = i.checked_sub(1).map(|p| &self.keys[p]).filter(|p| p.ease != Ease::Hold);
        let after = self.keys.get(i + 1).filter(|_| k.ease != Ease::Hold);
        let (Some(p), Some(n)) = (before, after) else { return 0.0 };
        let (rise, fall) = (k.value - p.value, n.value - k.value);
        if rise * fall <= 0.0 {
            return 0.0;
        }
        let (d0, d1) = ((k.frame - p.frame) as f32, (n.frame - k.frame) as f32);
        let most = 3.0 * (rise / d0).abs().min((fall / d1).abs());
        let slope = (n.value - p.value) / (d0 + d1);
        slope.clamp(-most, most)
    }

    /// The handle that shapes the curve on one side of a key, from the key.
    /// None where there is no curve to shape.
    pub fn handle(&self, i: usize, side: Side) -> Option<(f32, f32)> {
        let k = &self.keys[i];
        let (a, b, own) = match side {
            Side::Left => (self.keys.get(i.checked_sub(1)?)?, k, k.left),
            Side::Right => (k, self.keys.get(i + 1)?, k.right),
        };
        let third = (b.frame - a.frame) as f32 / 3.0;
        let rise = b.value - a.value;
        let toward = if side == Side::Left { -1.0 } else { 1.0 };
        let auto = |slope: f32| Some((third * toward, third * toward * slope));
        match (a.ease, side) {
            (Ease::Linear | Ease::Hold, _) => None,
            (Ease::Smooth, _) => own.or_else(|| auto(self.slope(i))),
            (Ease::In, Side::Left) | (Ease::Out, Side::Right) => Some((third * toward, toward * rise * 2.0 / 3.0)),
            (Ease::In, Side::Right) | (Ease::Out, Side::Left) => auto(0.0),
        }
    }

    /// The four points of the curve from a key to the next one, from the key.
    /// Handles never reach past the other key, so there is one value for every
    /// moment.
    fn bezier(&self, i: usize) -> Option<[(f32, f32); 4]> {
        let (a, b) = (&self.keys[i], self.keys.get(i + 1)?);
        let d = (b.frame - a.frame) as f32;
        let rise = b.value - a.value;
        let fit = |h: (f32, f32)| {
            let x = h.0.abs();
            let k = if x > d { d / x } else { 1.0 };
            (x * k, h.1 * k)
        };
        let (h, g) = (fit(self.handle(i, Side::Right)?), fit(self.handle(i + 1, Side::Left)?));
        Some([(0.0, 0.0), h, (d - g.0, rise + g.1), (d, rise)])
    }

    /// The value at any moment, also between frames.
    pub fn at(&self, frame: f32) -> f32 {
        let i = self.keys.partition_point(|k| k.frame as f32 <= frame);
        let Some(i) = i.checked_sub(1) else { return self.keys.first().map_or(self.value, |k| k.value) };
        let a = &self.keys[i];
        let Some(b) = self.keys.get(i + 1) else { return a.value };
        let x = frame - a.frame as f32;
        if x == 0.0 {
            return a.value;
        }
        match a.ease {
            Ease::Hold => a.value,
            Ease::Linear => a.value + (b.value - a.value) * x / (b.frame - a.frame) as f32,
            _ => {
                let p = self.bezier(i).expect("a curve between two keys");
                a.value + cubic(p.map(|p| p.1), time_at(p.map(|p| p.0), x))
            }
        }
    }

    /// Changes the value: for all time without keys, otherwise with a key at
    /// `frame`.
    pub fn set(&mut self, frame: i32, value: f32) {
        if self.keys.is_empty() {
            self.value = value;
        } else {
            self.add_key(frame, value);
        }
    }

    /// Puts a key at `frame`. A new one eases the way the key before it does.
    pub fn add_key(&mut self, frame: i32, value: f32) {
        match self.find(frame) {
            Ok(i) => self.keys[i].value = value,
            Err(i) => {
                let near = i.checked_sub(1).or((!self.keys.is_empty()).then_some(0));
                let ease = near.map_or(Ease::Smooth, |i| match self.keys[i].ease {
                    // Two slow starts in a row would stutter.
                    Ease::In | Ease::Out => Ease::Smooth,
                    e => e,
                });
                self.keys.insert(i, Key { ease, ..Key::new(frame, value) });
            }
        }
    }

    /// Puts a key on the curve without changing its shape. False if there is
    /// one already.
    pub fn split(&mut self, frame: i32) -> bool {
        let Err(i) = self.find(frame) else { return false };
        let value = self.at(frame as f32);
        let shape = i.checked_sub(1).and_then(|a| Some((a, self.bezier(a)?)));
        self.add_key(frame, value);
        if let Some((a, p)) = shape {
            let t = time_at(p.map(|p| p.0), (frame - self.keys[a].frame) as f32);
            let mid = |p: (f32, f32), q: (f32, f32)| (p.0 + (q.0 - p.0) * t, p.1 + (q.1 - p.1) * t);
            let from = |p: (f32, f32), q: (f32, f32)| Some((p.0 - q.0, p.1 - q.1));
            let (ab, bc, cd) = (mid(p[0], p[1]), mid(p[1], p[2]), mid(p[2], p[3]));
            let (abc, bcd) = (mid(ab, bc), mid(bc, cd));
            let on = mid(abc, bcd);
            (self.keys[a].ease, self.keys[i].ease) = (Ease::Smooth, Ease::Smooth);
            self.keys[a].right = from(ab, p[0]);
            (self.keys[i].left, self.keys[i].right) = (from(abc, on), from(bcd, on));
            self.keys[i + 1].left = from(cd, p[3]);
        }
        true
    }

    pub fn insert(&mut self, key: Key) {
        match self.find(key.frame) {
            Ok(i) => self.keys[i] = key,
            Err(i) => self.keys.insert(i, key),
        }
    }

    /// Takes a key away. After the last one its value stays.
    pub fn remove_key(&mut self, frame: i32) -> Option<Key> {
        let key = self.keys.remove(self.find(frame).ok()?);
        if self.keys.is_empty() {
            self.value = key.value;
        }
        Some(key)
    }

    /// Takes all keys away, keeping what is there at `frame`.
    pub fn clear_keys(&mut self, frame: i32) {
        self.value = self.at(frame as f32);
        self.keys.clear();
    }

    /// Moves keys in time and value. They replace those they land on.
    pub fn move_keys(&mut self, frames: &[i32], by: i32, more: f32) {
        let moved: Vec<Key> = self.keys.iter().filter(|k| frames.contains(&k.frame)).copied().collect();
        self.keys.retain(|k| !frames.contains(&k.frame));
        moved.into_iter().for_each(|k| self.insert(Key { frame: k.frame + by, value: k.value + more, ..k }));
    }

    /// Chooses how a key goes on to the next one.
    pub fn set_ease(&mut self, frame: i32, ease: Ease) {
        let Ok(i) = self.find(frame) else { return };
        self.keys[i].ease = ease;
        if ease == Ease::Smooth {
            self.keys[i].right = None;
            if let Some(n) = self.keys.get_mut(i + 1) {
                n.left = None;
            }
        }
    }

    /// Whether the handles of a key point in opposite directions.
    pub fn joined(&self, i: usize) -> bool {
        match (self.handle(i, Side::Left), self.handle(i, Side::Right)) {
            (Some(l), Some(r)) => {
                let cross = l.0 * r.1 - l.1 * r.0;
                let size = (l.0 * r.0).abs() + (l.1 * r.1).abs();
                cross.abs() <= 1e-3 * size.max(1e-6)
            }
            _ => true,
        }
    }

    /// Moves a handle. The one across turns along when `join` says so. What was
    /// a ready-made easing becomes a curve of its own.
    pub fn set_handle(&mut self, frame: i32, side: Side, to: (f32, f32), join: bool) {
        let Ok(i) = self.find(frame) else { return };
        let Some(first) = (if side == Side::Left { i.checked_sub(1) } else { Some(i) }) else { return };
        if first + 1 >= self.keys.len() {
            return;
        }
        let other = if side == Side::Left { Side::Right } else { Side::Left };
        let across = self.handle(i, other).filter(|_| join && self.curved(i, other));
        self.loosen(first);
        let to = if side == Side::Left { (to.0.min(0.0), to.1) } else { (to.0.max(0.0), to.1) };
        let k = &mut self.keys[i];
        *(if side == Side::Left { &mut k.left } else { &mut k.right }) = Some(to);
        if let Some(o) = across.filter(|_| to.0 != 0.0) {
            // It keeps its reach in time.
            let turned = Some((o.0, to.1 / to.0 * o.0));
            *(if side == Side::Left { &mut k.right } else { &mut k.left }) = turned;
        }
    }

    /// Whether the curve on one side of a key goes by handles set by hand.
    fn curved(&self, i: usize, side: Side) -> bool {
        let a = if side == Side::Left { i.checked_sub(1) } else { Some(i) };
        a.is_some_and(|a| a + 1 < self.keys.len() && self.keys[a].ease == Ease::Smooth)
    }

    /// Turns a ready-made easing into handles that can be moved.
    fn loosen(&mut self, i: usize) {
        if self.keys[i].ease == Ease::Smooth {
            return;
        }
        let d = (self.keys[i + 1].frame - self.keys[i].frame) as f32 / 3.0;
        let rise = (self.keys[i + 1].value - self.keys[i].value) / 3.0;
        let (right, left) = match self.keys[i].ease {
            Ease::Linear => (Some((d, rise)), Some((-d, -rise))),
            Ease::Hold => (Some((d, 0.0)), Some((-d, 0.0))),
            _ => (self.handle(i, Side::Right), self.handle(i + 1, Side::Left)),
        };
        self.keys[i].ease = Ease::Smooth;
        (self.keys[i].right, self.keys[i + 1].left) = (right, left);
    }

    /// Lets the curve run smoothly through a key by itself again.
    pub fn free_handles(&mut self, frame: i32) {
        if let Ok(i) = self.find(frame) {
            (self.keys[i].left, self.keys[i].right) = (None, None);
        }
    }

    /// Makes the curve level at a key, so that it comes to rest there.
    pub fn flatten_handles(&mut self, frame: i32) {
        let Ok(i) = self.find(frame) else { return };
        for (side, first) in [(Side::Left, i.checked_sub(1)), (Side::Right, Some(i))] {
            let Some(a) = first.filter(|a| a + 1 < self.keys.len()) else { continue };
            self.loosen(a);
            let reach = self.handle(i, side).map_or(0.0, |h| h.0);
            let k = &mut self.keys[i];
            *(if side == Side::Left { &mut k.left } else { &mut k.right }) = Some((reach, 0.0));
        }
    }

    pub fn shift(&mut self, by: i32) {
        self.keys.iter_mut().for_each(|k| k.frame += by);
    }

    /// The least and the most the value gets to.
    pub fn range(&self) -> (f32, f32) {
        let (Some(a), Some(b)) = (self.keys.first(), self.keys.last()) else { return (self.value, self.value) };
        let frames = (a.frame..=b.frame).map(|f| self.at(f as f32));
        frames.fold((a.value, a.value), |r, v| (r.0.min(v), r.1.max(v)))
    }
}

fn cubic(p: [f32; 4], t: f32) -> f32 {
    let u = 1.0 - t;
    u * u * u * p[0] + 3.0 * u * u * t * p[1] + 3.0 * u * t * t * p[2] + t * t * t * p[3]
}

/// Where along a curve it gets to `x`, for places that never go back.
fn time_at(p: [f32; 4], x: f32) -> f32 {
    let (mut low, mut high) = (0.0, 1.0);
    let mut t = (x / p[3]).clamp(0.0, 1.0);
    for _ in 0..24 {
        let off = cubic(p, t) - x;
        if off.abs() < 1e-5 {
            break;
        }
        *(if off > 0.0 { &mut high } else { &mut low }) = t;
        t = (low + high) / 2.0;
    }
    t
}

/// Where a layer is at one moment, and how well it is seen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pose {
    /// Moved by this much from where it was drawn.
    pub x: f32,
    pub y: f32,
    /// 1 is the size it was drawn at. Negative ones mirror it.
    pub scale_x: f32,
    pub scale_y: f32,
    /// Degrees, clockwise.
    pub turn: f32,
    pub opacity: f32,
}

impl Default for Pose {
    fn default() -> Pose {
        Pose::from_fn(Channel::still)
    }
}

impl Pose {
    pub fn from_fn(f: impl Fn(Channel) -> f32) -> Pose {
        use Channel::*;
        Pose { x: f(X), y: f(Y), scale_x: f(ScaleX), scale_y: f(ScaleY), turn: f(Turn), opacity: f(Opacity) }
    }
    pub fn get(&self, c: Channel) -> f32 {
        [self.x, self.y, self.scale_x, self.scale_y, self.turn, self.opacity][c as usize]
    }
    pub fn with(self, c: Channel, v: f32) -> Pose {
        Pose::from_fn(|o| if o == c { v } else { self.get(o) })
    }

    /// Takes the drawing to its place. It is scaled and turned around `pivot`.
    pub fn matrix(&self, pivot: (f32, f32)) -> Affine {
        Affine::translate(-pivot.0, -pivot.1)
            .then(&Affine::scale(self.scale_x, self.scale_y))
            .then(&Affine::rotate(self.turn.to_radians()))
            .then(&Affine::translate(pivot.0 + self.x, pivot.1 + self.y))
    }
}

/// How a layer or a folder moves.
#[derive(Clone, Debug, PartialEq)]
pub struct Motion {
    /// The point of the drawing that it is scaled and turned around. It is
    /// chosen when the layer is first moved.
    pub pivot: Option<(f32, f32)>,
    curves: [Curve; 6],
}

impl Default for Motion {
    fn default() -> Motion {
        Motion { pivot: None, curves: Channel::ALL.map(|c| Curve::new(c.still())) }
    }
}

/// Whether two places are the same, as far as can be seen.
pub fn same_place(a: &Affine, b: &Affine) -> bool {
    let near = |a: f32, b: f32, by: f32| (a - b).abs() < by;
    near(a.a, b.a, 1e-6)
        && near(a.b, b.b, 1e-6)
        && near(a.c, b.c, 1e-6)
        && near(a.d, b.d, 1e-6)
        && near(a.e, b.e, 5e-3)
        && near(a.f, b.f, 5e-3)
}

impl Motion {
    /// No motion yet, but scaled and turned around `pivot` once there is.
    pub fn around(pivot: Option<(f32, f32)>) -> Motion {
        Motion { pivot, ..Motion::default() }
    }

    pub fn curve(&self, c: Channel) -> &Curve {
        &self.curves[c as usize]
    }
    pub fn curve_mut(&mut self, c: Channel) -> &mut Curve {
        &mut self.curves[c as usize]
    }

    fn any(&self, list: &[Channel], f: impl Fn(Channel, &Curve) -> bool) -> bool {
        list.iter().any(|c| f(*c, self.curve(*c)))
    }

    /// Never changes anything about the layer.
    pub fn is_still(&self) -> bool {
        !self.any(&Channel::ALL, |c, k| k.is_keyed() || k.value != c.still())
    }
    /// Never moves the layer from where it was drawn.
    pub fn stays(&self) -> bool {
        !self.any(&Channel::PLACE, |c, k| !k.is_flat() || k.at(0.0) != c.still())
    }
    pub fn is_keyed(&self) -> bool {
        self.any(&Channel::ALL, |_, k| k.is_keyed())
    }
    /// Whether some of it is ever let through.
    pub fn fades(&self) -> bool {
        self.any(&[Channel::Opacity], |_, k| !k.is_flat() || k.at(0.0) != 1.0)
    }
    /// Whether anything is different at some times.
    pub fn changes(&self) -> bool {
        self.any(&Channel::ALL, |_, k| !k.is_flat())
    }

    pub fn pose(&self, frame: i32) -> Pose {
        Pose::from_fn(|c| c.sane(self.curve(c).at(frame as f32)))
    }
    pub fn opacity(&self, frame: i32) -> f32 {
        Channel::Opacity.sane(self.curve(Channel::Opacity).at(frame as f32))
    }

    /// Takes the drawing to where it is at `frame`. None if that is where it
    /// was drawn.
    pub fn place(&self, frame: i32) -> Option<Affine> {
        if self.curves.iter().all(|c| !c.is_keyed()) && self.stays() {
            return None;
        }
        let m = self.pose(frame).matrix(self.pivot.unwrap_or_default());
        (!same_place(&m, &Affine::IDENTITY)).then_some(m)
    }

    /// Changes the pose: for all time without keys, otherwise with a key at
    /// `frame`. A key holds the whole pose, so that later changes to one value
    /// elsewhere do not disturb the others here.
    pub fn set_pose(&mut self, frame: i32, pose: &Pose) {
        let now = self.pose(frame);
        if now == *pose {
            return;
        }
        if now.opacity != pose.opacity && !self.curve(Channel::Opacity).is_keyed() {
            // A fade begins and ends at the keys around it.
            let keys = self.key_frames(&Channel::PLACE);
            let around = [keys.iter().rfind(|f| **f < frame), keys.iter().find(|f| **f > frame)];
            let curve = self.curve_mut(Channel::Opacity);
            around.into_iter().flatten().for_each(|f| curve.add_key(*f, now.opacity));
        }
        for c in Channel::ALL {
            let v = c.sane(pose.get(c));
            let curve = self.curve_mut(c);
            if curve.is_keyed() || v != now.get(c) {
                curve.set(frame, v);
            }
        }
    }

    /// Puts a key on everything that moves the layer, with what is there now.
    /// The opacity only gets one if it was changed before.
    pub fn add_key(&mut self, frame: i32) {
        let pose = self.pose(frame);
        for c in Channel::ALL {
            let curve = self.curve_mut(c);
            if c != Channel::Opacity || curve.is_keyed() || curve.value != 1.0 {
                curve.add_key(frame, pose.get(c));
            }
        }
    }

    pub fn has_key(&self, frame: i32) -> bool {
        self.any(&Channel::ALL, |_, k| k.key_at(frame).is_some())
    }

    /// Frames with a key of any of these channels.
    pub fn key_frames(&self, list: &[Channel]) -> Vec<i32> {
        let mut out: Vec<i32> = list.iter().flat_map(|c| self.curve(*c).keys().iter().map(|k| k.frame)).collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// Takes the keys at a frame away.
    pub fn remove_key(&mut self, frame: i32) {
        self.curves.iter_mut().for_each(|c| {
            c.remove_key(frame);
        });
    }

    /// Takes all keys away, keeping what is there at `frame`.
    pub fn clear_keys(&mut self, frame: i32) {
        self.curves.iter_mut().for_each(|c| c.clear_keys(frame));
    }

    /// Moves the keys at a frame to another one.
    pub fn move_key(&mut self, from: i32, to: i32) {
        self.curves.iter_mut().for_each(|c| c.move_keys(&[from], to - from, 0.0));
    }

    /// Puts copies of the keys at a frame somewhere else.
    pub fn copy_key(&mut self, from: i32, to: i32) {
        for c in &mut self.curves {
            if let Some(k) = c.key_at(from).copied() {
                c.insert(Key { frame: to, ..k });
            }
        }
    }

    pub fn shift(&mut self, by: i32) {
        self.curves.iter_mut().for_each(|c| c.shift(by));
    }

    /// How it goes on from the keys at a frame. None if they differ.
    pub fn ease_at(&self, frame: i32) -> Option<Ease> {
        let mut list = self.curves.iter().filter_map(|c| c.key_at(frame)).map(|k| k.ease);
        let first = list.next()?;
        list.all(|e| e == first).then_some(first)
    }
    pub fn set_ease(&mut self, frame: i32, ease: Ease) {
        self.curves.iter_mut().for_each(|c| c.set_ease(frame, ease));
    }

    /// Chooses another point to scale and turn around. The layer stays where
    /// it is at `frame`.
    pub fn set_pivot(&mut self, frame: i32, to: (f32, f32)) {
        let pose = self.pose(frame);
        let from = self.pivot.unwrap_or_default();
        let (a, b) = (pose.matrix(from).apply(to.0, to.1), pose.matrix(to).apply(to.0, to.1));
        self.pivot = Some(to);
        for (c, by) in [(Channel::X, a.0 - b.0), (Channel::Y, a.1 - b.1)] {
            let curve = self.curve_mut(c);
            curve.value += by;
            curve.keys.iter_mut().for_each(|k| k.value += by);
        }
    }

    /// Goes along when all drawings are moved on the paper.
    pub(crate) fn move_paper(&mut self, dx: i32, dy: i32) {
        self.pivot = self.pivot.map(|p| (p.0 + dx as f32, p.1 + dy as f32));
    }

    /// Forgets where the layer goes, but not how it fades.
    pub fn without_place(&self) -> Motion {
        let mut out = Motion::default();
        *out.curve_mut(Channel::Opacity) = self.curve(Channel::Opacity).clone();
        out
    }
}

/// The layer whose motion counts for this one: itself, or that of the lines it
/// colours in as long as it has none.
pub fn source(layers: &[Arc<Layer>], idx: usize) -> usize {
    let l = &layers[idx];
    let lines = l.coloring.as_ref().filter(|_| l.motion.is_still());
    let moved = lines.and_then(|c| {
        (0..layers.len()).find(|i| *i != idx && c.lines.contains(&layers[*i].id) && !layers[*i].motion.is_still())
    });
    moved.unwrap_or(idx)
}

/// The motion that counts for a layer.
pub fn of(layers: &[Arc<Layer>], idx: usize) -> &Motion {
    &layers[source(layers, idx)].motion
}

/// The folder a layer is in.
fn parent(layers: &[Arc<Layer>], idx: usize) -> Option<usize> {
    let depth = layers[idx].depth;
    (idx + 1..layers.len()).find(|i| layers[*i].depth < depth)
}

/// One place after the other.
pub fn join(first: Option<Affine>, next: Option<Affine>) -> Option<Affine> {
    match (first, next) {
        (Some(a), Some(b)) => Some(a.then(&b)),
        (a, b) => a.or(b),
    }
}

/// Where the folders around a layer take it.
pub fn around(layers: &[Arc<Layer>], idx: usize, frame: u32) -> Option<Affine> {
    let mut out = None;
    let mut at = idx;
    while let Some(p) = parent(layers, at) {
        out = join(out, layers[p].motion.place(frame as i32));
        at = p;
    }
    out
}

/// Takes the drawing of a layer to where it is seen at `frame`, together with
/// the folders around it. None if that is where it was drawn.
pub fn place(layers: &[Arc<Layer>], idx: usize, frame: u32) -> Option<Affine> {
    let m = join(of(layers, idx).place(frame as i32), around(layers, idx, frame));
    m.filter(|m| !same_place(m, &Affine::IDENTITY))
}

/// The layers with everything where it was drawn, and nothing fading.
pub fn at_home(layers: &[Arc<Layer>]) -> Vec<Arc<Layer>> {
    let home = |l: &Arc<Layer>| match l.motion.is_still() {
        true => l.clone(),
        false => Arc::new(Layer { motion: Motion::default(), ..Layer::clone(l) }),
    };
    layers.iter().map(home).collect()
}

/// Around what is seen on a layer or in a folder at a frame, as it was drawn.
/// None if there is nothing. `of` knows what is on a drawing.
pub fn drawn_box(layers: &[Arc<Layer>], idx: usize, frame: u32, of: &dyn Fn(&Image) -> IRect) -> Option<IRect> {
    let own = |l: &Layer| Some(of(&l.instances[l.resolve(frame)?].image)).filter(|r| !r.is_empty());
    if !layers[idx].folder {
        return own(&layers[idx]);
    }
    let home = place(layers, idx, frame).map_or(Some(Affine::IDENTITY), |m| m.invert())?;
    let below = layers[..idx].iter().rposition(|l| l.depth <= layers[idx].depth).map_or(0, |i| i + 1);
    let inside = (below..idx).filter(|i| !layers[*i].folder && layers[*i].coloring.is_none());
    let there = |i: usize| {
        let m = place(layers, i, frame).unwrap_or(Affine::IDENTITY).then(&home);
        Some(m.map_rect(&own(&layers[i])?))
    };
    inside.filter_map(there).reduce(|a, b| a.union(&b))
}

/// Whether a layer is ever seen anywhere else than where it was drawn.
pub fn moves(layers: &[Arc<Layer>], idx: usize) -> bool {
    !of(layers, idx).stays() || parent(layers, idx).is_some_and(|p| moves(layers, p))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn curve(keys: &[(i32, f32)]) -> Curve {
        Curve::with_keys(0.0, keys.iter().map(|(f, v)| Key::new(*f, *v)))
    }
    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.02 * a.abs().max(b.abs()).max(1.0)
    }

    #[test]
    fn two_keys_ease_as_everywhere_else() {
        for ease in Ease::ALL {
            let mut c = curve(&[(10, 50.0), (30, 250.0)]);
            c.set_ease(10, ease);
            assert_eq!((c.at(0.0), c.at(10.0), c.at(30.0), c.at(99.0)), (50.0, 50.0, 250.0, 250.0));
            for f in 11..30 {
                let want = 50.0 + 200.0 * ease.apply((f - 10) as f32 / 20.0);
                assert!(close(c.at(f as f32), want), "{ease:?} at {f}: {} instead of {want}", c.at(f as f32));
            }
        }
        assert_eq!(Curve::new(7.0).at(3.0), 7.0);
    }

    #[test]
    fn it_runs_through_keys_without_stopping_or_overshooting() {
        let c = curve(&[(0, 0.0), (10, 100.0), (20, 200.0), (30, 0.0), (31, 0.0)]);
        // Straight on in the middle, at rest where it turns.
        assert!(close(c.at(11.0) - c.at(10.0), c.at(10.0) - c.at(9.0)));
        assert!(c.at(10.0) - c.at(9.0) > 8.0);
        assert!((c.at(20.0) - c.at(19.0)).abs() < 5.0);
        for f in 0..310 {
            assert!((0.0..=200.0).contains(&c.at(f as f32 / 10.0)));
        }
        // A key right after a slow stretch must not make it dip.
        let c = curve(&[(0, 0.0), (20, 1.0), (22, 100.0)]);
        let v: Vec<f32> = (0..=22).map(|f| c.at(f as f32)).collect();
        assert!(v.windows(2).all(|w| w[1] >= w[0] - 1e-3), "{v:?}");
        assert_eq!(c.range(), (0.0, 100.0));
    }

    #[test]
    fn a_split_keeps_the_shape() {
        for ease in Ease::ALL {
            let mut c = curve(&[(0, 0.0), (24, 300.0), (40, 100.0)]);
            c.set_ease(0, ease);
            c.set_handle(24, Side::Left, (-15.0, -10.0), true);
            c.set_ease(0, ease);
            let before: Vec<f32> = (0..400).map(|f| c.at(f as f32 / 10.0)).collect();
            assert!(c.split(7) && c.split(31) && !c.split(7));
            assert_eq!(c.keys().len(), 5);
            for (i, v) in before.iter().enumerate() {
                let now = c.at(i as f32 / 10.0);
                assert!((now - v).abs() < 0.15, "{ease:?} at {}: {now} instead of {v}", i as f32 / 10.0);
            }
        }
    }

    #[test]
    fn handles_turn_together_until_they_are_broken() {
        let mut c = curve(&[(0, 0.0), (10, 100.0), (20, 200.0)]);
        c.set_handle(10, Side::Right, (5.0, 0.0), true);
        assert_eq!(c.handle(1, Side::Left).unwrap().1, 0.0);
        assert!(c.joined(1));
        c.set_handle(10, Side::Right, (5.0, 100.0), false);
        assert_eq!(c.handle(1, Side::Left).unwrap().1, 0.0, "stays");
        assert!(!c.joined(1));
        // Never past the key or backwards in time.
        c.set_handle(10, Side::Right, (-5.0, 10.0), false);
        assert_eq!(c.keys()[1].right, Some((0.0, 10.0)));
        c.set_handle(10, Side::Left, (-500.0, 0.0), false);
        let v: Vec<f32> = (0..=100).map(|f| c.at(f as f32 / 10.0)).collect();
        assert!(v.iter().all(|v| (-0.1..=100.1).contains(v)));
        c.free_handles(10);
        assert_eq!(c, curve(&[(0, 0.0), (10, 100.0), (20, 200.0)]));
        c.flatten_handles(10);
        assert!(c.at(11.0) - c.at(10.0) < 4.0 && c.joined(1));
        // A ready-made easing becomes a curve when it is taken hold of.
        c.free_handles(10);
        c.set_ease(0, Ease::In);
        let was = c.at(5.0);
        let h = c.handle(0, Side::Right).unwrap();
        c.set_handle(0, Side::Right, h, true);
        assert!(c.keys()[0].ease == Ease::Smooth && close(c.at(5.0), was));
    }

    #[test]
    fn keys_move_and_go() {
        let mut c = curve(&[(0, 0.0), (10, 100.0), (20, 200.0)]);
        c.move_keys(&[0, 10], 5, 1.0);
        assert_eq!(
            c.keys().iter().map(|k| (k.frame, k.value)).collect::<Vec<_>>(),
            [(5, 1.0), (15, 101.0), (20, 200.0)]
        );
        c.move_keys(&[15], 5, 0.0);
        assert_eq!(c.keys().len(), 2, "it replaces the one that was there");
        c.remove_key(5);
        c.remove_key(20);
        assert_eq!(c, Curve::new(101.0));
    }

    #[test]
    fn a_key_holds_the_whole_pose() {
        let mut m = Motion::default();
        assert!(m.is_still() && m.stays() && m.place(5).is_none());
        m.set_pose(0, &Pose { x: 30.0, ..Pose::default() });
        assert!(!m.is_still() && !m.stays() && !m.is_keyed() && !m.changes());
        assert_eq!(m.place(9).unwrap(), Affine::translate(30.0, 0.0));
        m.add_key(0);
        m.set_pose(12, &Pose { x: 90.0, ..Pose::default() });
        m.set_pose(24, &Pose { x: 90.0, turn: 90.0, ..Pose::default() });
        assert_eq!(m.pose(12).turn, 0.0, "as it was seen when the key was set");
        assert_eq!(m.key_frames(&Channel::ALL), [0, 12, 24]);
        assert!(!m.curve(Channel::Opacity).is_keyed() && m.changes());
        m.set_pose(24, &Pose { x: 90.0, turn: 90.0, opacity: 0.5, ..Pose::default() });
        assert_eq!((m.opacity(0), m.opacity(12), m.opacity(24)), (1.0, 1.0, 0.5), "from the key before");
        m.move_key(12, 6);
        m.copy_key(0, 30);
        assert_eq!((m.pose(6).x, m.pose(30).x), (90.0, 30.0));
        m.set_ease(6, Ease::Hold);
        assert_eq!((m.ease_at(6), m.ease_at(7)), (Some(Ease::Hold), None));
        m.remove_key(24);
        m.clear_keys(6);
        assert!(!m.is_keyed() && m.pose(0).x == 90.0);
    }

    #[test]
    fn another_pivot_leaves_the_layer_in_place() {
        let mut m = Motion::around(Some((10.0, 10.0)));
        m.add_key(0);
        m.set_pose(10, &Pose { x: 50.0, turn: 90.0, scale_x: 2.0, scale_y: 2.0, ..Pose::default() });
        let before = m.place(10).unwrap();
        m.set_pivot(10, (40.0, -7.0));
        let after = m.place(10).unwrap();
        for (x, y) in [(0.0, 0.0), (30.0, 80.0)] {
            let (a, b) = (before.apply(x, y), after.apply(x, y));
            assert!((a.0 - b.0).abs() < 1e-2 && (a.1 - b.1).abs() < 1e-2);
        }
        // Turned by a quarter around the new one at first.
        assert_eq!(m.pivot, Some((40.0, -7.0)));
    }

    #[test]
    fn folders_and_lines_take_others_along() {
        let mut lines = Layer::new("lines");
        lines.depth = 1;
        lines.motion.set_pose(0, &Pose { x: 5.0, ..Pose::default() });
        let mut colour = Layer::new("colour");
        colour.depth = 1;
        colour.coloring = Some(crate::doc::Coloring::new(vec![lines.id]));
        let mut folder = Layer::folder("f");
        folder.motion.set_pose(0, &Pose { scale_x: 2.0, scale_y: 2.0, ..Pose::default() });
        let mut other = Layer::new("other");
        other.depth = 1;
        let list = [colour, lines, other, folder, Layer::new("outside")].map(Arc::new);
        assert_eq!(place(&list, 0, 3).unwrap().apply(1.0, 1.0), (12.0, 2.0));
        assert_eq!(place(&list, 0, 3), place(&list, 1, 3));
        assert_eq!(place(&list, 2, 3).unwrap().apply(1.0, 1.0), (2.0, 2.0));
        assert!(place(&list, 4, 3).is_none() && !moves(&list, 4) && moves(&list, 2));
    }
}

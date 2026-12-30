//! Layers that move: position, scale, rotation and opacity over time, each as a
//! curve with keys that can be shaped by hand.

use crate::doc::Layer;
use crate::geom::{Affine, IRect};
use crate::image::Image;
use crate::keyed::Ease;
use serde::{Deserialize, Serialize};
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

/// How a curve goes on before its first key or after its last one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Beyond {
    #[default]
    Hold,
    /// As steep as it is at the key.
    Straight,
    /// Over and over from the first key to the last one.
    Cycle,
    /// The same, but every round begins where the last one ended.
    Offset,
    /// Every other round backwards.
    Mirror,
}

impl Beyond {
    pub const ALL: [Beyond; 5] = [Beyond::Hold, Beyond::Straight, Beyond::Cycle, Beyond::Offset, Beyond::Mirror];

    pub fn label(self) -> &'static str {
        ["Hold", "Go on straight", "Cycle", "Cycle and add up", "Back and forth"][self as usize]
    }
    pub fn loops(self) -> bool {
        self > Beyond::Straight
    }
}

/// What holds the handles of a key together, if they were set by hand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Grip {
    /// They turn together as long as they are in line.
    #[default]
    Joined,
    Free,
    /// They always point at the keys next to it.
    Straight,
}

/// The kinds of handles one can choose from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Handles {
    Auto,
    Joined,
    Free,
    Straight,
    Level,
}

impl Handles {
    pub const ALL: [Handles; 5] = [Handles::Auto, Handles::Joined, Handles::Free, Handles::Straight, Handles::Level];

    pub fn label(self) -> &'static str {
        ["Automatic", "Aligned", "Free", "Vector", "Flat"][self as usize]
    }
    pub fn about(self) -> &'static str {
        match self {
            Handles::Auto => "The curve finds its way through the key by itself",
            Handles::Joined => "The handles of a key stay in line, each as long as you like",
            Handles::Free => "Both handles go wherever you drag them",
            Handles::Straight => "Straight to the next key and from the last one, with a corner here",
            Handles::Level => "The curve comes to rest at the key",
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
    pub grip: Grip,
}

impl Key {
    pub fn new(frame: i32, value: f32) -> Key {
        Key { frame, value, ease: Ease::Smooth, left: None, right: None, grip: Grip::Joined }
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
    /// How it goes on before the first key and after the last one.
    pub before: Beyond,
    pub after: Beyond,
    /// In order of time, one per frame at most.
    keys: Vec<Key>,
}

impl Curve {
    pub fn new(value: f32) -> Curve {
        Curve { value, before: Beyond::Hold, after: Beyond::Hold, keys: Vec::new() }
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

    /// Whether it is a loop without a jump, so that the first key and the last
    /// one are the same moment.
    fn runs_on(&self) -> bool {
        let same = self.keys.first().map(|k| k.value) == self.keys.last().map(|k| k.value);
        [self.before, self.after].iter().any(|b| *b == Beyond::Offset || (*b == Beyond::Cycle && same))
    }

    /// The stretch on one side of a key, as (frames, value). None if there is
    /// none, or if nothing moves in it.
    fn stretch(&self, i: usize, side: Side) -> Option<(f32, f32)> {
        let n = self.keys.len();
        let a = match side {
            Side::Left if i > 0 => i - 1,
            Side::Right if i + 1 < n => i,
            _ if n < 2 || !self.runs_on() => return None,
            Side::Left => n - 2,
            Side::Right => 0,
        };
        let (a, b) = (&self.keys[a], &self.keys[a + 1]);
        (a.ease != Ease::Hold).then_some(((b.frame - a.frame) as f32, b.value - a.value))
    }

    /// How steep the curve runs through a key when left to itself: level where
    /// it turns and at its ends, and never so steep that it overshoots.
    fn slope(&self, i: usize) -> f32 {
        let (p, n) = match (self.stretch(i, Side::Left), self.stretch(i, Side::Right)) {
            (Some(p), Some(n)) => (p, n),
            // Where it goes on straight, it has to go somewhere.
            (None, Some(n)) if i == 0 && self.before == Beyond::Straight => return n.1 / n.0,
            (Some(p), None) if i + 1 == self.keys.len() && self.after == Beyond::Straight => return p.1 / p.0,
            _ => return 0.0,
        };
        if p.1 * n.1 <= 0.0 {
            return 0.0;
        }
        let most = 3.0 * (p.1 / p.0).abs().min((n.1 / n.0).abs());
        ((p.1 + n.1) / (p.0 + n.0)).clamp(-most, most)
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
            (Ease::Smooth, _) if k.grip == Grip::Straight => Some((third * toward, toward * rise / 3.0)),
            (Ease::Smooth, _) => own.or_else(|| auto(self.slope(i))),
            (Ease::In, Side::Left) | (Ease::Out, Side::Right) => Some((third * toward, toward * rise * 2.0 / 3.0)),
            (Ease::In, Side::Right) | (Ease::Out, Side::Left) => auto(0.0),
            _ => None,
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

    /// The moment between the keys that a loop shows at this one, and how much
    /// higher it is by then. None between the keys, and without a loop.
    fn folded(&self, frame: f32) -> Option<(f32, f32)> {
        let (a, b) = (self.keys.first()?, self.keys.last()?);
        let (long, far) = ((b.frame - a.frame) as f32, frame - a.frame as f32);
        // The last key counts for its frame in every round after the first one,
        // and the first key in every round before that.
        let (how, round) = match () {
            _ if far < 0.0 => (self.before, (far / long).floor()),
            _ if far > long => (self.after, (far / long).ceil() - 1.0),
            _ => return None,
        };
        if long == 0.0 || !how.loops() {
            return None;
        }
        let x = (far - round * long).clamp(0.0, long);
        let back = how == Beyond::Mirror && round.rem_euclid(2.0) == 1.0;
        let lift = if how == Beyond::Offset { round * (b.value - a.value) } else { 0.0 };
        Some((a.frame as f32 + if back { long - x } else { x }, lift))
    }

    /// The frame between the keys that decides what is seen at this one.
    pub fn home(&self, frame: i32) -> i32 {
        self.folded(frame as f32).map_or(frame, |f| f.0.round() as i32)
    }

    /// How steep it is at its first or last key, for going on like that.
    fn end_slope(&self, side: Side) -> f32 {
        let i = if side == Side::Left { 0 } else { self.keys.len() - 1 };
        // Its handle is on the other side, where the rest of the curve is.
        let inner = if side == Side::Left { Side::Right } else { Side::Left };
        if let Some(h) = self.handle(i, inner) {
            return if h.0 == 0.0 { 0.0 } else { h.1 / h.0 };
        }
        let first = if side == Side::Left { Some(0) } else { i.checked_sub(1) };
        let Some(w) = first.and_then(|a| self.keys.get(a..a + 2)) else { return 0.0 };
        let ease = |t: f32| w[0].ease.apply(t);
        let steep = match side {
            _ if w[0].ease == Ease::Hold => 0.0,
            Side::Left => ease(0.01) * 100.0,
            Side::Right => (1.0 - ease(0.99)) * 100.0,
        };
        steep * (w[1].value - w[0].value) / (w[1].frame - w[0].frame) as f32
    }

    /// The value at any moment, also between frames.
    pub fn at(&self, frame: f32) -> f32 {
        if let Some((there, lift)) = self.folded(frame) {
            return self.at(there) + lift;
        }
        let further = |k: &Key, how: Beyond, side: Side| match how {
            Beyond::Straight if k.frame as f32 != frame => k.value + self.end_slope(side) * (frame - k.frame as f32),
            _ => k.value,
        };
        let i = self.keys.partition_point(|k| k.frame as f32 <= frame);
        let Some(i) = i.checked_sub(1) else {
            return self.keys.first().map_or(self.value, |k| further(k, self.before, Side::Left));
        };
        let a = &self.keys[i];
        let Some(b) = self.keys.get(i + 1) else { return further(a, self.after, Side::Right) };
        let x = frame - a.frame as f32;
        if x == 0.0 {
            return a.value;
        }
        if !a.ease.bends() {
            return a.value + (b.value - a.value) * a.ease.apply(x / (b.frame - a.frame) as f32);
        }
        let p = self.bezier(i).expect("a curve between two keys");
        a.value + cubic(p.map(|p| p.1), time_at(p.map(|p| p.0), x))
    }

    /// The value a part of a frame before or after one, while a shutter is
    /// open. Where it jumps from key to key it does so while the shutter is
    /// shut.
    pub fn near(&self, frame: i32, off: f32) -> f32 {
        let time = frame as f32 + off;
        let there = self.folded(time).map_or(time, |f| f.0);
        let before = self.keys.iter().rev().find(|k| k.frame as f32 <= there);
        if off == 0.0 || before.is_some_and(|k| k.ease == Ease::Hold) {
            return self.at(frame as f32);
        }
        self.at(time)
    }

    /// Changes the value: for all time without keys, otherwise with a key at
    /// `frame`, or where a loop shows it from.
    pub fn set(&mut self, frame: i32, value: f32) {
        if self.keys.is_empty() {
            self.value = value;
        } else {
            self.key_seen(frame, value);
        }
    }

    /// Puts a key where it is seen at `frame`.
    fn key_seen(&mut self, frame: i32, value: f32) {
        let (there, lift) = self.folded(frame as f32).unwrap_or((frame as f32, 0.0));
        self.add_key(there.round() as i32, value - lift);
    }

    /// Puts a key at `frame`. A new one eases the way the key before it does.
    pub fn add_key(&mut self, frame: i32, value: f32) {
        match self.find(frame) {
            Ok(i) => self.keys[i].value = value,
            Err(i) => {
                let near = i.checked_sub(1).or((!self.keys.is_empty()).then_some(0));
                let ease = near.map_or(Ease::Smooth, |i| match self.keys[i].ease {
                    e @ (Ease::Linear | Ease::Hold) => e,
                    // Two slow starts in a row would stutter.
                    _ => Ease::Smooth,
                });
                self.keys.insert(i, Key { ease, ..Key::new(frame, value) });
            }
        }
    }

    /// Puts a key on the curve without changing its shape, in a loop where it
    /// is seen from. False if there is one already.
    pub fn split(&mut self, frame: i32) -> bool {
        let frame = self.home(frame);
        let Err(i) = self.find(frame) else { return false };
        let value = self.at(frame as f32);
        let shape = i.checked_sub(1).and_then(|a| Some((a, self.bezier(a)?)));
        if let Some((a, _)) = shape {
            // The keys next to it have to go on as if it was not there.
            let last = self.keys.len() - 1;
            let far = [(a == 0).then_some(last), (a + 1 == last).then_some(0)];
            let far = far.into_iter().flatten().filter(|_| self.runs_on());
            let near: Vec<usize> = [a, a + 1].into_iter().chain(far).collect();
            near.into_iter().for_each(|k| self.fix_handles(k));
        }
        let straight = match i {
            0 => self.before == Beyond::Straight,
            _ => i == self.keys.len() && self.after == Beyond::Straight,
        };
        self.add_key(frame, value);
        if straight {
            self.keys[i.saturating_sub(1)].ease = Ease::Linear;
        }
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
            *self = Curve::new(key.value);
        }
        Some(key)
    }

    /// Takes all keys away, keeping what is there at `frame`.
    pub fn clear_keys(&mut self, frame: i32) {
        *self = Curve::new(self.at(frame as f32));
    }

    /// Moves keys in time and value. They replace those they land on.
    pub fn move_keys(&mut self, frames: &[i32], by: i32, more: f32) {
        let moved: Vec<Key> = self.keys.iter().filter(|k| frames.contains(&k.frame)).copied().collect();
        self.keys.retain(|k| !frames.contains(&k.frame));
        moved.into_iter().for_each(|k| self.insert(Key { frame: k.frame + by, value: k.value + more, ..k }));
    }

    /// Copies keys to elsewhere in time and value.
    pub fn copy_keys(&mut self, frames: &[i32], by: i32, more: f32) {
        let list: Vec<Key> = self.keys.iter().filter(|k| frames.contains(&k.frame)).copied().collect();
        list.into_iter().for_each(|k| self.insert(Key { frame: k.frame + by, value: k.value + more, ..k }));
    }

    /// Spreads keys out or brings them together around a moment and a value,
    /// with their handles. Returns where they are then.
    pub fn scale_keys(&mut self, frames: &[i32], about: (f32, f32), by: (f32, f32)) -> Vec<i32> {
        let (mut list, rest): (Vec<Key>, Vec<Key>) = self.keys.iter().partition(|k| frames.contains(&k.frame));
        self.keys = rest;
        for k in &mut list {
            k.frame = (about.0 + (k.frame as f32 - about.0) * by.0).round() as i32;
            k.value = about.1 + (k.value - about.1) * by.1;
            let far = |h: Option<(f32, f32)>| h.map(|h| (h.0 * by.0, h.1 * by.1));
            (k.left, k.right) = (far(k.left), far(k.right));
        }
        list.iter().for_each(|k| self.insert(*k));
        list.iter().map(|k| k.frame).collect()
    }

    /// Chooses how a key goes on to the next one. Its handles are kept for when
    /// it goes by them again.
    pub fn set_ease(&mut self, frame: i32, ease: Ease) {
        let Ok(i) = self.find(frame) else { return };
        self.keys[i].ease = ease;
    }

    /// Whether the handles of a key turn together: those that point in opposite
    /// directions, unless it was said that they are free.
    pub fn joined(&self, i: usize) -> bool {
        if self.keys[i].grip != Grip::Joined {
            return false;
        }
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
        self.settle(i);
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

    /// Keeps all handles of a key where they are now.
    fn fix_handles(&mut self, i: usize) {
        self.settle(i);
        let of = |side| self.handle(i, side).filter(|_| self.curved(i, side));
        let (left, right) = (of(Side::Left), of(Side::Right));
        (self.keys[i].left, self.keys[i].right) = (left, right);
    }

    /// Keeps handles that find their way by themselves where they are now.
    fn settle(&mut self, i: usize) {
        if self.keys[i].grip == Grip::Straight {
            let (left, right) = (self.handle(i, Side::Left), self.handle(i, Side::Right));
            self.keys[i] = Key { left, right, grip: Grip::Free, ..self.keys[i] };
        }
    }

    /// What kind of handles a key has.
    pub fn handles(&self, i: usize) -> Handles {
        let k = &self.keys[i];
        match () {
            _ if k.grip == Grip::Straight => Handles::Straight,
            _ if !self.joined(i) => Handles::Free,
            _ if k.left.or(k.right).is_none() => Handles::Auto,
            _ if [k.left, k.right].into_iter().flatten().all(|h| h.1 == 0.0) => Handles::Level,
            _ => Handles::Joined,
        }
    }

    /// Chooses the kind of handles at a key. Ready-made easings next to it
    /// become curves for that, but where the value holds, it goes on holding.
    pub fn set_handles(&mut self, frame: i32, to: Handles) {
        let Ok(i) = self.find(frame) else { return };
        for a in [i.checked_sub(1), Some(i)].into_iter().flatten() {
            if a + 1 < self.keys.len() && self.keys[a].ease != Ease::Hold {
                self.loosen(a);
            }
        }
        let (left, right) = (self.handle(i, Side::Left), self.handle(i, Side::Right));
        let bare = Key { left: None, right: None, grip: Grip::Joined, ..self.keys[i] };
        let along = |h: Option<(f32, f32)>, slope: f32| h.map(|h| (h.0, h.0 * slope));
        self.keys[i] = match to {
            Handles::Auto => bare,
            Handles::Straight => Key { grip: Grip::Straight, ..bare },
            Handles::Free => Key { left, right, grip: Grip::Free, ..bare },
            Handles::Level => Key { left: along(left, 0.0), right: along(right, 0.0), ..bare },
            Handles::Joined => {
                let steep: Vec<f32> =
                    [left, right].into_iter().flatten().filter(|h| h.0 != 0.0).map(|h| h.1 / h.0).collect();
                let slope = steep.iter().sum::<f32>() / steep.len().max(1) as f32;
                Key { left: along(left, slope), right: along(right, slope), ..bare }
            }
        };
    }

    pub fn shift(&mut self, by: i32) {
        self.keys.iter_mut().for_each(|k| k.frame += by);
    }

    /// Makes all values this many times as large.
    fn larger(&mut self, k: f32) {
        self.value *= k;
        let far = |h: Option<(f32, f32)>| h.map(|h| (h.0, h.1 * k));
        for key in &mut self.keys {
            key.value *= k;
            (key.left, key.right) = (far(key.left), far(key.right));
        }
    }

    /// Makes sense of all values, one by one.
    pub(crate) fn repair(&mut self, sane: impl Fn(f32) -> f32) {
        self.value = sane(self.value);
        self.keys.iter_mut().for_each(|k| k.value = sane(k.value));
    }

    /// The least and the most the value gets to.
    pub fn range(&self) -> (f32, f32) {
        let (Some(a), Some(b)) = (self.keys.first(), self.keys.last()) else { return (self.value, self.value) };
        let frames = (a.frame..=b.frame).map(|f| self.at(f as f32));
        frames.fold((a.value, a.value), |r, v| (r.0.min(v), r.1.max(v)))
    }
}

pub(crate) fn cubic(p: [f32; 4], t: f32) -> f32 {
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
        self.place_near(frame, 0.0)
    }
    /// The same a part of a frame before or after that; see [`Curve::near`].
    pub fn place_near(&self, frame: i32, off: f32) -> Option<Affine> {
        if self.curves.iter().all(|c| !c.is_keyed()) && self.stays() {
            return None;
        }
        let pose = Pose::from_fn(|c| c.sane(self.curve(c).near(frame, off)));
        let m = pose.matrix(self.pivot.unwrap_or_default());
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
                curve.key_seen(frame, pose.get(c));
            }
        }
    }

    /// Whether anything goes on before the first or after the last key.
    pub fn runs_on(&self) -> bool {
        self.any(&Channel::ALL, |_, k| k.is_keyed() && (k.before, k.after) != (Beyond::Hold, Beyond::Hold))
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
    /// Spreads all keys out from frame 0, or brings them together.
    pub(crate) fn stretch(&mut self, k: f64) {
        for c in &mut self.curves {
            let all: Vec<i32> = c.keys.iter().map(|k| k.frame).collect();
            c.scale_keys(&all, (0.0, 0.0), (k as f32, 1.0));
        }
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

    /// Goes along when everything gets `k` times as large and is put elsewhere.
    pub(crate) fn resize(&mut self, k: f32, way: &Affine) {
        if self.pivot.is_some() || !self.stays() {
            let p = self.pivot.unwrap_or_default();
            self.pivot = Some(way.apply(p.0, p.1));
        }
        self.larger(k);
    }
    /// Only how far it goes.
    pub(crate) fn larger(&mut self, k: f32) {
        [Channel::X, Channel::Y].into_iter().for_each(|c| self.curve_mut(c).larger(k));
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
    around_near(layers, idx, frame, 0.0)
}
fn around_near(layers: &[Arc<Layer>], idx: usize, frame: u32, off: f32) -> Option<Affine> {
    let mut out = None;
    let mut at = idx;
    while let Some(p) = parent(layers, at) {
        out = join(out, layers[p].motion.place_near(frame as i32, off));
        at = p;
    }
    out
}

/// Takes the drawing of a layer to where it is seen at `frame`, together with
/// the folders around it. None if that is where it was drawn.
pub fn place(layers: &[Arc<Layer>], idx: usize, frame: u32) -> Option<Affine> {
    place_near(layers, idx, frame, 0.0)
}
/// The same a part of a frame before or after that; see [`Curve::near`].
pub fn place_near(layers: &[Arc<Layer>], idx: usize, frame: u32, off: f32) -> Option<Affine> {
    let m = join(of(layers, idx).place_near(frame as i32, off), around_near(layers, idx, frame, off));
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
        for ease in Ease::ALL.into_iter().filter(|e| !e.swings()) {
            let mut c = curve(&[(0, 0.0), (24, 300.0), (40, 100.0)]);
            c.set_ease(0, ease);
            c.set_handle(24, Side::Left, (-15.0, -10.0), true);
            c.set_ease(0, ease);
            let before: Vec<f32> = (0..400).map(|f| c.at(f as f32 / 10.0)).collect();
            assert!(c.split(7) && c.split(31) && !c.split(7));
            // Next to a key that has found its way by itself so far.
            let mut own = curve(&[(0, 0.0), (10, 50.0), (24, 300.0), (40, 320.0)]);
            own.set_ease(24, ease);
            let was: Vec<f32> = (0..400).map(|f| own.at(f as f32 / 10.0)).collect();
            assert!(own.split(15) && own.split(27));
            assert!(was.iter().enumerate().all(|(i, v)| (own.at(i as f32 / 10.0) - v).abs() < 0.15), "{ease:?}");
            assert_eq!(c.keys().len(), 5);
            for (i, v) in before.iter().enumerate() {
                let now = c.at(i as f32 / 10.0);
                assert!((now - v).abs() < 0.15, "{ease:?} at {}: {now} instead of {v}", i as f32 / 10.0);
            }
        }
    }

    #[test]
    fn it_goes_on_beyond_its_keys() {
        let mut c = curve(&[(10, 0.0), (14, 100.0), (20, 40.0)]);
        let inside: Vec<f32> = (10..=20).map(|f| c.at(f as f32)).collect();
        (c.before, c.after) = (Beyond::Mirror, Beyond::Cycle);
        for (i, v) in inside.iter().enumerate() {
            let f = i as f32;
            let want = (*v, if i == 0 { 40.0 } else { *v }, *v, *v);
            assert_eq!((c.at(10.0 + f), c.at(30.0 + f), c.at(10.0 - f), c.at(-10.0 + f)), want, "{i}");
        }
        (c.before, c.after) = (Beyond::Offset, Beyond::Offset);
        assert_eq!((c.at(20.0), c.at(30.0), c.at(34.0), c.at(0.0), c.at(-6.0)), (40.0, 80.0, 180.0, -40.0, 20.0));
        // One key alone has nothing to repeat.
        let mut one = curve(&[(5, 3.0)]);
        (one.before, one.after) = (Beyond::Cycle, Beyond::Straight);
        assert_eq!((one.at(-9.0), one.at(99.0)), (3.0, 3.0));

        // Turning on and on, at an even speed.
        let mut c = curve(&[(0, 0.0), (12, 360.0)]);
        assert!(c.at(1.0) < 10.0);
        c.after = Beyond::Offset;
        assert!((0..60).all(|f| close(c.at(f as f32), f as f32 * 30.0)));
        c.after = Beyond::Straight;
        assert!(c.at(1.0) < 10.0 && close(c.at(24.0) - c.at(12.0), 360.0));
        for (ease, steep) in [(Ease::Linear, 1.0), (Ease::Out, 0.0), (Ease::In, 2.0), (Ease::Hold, 0.0)] {
            c.set_ease(0, ease);
            assert!(close(c.at(13.0), 360.0 + 30.0 * steep), "{ease:?}");
        }
    }

    #[test]
    fn a_key_in_a_loop_goes_where_it_is_seen_from() {
        let mut c = curve(&[(0, 0.0), (10, 100.0)]);
        c.after = Beyond::Offset;
        c.set(24, 230.0);
        assert_eq!((c.at(4.0), c.at(24.0), c.home(24), c.home(7)), (30.0, 230.0, 4, 7));
        let before: Vec<f32> = (0..50).map(|f| c.at(f as f32)).collect();
        assert!(c.split(37) && c.key_at(7).is_some() && !c.split(47));
        assert!((0..50).all(|f| close(c.at(f as f32), before[f])));
        // And on a straight way out it stays on the line.
        let mut c = curve(&[(0, 0.0), (10, 100.0)]);
        (c.before, c.after) = (Beyond::Straight, Beyond::Straight);
        let before: Vec<f32> = (-20..40).map(|f| c.at(f as f32)).collect();
        assert!(c.split(20) && c.split(-5));
        assert!((-20..40).all(|f| close(c.at(f as f32), before[(f + 20) as usize])));
    }

    #[test]
    fn every_kind_of_handle() {
        let new = || curve(&[(0, 0.0), (10, 100.0), (20, 110.0)]);
        for h in Handles::ALL {
            let mut c = new();
            c.set_handles(10, h);
            assert_eq!(c.handles(1), h);
        }
        let mut c = new();
        c.set_handles(10, Handles::Straight);
        assert!(close(c.handle(1, Side::Left).unwrap().1, -100.0 / 3.0));
        c.move_keys(&[20], 0, 20.0);
        assert!(close(c.handle(1, Side::Right).unwrap().1, 10.0), "it still points there");
        c.set_handle(10, Side::Right, (3.0, 0.0), c.joined(1));
        assert_eq!((c.handles(1), c.handle(1, Side::Left).map(|h| h.1.round())), (Handles::Free, Some(-33.0)));
        c.set_handles(10, Handles::Joined);
        assert!(c.joined(1) && close(c.handle(1, Side::Left).unwrap().1, -50.0 / 3.0));
        // What holds goes on holding.
        c.set_ease(10, Ease::Hold);
        c.set_ease(0, Ease::Linear);
        c.set_handles(10, Handles::Level);
        assert_eq!((c.keys()[0].ease, c.keys()[1].ease), (Ease::Smooth, Ease::Hold));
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
        c.set_handles(10, Handles::Auto);
        assert_eq!(c, curve(&[(0, 0.0), (10, 100.0), (20, 200.0)]));
        c.set_handles(10, Handles::Level);
        assert!(c.at(11.0) - c.at(10.0) < 4.0 && c.joined(1));
        // A ready-made easing becomes a curve when it is taken hold of.
        c.set_handles(10, Handles::Auto);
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
        let mut twice = c.clone();
        assert_eq!(twice.scale_keys(&[5, 20], (5.0, 1.0), (2.0, 0.5)), [5, 35]);
        assert_eq!((twice.at(5.0), twice.at(35.0)), (1.0, 51.0));
        twice.copy_keys(&[35], 10, 9.0);
        assert_eq!((twice.keys().len(), twice.at(45.0)), (3, 60.0));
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

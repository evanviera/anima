//! Values that change over time: keys and the easing between them. Used by the
//! camera and by every number and colour of the compositor.

use serde::{Deserialize, Serialize};

/// How a value gets from one key to the next.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Ease {
    Linear,
    #[default]
    Smooth,
    In,
    Out,
    Hold,
    WindUp,
    Overshoot,
    Bounce,
    Spring,
}

impl Ease {
    pub const ALL: [Ease; 9] = [
        Ease::Hold,
        Ease::Linear,
        Ease::Smooth,
        Ease::In,
        Ease::Out,
        Ease::WindUp,
        Ease::Overshoot,
        Ease::Bounce,
        Ease::Spring,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Ease::Linear => "Linear",
            Ease::Smooth => "Smooth",
            Ease::In => "Slow start",
            Ease::Out => "Slow end",
            Ease::Hold => "Constant",
            Ease::WindUp => "Wind up first",
            Ease::Overshoot => "Overshoot",
            Ease::Bounce => "Bounce",
            Ease::Spring => "Spring",
        }
    }

    /// Its name where a smooth way has handles to shape it with.
    pub fn curve_label(self) -> &'static str {
        if self == Ease::Smooth {
            "Bezier"
        } else {
            self.label()
        }
    }
    /// The one with this name, also if it is one from before.
    pub fn named(name: &str) -> Option<Ease> {
        let name = name.trim().to_lowercase();
        let old = match name.as_str() {
            "bezier" | "slow start and end" => Some(Ease::Smooth),
            "even speed" => Some(Ease::Linear),
            "hold" | "hold, then jump" => Some(Ease::Hold),
            _ => None,
        };
        old.or_else(|| Self::ALL.into_iter().find(|e| e.label().to_lowercase() == name))
    }
    pub fn about(self) -> &'static str {
        match self {
            Ease::Linear => "Straight to the next key, at the same speed all the way",
            Ease::Smooth => "Slowly off and slowly to a halt",
            Ease::In => "Slowly off, and into the next key at full speed",
            Ease::Out => "Off at full speed, and slowly to a halt",
            Ease::Hold => "Holds the value, then jumps to that of the next key",
            Ease::WindUp => "Goes back a little before it sets off",
            Ease::Overshoot => "Goes a little too far and comes back",
            Ease::Bounce => "Bounces off the next key like a ball",
            Ease::Spring => "Swings around the next key until it comes to rest",
        }
    }

    /// Whether two handles can describe it.
    pub fn bends(self) -> bool {
        matches!(self, Ease::Smooth | Ease::In | Ease::Out)
    }
    /// Those that go back or past the ends on their way.
    #[cfg(test)]
    pub(crate) fn swings(self) -> bool {
        matches!(self, Ease::WindUp | Ease::Overshoot | Ease::Bounce | Ease::Spring)
    }

    /// Eased position for a position in time from 0 to 1. Some go past the
    /// ends on their way.
    pub fn apply(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            Ease::Linear => t,
            Ease::Smooth => t * t * (3.0 - 2.0 * t),
            Ease::In => t * t,
            Ease::Out => t * (2.0 - t),
            Ease::Hold if t < 1.0 => 0.0,
            Ease::Hold => 1.0,
            Ease::WindUp => t * t * (2.70158 * t - 1.70158),
            Ease::Overshoot => 1.0 - Ease::WindUp.apply(1.0 - t),
            Ease::Bounce => {
                // One fall and three smaller bounces.
                let fall = |from: f32, up: f32| 7.5625 * (t - from / 2.75).powi(2) + up;
                match t * 2.75 {
                    x if x < 1.0 => fall(0.0, 0.0),
                    x if x < 2.0 => fall(1.5, 0.75),
                    x if x < 2.5 => fall(2.25, 0.9375),
                    _ => fall(2.625, 0.984375),
                }
            }
            Ease::Spring if t == 0.0 || t == 1.0 => t,
            Ease::Spring => 1.0 - (-10.0 * t).exp2() * (t * std::f32::consts::TAU / 0.3).cos(),
        }
    }
}

/// Something that can be worked out between two keys.
pub trait Between: Clone + PartialEq {
    fn between(a: &Self, b: &Self, t: f32) -> Self;
}

impl Between for f32 {
    fn between(a: &f32, b: &f32, t: f32) -> f32 {
        a + (b - a) * t
    }
}

impl<const N: usize> Between for [f32; N] {
    fn between(a: &Self, b: &Self, t: f32) -> Self {
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
    }
}

/// Keys may lie before the first frame, which happens when a shot is cut in
/// two in the middle of a move.
#[derive(Clone, Debug, PartialEq)]
pub struct Key<T> {
    pub frame: i32,
    pub value: T,
    /// Used on the way to the next key.
    pub ease: Ease,
}

/// A value with or without keys.
#[derive(Clone, Debug, PartialEq)]
pub struct Keyed<T> {
    /// Counts as long as there are no keys.
    pub value: T,
    /// In order of time, one per frame at most.
    keys: Vec<Key<T>>,
}

impl<T: Default> Default for Keyed<T> {
    fn default() -> Self {
        Keyed { value: T::default(), keys: Vec::new() }
    }
}

impl<T: Between> Keyed<T> {
    pub fn new(value: T) -> Self {
        Keyed { value, keys: Vec::new() }
    }

    /// From stored keys in any order; of several on one frame the last counts.
    pub fn with_keys(value: T, keys: Vec<Key<T>>) -> Self {
        let mut out = Keyed::new(value);
        keys.into_iter().for_each(|k| out.insert(k));
        out
    }

    pub fn keys(&self) -> &[Key<T>] {
        &self.keys
    }
    /// The same with every value changed.
    pub fn map(&self, f: impl Fn(&T) -> T) -> Self {
        let keys = self.keys.iter().map(|k| Key { value: f(&k.value), ..*k }).collect();
        Keyed { value: f(&self.value), keys }
    }
    pub fn is_keyed(&self) -> bool {
        !self.keys.is_empty()
    }
    fn find(&self, frame: i32) -> Result<usize, usize> {
        self.keys.binary_search_by_key(&frame, |k| k.frame)
    }
    pub fn key_at(&self, frame: i32) -> Option<&Key<T>> {
        self.find(frame).ok().map(|i| &self.keys[i])
    }

    pub fn at(&self, frame: i32) -> T {
        let i = match self.find(frame) {
            Ok(i) => return self.keys[i].value.clone(),
            Err(i) => i,
        };
        match (i.checked_sub(1).map(|i| &self.keys[i]), self.keys.get(i)) {
            (Some(a), Some(b)) => {
                let t = (frame as f32 - a.frame as f32) / (b.frame as f32 - a.frame as f32);
                T::between(&a.value, &b.value, a.ease.apply(t))
            }
            (Some(k), None) | (None, Some(k)) => k.value.clone(),
            (None, None) => self.value.clone(),
        }
    }

    /// The value at any moment, also between frames.
    pub fn at_time(&self, time: f32) -> T {
        let i = self.keys.partition_point(|k| k.frame as f32 <= time);
        match (i.checked_sub(1).map(|i| &self.keys[i]), self.keys.get(i)) {
            (Some(a), Some(b)) if a.frame as f32 != time => {
                let t = (time - a.frame as f32) / (b.frame as f32 - a.frame as f32);
                T::between(&a.value, &b.value, a.ease.apply(t))
            }
            (Some(k), _) | (None, Some(k)) => k.value.clone(),
            (None, None) => self.value.clone(),
        }
    }

    /// The value a part of a frame before or after one, while a shutter is
    /// open. Where it jumps from key to key it does so while the shutter is
    /// shut.
    pub fn near(&self, frame: i32, off: f32) -> T {
        let time = frame as f32 + off;
        let before = self.keys.iter().rev().find(|k| k.frame as f32 <= time);
        if off == 0.0 || before.is_some_and(|k| k.ease == Ease::Hold) {
            return self.at(frame);
        }
        self.at_time(time)
    }

    /// Changes the value: for all time without keys, otherwise with a key at
    /// `frame`.
    pub fn set(&mut self, frame: i32, value: T) {
        if self.keys.is_empty() {
            self.value = value;
        } else {
            self.add_key(frame, value);
        }
    }

    /// Puts a key at `frame`. A new one eases the way the key before it does.
    pub fn add_key(&mut self, frame: i32, value: T) {
        match self.find(frame) {
            Ok(i) => self.keys[i].value = value,
            Err(i) => {
                let ease = i.checked_sub(1).or((!self.keys.is_empty()).then_some(0)).map(|i| self.keys[i].ease);
                self.keys.insert(i, Key { frame, value, ease: ease.unwrap_or_default() });
            }
        }
    }

    pub fn insert(&mut self, key: Key<T>) {
        match self.find(key.frame) {
            Ok(i) => self.keys[i] = key,
            Err(i) => self.keys.insert(i, key),
        }
    }

    /// Takes a key away. After the last one its value stays.
    pub fn remove_key(&mut self, frame: i32) -> Option<Key<T>> {
        let key = self.keys.remove(self.find(frame).ok()?);
        if self.keys.is_empty() {
            self.value = key.value.clone();
        }
        Some(key)
    }

    /// Takes all keys away, keeping what is there at `frame`.
    pub fn clear_keys(&mut self, frame: i32) {
        self.value = self.at(frame);
        self.keys.clear();
    }

    /// Moves a key in time, replacing one that is already there.
    pub fn move_key(&mut self, from: i32, to: i32) {
        if from != to {
            if let Some(k) = self.remove_key(from) {
                self.insert(Key { frame: to, ..k });
            }
        }
    }

    pub fn set_ease(&mut self, frame: i32, ease: Ease) {
        if let Ok(i) = self.find(frame) {
            self.keys[i].ease = ease;
        }
    }

    /// The keys before / after a frame.
    pub fn prev_key(&self, frame: i32) -> Option<i32> {
        self.keys.iter().rev().map(|k| k.frame).find(|f| *f < frame)
    }
    pub fn next_key(&self, frame: i32) -> Option<i32> {
        self.keys.iter().map(|k| k.frame).find(|f| *f > frame)
    }

    /// Spreads all keys out from frame 0, or brings them together.
    pub(crate) fn stretch(&mut self, k: f64) {
        let keys = std::mem::take(&mut self.keys);
        let at = |f: i32| (f as f64 * k).round() as i32;
        keys.into_iter().for_each(|key| self.insert(Key { frame: at(key.frame), ..key }));
    }
    pub fn shift(&mut self, by: i32) {
        self.keys.iter_mut().for_each(|k| k.frame = k.frame.saturating_add(by));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_ease_between_keys_and_stay_outside() {
        let mut v = Keyed::new(5.0f32);
        assert_eq!(v.at(100), 5.0);
        v.set(3, 7.0);
        assert_eq!((v.at(0), v.is_keyed()), (7.0, false));
        v.add_key(10, 0.0);
        v.set(20, 100.0);
        assert_eq!((v.at(-5), v.at(10), v.at(15), v.at(20), v.at(99)), (0.0, 0.0, 50.0, 100.0, 100.0));
        assert!(v.at(12) < 20.0, "slow start");
        v.set_ease(10, Ease::Linear);
        assert_eq!(v.at(12), 20.0);
        v.set_ease(10, Ease::Hold);
        assert_eq!((v.at(19), v.at(20)), (0.0, 100.0));
        assert!((-5..99).all(|f| v.at_time(f as f32) == v.at(f)));
        v.set_ease(10, Ease::Linear);
        assert_eq!((v.at_time(12.5), v.at_time(-0.5), v.at_time(20.5)), (25.0, 0.0, 100.0));
        assert_eq!((v.prev_key(15), v.next_key(15), v.next_key(20)), (Some(10), Some(20), None));
        for e in Ease::ALL {
            assert_eq!((e.apply(0.0), e.apply(1.0)), (0.0, 1.0));
            let goes_on = (0..100).all(|i| e.apply(i as f32 / 100.0) <= e.apply((i + 1) as f32 / 100.0));
            assert_eq!(goes_on, !e.swings(), "{e:?}");
            assert!((0..100).all(|i| (-0.4..1.4).contains(&e.apply(i as f32 / 100.0))));
        }
    }

    #[test]
    fn keys_are_moved_replaced_and_removed() {
        let mut v = Keyed::new([0.0f32; 2]);
        v.add_key(0, [1.0, 0.0]);
        v.add_key(8, [2.0, 0.0]);
        v.add_key(16, [3.0, 0.0]);
        v.move_key(16, 8);
        assert_eq!(v.keys().iter().map(|k| (k.frame, k.value[0])).collect::<Vec<_>>(), [(0, 1.0), (8, 3.0)]);
        v.shift(-4);
        assert_eq!(v.at(0), [2.0, 0.0], "half way");
        v.remove_key(-4);
        assert_eq!(v.remove_key(99), None);
        v.remove_key(4);
        assert_eq!((v.is_keyed(), v.value), (false, [3.0, 0.0]));
        let v = Keyed::with_keys(
            0.0,
            vec![
                Key { frame: 9, value: 1.0, ease: Ease::Hold },
                Key { frame: 2, value: 2.0, ease: Ease::In },
                Key { frame: 9, value: 3.0, ease: Ease::Out },
            ],
        );
        assert_eq!(v.keys().iter().map(|k| (k.frame, k.value)).collect::<Vec<_>>(), [(2, 2.0), (9, 3.0)]);
    }
}

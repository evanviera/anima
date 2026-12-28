//! Keeps stamps for as long as the same tip is in use, also from one stroke to
//! the next. A line that follows the pen is drawn anew for every frame, always
//! with the same ones.

use super::stamp::{stamp, Placement, Stamp};
use super::Tip;
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// So many tips are remembered: two of a brush, and those of the eraser.
const SHELVES: usize = 4;
/// Pixels of all stamps on one half of a shelf: 16 MB.
const FULL: usize = 4_000_000;

type Key = [u32; 6];

pub(super) struct Shelf {
    tip: Tip,
    antialias: bool,
    noise: bool,
    stamps: Mutex<Stamps>,
}

/// When the new half is full it becomes the old one, and what was not asked for
/// since the last time is gone.
#[derive(Default)]
struct Stamps {
    new: HashMap<Key, Arc<Stamp>>,
    old: HashMap<Key, Arc<Stamp>>,
    size: usize,
}

impl Stamps {
    fn get(&mut self, key: &Key) -> Option<Arc<Stamp>> {
        if let Some(s) = self.new.get(key) {
            return Some(s.clone());
        }
        let s = self.old.remove(key)?;
        self.put(*key, s.clone());
        Some(s)
    }

    fn put(&mut self, key: Key, s: Arc<Stamp>) {
        if self.size + s.data.len() > FULL {
            self.old = std::mem::take(&mut self.new);
            self.size = 0;
        }
        self.size += s.data.len();
        self.new.insert(key, s);
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Shelf {
    /// The one for this tip.
    pub fn of(tip: &Tip, antialias: bool, noise: bool) -> Arc<Shelf> {
        static ALL: Mutex<Vec<Arc<Shelf>>> = Mutex::new(Vec::new());
        let same = |s: &Arc<Shelf>| {
            s.antialias == antialias
                && s.noise == noise
                && match (&s.tip, tip) {
                    (Tip::Round { hardness: a }, Tip::Round { hardness: b }) => a.to_bits() == b.to_bits(),
                    (Tip::Sampled(a), Tip::Sampled(b)) => Arc::ptr_eq(a, b),
                    _ => false,
                }
        };
        let mut all = lock(&ALL);
        let shelf = match all.iter().position(same) {
            Some(i) => all.remove(i),
            None => Arc::new(Shelf { tip: tip.clone(), antialias, noise, stamps: Mutex::default() }),
        };
        all.insert(0, shelf.clone());
        all.truncate(SHELVES);
        shelf
    }

    fn make(&self, p: &Placement) -> Arc<Stamp> {
        Arc::new(stamp(&self.tip, p, self.antialias, self.noise))
    }

    fn keeps(p: &Placement, s: &Stamp) -> bool {
        p.is_large() && s.data.len() < FULL / 8
    }

    pub fn get(&self, p: &Placement) -> Arc<Stamp> {
        self.all(std::slice::from_ref(p)).swap_remove(0)
    }

    /// A stamp for each of the places.
    pub fn all(&self, places: &[Placement]) -> Vec<Arc<Stamp>> {
        let mut out: Vec<Option<Arc<Stamp>>> = {
            let mut known = lock(&self.stamps);
            places.iter().map(|p| known.get(&p.key()).filter(|_| p.is_large())).collect()
        };
        // Many of those that are missing can be the same one.
        let missing: Vec<usize> = (0..places.len()).filter(|i| out[*i].is_none()).collect();
        let mut first = HashMap::new();
        let mut is_first = |i: &usize| !places[*i].is_large() || *first.entry(places[*i].key()).or_insert(*i) == *i;
        let to_make: Vec<usize> = missing.iter().copied().filter(|i| is_first(i)).collect();
        let made: Vec<_> = to_make.par_iter().with_min_len(8).map(|i| self.make(&places[*i])).collect();
        let mut known = lock(&self.stamps);
        for (i, s) in to_make.into_iter().zip(made) {
            if Shelf::keeps(&places[i], &s) {
                known.put(places[i].key(), s.clone());
            }
            out[i] = Some(s);
        }
        for i in missing {
            if out[i].is_none() {
                out[i] = out[first[&places[i].key()]].clone();
            }
        }
        out.into_iter().map(|s| s.expect("all of them were made")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(size: f32) -> Placement {
        Placement { cx: 0.25, cy: 0.5, size, angle: 0.0, roundness: 1.0, flip_x: false, flip_y: false }
    }

    #[test]
    fn stamps_are_made_only_once() {
        let tip = Tip::Round { hardness: 0.1234 };
        let shelf = Shelf::of(&tip, true, false);
        let all = shelf.all(&[place(30.0), place(40.0), place(30.0), place(5.0), place(5.0)]);
        assert!(Arc::ptr_eq(&all[0], &all[2]) && !Arc::ptr_eq(&all[0], &all[1]));
        assert!(!Arc::ptr_eq(&all[3], &all[4]), "small ones are not worth it");
        assert!(Arc::ptr_eq(&Shelf::of(&tip, true, false).get(&place(40.0)), &all[1]), "also for the next stroke");
        let same = stamp(&tip, &place(40.0), true, false);
        assert!(all[1].data == same.data && all[1].rect == same.rect);
        let other = Shelf::of(&tip, false, false).get(&place(40.0));
        assert!(!Arc::ptr_eq(&other, &all[1]));
    }

    #[test]
    fn a_shelf_does_not_grow_for_ever() {
        let shelf = Shelf::of(&Tip::Round { hardness: 0.4321 }, true, false);
        (0..600).for_each(|i| _ = shelf.get(&place(200.0 + i as f32 * 0.125)));
        let known = lock(&shelf.stamps);
        let size: usize = known.new.values().chain(known.old.values()).map(|s| s.data.len()).sum();
        assert!(size <= 2 * FULL && known.new.len() > 10, "{size}");
    }
}

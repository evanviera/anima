//! What comes after a shot: a new one that goes on with its background, its
//! number, its place in the film, and what is on both sides of a cut.

use crate::doc::{Behavior, Instance, Layer, Project, Shot};
use crate::film::{Cut, Place, Source, Strip, Track};
use crate::motion::{Channel, Motion};
use crate::timing::Timing;
use std::ops::Range;
use std::sync::Arc;

/// A shot that was made to come after another one.
pub struct Next {
    pub shot: Shot,
    /// The layer to draw on.
    pub layer: usize,
    /// Names of the layers that came along with what is painted on them.
    pub carried: Vec<String>,
}

impl Shot {
    /// One drawing is seen on the layer for all of the shot, as it is with a
    /// background.
    fn is_held(&self, idx: usize) -> bool {
        let (l, r) = (&self.layers[idx], self.range());
        let seen = |f: u32| l.resolve(f) == Some(0);
        !l.folder && l.instances.len() == 1 && !l.instances[0].image.is_blank() && seen(r.start) && seen(r.end - 1)
    }

    /// Whether each layer goes on in the next shot with what is painted on it.
    /// There is always one left to draw on: that is `current`, unless it lies
    /// below all the others.
    fn carried(&self, current: usize) -> Vec<bool> {
        let mut on: Vec<bool> = (0..self.layers.len()).map(|i| self.is_held(i)).collect();
        let paint = |i: &usize| !self.layers[*i].folder && self.layers[*i].coloring.is_none();
        let all: Vec<usize> = (0..self.layers.len()).filter(paint).collect();
        if all.iter().all(|i| on[*i]) {
            let current = Some(current).filter(|i| all[1..].contains(i));
            on[current.unwrap_or(all[all.len() - 1])] = false;
        }
        // Colours go with their lines.
        for (i, l) in self.layers.iter().enumerate() {
            if let Some(c) = &l.coloring {
                let gone = |id: &u64| self.find(*id).is_some_and(|at| self.span(at).any(|k| paint(&k) && !on[k]));
                on[i] &= !c.lines.iter().any(gone);
            }
        }
        on
    }

    /// A shot with an empty layer. Its out mark says how long it is, so the
    /// layer does not have to be filled up: the next drawing comes right after
    /// the first one, which is held for as long as there is no other.
    pub fn empty(name: impl Into<String>, len: u32) -> Shot {
        let mut shot = Shot::new(name);
        shot.layer_mut(0).post = Behavior::Hold;
        shot.last_for(len);
        shot
    }

    /// Frames from the first one to the end of the last drawing.
    fn drawn(&self) -> u32 {
        self.layers.iter().map(|l| l.end()).max().unwrap_or(1)
    }

    /// Makes it so long, if its drawings are not.
    pub(crate) fn last_for(&mut self, len: u32) {
        self.marks = (self.drawn() < len).then(|| (0, len - 1));
    }

    /// If the shot went on after all drawings up to its out mark, that mark
    /// moves along when the drawings go past it now.
    pub fn stretch_marks(&mut self, before: &Shot) {
        if let Some((0, out)) = self.marks.filter(|_| self.id == before.id && self.marks == before.marks) {
            if before.drawn() <= out + 1 && self.drawn() > out + 1 {
                self.marks = Some((0, self.drawn() - 1));
            }
        }
    }

    /// A shot of so many frames with the same layers. What was a background
    /// here is there as well, where it was seen last. All other layers are
    /// empty.
    pub fn next(&self, current: usize, name: impl Into<String>, len: u32) -> Next {
        let on = self.carried(current);
        let last = self.range().end - 1;
        let paint = |i: usize| !self.layers[i].folder && self.layers[i].coloring.is_none();
        let mut layers = crate::doc::duplicate_layers(&self.layers);
        for (i, l) in layers.iter_mut().enumerate() {
            let goes_on = if l.folder { self.span(i).any(|k| on[k]) } else { on[i] };
            l.motion = if goes_on { l.motion.stopped(last as i32) } else { Motion::default() };
            if l.folder {
                continue;
            }
            if on[i] {
                l.hold_throughout(len);
                continue;
            }
            // One drawing is held as it was here. Several follow each other.
            let held = l.coloring.is_some() || l.instances.len() == 1 || l.post == Behavior::Hold;
            l.start = 0;
            l.instances = vec![Instance::blank(1)];
            (l.locked, l.alpha_lock) = (false, false);
            l.pre = Behavior::None;
            l.post = if held { Behavior::Hold } else { Behavior::None };
        }
        // Those that follow another one have its timing.
        for i in 0..layers.len() {
            let mut at = i;
            for _ in 0..layers.len() {
                let Timing::Follows(id) = layers[at].timing else { break };
                let Some(of) = layers.iter().position(|l| l.id == id) else { break };
                at = of;
            }
            if at != i && layers[i].instances.len() == 1 {
                layers[i].instances[0].len = layers[at].instances[0].len;
            }
        }
        let free = |i: &usize| paint(*i) && !on[*i] && self.shown(*i);
        let layer = Some(current).filter(free).or_else(|| (0..self.layers.len()).rev().find(free));
        let carried = (0..self.layers.len()).rev().filter(|i| paint(*i) && on[*i]);
        let carried = carried.map(|i| self.layers[i].name.clone()).collect();
        let layer = layer.or_else(|| (0..self.layers.len()).rev().find(|i| paint(*i) && !on[*i]));
        let mut shot = Shot { layers: layers.into_iter().map(Arc::new).collect(), home: self.home, ..Shot::new(name) };
        shot.last_for(len);
        Next { shot, layer: layer.unwrap_or(0), carried }
    }

    /// Nobody has worked on its timing yet.
    pub fn is_fresh(&self, second: u32) -> bool {
        let still = |l: &Arc<Layer>| l.folder || (l.instances.len() == 1 && l.start == 0);
        self.marks.is_none_or(|m| m == (0, second - 1)) && self.len() <= second && self.layers.iter().all(still)
    }
}

impl Motion {
    /// Stays where it is at a frame. Something that has faded can be seen
    /// again.
    fn stopped(&self, frame: i32) -> Motion {
        if !self.is_keyed() {
            return self.clone();
        }
        let mut out = Motion::around(self.pivot);
        for c in Channel::PLACE {
            out.curve_mut(c).value = self.pose(frame).get(c);
        }
        if !self.curve(Channel::Opacity).is_keyed() {
            out.curve_mut(Channel::Opacity).value = self.opacity(frame);
        }
        out
    }
}

/// `Shot 010A` is the stem `Shot `, the number 10 in three digits, and an `A`.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Number<'a> {
    stem: &'a str,
    width: usize,
    n: u32,
    letter: Option<char>,
}

fn number(name: &str) -> Option<Number<'_>> {
    let name = name.trim_end();
    let is_digit = |c: char| c.is_ascii_digit();
    let short = name.strip_suffix(|c: char| c.is_ascii_alphabetic()).filter(|s| s.ends_with(is_digit));
    let letter = short.and(name.chars().last());
    let all = short.unwrap_or(name);
    let stem = all.trim_end_matches(is_digit);
    let digits = &all[stem.len()..];
    let n = digits.parse().ok().filter(|_| digits.len() <= 6)?;
    Some(Number { stem, width: digits.len(), n, letter })
}

impl Project {
    /// Frames of one second.
    pub fn second(&self) -> u32 {
        self.fps.round().max(1.0) as u32
    }

    /// Name for a shot that gets this place in the list: the next number, or
    /// one between those around it. As on a real film the others keep theirs.
    pub fn shot_name_at(&self, at: usize) -> String {
        let (left, right) = self.shots.split_at(at.min(self.shots.len()));
        let before = left.iter().rev().find_map(|s| number(&s.name));
        let after = right.iter().find_map(|s| number(&s.name));
        let Some(like) = before.or(after) else { return self.free_shot_name() };
        let (stem, width) = (like.stem, like.width);
        let is_free = |name: &String| self.shots.iter().all(|s| !s.name.trim().eq_ignore_ascii_case(name.trim()));
        let named = |n: u32| format!("{stem}{n:0width$}");
        // Most count in tens to leave room. Some do not.
        let all: Vec<u32> =
            self.shots.iter().filter_map(|s| number(&s.name)).filter(|n| n.stem == stem).map(|n| n.n).collect();
        let tens = all.iter().filter(|n| *n % 5 == 0).count() * 2 >= all.len();
        let low = before.map_or(0, |b| b.n);
        if let Some(high) = after.filter(|a| a.stem == stem && a.n >= low && (a.n > low || a.letter.is_some())) {
            let high = high.n;
            let mut between: Vec<u32> = (low + 1..high).take(10_000).collect();
            if tens {
                // Round numbers first, then those with most room on both sides.
                let middle = (low + high) / 2;
                let round = |n: u32| if n.is_multiple_of(10) { 0 } else { 1 + u8::from(!n.is_multiple_of(5)) };
                between.sort_by_key(|n| (round(*n), if n % 10 == 0 { *n } else { n.abs_diff(middle) }));
            }
            if let Some(name) = between.into_iter().map(named).find(is_free) {
                return name;
            }
            if let Some(b) = before {
                let from = b.letter.map_or(b'A', |c| c as u8 + 1);
                let to = if b.letter.is_some_and(|c| c.is_ascii_lowercase()) { b'z' } else { b'Z' };
                if let Some(name) = (from..=to).map(|c| format!("{}{}", named(low), c as char)).find(is_free) {
                    return name;
                }
            }
        }
        let step = if tens { 10 } else { 1 };
        (1..).map(|i| named((low / step + i) * step)).find(is_free).expect("numbers do not end")
    }

    /// The number of a shot that gets this place and belongs to one of this
    /// name, if that has a number.
    pub(crate) fn number_like(&self, name: &str, at: usize) -> Option<String> {
        number(name).map(|_| self.shot_name_at(at))
    }

    /// Name for a copy of a shot that gets this place in the list.
    pub fn copy_name_at(&self, name: &str, at: usize) -> String {
        if let Some(name) = self.number_like(name, at) {
            return name;
        }
        let list = std::iter::once(format!("{name} copy")).chain((2..).map(|i| format!("{name} copy {i}")));
        let is_free = |n: &String| self.shots.iter().all(|s| s.name != *n);
        list.into_iter().find(is_free).expect("numbers do not end")
    }

    /// Puts shots that are new in the list into the film, after the one that
    /// is before them there. `near` is the clip one has come from, for a shot
    /// that is seen several times. False if they are not in the film now, as
    /// its track is locked. Without a film there is nothing to do.
    pub fn add_to_film(&mut self, new: Range<usize>, near: Option<u64>) -> bool {
        let Some(cut) = self.cut() else { return true };
        let (left, right) = (&self.shots[..new.start], &self.shots[new.end..]);
        let (at, mut start) = left
            .iter()
            .rev()
            .find_map(|s| cut.end_of_shot(s.id, near))
            .or_else(|| right.iter().find_map(|s| cut.start_of_shot(s.id)))
            .unwrap_or((Place::video(0), cut.video[0].end()));
        let mut strips = Vec::new();
        for shot in &self.shots[new.clone()] {
            let s = Strip::of_shot(shot, start);
            start = s.end();
            strips.push((at, s));
        }
        self.film_mut().place(strips, true);
        let cut = self.cut().expect("it was there");
        self.shots[new].iter().all(|s| cut.first_of(s.id).is_some())
    }
}

/// The other side of a cut.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Beside {
    pub shot: usize,
    /// Its frame right at the cut.
    pub there: u32,
    /// The frame at the cut of the shot that was asked about.
    pub here: u32,
}

impl Project {
    /// The shot right before or after another one: in the film if there is
    /// one, or else in the list. `near` is the clip one has come from.
    pub fn beside(&self, shot: usize, near: Option<u64>, before: bool) -> Option<Beside> {
        let own = &self.shots[shot];
        if let Some((track, mut here)) = self.cut().and_then(|c| c.clip_of(own.id, near)) {
            loop {
                let next = if before { track.at(here.start.checked_sub(1)?) } else { track.at(here.end()) }?;
                if next.source == here.source {
                    here = next;
                    continue;
                }
                let Source::Shot(id) = next.source else { return None };
                let i = self.shots.iter().position(|s| s.id == id)?;
                let edge = |s: &Strip, of: &Shot, first: bool| {
                    s.source_frame(if first { 0 } else { s.len as i64 - 1 }).clamp(0, of.len() as i64 - 1) as u32
                };
                let (there, here) = (edge(next, &self.shots[i], !before), edge(here, own, before));
                return Some(Beside { shot: i, there, here });
            }
        }
        let i = if before { shot.checked_sub(1)? } else { shot + 1 };
        let edge = |s: &Shot, first: bool| if first { s.range().start } else { s.range().end - 1 };
        Some(Beside { shot: i, there: edge(self.shots.get(i)?, !before), here: edge(own, before) })
    }
}

impl Shot {
    /// The layer with the same name as one of another shot, if it can be seen.
    pub fn layer_like(&self, name: &str) -> Option<usize> {
        let same = |l: &Layer| !l.folder && l.coloring.is_none() && l.name.trim().eq_ignore_ascii_case(name.trim());
        (0..self.layers.len()).rev().find(|i| same(&self.layers[*i]) && self.shown(*i))
    }
}

impl Layer {
    /// Drawings from the one that is seen at a frame on, going back or forth.
    pub fn drawings_from(&self, frame: u32, back: bool) -> Vec<usize> {
        let n = self.instances.len();
        let near = || match back {
            true => (0..n).rev().find(|i| self.head(*i) <= frame),
            false => (0..n).find(|i| self.head(*i) >= frame),
        };
        match (self.resolve(frame).or_else(near), back) {
            (None, _) => Vec::new(),
            (Some(i), true) => (0..=i).rev().collect(),
            (Some(i), false) => (i..n).collect(),
        }
    }
}

impl Cut {
    /// The clip that shows a shot, and its track: `near` if that is one, or
    /// else the first.
    fn clip_of(&self, shot: u64, near: Option<u64>) -> Option<(&Track, &Arc<Strip>)> {
        let shows = |s: &Strip| s.source == Source::Shot(shot);
        let id = near.and_then(|id| self.strip(id)).filter(|s| shows(s)).or_else(|| self.first_of(shot))?.id;
        let (at, i) = self.find(id).filter(|(at, _)| at.video)?;
        let track = self.track(at);
        Some((track, &track.strips[i]))
    }

    /// Where a shot is over: its track and the first frame after it.
    pub(crate) fn end_of_shot(&self, shot: u64, near: Option<u64>) -> Option<(Place, u32)> {
        let shows = |s: &Strip| s.source == Source::Shot(shot);
        let all = || self.strips().filter(|(at, s)| at.video && shows(s));
        let (at, strip) = all().find(|(_, s)| Some(s.id) == near).or_else(|| all().max_by_key(|(_, s)| s.end()))?;
        // It may go on in the next clip.
        let mut end = strip.end();
        while let Some(s) = self.track(at).at(end).filter(|s| s.start == end && shows(s)) {
            end = s.end();
        }
        Some((at, end))
    }

    fn start_of_shot(&self, shot: u64) -> Option<(Place, u32)> {
        let first = self.first_of(shot)?.id;
        self.strips().find(|(_, s)| s.id == first).map(|(at, s)| (at, s.start))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{IRect, Image};

    fn painted(v: u8) -> Arc<Image> {
        let r = IRect::new(0, 0, 8, 8);
        Arc::new(Image::from_pixels(r, &vec![[v, 0, 0, 255]; r.area()]))
    }
    fn layer(name: &str, lens: &[u32], paint: bool) -> Layer {
        let new =
            |(i, n): (usize, &u32)| if paint { Instance::new(painted(i as u8 + 1), *n) } else { Instance::blank(*n) };
        Layer::with_instances(name, 0, lens.iter().enumerate().map(new).collect())
    }
    fn shot(layers: Vec<Layer>) -> Shot {
        let mut s = Shot::new("Shot 010");
        s.set_layers(layers.into_iter().map(Arc::new).collect());
        s
    }
    fn told(n: &Next) -> Vec<(&str, u32, usize, bool)> {
        let of = |l: &'_ Arc<Layer>| (l.instances[0].len, l.instances.len(), !l.instances[0].image.is_blank());
        n.shot.layers.iter().map(|l| (l.name.as_str(), of(l).0, of(l).1, of(l).2)).collect()
    }

    #[test]
    fn the_background_goes_on_and_the_rest_is_empty() {
        let mut bg = layer("Sky", &[1], true);
        bg.post = Behavior::Hold;
        bg.locked = true;
        let mut ink = layer("Ink", &[2, 2, 3], true);
        ink.locked = true;
        let s = shot(vec![bg, layer("Hills", &[7], true), ink, layer("Notes", &[7], false)]);
        let n = s.next(2, "Shot 020", 24);
        assert_eq!(
            told(&n),
            [("Sky", 24, 1, true), ("Hills", 24, 1, true), ("Ink", 1, 1, false), ("Notes", 1, 1, false)]
        );
        assert_eq!((n.shot.len(), n.layer, n.shot.name.as_str()), (24, 2, "Shot 020"));
        assert_eq!(n.carried, ["Hills", "Sky"]);
        assert!(n.shot.layers[0].locked && !n.shot.layers[2].locked);
        // The same paint, but drawings and layers of their own.
        assert!(Arc::ptr_eq(&n.shot.layers[0].instances[0].image, &s.layers[0].instances[0].image));
        assert_ne!(n.shot.layers[0].instances[0].id, s.layers[0].instances[0].id);
        assert_ne!((n.shot.id, n.shot.layers[0].id), (s.id, s.layers[0].id));
    }

    #[test]
    fn something_is_always_left_to_draw_on() {
        // A board with one drawing: the next one is empty.
        let one = shot(vec![layer("Layer 1", &[24], true)]).next(0, "n", 24);
        assert_eq!((told(&one), one.carried.len()), (vec![("Layer 1", 1, 1, false)], 0));
        assert_eq!((one.shot.len(), one.shot.layers[0].post), (24, Behavior::Hold));
        // One pose on a background, and something in front.
        let s = shot(vec![layer("BG", &[9], true), layer("Pose", &[9], true), layer("Front", &[9], true)]);
        let empty = |current| s.next(current, "n", 24).shot.layers.iter().position(|l| l.instances[0].image.is_blank());
        assert_eq!([empty(0), empty(1), empty(2)], [Some(2), Some(1), Some(2)]);
        // Only drawings after each other: the shot is still a second long.
        let n = shot(vec![layer("A", &[1, 1], true), layer("B", &[1, 1], true)]).next(1, "n", 24);
        assert_eq!((told(&n), n.shot.len()), (vec![("A", 1, 1, false), ("B", 1, 1, false)], 24));
        assert_eq!(n.shot.layers[1].post, Behavior::None);
        // A drawing that is not there all the time is no background.
        let n = shot(vec![layer("Flash", &[3], true), layer("Ink", &[1, 9], true)]).next(1, "n", 24);
        assert_eq!(n.carried.len(), 0);
    }

    #[test]
    fn a_background_stays_where_it_was_seen_last() {
        let mut bg = layer("BG", &[11], true);
        bg.motion.curve_mut(Channel::X).add_key(0, 0.0);
        bg.motion.curve_mut(Channel::X).add_key(10, 50.0);
        bg.motion.curve_mut(Channel::Opacity).add_key(5, 1.0);
        bg.motion.curve_mut(Channel::Opacity).add_key(10, 0.0);
        let mut ink = layer("Ink", &[1, 10], true);
        ink.motion.curve_mut(Channel::Y).value = 30.0;
        let n = shot(vec![bg, ink]).next(1, "n", 24);
        let m = &n.shot.layers[0].motion;
        assert!(!m.is_keyed() && n.shot.layers[1].motion.is_still());
        assert_eq!((m.pose(0).x, m.pose(20).x, m.pose(20).opacity), (50.0, 50.0, 1.0));
    }

    #[test]
    fn colours_and_followers_keep_to_their_lines() {
        let mut s = shot(vec![layer("Lines", &[4, 4], true), layer("Still", &[8], true)]);
        s.insert_coloring(1, "Still colours");
        s.insert_coloring(0, "Colours");
        for i in [0, 2] {
            s.layer_mut(i).instances[0].image = painted(9);
        }
        let lines = s.layers[1].id;
        s.insert_above(1, Layer { timing: Timing::Follows(lines), ..layer("Shade", &[4, 4], true) });
        let n = s.next(1, "n", 24);
        let all = [("Colours", 1, 1, false), ("Lines", 1, 1, false), ("Shade", 1, 1, false)];
        assert_eq!(told(&n)[..3], all);
        assert_eq!(told(&n)[3..], [("Still colours", 24, 1, true), ("Still", 24, 1, true)]);
        let ids: Vec<u64> = n.shot.layers.iter().map(|l| l.id).collect();
        assert_eq!(n.shot.layers[0].coloring.as_ref().unwrap().lines, [ids[1]]);
        assert_eq!(n.shot.layers[2].timing, Timing::Follows(ids[1]));
    }

    fn list(names: &[&str]) -> Project {
        let mut p = Project::new("p", 100, 100, 24.0);
        p.shots = names.iter().map(|n| Arc::new(shot(vec![layer("L", &[10], true)]).named(n))).collect();
        p
    }
    impl Shot {
        fn named(mut self, name: &str) -> Shot {
            self.name = name.into();
            self
        }
    }

    #[test]
    fn numbers_leave_the_others_alone() {
        let at = |names: &[&str], i: usize| list(names).shot_name_at(i);
        let usual = ["Shot 010", "Shot 020", "Shot 030"];
        assert_eq!(at(&usual, 3), "Shot 040");
        assert_eq!(at(&usual, 1), "Shot 015");
        assert_eq!(at(&usual, 0), "Shot 005");
        assert_eq!(at(&["Shot 010", "Shot 015", "Shot 020"], 2), "Shot 017");
        assert_eq!(at(&["Shot 010", "Shot 015", "Shot 020"], 1), "Shot 012");
        assert_eq!(at(&["Shot 010", "Shot 040"], 1), "Shot 020");
        assert_eq!(at(&["Shot 010", "Shot 015"], 2), "Shot 020");
        // No room left: letters, as in a script.
        assert_eq!(at(&["Shot 010", "Shot 011", "Shot 020"], 1), "Shot 010A");
        assert_eq!(at(&["Shot 010", "Shot 010A", "Shot 011", "Shot 020"], 2), "Shot 010B");
        assert_eq!(at(&["Shot 010", "Shot 010A", "Shot 020"], 1), "Shot 010B");
        // Moved around, and with names of all kinds.
        assert_eq!(at(&["Shot 010", "Shot 030", "Shot 020"], 2), "Shot 040");
        assert_eq!(at(&["Shot 010", "Storm", "Shot 020"], 2), "Shot 015");
        assert_eq!(at(&["sq2_sh0100", "sq2_sh0110"], 1), "sq2_sh0105");
        assert_eq!(at(&["Shot 1", "Shot 2", "Shot 3"], 3), "Shot 4");
        assert_eq!(at(&["Shot 1", "Shot 2", "Shot 3"], 1), "Shot 1A");
        assert_eq!(at(&["Opening", "Storm"], 1), "Shot 010");
        let p = list(&["Shot 010", "Storm", "Shot 020"]);
        assert_eq!([p.copy_name_at("Shot 010", 1), p.copy_name_at("Storm", 2)], ["Shot 015", "Storm copy"]);
    }

    fn film(p: &Project) -> Vec<(String, u32, u32)> {
        let name = |s: &Strip| p.shots.iter().find(|x| s.source == Source::Shot(x.id)).map(|x| x.name.clone());
        p.cut().unwrap().video[0].strips.iter().map(|s| (name(s).unwrap_or_default(), s.start, s.len)).collect()
    }
    fn add(p: &mut Project, at: usize, near: Option<u64>) -> bool {
        let new = shot(vec![layer("L", &[24], false)]).named("New");
        p.shots.insert(at, Arc::new(new));
        p.add_to_film(at..at + 1, near)
    }

    #[test]
    fn a_new_shot_goes_into_the_film_after_the_one_before_it() {
        let mut p = list(&["A", "B", "C"]);
        assert!(add(&mut p, 1, None) && p.cuts.is_empty(), "nothing to do yet");
        p.shots.remove(1);
        p.film_mut();
        let old = p.clone();
        assert!(add(&mut p, 1, None));
        let want = |l: &[(&str, u32, u32)]| l.iter().map(|(n, a, b)| (n.to_string(), *a, *b)).collect::<Vec<_>>();
        assert_eq!(film(&p), want(&[("A", 0, 10), ("New", 10, 24), ("B", 34, 10), ("C", 44, 10)]));
        assert!(p.cut().unwrap().video[0].strips[1].whole, "it gets longer with its shot");
        // At the beginning.
        p = old.clone();
        assert!(add(&mut p, 0, None));
        assert_eq!(film(&p)[..2], want(&[("New", 0, 24), ("A", 24, 10)]));
        // The one before it is not in the film: after the one before that.
        p = old.clone();
        let b = p.shots[1].id;
        p.film_mut().forget_shot(b);
        assert!(add(&mut p, 2, None));
        assert_eq!(film(&p)[..2], want(&[("A", 0, 10), ("New", 10, 24)]));
        // Cut in two, it goes after both halves.
        p = old.clone();
        p.film_mut().split_at(None, 4);
        let first = p.cut().unwrap().video[0].strips[0].id;
        assert!(add(&mut p, 1, Some(first)));
        assert_eq!(film(&p)[..3], want(&[("A", 0, 4), ("A", 4, 6), ("New", 10, 24)]));
        // A locked track stays as it is.
        p = old;
        p.film_mut().video[0].locked = true;
        assert!(!add(&mut p, 1, None));
        assert_eq!(film(&p).len(), 3);
    }

    #[test]
    fn both_sides_of_a_cut_are_known() {
        let mut p = list(&["A", "B", "C"]);
        p.shot_mut(1).marks = Some((2, 6));
        let at = |shot, there, here| Some(Beside { shot, there, here });
        // Without a film it goes by the list.
        assert_eq!([p.beside(1, None, true), p.beside(1, None, false)], [at(0, 9, 2), at(2, 0, 6)]);
        assert_eq!([p.beside(0, None, true), p.beside(2, None, false)], [None, None]);
        // The film has them in another order, and trimmed.
        let ids: Vec<u64> = p.shots.iter().map(|s| s.id).collect();
        let clip = |i: usize, start, len, from: f64| Strip { from, ..Strip::new(Source::Shot(ids[i]), start, len) };
        let film = p.film_mut();
        film.video[0].strips =
            [clip(2, 0, 5, 1.0), clip(1, 5, 2, 2.0), clip(1, 7, 2, 4.0), clip(0, 9, 4, 3.0), clip(2, 20, 3, 0.0)]
                .map(Arc::new)
                .into();
        let last = film.video[0].strips[4].id;
        assert_eq!([p.beside(1, None, true), p.beside(1, None, false)], [at(2, 5, 2), at(0, 3, 5)]);
        assert_eq!([p.beside(0, None, true), p.beside(0, None, false)], [at(1, 5, 3), None]);
        // This time from where it is seen again, after a gap.
        assert_eq!([p.beside(2, None, false), p.beside(2, Some(last), true)], [at(1, 2, 5), None]);
    }

    #[test]
    fn drawings_go_on_from_the_cut() {
        let l = Layer { start: 2, ..layer("L", &[3, 1, 4], true) };
        assert_eq!([l.drawings_from(5, true), l.drawings_from(5, false)], [vec![1, 0], vec![1, 2]]);
        // Nothing is seen there any more, or not yet.
        assert_eq!([l.drawings_from(30, true), l.drawings_from(0, false)], [vec![2, 1, 0], vec![0, 1, 2]]);
        assert!(l.drawings_from(0, true).is_empty() && l.drawings_from(30, false).is_empty());
        // In a loop it is what is seen then.
        let l = Layer { post: Behavior::Repeat, start: 0, ..l };
        assert_eq!(l.drawings_from(9, true), [0]);
        let mut s = shot(vec![layer("Ink", &[1], true), layer("ink ", &[1], true)]);
        assert_eq!((s.layer_like("INK"), s.layer_like("Paint")), (Some(1), None));
        s.layer_mut(1).visible = false;
        assert_eq!(s.layer_like("Ink"), Some(0));
    }

    #[test]
    fn a_new_shot_keeps_its_length_until_the_drawings_go_past_it() {
        let mut s = Shot::empty("n", 24);
        assert_eq!((s.len(), s.range(), s.layers[0].len()), (24, 0..24, 1));
        assert!(s.is_fresh(24) && Shot::empty("n", 1).marks.is_none());
        let mut change = |f: &dyn Fn(&mut Shot)| {
            let before = s.clone();
            f(&mut s);
            s.stretch_marks(&before);
            s.range()
        };
        // Drawing after drawing.
        assert_eq!(change(&|s| assert_eq!(s.layer_mut(0).new_drawing(0), 1)), 0..24);
        assert_eq!(change(&|s| assert_eq!(s.layer_mut(0).new_drawing(29), 29)), 0..30);
        // Marks inside of what is drawn stay, and so do those that are set.
        assert_eq!(change(&|s| s.marks = Some((0, 9))), 0..10);
        assert_eq!(change(&|s| assert_eq!(s.layer_mut(0).new_drawing(40), 40)), 0..10);
        // Both halves of a shot are as long as they were in it.
        let mut s = Shot::empty("n", 24);
        let tail = s.split_at(10).unwrap();
        assert_eq!((s.len(), tail.len()), (10, 14));
    }

    #[test]
    fn only_untouched_shots_are_fresh() {
        assert!(Shot::new("a").is_fresh(24));
        assert!(shot(vec![layer("BG", &[24], true), layer("Ink", &[1], false)]).is_fresh(24));
        assert!(!shot(vec![layer("Ink", &[1, 1], true)]).is_fresh(24));
        assert!(!shot(vec![layer("Ink", &[48], true)]).is_fresh(24));
    }
}

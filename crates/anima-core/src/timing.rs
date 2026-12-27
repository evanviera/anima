//! Edits of timing: copying it from one layer to another, repeating and
//! stretching drawings, and writing over what is there.

use crate::doc::{Instance, Layer, Mark, Project, Shot, MAX_FRAME};
use crate::image::Image;
use crate::mask::Mask;
use rayon::prelude::*;
use std::collections::HashMap;
use std::ops::{Range, RangeInclusive};
use std::sync::Arc;

/// Who decides about the timing of a layer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Timing {
    #[default]
    Free,
    /// It stays as it is, whatever is painted.
    Locked,
    /// It is that of the layer with this id.
    Follows(u64),
}

/// The order in which drawings come again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Cycle {
    #[default]
    Loop,
    PingPong,
    /// Never the same one twice in a row: lines that seem to boil.
    Random,
}

impl Cycle {
    pub const ALL: [Cycle; 3] = [Cycle::Loop, Cycle::PingPong, Cycle::Random];
    pub fn label(self) -> &'static str {
        match self {
            Cycle::Loop => "Loop",
            Cycle::PingPong => "Back and forth",
            Cycle::Random => "Random",
        }
    }

    /// Which of `n` drawings come next, once they have been seen in order.
    pub fn after(self, n: usize, seed: u64) -> Box<dyn Iterator<Item = usize>> {
        match self {
            _ if n < 2 => Box::new(std::iter::repeat(0)),
            Cycle::Loop => Box::new((0..n).cycle()),
            Cycle::PingPong => Box::new((0..n - 1).rev().chain(1..n).cycle()),
            Cycle::Random => {
                let (mut x, mut last) = (seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, n - 1);
                Box::new(std::iter::from_fn(move || {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    // One of the others.
                    let step = 1 + (x >> 33) as usize % (n - 1);
                    last = (last + step) % n;
                    Some(last)
                }))
            }
        }
    }
}

/// How far to repeat.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Amount {
    /// This often, moving along what comes after.
    Times(u32),
    /// Up to this frame, over whatever is there.
    Until(u32),
}

fn total(list: &[Instance]) -> u32 {
    list.iter().map(|i| i.len).sum()
}

impl Layer {
    /// The timing of this layer without its drawings. It moves the same way.
    pub fn structure(&self, name: impl Into<String>) -> Layer {
        let blank = |i: &Instance| Instance { mark: i.mark, ..Instance::blank(i.len) };
        Layer {
            pre: self.pre,
            post: self.post,
            tag: self.tag,
            group: self.group,
            motion: self.motion.clone(),
            ..Layer::with_instances(name, self.start, self.instances.iter().map(blank).collect())
        }
    }

    /// Drawings begin and end at the same frames and are repeated alike.
    pub fn same_timing(&self, o: &Layer) -> bool {
        (self.start, self.pre, self.post) == (o.start, o.pre, o.post)
            && self.instances.iter().map(|i| i.len).eq(o.instances.iter().map(|i| i.len))
    }

    /// Takes over the timing of another layer, drawing by drawing. A single
    /// drawing is cut wherever the other layer has a new one. Returns how many
    /// drawings the other layer has no counterpart for; they come last.
    pub fn take_timing(&mut self, of: &Layer) -> usize {
        let single = self.instances.len() == 1;
        let mut old = std::mem::take(&mut self.instances).into_iter();
        let mut last = None;
        for i in &of.instances {
            let next = old.next().map(|o| Instance { len: i.len, ..o });
            let next = next.unwrap_or_else(|| {
                let image = last.clone().filter(|_| single).unwrap_or_default();
                Instance { mark: i.mark, ..Instance::new(image, i.len) }
            });
            last = Some(next.image.clone());
            self.instances.push(next);
        }
        let more = old.len();
        self.instances.extend(old);
        (self.start, self.pre, self.post) = (of.start, of.pre, of.post);
        more
    }

    /// Follows a layer from one timing to another. This layer has to be in
    /// step with `old`.
    fn pass_on(&mut self, old: &Layer, new: &Layer) {
        let ids: HashMap<u64, usize> = old.instances.iter().enumerate().map(|(i, o)| (o.id, i)).collect();
        let revs: HashMap<u64, usize> = old.instances.iter().enumerate().map(|(i, o)| (o.image.rev(), i)).collect();
        // When layers are merged, none of the drawings is the same as before.
        let rebuilt = !new.instances.iter().any(|n| ids.contains_key(&n.id));
        let mut head = new.start;
        let follow = |n: &Instance| {
            let at = head;
            head += n.len;
            if let Some(i) = ids.get(&n.id) {
                return Instance { len: n.len, ..self.instances[*i].clone() };
            }
            // A copy of a drawing, or one that was cut off its hold.
            let source = revs.get(&n.image.rev()).copied().or_else(|| {
                let (held, off) = old.locate(at).or_else(|| Some((old.resolve(at)?, 0)))?;
                (rebuilt || (off > 0 && !n.image.is_blank())).then_some(held)
            });
            let image = source.map_or_else(Default::default, |i| self.instances[i].image.clone());
            Instance { mark: n.mark, ..Instance::new(image, n.len) }
        };
        let instances = new.instances.iter().map(follow).collect();
        self.instances = instances;
        (self.start, self.pre, self.post) = (new.start, new.pre, new.post);
    }

    /// Repeats drawings right after themselves. Returns the new ones.
    pub fn repeat(&mut self, range: RangeInclusive<usize>, cycle: Cycle, amount: Amount, seed: u64) -> Range<usize> {
        let source = self.instances[range.clone()].to_vec();
        let n = source.len();
        let at = range.end() + 1;
        let mut again = cycle.after(n, seed).map(|i| source[i].copy());
        match amount {
            Amount::Times(times) => {
                let pass = if cycle == Cycle::PingPong { (n - 1).max(1) } else { n };
                let room = MAX_FRAME.saturating_sub(self.end());
                let mut used = 0;
                let new: Vec<Instance> = again
                    .take(pass.saturating_mul(times as usize))
                    .take_while(|i| {
                        used += i.len;
                        used <= room
                    })
                    .collect();
                let end = at + new.len();
                self.instances.splice(at..at, new);
                at..end
            }
            Amount::Until(frame) => {
                let from = self.head(at);
                let mut left = frame.min(MAX_FRAME).saturating_sub(from);
                let mut new = Vec::new();
                while left > 0 {
                    let mut i = again.next().expect("never ends");
                    i.len = i.len.min(left);
                    left -= i.len;
                    new.push(i);
                }
                if new.is_empty() {
                    return at..at;
                }
                self.overwrite(from, new)
            }
        }
    }

    /// Changes exposures so that the drawings last `frames` together, or at
    /// least one frame each. Returns how long they last.
    pub fn fit(&mut self, range: RangeInclusive<usize>, frames: u32) -> u32 {
        let list = &mut self.instances[range];
        let n = list.len() as u32;
        let before = total(list) as f64;
        let frames = frames.clamp(n, MAX_FRAME.max(n));
        let (mut sum, mut cut) = (0, 0);
        for (i, inst) in list.iter_mut().enumerate() {
            sum += inst.len;
            // Every drawing still to come needs a frame.
            let last = frames - (n - 1 - i as u32);
            let to = ((sum as f64 / before * frames as f64).round() as u32).clamp(cut + 1, last);
            inst.len = to - cut;
            cut = to;
        }
        frames
    }

    /// Makes one drawing of neighbours that look the same. Returns how many
    /// went.
    pub fn join_same(&mut self, range: RangeInclusive<usize>) -> usize {
        let tail = self.instances.split_off(range.end() + 1);
        let mut out: Vec<Instance> = Vec::new();
        for i in self.instances.drain(*range.start()..) {
            match out.last_mut().filter(|o| o.image.same_pixels(&i.image)) {
                Some(o) => {
                    o.len += i.len;
                    if o.mark == Mark::None {
                        o.mark = i.mark;
                    }
                }
                None => out.push(i),
            }
        }
        let gone = range.count() - out.len();
        self.instances.extend(out);
        self.instances.extend(tail);
        gone
    }

    /// Takes drawings out. The one before is held instead, so that nothing
    /// else moves.
    pub fn take_out(&mut self, range: RangeInclusive<usize>) -> Vec<Instance> {
        let first = *range.start();
        let out: Vec<Instance> = self.instances.drain(range).collect();
        let len = total(&out);
        if self.instances.is_empty() {
            self.instances.push(Instance::blank(len));
        } else if first == 0 {
            self.start += len;
        } else {
            self.instances[first - 1].len += len;
        }
        out
    }

    /// Puts pictures into drawings from `idx` on, which keep their timing.
    /// Returns how many there was room for.
    pub fn fill_in(&mut self, idx: usize, list: &[Instance]) -> usize {
        let to = self.instances[idx..].iter_mut();
        to.zip(list).map(|(i, new)| i.image = new.image.clone()).count()
    }

    /// Makes a drawing begin at `frame`. Going back it covers the ones before
    /// it, going on the one before is held longer. Nothing else moves. Returns
    /// its place.
    pub fn begin_at(&mut self, idx: usize, frame: u32) -> usize {
        let end = self.head(idx) + self.instances[idx].len;
        let frame = frame.min(end - 1);
        let mut head = self.start;
        let mut kept = 0;
        while kept < idx && head < frame {
            head += self.instances[kept].len;
            kept += 1;
        }
        // The last one that is still seen goes on until here.
        match kept.checked_sub(1) {
            Some(last) => self.instances[last].len = frame - self.head(last),
            None => self.start = frame,
        }
        self.instances[idx].len = end - frame;
        self.instances.drain(kept..idx);
        kept
    }

    /// Puts drawings in from `frame` on, over whatever is there. Nothing else
    /// moves. Returns their places.
    pub fn overwrite(&mut self, frame: u32, mut list: Vec<Instance>) -> Range<usize> {
        let (from, to) = (frame, frame + total(&list));
        let n = list.len();
        if from > self.end() {
            // As with new drawings, the last one is held up to here.
            let gap = from - self.end();
            self.instances.last_mut().expect("never empty").len += gap;
        } else if to < self.start {
            list.push(Instance::blank(self.start - to));
        }
        let (mut before, mut after) = (Vec::new(), Vec::new());
        let mut head = self.start;
        for i in std::mem::take(&mut self.instances) {
            let (a, b) = (head, head + i.len);
            head = b;
            if b > to {
                let len = b - a.max(to);
                // What is left of a hold that was covered in the middle.
                after.push(if a < from { Instance::new(i.image.clone(), len) } else { Instance { len, ..i.clone() } });
            }
            if a < from {
                before.push(Instance { len: b.min(from) - a, ..i });
            }
        }
        let at = before.len();
        self.start = self.start.min(from);
        self.instances = before;
        self.instances.extend(list);
        self.instances.extend(after);
        at..at + n
    }
}

/// `name` with a number that counts on from the one it has.
pub fn next_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
    let (stem, from) = match name[stem.len()..].parse::<u32>() {
        Ok(n) if stem.ends_with(' ') => (stem.trim_end(), n.saturating_add(1)),
        _ => (name.trim_end(), 2),
    };
    (from..).map(|i| format!("{stem} {i}")).find(|n| !taken(n)).expect("there are enough numbers")
}

impl Shot {
    /// Name for a layer made from layer `idx`.
    pub fn name_after(&self, idx: usize) -> String {
        next_name(&self.layers[idx].name, |n| self.layers.iter().any(|l| l.name == n))
    }

    pub fn find(&self, id: u64) -> Option<usize> {
        self.layers.iter().position(|l| l.id == id)
    }

    /// The layer whose timing layer `idx` has in the end.
    pub fn timing_source(&self, idx: usize) -> Option<usize> {
        let mut at = idx;
        for _ in 0..self.layers.len() {
            match self.layers[at].timing {
                Timing::Follows(id) => at = self.find(id)?,
                _ => return (at != idx).then_some(at),
            }
        }
        None
    }

    /// Whether layer `idx` can follow layer `of`: not itself, and not one that
    /// goes by it.
    pub fn can_follow(&self, idx: usize, of: usize) -> bool {
        let usable = |l: &Layer| !l.folder && l.coloring.is_none();
        idx != of
            && usable(&self.layers[idx])
            && usable(&self.layers[of])
            && self.timing_source(of).unwrap_or(of) != idx
            && !self.goes_through(of, idx)
    }

    fn goes_through(&self, from: usize, id: usize) -> bool {
        let mut at = from;
        for _ in 0..self.layers.len() {
            let Timing::Follows(next) = self.layers[at].timing else { return false };
            match self.find(next) {
                Some(n) if n == id => return true,
                Some(n) => at = n,
                None => return false,
            }
        }
        true
    }

    /// Adds an empty layer with the timing of layer `idx`, right above or below
    /// it. Returns its place.
    pub fn duplicate_structure(&mut self, idx: usize, timing: Timing, above: bool) -> usize {
        let mut new = self.layers[idx].structure(self.name_after(idx));
        new.timing = timing;
        new.depth = self.layers[idx].depth;
        // A layer that is clipped to this one stays next to it.
        let at = if above { idx + 1 } else { idx };
        self.layers.insert(at, Arc::new(new));
        at
    }

    /// Passes changes of timing on to the layers that follow others. `before`
    /// is the shot as it was until then. Returns the names of layers that could
    /// not go on following.
    pub fn follow(&mut self, before: &Shot) -> Vec<String> {
        let mut left_alone = Vec::new();
        let follower = |l: &Arc<Layer>| match l.timing {
            Timing::Follows(of) => Some((l.id, of)),
            _ => None,
        };
        let mut todo: Vec<(u64, u64)> = self.layers.iter().filter_map(follower).collect();
        while !todo.is_empty() {
            // Those further up a chain come first.
            let next = todo.iter().position(|(_, of)| !todo.iter().any(|(id, _)| id == of));
            let (id, of) = todo.swap_remove(next.unwrap_or(0));
            let idx = self.find(id).expect("just seen");
            let source = self.find(of).filter(|_| next.is_some()).map(|i| self.layers[i].clone());
            let Some(source) = source else {
                self.layer_mut(idx).timing = Timing::Free;
                left_alone.push(self.layers[idx].name.clone());
                continue;
            };
            let ids = |l: &Layer| l.instances.iter().map(|i| i.id).collect::<Vec<_>>();
            let was = |id| before.find(id).map(|i| &before.layers[i]);
            let l = &self.layers[idx];
            // Was in step until now, and the change did not take care of it.
            let left = was(id).is_none_or(|w| ids(w) == ids(l));
            match was(of).filter(|o| left && l.same_timing(o)) {
                Some(old) if !l.same_timing(&source) || ids(old) != ids(&source) => {
                    self.layer_mut(idx).pass_on(old, &source)
                }
                _ if l.same_timing(&source) => {}
                // It was changed on its own.
                _ => {
                    self.layer_mut(idx).timing = Timing::Free;
                    left_alone.push(self.layers[idx].name.clone());
                }
            }
        }
        left_alone
    }

    /// Puts drawings, or the part of them inside `mask`, on a new layer right
    /// above, at the same frames. With `cut` they are taken off this one. None
    /// if there is nothing in them.
    pub fn lift(&mut self, idx: usize, range: RangeInclusive<usize>, mask: Option<&Mask>, cut: bool) -> Option<usize> {
        let l = &self.layers[idx];
        let list = &l.instances[range.clone()];
        // Drawings that are used twice stay the same drawing.
        let mut parts: HashMap<u64, (Arc<Image>, Arc<Image>)> =
            list.iter().map(|i| (i.image.rev(), (i.image.clone(), Arc::default()))).collect();
        if let Some(m) = mask {
            parts.par_iter_mut().for_each(|(_, p)| {
                let (inside, outside) = m.cut(&p.0);
                *p = (Arc::new(inside), Arc::new(outside));
            });
        }
        if parts.values().all(|p| p.0.is_blank()) {
            return None;
        }
        let up = |i: &Instance| Instance { mark: i.mark, ..Instance::new(parts[&i.image.rev()].0.clone(), i.len) };
        let whole = list.len() == l.instances.len();
        let mut new = Layer {
            pre: if whole { l.pre } else { Default::default() },
            post: if whole { l.post } else { Default::default() },
            opacity: l.opacity,
            blend: l.blend,
            tag: l.tag,
            group: l.group,
            clip: l.clip,
            depth: l.depth,
            motion: l.motion.clone(),
            ..Layer::with_instances(self.name_after(idx), l.head(*range.start()), list.iter().map(up).collect())
        };
        new.visible = true;
        if cut {
            for i in &mut self.layer_mut(idx).instances[range] {
                i.image = parts[&i.image.rev()].1.clone();
            }
        }
        // What coloured these lines goes on doing so.
        let id = self.layers[idx].id;
        for l in &mut self.layers {
            if l.coloring.as_ref().is_some_and(|c| c.lines.contains(&id)) {
                Arc::make_mut(l).coloring.as_mut().unwrap().lines.push(new.id);
            }
        }
        self.layers.insert(idx + 1, Arc::new(new));
        Some(idx + 1)
    }
}

impl Project {
    /// Whether any layer goes by the timing of another one.
    pub fn has_followers(&self) -> bool {
        self.shots.iter().flat_map(|s| &s.layers).any(|l| matches!(l.timing, Timing::Follows(_)))
    }

    /// See [`Shot::follow`].
    pub fn follow(&mut self, before: &Project) -> Vec<String> {
        let mut left_alone = Vec::new();
        for i in 0..self.shots.len() {
            let now = &self.shots[i];
            let Some(old) = before.shots.iter().find(|s| s.id == now.id) else { continue };
            if !Arc::ptr_eq(old, now) && now.layers.iter().any(|l| matches!(l.timing, Timing::Follows(_))) {
                left_alone.extend(self.shot_mut(i).follow(old));
            }
        }
        left_alone
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::Behavior;
    use crate::geom::IRect;

    fn drawing(v: u8) -> Arc<Image> {
        Arc::new(Image::from_pixels(IRect::new(0, 0, 2, 1), &[[v, v, v, 255]; 2]))
    }
    /// Layer with the numbers from `first` on for drawings.
    fn layer(name: &str, start: u32, first: u8, lens: &[u32]) -> Layer {
        let v = lens.iter().enumerate().map(|(i, l)| Instance::new(drawing(i as u8 + first), *l)).collect();
        Layer::with_instances(name, start, v)
    }
    fn number(i: &Instance) -> u8 {
        i.image.get(0, 0)[0]
    }
    /// "2: 1x3 0x1" is a layer that starts at 2 with drawing 1 on three frames
    /// and a blank one on the next.
    fn text(l: &Layer) -> String {
        let list: Vec<_> = l.instances.iter().map(|i| format!("{}x{}", number(i), i.len)).collect();
        format!("{}: {}", l.start, list.join(" "))
    }
    fn shot(layers: Vec<Layer>) -> Shot {
        let mut s = Shot::new("s");
        s.layers = layers.into_iter().map(Arc::new).collect();
        s
    }

    #[test]
    fn structure_is_the_timing_without_the_drawings() {
        let mut l = layer("Lines", 3, 1, &[2, 1, 4]);
        l.post = Behavior::Repeat;
        l.instances[1].mark = Mark::Key;
        let mut s = shot(vec![l]);
        let at = s.duplicate_structure(0, Timing::Locked, true);
        let (a, b) = (&s.layers[0], &s.layers[at]);
        assert_eq!((at, text(b), b.name.as_str()), (1, "3: 0x2 0x1 0x4".into(), "Lines 2"));
        assert!(b.same_timing(a) && b.id != a.id && b.timing == Timing::Locked);
        assert_eq!(b.instances[1].mark, Mark::Key);
        assert_eq!(s.duplicate_structure(0, Timing::Free, false), 0);
        assert_eq!((s.layers[0].name.as_str(), s.layers[1].name.as_str()), ("Lines 3", "Lines"));
    }

    #[test]
    fn names_count_on() {
        let next = |n: &str| next_name(n, |n| n == "Layer 4" || n == "Hair 2");
        assert_eq!([next("Layer 3"), next("Hair"), next("v2"), next("A 0")], ["Layer 5", "Hair 3", "v2 2", "A 1"]);
    }

    #[test]
    fn timing_is_taken_over_drawing_by_drawing() {
        let of = Layer { post: Behavior::Hold, ..layer("a", 2, 1, &[1, 2, 3]) };
        let mut few = layer("b", 0, 7, &[5, 5]);
        assert_eq!((few.take_timing(&of), text(&few)), (0, "2: 7x1 8x2 0x3".into()));
        assert_eq!(few.post, Behavior::Hold);
        let mut many = layer("c", 0, 5, &[9, 9, 9, 9]);
        assert_eq!((many.take_timing(&of), text(&many)), (1, "2: 5x1 6x2 7x3 8x9".into()));
        let mut held = layer("d", 0, 5, &[9]);
        assert_eq!((held.take_timing(&of), text(&held)), (0, "2: 5x1 5x2 5x3".into()));
    }

    /// Lines with a shadow that follows them, and a change of the lines.
    fn after(change: impl FnOnce(&mut Shot)) -> String {
        let mut lines = layer("Lines", 0, 1, &[2, 2, 2]);
        lines.id = 77;
        let shadow = Layer { timing: Timing::Follows(77), ..layer("Shadow", 0, 11, &[2, 2, 2]) };
        let before = shot(vec![shadow, lines]);
        let mut s = before.clone();
        change(&mut s);
        s.follow(&before);
        let i = s.layers.iter().position(|l| l.name == "Shadow").unwrap();
        format!("{}{}", text(&s.layers[i]), if s.layers[i].timing == Timing::Free { " free" } else { "" })
    }

    #[test]
    fn followers_keep_their_drawings_with_the_right_ones() {
        assert_eq!(after(|_| ()), "0: 11x2 12x2 13x2");
        assert_eq!(after(|s| s.layer_mut(1).set_exposure(1, 5)), "0: 11x2 12x5 13x2");
        assert_eq!(after(|s| s.layer_mut(1).start = 4), "4: 11x2 12x2 13x2");
        assert_eq!(after(|s| s.layer_mut(1).move_cut(1, 1)), "0: 11x1 12x3 13x2");
        assert_eq!(after(|s| s.layer_mut(1).reverse()), "0: 13x2 12x2 11x2");
        assert_eq!(after(|s| s.layer_mut(1).remove_instance(0)), "0: 12x2 13x2");
        assert_eq!(after(|s| s.layer_mut(1).erase_instance(1)), "0: 11x4 13x2");
        assert_eq!(after(|s| s.layer_mut(1).move_instance(2, 0)), "0: 13x2 11x2 12x2");
        // New ones are blank, copies are copied.
        assert_eq!(after(|s| _ = s.layer_mut(1).new_drawing(1)), "0: 11x1 0x1 12x2 13x2");
        assert_eq!(after(|s| _ = s.layer_mut(1).new_drawing(9)), "0: 11x2 12x2 13x5 0x1");
        assert_eq!(after(|s| _ = s.layer_mut(1).duplicate_instance(1)), "0: 11x2 12x2 12x2 13x2");
        assert_eq!(after(|s| _ = s.layer_mut(1).split_instance(3)), "0: 11x2 12x1 12x1 13x2");
        // Painting into a hold makes a drawing that was not there before.
        let paint = |s: &mut Shot| {
            s.layer_mut(1).split_instance(3);
            s.layer_mut(1).instances[2].image = drawing(9);
        };
        assert_eq!(after(paint), "0: 11x2 12x1 12x1 13x2");
        assert_eq!(after(|s| s.layer_mut(1).instances[1].image = drawing(9)), "0: 11x2 12x2 13x2");
        let paste = |s: &mut Shot| s.layer_mut(1).instances.insert(1, Instance::new(drawing(9), 3));
        assert_eq!(after(paste), "0: 11x2 0x3 12x2 13x2");
        // Merging another layer in makes all of the drawings new.
        let merge = |s: &mut Shot| {
            s.layers.insert(2, Arc::new(layer("Eyes", 1, 50, &[2])));
            assert!(s.merge_down(2, IRect::new(0, 0, 4, 4)));
        };
        assert_eq!(after(merge), "0: 11x1 11x1 12x1 12x1 13x2");
    }

    #[test]
    fn followers_let_go_when_they_have_to() {
        assert_eq!(after(|s| s.remove_layer(1)), "0: 11x2 12x2 13x2 free");
        assert_eq!(after(|s| s.layer_mut(0).set_exposure(0, 3)), "0: 11x3 12x2 13x2 free", "changed on its own");
        let ring = |s: &mut Shot| s.layer_mut(1).timing = Timing::Follows(s.layers[0].id);
        assert!(after(ring).ends_with("free"));
    }

    #[test]
    fn chains_are_followed_from_the_top() {
        let a = layer("a", 0, 1, &[1, 1]);
        let b = Layer { timing: Timing::Follows(a.id), ..layer("b", 0, 11, &[1, 1]) };
        let c = Layer { timing: Timing::Follows(b.id), ..layer("c", 0, 21, &[1, 1]) };
        let before = shot(vec![c, b, a]);
        assert_eq!((before.timing_source(0), before.timing_source(2)), (Some(2), None));
        assert!(!before.can_follow(2, 0) && !before.can_follow(1, 0) && before.can_follow(0, 2));
        let mut s = before.clone();
        s.layer_mut(2).duplicate_instance(0);
        s.layer_mut(2).set_exposure(2, 4);
        s.follow(&before);
        assert_eq!((text(&s.layers[1]), text(&s.layers[0])), ("0: 11x1 11x1 12x4".into(), "0: 21x1 21x1 22x4".into()));
    }

    #[test]
    fn splitting_and_copying_keep_followers() {
        let lines = layer("Lines", 0, 1, &[2, 2, 2]);
        let shadow = Layer { timing: Timing::Follows(lines.id), ..layer("Shadow", 0, 11, &[2, 2, 2]) };
        let s = shot(vec![shadow, lines]);
        let copy = s.duplicate();
        assert_eq!(copy.layers[0].timing, Timing::Follows(copy.layers[1].id));

        let mut t = s.clone();
        assert_eq!(t.split_layer(1, 3), Some(3));
        assert_eq!(
            t.layers.iter().map(|l| text(l)).collect::<Vec<_>>(),
            ["0: 11x2 12x1", "3: 12x1 13x2", "0: 1x2 2x1", "3: 2x1 3x2"]
        );
        let follows = |s: &Shot, i: usize| s.timing_source(i);
        assert_eq!((follows(&t, 0), follows(&t, 1)), (Some(2), Some(3)));

        let mut t = s.clone();
        let tail = t.split_at(3).unwrap();
        assert_eq!((follows(&t, 0), follows(&tail, 0)), (Some(1), Some(1)));
        assert!(tail.layers[0].same_timing(&tail.layers[1]));
    }

    #[test]
    fn repeats() {
        let l = layer("a", 1, 1, &[1, 2, 1, 1]);
        let run = |r, cycle, amount| {
            let mut l = l.clone();
            let new = l.repeat(r, cycle, amount, 5);
            (text(&l), new)
        };
        assert_eq!(run(0..=1, Cycle::Loop, Amount::Times(2)), ("1: 1x1 2x2 1x1 2x2 1x1 2x2 3x1 4x1".into(), 2..6));
        assert_eq!(run(0..=2, Cycle::PingPong, Amount::Times(2)).0, "1: 1x1 2x2 3x1 2x2 1x1 2x2 3x1 4x1");
        assert_eq!(run(3..=3, Cycle::PingPong, Amount::Times(2)).0, "1: 1x1 2x2 3x1 4x1 4x1 4x1");
        // Up to a frame, the rest stays where it is.
        assert_eq!(run(0..=0, Cycle::Loop, Amount::Until(5)).0, "1: 1x1 1x1 1x1 1x1 4x1");
        assert_eq!(run(0..=3, Cycle::Loop, Amount::Until(9)), ("1: 1x1 2x2 3x1 4x1 1x1 2x2".into(), 4..6));
        assert_eq!(run(0..=3, Cycle::Loop, Amount::Until(6)).1, 4..4);
        let mut boil = l.clone();
        boil.repeat(0..=2, Cycle::Random, Amount::Times(30), 5);
        let seen: Vec<u8> = boil.instances.iter().map(number).collect();
        assert!(seen.windows(2).all(|w| w[0] != w[1]) && [1, 2, 3].iter().all(|n| seen[3..].contains(n)));
    }

    #[test]
    fn stretching_keeps_the_proportions() {
        let run = |lens: &[u32], r: RangeInclusive<usize>, n: u32| {
            let mut l = layer("a", 0, 1, lens);
            let got = l.fit(r, n);
            (l.instances.iter().map(|i| i.len).collect::<Vec<_>>(), got)
        };
        assert_eq!(run(&[1, 2, 3], 0..=2, 12), (vec![2, 4, 6], 12));
        assert_eq!(run(&[2, 4, 6], 0..=2, 6), (vec![1, 2, 3], 6));
        assert_eq!(run(&[2, 2, 9], 0..=1, 5), (vec![3, 2, 9], 5));
        assert_eq!(run(&[8, 1, 1], 0..=2, 3), (vec![1, 1, 1], 3));
        assert_eq!(run(&[8, 1, 1], 0..=2, 1), (vec![1, 1, 1], 3), "one frame each at least");
        assert_eq!(run(&[1, 1, 8], 0..=2, 4), (vec![1, 1, 2], 4));
        for n in 7..60 {
            assert_eq!(run(&[1, 5, 2, 2, 9, 1, 3], 0..=6, n).0.iter().sum::<u32>(), n);
        }
    }

    #[test]
    fn same_neighbours_become_one() {
        let mut l = layer("a", 0, 1, &[1, 1, 1]);
        // The same pixels, but drawn anew.
        l.instances[1].image = drawing(1);
        l.instances[1].mark = Mark::Key;
        l.instances.extend([Instance::blank(1), Instance::blank(2)]);
        let mut part = l.clone();
        assert_eq!((l.join_same(0..=4), text(&l)), (2, "0: 1x2 3x1 0x3".into()));
        assert_eq!(l.instances[0].mark, Mark::Key);
        assert_eq!((part.join_same(2..=4), text(&part)), (1, "0: 1x1 1x1 3x1 0x3".into()));
    }

    #[test]
    fn writing_over_moves_nothing_else() {
        let l = layer("a", 2, 1, &[2, 4, 2]);
        let over = |frame, lens: &[u32]| {
            let mut l = l.clone();
            let r = l.overwrite(frame, layer("", 0, 8, lens).instances);
            (text(&l), r)
        };
        assert_eq!(over(5, &[1, 1]), ("2: 1x2 2x1 8x1 9x1 2x1 3x2".into(), 2..4));
        assert_eq!(over(4, &[4]), ("2: 1x2 8x4 3x2".into(), 1..2));
        assert_eq!(over(3, &[6]), ("2: 1x1 8x6 3x1".into(), 1..2));
        assert_eq!(over(10, &[1]), ("2: 1x2 2x4 3x2 8x1".into(), 3..4));
        assert_eq!(over(12, &[1]), ("2: 1x2 2x4 3x4 8x1".into(), 3..4), "the last one is held up to it");
        assert_eq!(over(0, &[1]), ("0: 8x1 0x1 1x2 2x4 3x2".into(), 0..1));
        assert_eq!(over(1, &[2]), ("1: 8x2 1x1 2x4 3x2".into(), 0..1));
        assert_eq!(over(0, &[20]), ("0: 8x20".into(), 0..1));
        let ids = {
            let mut l = l.clone();
            l.overwrite(5, vec![Instance::blank(1)]);
            l.instances.iter().map(|i| i.id).collect::<std::collections::HashSet<_>>()
        };
        assert_eq!(ids.len(), 5, "both ends of a hold are drawings of their own");
    }

    #[test]
    fn a_drawing_begins_earlier_over_the_others() {
        let l = layer("a", 2, 1, &[2, 3, 1, 4]);
        let to = |idx, frame| {
            let mut l = l.clone();
            let at = l.begin_at(idx, frame);
            (text(&l), at)
        };
        assert_eq!(to(3, 8), (text(&l), 3), "where it was");
        assert_eq!(to(3, 7), ("2: 1x2 2x3 4x5".into(), 2));
        assert_eq!(to(3, 5), ("2: 1x2 2x1 4x7".into(), 2));
        assert_eq!(to(3, 4), ("2: 1x2 4x8".into(), 1));
        assert_eq!(to(3, 3), ("2: 1x1 4x9".into(), 1));
        assert_eq!(to(3, 2), ("2: 4x10".into(), 0));
        assert_eq!(to(2, 0), ("0: 3x8 4x4".into(), 0), "also before the first one");
        assert_eq!(to(1, 6), ("2: 1x4 2x1 3x1 4x4".into(), 1), "the one before is held");
        assert_eq!(to(1, 50), ("2: 1x4 2x1 3x1 4x4".into(), 1), "a frame of it stays");
        assert_eq!(to(0, 0), ("0: 1x4 2x3 3x1 4x4".into(), 0));
        assert_eq!(to(0, 3), ("3: 1x1 2x3 3x1 4x4".into(), 0));
    }

    #[test]
    fn layers_that_follow_are_covered_alike() {
        let mut s = shot(vec![layer("a", 0, 1, &[2, 2, 2]), layer("b", 0, 11, &[2, 2, 2])]);
        s.layer_mut(1).timing = Timing::Follows(s.layers[0].id);
        let before = s.clone();
        s.layer_mut(0).begin_at(2, 1);
        assert_eq!((s.follow(&before).len(), text(&s.layers[1])), (0, "0: 11x1 13x5".into()));
    }

    #[test]
    fn pictures_go_into_the_timing_there_is() {
        let mut l = layer("a", 1, 1, &[2, 3, 4]);
        let list = layer("b", 0, 8, &[7, 7, 7]).instances;
        assert_eq!((l.fill_in(1, &list), text(&l)), (2, "1: 1x2 8x3 9x4".into()));
    }

    #[test]
    fn taking_out_moves_nothing_else() {
        let out = |r| {
            let mut l = layer("a", 1, 1, &[2, 3, 4]);
            let n = l.take_out(r).len();
            (text(&l), n)
        };
        assert_eq!(out(1..=1), ("1: 1x5 3x4".into(), 1));
        assert_eq!(out(0..=1), ("6: 3x4".into(), 2));
        assert_eq!(out(1..=2), ("1: 1x9".into(), 2));
        assert_eq!(out(0..=2), ("1: 0x9".into(), 3));
    }

    #[test]
    fn parts_go_to_a_layer_of_their_own() {
        let l = Layer { opacity: 0.5, post: Behavior::Hold, ..layer("a", 1, 1, &[2, 3, 4]) };
        let s = shot(vec![l, Layer::new("top")]);
        let left = Mask::full(IRect::new(0, 0, 1, 1));
        let mut t = s.clone();
        assert_eq!(t.lift(0, 1..=2, Some(&left), true), Some(1));
        let (low, up) = (&t.layers[0], &t.layers[1]);
        assert_eq!((text(low), text(up)), ("1: 1x2 0x3 0x4".into(), "3: 2x3 3x4".into()));
        assert_eq!((up.opacity, up.post, up.name.as_str()), (0.5, Behavior::None, "a 2"));
        let px = |i: &Instance| [i.image.get(0, 0)[3], i.image.get(1, 0)[3]];
        assert_eq!((px(&low.instances[1]), px(&up.instances[0])), ([0, 255], [255, 0]));
        let mut t = s.clone();
        assert_eq!(t.lift(0, 0..=2, None, false), Some(1));
        assert_eq!((text(&t.layers[0]), text(&t.layers[1])), (text(&s.layers[0]), text(&s.layers[0])));
        assert_eq!(t.layers[1].post, Behavior::Hold);
        let far = Mask::full(IRect::new(50, 0, 51, 1));
        assert_eq!(t.lift(0, 0..=2, Some(&far), true), None);
    }
}

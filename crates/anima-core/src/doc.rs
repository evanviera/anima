//! The document: a project is a list of shots, a shot is a stack of layers,
//! and a layer is a run of drawings ("instances"), each held for a number of
//! frames. This is TVPaint's clip / layer / instance model.
//!
//! ```text
//! frame     0   1   2   3   4   5   6   7
//! layer     [A------][B--][C----------]>>>    exposure 3, 2, 4, then post
//! ```
//!
//! Every level is behind an `Arc`, so a clone of the project is a snapshot.
//! Edit through [`Project::shot_mut`] / [`Shot::layer_mut`], which copy only
//! the path being changed.

use crate::blend::BlendMode;
use crate::image::Image;
use crate::render;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

/// Longest exposure and timeline position we accept.
pub const MAX_FRAME: u32 = 1_000_000;

fn new_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// What a layer shows before its first / after its last drawing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Behavior {
    #[default]
    None,
    Hold,
    Repeat,
    PingPong,
}

impl Behavior {
    pub const ALL: [Behavior; 4] = [Behavior::None, Behavior::Hold, Behavior::Repeat, Behavior::PingPong];
    pub fn label(self) -> &'static str {
        match self {
            Behavior::None => "None",
            Behavior::Hold => "Hold",
            Behavior::Repeat => "Repeat",
            Behavior::PingPong => "Ping-pong",
        }
    }
}

/// One drawing and how long it is held.
#[derive(Clone, Debug)]
pub struct Instance {
    pub id: u64,
    pub image: Arc<Image>,
    /// Exposure in frames, at least 1.
    pub len: u32,
}

impl Instance {
    pub fn new(image: Arc<Image>, len: u32) -> Self {
        Self { id: new_id(), image, len: len.clamp(1, MAX_FRAME) }
    }
    pub fn blank(len: u32) -> Self {
        Self::new(Arc::new(Image::new()), len)
    }
}

#[derive(Clone, Debug)]
pub struct Layer {
    pub id: u64,
    pub name: String,
    /// Frame of the first instance.
    pub start: u32,
    /// Never empty.
    pub instances: Vec<Instance>,
    pub pre: Behavior,
    pub post: Behavior,
    pub opacity: f32,
    pub blend: BlendMode,
    pub visible: bool,
    pub locked: bool,
    /// Paint only where there already is paint.
    pub alpha_lock: bool,
    /// Whether the light table (onion skin) shows this layer.
    pub light_table: bool,
    /// Index into the UI's label colours.
    pub tag: u8,
}

impl Layer {
    pub fn new(name: impl Into<String>) -> Self {
        Self::with_instances(name, 0, vec![Instance::blank(1)])
    }

    pub fn with_instances(name: impl Into<String>, start: u32, instances: Vec<Instance>) -> Self {
        assert!(!instances.is_empty());
        Layer {
            id: new_id(),
            name: name.into(),
            start,
            instances,
            pre: Behavior::None,
            post: Behavior::None,
            opacity: 1.0,
            blend: BlendMode::Normal,
            visible: true,
            locked: false,
            alpha_lock: false,
            light_table: true,
            tag: 0,
        }
    }

    /// A copy with fresh ids that shares all pixels.
    pub fn duplicate(&self) -> Layer {
        let mut l = self.clone();
        l.id = new_id();
        l.instances.iter_mut().for_each(|i| i.id = new_id());
        l
    }

    pub fn len(&self) -> u32 {
        self.instances.iter().map(|i| i.len).sum()
    }
    pub fn is_empty(&self) -> bool {
        false
    }
    /// First frame after the last instance.
    pub fn end(&self) -> u32 {
        self.start + self.len()
    }
    /// Frame at which instance `idx` begins.
    pub fn head(&self, idx: usize) -> u32 {
        self.start + self.instances[..idx.min(self.instances.len())].iter().map(|i| i.len).sum::<u32>()
    }

    /// Instance exposed at `frame` and the offset into its hold. Ignores
    /// pre/post behaviours.
    pub fn locate(&self, frame: u32) -> Option<(usize, u32)> {
        let mut at = frame.checked_sub(self.start)?;
        for (i, inst) in self.instances.iter().enumerate() {
            if at < inst.len {
                return Some((i, at));
            }
            at -= inst.len;
        }
        None
    }

    /// Instance visible at `frame`, taking pre/post behaviours into account.
    pub fn resolve(&self, frame: u32) -> Option<usize> {
        let n = self.len() as i64;
        let at = frame as i64 - self.start as i64;
        let behavior = match at {
            a if a < 0 => self.pre,
            a if a >= n => self.post,
            _ => return self.locate(frame).map(|l| l.0),
        };
        let at = match behavior {
            Behavior::None => return None,
            Behavior::Hold => at.clamp(0, n - 1),
            Behavior::Repeat => at.rem_euclid(n),
            Behavior::PingPong => {
                let period = (2 * n - 2).max(1);
                let m = at.rem_euclid(period);
                if m < n {
                    m
                } else {
                    period - m
                }
            }
        };
        self.locate(self.start + at as u32).map(|l| l.0)
    }

    /// Heads before `frame` / after it, for flipping between drawings.
    pub fn prev_head(&self, frame: u32) -> Option<u32> {
        (0..self.instances.len()).map(|i| self.head(i)).take_while(|h| *h < frame).last()
    }
    pub fn next_head(&self, frame: u32) -> Option<u32> {
        (0..self.instances.len()).map(|i| self.head(i)).find(|h| *h > frame)
    }

    /// Makes room for a new blank drawing at `frame` and returns its head.
    ///
    /// * past the end: the last drawing is held up to `frame`
    /// * inside a hold: the hold is cut and the rest becomes the new drawing
    /// * on a head: the new drawing is inserted after the current one
    /// * before the start: the layer grows to the left
    pub fn new_drawing(&mut self, frame: u32) -> u32 {
        let frame = frame.min(MAX_FRAME);
        if frame < self.start {
            self.instances.insert(0, Instance::blank(self.start - frame));
            self.start = frame;
            return frame;
        }
        match self.locate(frame) {
            None => {
                let gap = frame - self.end();
                self.instances.last_mut().unwrap().len += gap;
                self.instances.push(Instance::blank(1));
                frame
            }
            Some((i, 0)) => {
                self.instances.insert(i + 1, Instance::blank(1));
                self.head(i + 1)
            }
            Some((i, off)) => {
                let rest = self.instances[i].len - off;
                self.instances[i].len = off;
                self.instances.insert(i + 1, Instance::blank(rest));
                frame
            }
        }
    }

    /// Cuts a hold in two at `frame`; both halves show the same drawing and
    /// can then be edited separately. False if there is nothing to cut.
    pub fn split_instance(&mut self, frame: u32) -> bool {
        match self.locate(frame) {
            Some((i, off)) if off > 0 => {
                let inst = &mut self.instances[i];
                let tail = Instance::new(inst.image.clone(), inst.len - off);
                inst.len = off;
                self.instances.insert(i + 1, tail);
                true
            }
            _ => false,
        }
    }

    /// Inserts a copy of a drawing right after it. Returns the copy's head.
    pub fn duplicate_instance(&mut self, idx: usize) -> u32 {
        let src = &self.instances[idx];
        let copy = Instance::new(src.image.clone(), src.len);
        self.instances.insert(idx + 1, copy);
        self.head(idx + 1)
    }

    /// Removes a drawing; later drawings move left to close the gap.
    pub fn remove_instance(&mut self, idx: usize) {
        self.instances.remove(idx);
        if self.instances.is_empty() {
            self.instances.push(Instance::blank(1));
        }
    }

    /// Removes a drawing and holds its neighbour instead, keeping the timing
    /// of everything else.
    pub fn erase_instance(&mut self, idx: usize) {
        let len = self.instances[idx].len;
        if self.instances.len() == 1 {
            self.instances[0] = Instance::blank(len);
            return;
        }
        self.instances.remove(idx);
        if idx > 0 {
            self.instances[idx - 1].len += len;
        } else {
            self.start += len;
        }
    }

    /// Changes one exposure; everything after it shifts.
    pub fn set_exposure(&mut self, idx: usize, len: u32) {
        self.instances[idx].len = len.clamp(1, MAX_FRAME);
    }

    /// Gives every drawing the same exposure ("on ones", "on twos", ...).
    pub fn set_all_exposures(&mut self, len: u32) {
        self.instances.iter_mut().for_each(|i| i.len = len.clamp(1, MAX_FRAME));
    }

    /// Moves the cut between `idx - 1` and `idx` without moving anything else.
    /// For the first instance this trims or extends the layer's start.
    pub fn move_cut(&mut self, idx: usize, frame: u32) {
        let end = self.head(idx) + self.instances[idx].len;
        if idx == 0 {
            let head = frame.min(end - 1);
            self.start = head;
            self.instances[0].len = end - head;
        } else {
            let prev = self.head(idx - 1);
            if end - prev < 2 {
                return;
            }
            let cut = frame.clamp(prev + 1, end - 1);
            self.instances[idx - 1].len = cut - prev;
            self.instances[idx].len = end - cut;
        }
    }

    /// Reorders drawings, exposures travelling with them.
    pub fn move_instance(&mut self, from: usize, to: usize) {
        let inst = self.instances.remove(from);
        self.instances.insert(to.min(self.instances.len()), inst);
    }

    pub fn reverse(&mut self) {
        self.instances.reverse();
    }

    /// Splits the layer in two at `frame`. `self` keeps everything before and
    /// the part from `frame` on is returned. `None` if either side would be
    /// empty.
    pub fn split_at(&mut self, frame: u32) -> Option<Layer> {
        if frame <= self.start || frame >= self.end() {
            return None;
        }
        self.split_instance(frame);
        let (idx, _) = self.locate(frame)?;
        let mut tail = Layer {
            id: new_id(),
            start: frame,
            instances: self.instances.split_off(idx),
            pre: Behavior::None,
            ..self.clone_meta()
        };
        tail.name = format!("{} (2)", self.name);
        self.post = Behavior::None;
        Some(tail)
    }

    fn clone_meta(&self) -> Layer {
        Layer { instances: Vec::new(), ..self.clone() }
    }

    /// The frames `from..to` with pre/post behaviours written out as real
    /// drawings, starting at frame `0`. `None` if nothing is visible.
    pub fn bake(&self, from: u32, to: u32) -> Option<Layer> {
        let mut out: Vec<Instance> = Vec::new();
        let mut start = None;
        let mut last = None;
        for f in from..to {
            let now = self.resolve(f);
            match now {
                Some(i) if last == Some(i) && !out.is_empty() && !self.is_head_repeat(f) => {
                    out.last_mut().unwrap().len += 1
                }
                Some(i) => {
                    start.get_or_insert(f - from);
                    out.push(Instance::new(self.instances[i].image.clone(), 1));
                }
                None => {}
            }
            last = now;
        }
        let mut l = Layer { id: new_id(), start: start?, instances: out, ..self.clone_meta() };
        l.pre = Behavior::None;
        l.post = Behavior::None;
        Some(l)
    }

    /// True when `frame` starts an instance inside the layer's own range.
    fn is_head_repeat(&self, frame: u32) -> bool {
        matches!(self.locate(frame), Some((_, 0)))
    }
}

#[derive(Clone, Debug)]
pub struct Shot {
    pub id: u64,
    pub name: String,
    /// Bottom to top. Never empty.
    pub layers: Vec<Arc<Layer>>,
    /// Mark in / mark out, inclusive.
    pub marks: Option<(u32, u32)>,
}

impl Shot {
    pub fn new(name: impl Into<String>) -> Self {
        Shot { id: new_id(), name: name.into(), layers: vec![Arc::new(Layer::new("Layer 1"))], marks: None }
    }

    pub fn duplicate(&self) -> Shot {
        Shot {
            id: new_id(),
            layers: self.layers.iter().map(|l| Arc::new(l.duplicate())).collect(),
            ..self.clone()
        }
    }

    /// Frames from 0 to the end of the longest layer.
    pub fn len(&self) -> u32 {
        self.layers.iter().map(|l| l.end()).max().unwrap_or(1).max(1)
    }
    pub fn is_empty(&self) -> bool {
        false
    }
    /// Frames that play: the marked range, or everything.
    pub fn range(&self) -> std::ops::Range<u32> {
        match self.marks {
            Some((a, b)) => a..b.max(a) + 1,
            None => 0..self.len(),
        }
    }

    pub fn layer_mut(&mut self, idx: usize) -> &mut Layer {
        Arc::make_mut(&mut self.layers[idx])
    }

    /// `"Layer 4"` style name not used yet.
    pub fn free_layer_name(&self) -> String {
        (1..).map(|i| format!("Layer {i}")).find(|n| self.layers.iter().all(|l| l.name != *n)).unwrap()
    }

    pub fn remove_layer(&mut self, idx: usize) {
        self.layers.remove(idx);
        if self.layers.is_empty() {
            self.layers.push(Arc::new(Layer::new("Layer 1")));
        }
    }

    pub fn move_layer(&mut self, from: usize, to: usize) {
        let l = self.layers.remove(from);
        self.layers.insert(to.min(self.layers.len()), l);
    }

    /// Splits layer `idx` at `frame`; the second half goes right above it.
    pub fn split_layer(&mut self, idx: usize, frame: u32) -> bool {
        match self.layer_mut(idx).split_at(frame) {
            Some(tail) => {
                self.layers.insert(idx + 1, Arc::new(tail));
                true
            }
            None => false,
        }
    }

    /// Flattens layer `idx` onto the one below, keeping every timing cut.
    pub fn merge_down(&mut self, idx: usize) -> bool {
        if idx == 0 || idx >= self.layers.len() {
            return false;
        }
        let top = self.layers.remove(idx);
        let low = self.layers[idx - 1].clone();
        let hold = top.post == Behavior::Hold && low.post == Behavior::Hold;
        // Without a common hold, loops have to be written out in full.
        let end = if hold { top.end().max(low.end()) } else { self.len().max(top.end()) };
        let start = top.start.min(low.start);
        let from = if top.pre == Behavior::None && low.pre == Behavior::None { start } else { 0 };
        let mut cache: HashMap<(Option<u64>, Option<u64>), Arc<Image>> = HashMap::new();
        let mut out: Vec<Instance> = Vec::new();
        let mut last = None;
        for f in from..end {
            let pair = (low.resolve(f), top.resolve(f));
            if last == Some(pair) {
                out.last_mut().unwrap().len += 1;
                continue;
            }
            last = Some(pair);
            let (a, b) = (pair.0.map(|i| &low.instances[i].image), pair.1.map(|i| &top.instances[i].image));
            let image = cache.entry((a.map(|i| i.rev()), b.map(|i| i.rev()))).or_insert_with(|| {
                render::merge(a.map(|i| (&**i, low.opacity)), b.map(|i| (&**i, top.opacity)), top.blend)
            });
            out.push(Instance::new(image.clone(), 1));
        }
        let merged = Layer {
            start: from,
            instances: out,
            opacity: 1.0,
            pre: Behavior::None,
            post: if hold { Behavior::Hold } else { Behavior::None },
            ..low.clone_meta()
        };
        self.layers[idx - 1] = Arc::new(merged);
        true
    }

    /// Cuts the whole shot at `frame` and returns the second half.
    pub fn split_at(&mut self, frame: u32) -> Option<Shot> {
        let len = self.len();
        if frame == 0 || frame >= len {
            return None;
        }
        let halves = |from: u32, to: u32| -> Vec<Arc<Layer>> {
            let part = |l: &Arc<Layer>| {
                // A single held drawing (a background) stays a held drawing.
                if l.instances.len() == 1 && l.post == Behavior::Hold && l.start <= from {
                    let mut l = l.duplicate();
                    l.set_exposure(0, l.end().min(to).saturating_sub(from));
                    l.start = 0;
                    return Some(Arc::new(l));
                }
                l.bake(from, to).map(Arc::new)
            };
            let v: Vec<_> = self.layers.iter().filter_map(part).collect();
            if v.is_empty() {
                vec![Arc::new(Layer::new("Layer 1"))]
            } else {
                v
            }
        };
        let (a, b) = (halves(0, frame), halves(frame, len));
        self.layers = a;
        self.marks = None;
        Some(Shot { id: new_id(), name: format!("{} (2)", self.name), layers: b, marks: None })
    }
}

#[derive(Clone, Debug)]
pub struct Project {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    /// Paper colour; `None` is transparent.
    pub background: Option<[u8; 3]>,
    /// Never empty.
    pub shots: Vec<Arc<Shot>>,
}

impl Project {
    pub const MAX_SIZE: u32 = 8192;

    pub fn new(name: impl Into<String>, width: u32, height: u32, fps: f32) -> Self {
        Project {
            name: name.into(),
            width: width.clamp(1, Self::MAX_SIZE),
            height: height.clamp(1, Self::MAX_SIZE),
            fps: fps.clamp(1.0, 240.0),
            background: Some([255; 3]),
            shots: vec![Arc::new(Shot::new("Shot 010"))],
        }
    }

    pub fn canvas(&self) -> crate::geom::IRect {
        crate::geom::IRect::from_size(self.width, self.height)
    }

    pub fn shot_mut(&mut self, idx: usize) -> &mut Shot {
        Arc::make_mut(&mut self.shots[idx])
    }

    /// Next name in the studio convention 010, 020, 030...
    pub fn free_shot_name(&self) -> String {
        (1..)
            .map(|i| format!("Shot {:03}", i * 10))
            .find(|n| self.shots.iter().all(|s| s.name != *n))
            .unwrap()
    }

    pub fn remove_shot(&mut self, idx: usize) {
        self.shots.remove(idx);
        if self.shots.is_empty() {
            self.shots.push(Arc::new(Shot::new("Shot 010")));
        }
    }

    pub fn move_shot(&mut self, from: usize, to: usize) {
        let s = self.shots.remove(from);
        self.shots.insert(to.min(self.shots.len()), s);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::geom::IRect;

    fn drawing(v: u8) -> Arc<Image> {
        Arc::new(Image::from_pixels(IRect::new(0, 0, 1, 1), &[[v, v, v, 255]]))
    }
    /// Layer whose drawings are numbered 1, 2, 3...
    fn layer(start: u32, lens: &[u32]) -> Layer {
        let v = lens.iter().enumerate().map(|(i, l)| Instance::new(drawing(i as u8 + 1), *l)).collect();
        Layer::with_instances("L", start, v)
    }
    /// What is on screen for frames `0..n`, 0 meaning nothing.
    fn sheet(l: &Layer, n: u32) -> Vec<u8> {
        (0..n).map(|f| l.resolve(f).map_or(0, |i| l.instances[i].image.get(0, 0)[0])).collect()
    }

    #[test]
    fn behaviours() {
        let mut l = layer(2, &[1, 2]);
        assert_eq!(sheet(&l, 8), [0, 0, 1, 2, 2, 0, 0, 0]);
        l.post = Behavior::Hold;
        l.pre = Behavior::Hold;
        assert_eq!(sheet(&l, 8), [1, 1, 1, 2, 2, 2, 2, 2]);
        l.post = Behavior::Repeat;
        l.pre = Behavior::Repeat;
        assert_eq!(sheet(&l, 9), [2, 2, 1, 2, 2, 1, 2, 2, 1]);
        let mut l = layer(0, &[1, 1, 1]);
        l.post = Behavior::PingPong;
        assert_eq!(sheet(&l, 9), [1, 2, 3, 2, 1, 2, 3, 2, 1]);
        let mut one = layer(1, &[1]);
        one.post = Behavior::PingPong;
        assert_eq!(sheet(&one, 4), [0, 1, 1, 1]);
    }

    #[test]
    fn new_drawing_in_every_position() {
        let mut l = layer(2, &[3]);
        assert_eq!(l.new_drawing(3), 3); // cuts the hold
        assert_eq!(sheet(&l, 6), [0, 0, 1, 0, 0, 0]);
        assert_eq!(l.instances.iter().map(|i| i.len).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(l.new_drawing(2), 3); // on a head: inserted after
        assert_eq!(l.len(), 4);
        assert_eq!(l.new_drawing(9), 9); // past the end: previous is held
        assert_eq!((l.end(), l.instances.len()), (10, 4));
        assert_eq!(l.new_drawing(0), 0); // before the start
        assert_eq!((l.start, l.instances[0].len), (0, 2));
    }

    #[test]
    fn split_instance_shares_the_drawing_but_edits_apart() {
        let mut l = layer(0, &[4]);
        assert!(!l.split_instance(0));
        assert!(l.split_instance(1));
        assert_eq!(sheet(&l, 4), [1, 1, 1, 1]);
        assert!(Arc::ptr_eq(&l.instances[0].image, &l.instances[1].image));
        l.instances[1].image = drawing(9);
        assert_eq!(sheet(&l, 4), [1, 9, 9, 9]);
    }

    #[test]
    fn split_layer_partitions_time() {
        let mut shot = Shot::new("s");
        shot.layers = vec![Arc::new(Layer { post: Behavior::Repeat, ..layer(1, &[2, 2]) })];
        assert!(!shot.clone().split_layer(0, 1));
        assert!(!shot.clone().split_layer(0, 5));
        assert!(shot.split_layer(0, 4));
        assert_eq!(sheet(&shot.layers[0], 6), [0, 1, 1, 2, 0, 0]);
        assert_eq!(shot.layers[1].start, 4);
        assert_eq!(shot.layers[1].post, Behavior::Repeat);
        assert_ne!(shot.layers[0].id, shot.layers[1].id);
    }

    #[test]
    fn exposure_edits() {
        let mut l = layer(0, &[2, 2, 2]);
        l.set_exposure(0, 4);
        assert_eq!(sheet(&l, 8), [1, 1, 1, 1, 2, 2, 3, 3]);
        l.move_cut(1, 2);
        assert_eq!(sheet(&l, 8), [1, 1, 2, 2, 2, 2, 3, 3]);
        l.move_cut(1, 100);
        assert_eq!(sheet(&l, 8), [1, 1, 1, 1, 1, 2, 3, 3]);
        l.move_cut(0, 3);
        assert_eq!(sheet(&l, 8), [0, 0, 0, 1, 1, 2, 3, 3]);
        l.erase_instance(1);
        assert_eq!(sheet(&l, 8), [0, 0, 0, 1, 1, 1, 3, 3]);
        l.remove_instance(0);
        assert_eq!(sheet(&l, 6), [0, 0, 0, 3, 3, 0]);
        l.set_all_exposures(1);
        assert_eq!(l.len(), 1);
        l.remove_instance(0);
        assert!(l.instances[0].image.is_blank());
    }

    #[test]
    fn heads() {
        let l = layer(1, &[2, 3]);
        assert_eq!((l.prev_head(0), l.prev_head(3), l.prev_head(4)), (None, Some(1), Some(3)));
        assert_eq!((l.next_head(0), l.next_head(1), l.next_head(3)), (Some(1), Some(3), None));
    }

    #[test]
    fn merge_down_keeps_every_cut() {
        let mut shot = Shot::new("s");
        shot.layers = vec![Arc::new(layer(0, &[4])), Arc::new(Layer { opacity: 1.0, ..layer(1, &[1, 1]) })];
        assert!(shot.merge_down(1));
        assert_eq!(shot.layers.len(), 1);
        assert_eq!(sheet(&shot.layers[0], 5), [1, 1, 2, 1, 0]);
        assert_eq!(shot.layers[0].instances.len(), 4);
        assert!(!shot.merge_down(0));
    }

    #[test]
    fn split_shot_keeps_the_picture() {
        let mut shot = Shot::new("s");
        let mut bg = layer(0, &[1]);
        bg.post = Behavior::Hold;
        let mut cycle = layer(0, &[1, 1]);
        cycle.post = Behavior::Repeat;
        shot.layers = vec![Arc::new(bg), Arc::new(cycle), Arc::new(layer(5, &[3]))];
        let before: Vec<_> = shot.layers.iter().map(|l| sheet(l, 8)).collect();
        let tail = shot.split_at(3).unwrap();
        assert_eq!(shot.layers.len(), 2, "a layer that starts later is dropped from the first half");
        assert_eq!(tail.len(), 5);
        for (i, b) in before.iter().enumerate() {
            assert_eq!(sheet(&tail.layers[i], 5), b[3..], "layer {i}");
            if i < 2 {
                assert_eq!(sheet(&shot.layers[i], 3), b[..3], "layer {i}");
            }
        }
        assert_eq!(tail.layers[0].post, Behavior::Hold);
        assert!(shot.split_at(0).is_none());
    }

    #[test]
    fn snapshots_are_independent() {
        let mut p = Project::new("p", 100, 100, 24.0);
        let snap = p.clone();
        p.shot_mut(0).layer_mut(0).name = "changed".into();
        assert_eq!(snap.shots[0].layers[0].name, "Layer 1");
        assert_eq!(p.free_shot_name(), "Shot 020");
    }
}

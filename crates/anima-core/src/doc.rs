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
use crate::camera::{self, Camera};
use crate::comp::Look;
use crate::film::Cut;
use crate::geom::IRect;
use crate::guide::Guide;
use crate::image::{Image, TILE};
use crate::motion::{self, Channel, Motion};
use crate::regions;
use crate::render;
use crate::sound::Sound;
use crate::timing::Timing;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::ops::Range;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::Arc;

/// Longest exposure and timeline position we accept.
pub const MAX_FRAME: u32 = 1_000_000;

/// A number that nothing else has.
pub fn new_id() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

/// A number that nothing else has in any project, not even one of somebody
/// else. It is kept in files. Never 0.
pub fn new_key() -> u64 {
    // Its keys are random, and different each time.
    use std::hash::BuildHasher;
    std::hash::RandomState::new().hash_one((std::process::id(), new_id())).max(1)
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

/// What a drawing is in the animation.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Mark {
    #[default]
    None,
    Key,
    Breakdown,
    Inbetween,
    /// Something to come back to.
    Fix,
}

/// Colour labels of layers, groups and clips, by their number.
pub const TAG_NAMES: [&str; 9] = ["None", "Red", "Orange", "Yellow", "Green", "Teal", "Blue", "Violet", "Pink"];

impl Mark {
    pub const ALL: [Mark; 5] = [Mark::None, Mark::Key, Mark::Breakdown, Mark::Inbetween, Mark::Fix];
    pub fn label(self) -> &'static str {
        match self {
            Mark::None => "No mark",
            Mark::Key => "Key",
            Mark::Breakdown => "Breakdown",
            Mark::Inbetween => "In-between",
            Mark::Fix => "To fix",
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
    pub mark: Mark,
}

impl Instance {
    pub fn new(image: Arc<Image>, len: u32) -> Self {
        Self { id: new_id(), image, len: len.clamp(1, MAX_FRAME), mark: Mark::None }
    }
    /// The same drawing with an id of its own.
    pub fn copy(&self) -> Self {
        Self { id: new_id(), ..self.clone() }
    }
    pub fn blank(len: u32) -> Self {
        Self::new(Arc::new(Image::new()), len)
    }
}

/// Makes a layer colour in the areas between the lines of other layers. Its
/// own drawings are then rough strokes that say which colour goes where.
#[derive(Clone, Debug, PartialEq)]
pub struct Coloring {
    /// Ids of the layers with the lines. A folder stands for all it contains.
    pub lines: Vec<u64>,
    /// Openings in the lines up to this many pixels wide count as closed.
    pub gaps: u32,
    /// How opaque a line has to be to hold back colour, 0..=1.
    pub threshold: f32,
}

impl Coloring {
    pub fn new(lines: Vec<u64>) -> Self {
        Coloring { lines, gaps: 6, threshold: 0.35 }
    }
}

/// Layers that belong together across shots, such as all backgrounds. Looks
/// can treat each group on its own, and the camera can move past them at
/// different speeds.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: u64,
    pub name: String,
    /// Index into the UI's label colours.
    pub tag: u8,
    /// How much it moves with the camera: 1 fully, less is further away.
    pub depth: f32,
}

impl Group {
    pub const MAX_DEPTH: f32 = 4.0;
    pub fn new(name: impl Into<String>, tag: u8) -> Self {
        Group { id: new_id(), name: name.into(), tag, depth: 1.0 }
    }
    /// Those a project starts with.
    pub fn usual() -> Vec<Group> {
        [("BG", 6), ("Mid", 5), ("FG", 2), ("Character", 8)].map(|(n, t)| Group::new(n, t)).into()
    }
    /// The same but for the id.
    pub fn same_as(&self, o: &Group) -> bool {
        (&self.name, self.tag, self.depth) == (&o.name, o.tag, o.depth)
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
    /// Show this layer's neighbours on the light table (onion skin) even when
    /// another layer is being drawn on.
    pub light_table: bool,
    /// Index into the UI's label colours.
    pub tag: u8,
    /// Shown only where the layer below it has paint.
    pub clip: bool,
    /// How many folders this layer is inside of.
    pub depth: u8,
    /// A folder holds the layers right below it that are one deeper. Its own
    /// drawing is unused.
    pub folder: bool,
    /// Whether the timeline shows the folder's contents.
    pub open: bool,
    /// Set on layers that colour in the lines of others.
    pub coloring: Option<Coloring>,
    /// Id of the [`Group`] it was put into. See [`Shot::group_of`].
    pub group: Option<u64>,
    pub timing: Timing,
    /// Where it goes over time, counted in frames of the shot.
    pub motion: Motion,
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
            light_table: false,
            tag: 0,
            clip: false,
            depth: 0,
            folder: false,
            open: true,
            coloring: None,
            group: None,
            timing: Timing::Free,
            motion: Motion::default(),
        }
    }

    pub fn folder(name: impl Into<String>) -> Self {
        Layer { folder: true, blend: BlendMode::PassThrough, ..Self::new(name) }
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

    /// Leaves one drawing, for all of a shot of so many frames, and for what is
    /// added to it later.
    pub fn hold_throughout(&mut self, len: u32) {
        self.start = 0;
        self.instances.truncate(1);
        self.set_exposure(0, len);
        self.post = Behavior::Hold;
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
                    let mark = if self.is_head_repeat(f) { self.instances[i].mark } else { Mark::None };
                    out.push(Instance { mark, ..Instance::new(self.instances[i].image.clone(), 1) });
                }
                None => {}
            }
            last = now;
        }
        let mut l = Layer { id: new_id(), start: start?, instances: out, ..self.clone_meta() };
        l.pre = Behavior::None;
        l.post = Behavior::None;
        l.motion.shift(-(from as i32));
        Some(l)
    }

    /// True when `frame` starts an instance inside the layer's own range.
    fn is_head_repeat(&self, frame: u32) -> bool {
        matches!(self.locate(frame), Some((_, 0)))
    }
}

/// Copies of layers that belong together.
pub(crate) fn duplicate_layers(layers: &[Arc<Layer>]) -> Vec<Layer> {
    let mut out: Vec<Layer> = layers.iter().map(|l| l.duplicate()).collect();
    let ids = layers.iter().zip(&out).map(|(a, b)| (a.id, b.id)).collect();
    out.iter_mut().for_each(|l| relink(l, &ids));
    out
}

/// Points a layer at the copies of the lines it colours in, or of the layer it
/// follows, where there are any.
fn relink(l: &mut Layer, ids: &HashMap<u64, u64>) {
    if let Timing::Follows(id) = &mut l.timing {
        *id = ids.get(id).copied().unwrap_or(*id);
    }
    if let Some(c) = &mut l.coloring {
        c.lines.iter_mut().for_each(|id| *id = ids.get(id).copied().unwrap_or(*id));
    }
}

#[derive(Clone, Debug)]
pub struct Shot {
    pub id: u64,
    /// What it is known by in other projects that show it, whatever happens to
    /// its name and its place. See [`new_key`].
    pub key: u64,
    pub name: String,
    /// Bottom to top, with at least one paint layer. A folder comes right
    /// after (above) its contents.
    pub layers: Vec<Arc<Layer>>,
    /// Mark in / mark out, inclusive.
    pub marks: Option<(u32, u32)>,
    /// Sounds that belong to this shot. Frame 0 is its first frame.
    pub sounds: Vec<Sound>,
    pub camera: Camera,
    /// Id of the [`Look`] in the project that finishes this shot.
    pub look: Option<u64>,
    /// What there is to draw along. It is never part of the picture.
    pub guide: Option<Guide>,
    /// Id of the scene that it was drawn for, in a film that is linked to it.
    /// See [`crate::film::parcel`].
    pub home: Option<u64>,
}

impl Shot {
    pub fn new(name: impl Into<String>) -> Self {
        let layers = vec![Arc::new(Layer::new("Layer 1"))];
        Shot {
            id: new_id(),
            key: new_key(),
            name: name.into(),
            layers,
            marks: None,
            sounds: Vec::new(),
            camera: Camera::default(),
            look: None,
            guide: None,
            home: None,
        }
    }

    pub fn duplicate(&self) -> Shot {
        let layers = duplicate_layers(&self.layers).into_iter().map(Arc::new).collect();
        let sounds = self.sounds.iter().map(Sound::copy).collect();
        Shot { id: new_id(), key: new_key(), layers, sounds, ..self.clone() }
    }

    /// Frames from 0 to the end of the longest layer, or to a later mark out.
    pub fn len(&self) -> u32 {
        let marked = self.marks.map_or(1, |m| m.1 + 1);
        self.layers.iter().map(|l| l.end()).max().unwrap_or(1).max(marked)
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

    /// The layer itself, or a folder with everything inside it.
    pub fn span(&self, idx: usize) -> Range<usize> {
        let l = &self.layers[idx];
        let mut start = idx;
        while l.folder && start > 0 && self.layers[start - 1].depth > l.depth {
            start -= 1;
        }
        start..idx + 1
    }

    /// The folder a layer is in.
    pub fn parent(&self, idx: usize) -> Option<usize> {
        let depth = self.layers[idx].depth;
        (idx + 1..self.layers.len()).find(|i| self.layers[*i].depth < depth)
    }

    /// The layer that layer `idx` is clipped to, if there is one.
    pub fn clip_base(&self, idx: usize) -> Option<usize> {
        let mut at = idx;
        while self.layers[at].clip {
            let below = self.span(at).start.checked_sub(1)?;
            if self.layers[below].depth != self.layers[idx].depth {
                return None;
            }
            at = below;
        }
        (at != idx).then_some(at)
    }

    /// The group a layer counts for: its own or that of the folder it is in.
    /// A clipped layer goes with the one it is clipped to.
    pub fn group_of(&self, idx: usize) -> Option<u64> {
        let idx = self.clip_base(idx).unwrap_or(idx);
        self.layers[idx].group.or_else(|| self.group_of(self.parent(idx)?))
    }

    /// Visible, taking the folders around it into account.
    pub fn shown(&self, idx: usize) -> bool {
        self.layers[idx].visible && self.parent(idx).is_none_or(|p| self.shown(p))
    }

    /// Not hidden inside a closed folder.
    pub fn unfolded(&self, idx: usize) -> bool {
        self.parent(idx).is_none_or(|p| self.layers[p].open && self.unfolded(p))
    }

    /// Replaces the whole stack, repairing it if needed.
    pub fn set_layers(&mut self, mut layers: Vec<Arc<Layer>>) {
        if layers.iter().all(|l| l.folder) {
            layers.insert(0, Arc::new(Layer::new("Layer 1")));
        }
        self.layers = layers;
        self.fix_depths();
    }

    /// Makes nesting consistent after layers were added, moved or removed.
    pub(crate) fn fix_depths(&mut self) {
        let mut max = 0;
        for l in self.layers.iter_mut().rev() {
            if l.depth > max {
                Arc::make_mut(l).depth = max;
            }
            max = l.depth + l.folder as u8;
        }
    }

    /// Inserts a stack of layers (bottom to top) above `idx` the way
    /// [`insert_above`](Self::insert_above) does. Returns the topmost one.
    pub fn insert_stack(&mut self, idx: usize, stack: Vec<Layer>) -> usize {
        let l = &self.layers[idx];
        let inside = l.folder && l.open;
        let depth = l.depth + inside as u8;
        let at = if inside { idx } else { idx + 1 };
        let n = stack.len();
        self.layers.splice(
            at..at,
            stack.into_iter().map(|mut l| {
                l.depth = l.depth.saturating_add(depth);
                Arc::new(l)
            }),
        );
        self.fix_depths();
        (at + n).saturating_sub(1)
    }

    /// Inserts above `idx`, in the same folder. Into the folder if `idx` is an
    /// open one.
    pub fn insert_above(&mut self, idx: usize, mut layer: Layer) -> usize {
        let l = &self.layers[idx];
        let inside = l.folder && l.open;
        layer.depth = l.depth + inside as u8;
        let at = if inside { idx } else { idx + 1 };
        self.layers.insert(at, Arc::new(layer));
        at
    }

    /// Copies a layer, or a folder with its contents, right above itself.
    pub fn duplicate_layer(&mut self, idx: usize) -> usize {
        self.duplicate_layers(&[idx])[0]
    }

    /// Removes a layer, or a folder with its contents.
    pub fn remove_layer(&mut self, idx: usize) {
        self.remove_layers(&[idx]);
    }

    /// Depths a layer dropped into gap `gap` (0 = under everything) may have.
    pub fn gap_depths(&self, gap: usize) -> (u8, u8) {
        let max = self.layers.get(gap).map_or(0, |l| l.depth + l.folder as u8);
        let min = gap.checked_sub(1).map_or(0, |i| self.layers[i].depth);
        (min.min(max), max)
    }

    /// Moves a layer or folder into the gap below layer `gap` and returns its
    /// new index.
    pub fn move_layer(&mut self, from: usize, gap: usize, depth: u8) -> usize {
        self.move_layers(&[from], gap, depth)[0]
    }

    /// Puts a layer into a folder of its own. Returns the folder's index.
    pub fn group(&mut self, idx: usize, name: impl Into<String>) -> usize {
        self.group_layers(&[idx], name)
    }

    /// Dissolves a folder, keeping its contents.
    pub fn ungroup(&mut self, idx: usize) -> bool {
        if !self.layers[idx].folder {
            return false;
        }
        let span = self.span(idx);
        self.layers[span.start..idx].iter_mut().for_each(|l| Arc::make_mut(l).depth -= 1);
        self.layers.remove(idx);
        true
    }

    /// Splits layer `idx` at `frame`, and with it those that follow it. The
    /// second half goes right above it. Returns its place.
    pub fn split_layer(&mut self, idx: usize, frame: u32) -> Option<usize> {
        if self.layers[idx].folder {
            return None;
        }
        let tail = self.layer_mut(idx).split_at(frame)?;
        // What coloured the whole layer now colours both halves.
        let (id, new) = (self.layers[idx].id, tail.id);
        for l in &mut self.layers {
            if l.coloring.as_ref().is_some_and(|c| c.lines.contains(&id)) {
                Arc::make_mut(l).coloring.as_mut().unwrap().lines.push(new);
            }
        }
        self.layers.insert(idx + 1, Arc::new(tail));
        let followers: Vec<u64> =
            self.layers.iter().filter(|l| l.timing == Timing::Follows(id)).map(|l| l.id).collect();
        for f in followers {
            if let Some(half) = self.find(f).and_then(|i| self.split_layer(i, frame)) {
                self.layer_mut(half).timing = Timing::Follows(new);
            }
        }
        self.find(new)
    }

    /// Adds a layer that colours in the lines of layer `idx`, right below it.
    /// Its one drawing is held as long as there are lines.
    pub fn insert_coloring(&mut self, idx: usize, name: impl Into<String>) -> usize {
        let l = &self.layers[idx];
        let inside = self.span(idx).start..idx + 1;
        let (a, b) = inside
            .filter(|i| !self.layers[*i].folder)
            .fold((u32::MAX, 1), |r, i| (r.0.min(self.layers[i].start), r.1.max(self.layers[i].end())));
        let mut new = Layer::with_instances(name, a.min(b - 1), vec![Instance::blank(b - a.min(b - 1))]);
        (new.pre, new.post) = (Behavior::Hold, Behavior::Hold);
        new.coloring = Some(Coloring::new(vec![l.id]));
        new.depth = l.depth;
        let at = self.span(idx).start;
        self.layers.insert(at, Arc::new(new));
        self.fix_depths();
        at
    }

    /// Turns a layer that colours in lines into one with ordinary drawings, cut
    /// wherever the lines change.
    pub fn bake_coloring(&mut self, idx: usize, canvas: IRect) -> bool {
        if self.layers[idx].coloring.is_none() {
            return false;
        }
        let l = self.layers[idx].clone();
        let sources = regions::sources(&self.layers, idx);
        let end = sources.iter().map(|i| self.layers[*i].end()).max().unwrap_or(0).max(l.end()).max(self.len());
        let look = |f: u32| -> (Option<usize>, Vec<Option<usize>>) {
            (l.resolve(f), sources.iter().map(|i| self.layers[*i].resolve(f)).collect())
        };
        let mut cuts: Vec<(u32, u32)> = Vec::new();
        let mut last = None;
        for f in 0..end {
            let now = look(f);
            match cuts.last_mut() {
                Some(c) if last.as_ref() == Some(&now) => c.1 += 1,
                _ => cuts.push((f, 1)),
            }
            last = Some(now);
        }
        let images = cuts.iter().map(|(f, _)| regions::colored(&self.layers, idx, *f, canvas));
        let mut instances: Vec<Instance> =
            images.zip(&cuts).map(|(i, (_, n))| Instance::new(i.unwrap_or_default(), *n)).collect();
        let blank = instances.iter().take_while(|i| i.image.is_blank()).count().min(instances.len() - 1);
        let start = instances.drain(..blank).map(|i| i.len).sum();
        while instances.len() > 1 && instances.last().is_some_and(|i| i.image.is_blank()) {
            instances.pop();
        }
        let baked = Layer {
            start,
            instances,
            coloring: None,
            pre: Behavior::None,
            post: Behavior::None,
            // It went where the lines go.
            motion: motion::of(&self.layers, idx).clone(),
            ..(*l).clone()
        };
        self.layers[idx] = Arc::new(baked);
        true
    }

    /// Flattens layer `idx` onto the one below, keeping every timing cut.
    /// False when there is no paint layer next to it to merge with.
    pub fn merge_down(&mut self, idx: usize, canvas: IRect) -> bool {
        if idx == 0 || idx >= self.layers.len() {
            return false;
        }
        let (low, top) = (&self.layers[idx - 1], &self.layers[idx]);
        if low.folder || top.folder || low.depth != top.depth || (low.clip && !top.clip) {
            return false;
        }
        self.bake_coloring(idx, canvas);
        self.bake_coloring(idx - 1, canvas);
        let (low, top) = (&self.layers[idx - 1], &self.layers[idx]);
        let mut pair = [(**low).clone(), (**top).clone()];
        pair[0].blend = BlendMode::Normal;
        pair[0].clip = false;
        pair.iter_mut().for_each(|l| l.visible = true);
        let flat = self.flatten(&pair.map(Arc::new), canvas, true);
        let merged = Layer {
            motion: flat.motion,
            opacity: 1.0,
            start: flat.start,
            instances: flat.instances,
            pre: flat.pre,
            post: flat.post,
            timing: Timing::Free,
            ..low.clone_meta()
        };
        self.layers[idx - 1] = Arc::new(merged);
        let gone = self.layers.remove(idx).id;
        self.replace_lines(&[gone], self.layers[idx - 1].id);
        true
    }

    /// Replaces a folder by a single layer that looks the same.
    pub fn flatten_folder(&mut self, idx: usize, canvas: IRect) -> bool {
        if !self.layers[idx].folder {
            return false;
        }
        let span = self.span(idx);
        span.clone().for_each(|i| {
            self.bake_coloring(i, canvas);
        });
        let folder = self.layers[idx].clone();
        let alone = folder.motion.is_still();
        let flat = self.flatten(&self.layers[span.start..idx], canvas, alone);
        let merged = Layer {
            motion: if alone { flat.motion } else { folder.motion.clone() },
            folder: false,
            blend: if folder.blend == BlendMode::PassThrough { BlendMode::Normal } else { folder.blend },
            start: flat.start,
            instances: flat.instances,
            pre: flat.pre,
            post: flat.post,
            timing: Timing::Free,
            ..folder.clone_meta()
        };
        self.layers.splice(span, [Arc::new(merged)]);
        true
    }

    /// A layer showing what `parts` show together, with a cut wherever any of
    /// them has one or moves. If all of them move alike, the new layer can do
    /// that instead, unless `keep` is false.
    fn flatten(&self, parts: &[Arc<Layer>], canvas: IRect, keep: bool) -> Layer {
        let mut parts = parts.to_vec();
        let paint = |l: &&Arc<Layer>| !l.folder;
        let mut common = parts.iter().find(paint).map(|l| l.motion.clone()).unwrap_or_default();
        let alike = |l: &Arc<Layer>| if l.folder { l.motion.is_still() } else { l.motion == common };
        // Fading each is not the same as fading all together.
        if keep && common.without_place().is_still() && parts.iter().all(alike) {
            parts.iter_mut().for_each(|l| Arc::make_mut(l).motion = Motion::default());
        } else {
            common = Motion::default();
        }
        let paint: Vec<&Arc<Layer>> = parts.iter().filter(paint).collect();
        let moving = parts.iter().any(|l| l.motion.changes());
        let hold = paint.iter().all(|l| l.post == Behavior::Hold);
        // Without a common hold, loops have to be written out in full.
        let own = paint.iter().map(|l| l.end()).max().unwrap_or(1);
        let ends = paint.iter().all(|l| l.post == Behavior::None);
        let end = if ends || (hold && !moving) { own } else { own.max(self.len()) };
        let from = if paint.iter().all(|l| l.pre == Behavior::None) {
            paint.iter().map(|l| l.start).min().unwrap_or(0)
        } else {
            0
        };
        let area = sheet_around(canvas);
        let mut cache: HashMap<(Vec<Option<u64>>, Vec<[u32; 6]>), Arc<Image>> = HashMap::new();
        let mut out: Vec<Instance> = Vec::new();
        let mut last = None;
        for f in from..end {
            let poses: Vec<[u32; 6]> = match moving {
                true => parts.iter().map(|l| Channel::ALL.map(|c| l.motion.curve(c).at(f as f32).to_bits())).collect(),
                false => Vec::new(),
            };
            let now: Vec<Option<usize>> = paint.iter().map(|l| l.resolve(f)).collect();
            let now = (now, poses);
            if last.as_ref() == Some(&now) {
                out.last_mut().unwrap().len += 1;
                continue;
            }
            let revs = now.0.iter().zip(&paint).map(|(i, l)| i.map(|i| l.instances[i].image.rev())).collect();
            let key = (revs, now.1.clone());
            last = Some(now);
            let draw = || Arc::new(render::flatten_image(&render::steps(&parts, f, &[], &|_| None), area));
            out.push(Instance::new(cache.entry(key).or_insert_with(draw).clone(), 1));
        }
        if out.is_empty() {
            out.push(Instance::blank(1));
        }
        let mut l = Layer::with_instances("", from, out);
        l.post = if hold { Behavior::Hold } else { Behavior::None };
        l.motion = common;
        l
    }

    /// Cuts the whole shot at `frame` and returns the second half.
    pub fn split_at(&mut self, frame: u32) -> Option<Shot> {
        let len = self.len();
        if frame == 0 || frame >= len {
            return None;
        }
        let halves = |from: u32, to: u32| -> Vec<Arc<Layer>> {
            // Others may be clipped to it even where it shows nothing.
            let holds = |i: usize| {
                let next = self.layers[i + 1..].iter().find(|o| o.depth <= self.layers[i].depth);
                next.is_some_and(|o| o.clip && o.depth == self.layers[i].depth)
            };
            let part = |(i, l): (usize, &Arc<Layer>)| {
                if l.folder {
                    let mut l = l.duplicate();
                    l.motion.shift(-(from as i32));
                    return Some(Arc::new(l));
                }
                // A single held drawing (a background) stays a held drawing.
                if l.instances.len() == 1 && l.post == Behavior::Hold && l.start <= from {
                    let mut l = l.duplicate();
                    l.set_exposure(0, l.end().min(to).saturating_sub(from));
                    l.start = 0;
                    l.motion.shift(-(from as i32));
                    return Some(Arc::new(l));
                }
                let baked = l.bake(from, to).or_else(|| {
                    let empty =
                        || Layer { id: new_id(), start: 0, instances: vec![Instance::blank(1)], ..l.clone_meta() };
                    holds(i).then(empty)
                });
                baked.map(Arc::new)
            };
            let made: Vec<_> = self.layers.iter().enumerate().map(part).collect();
            let ids = self.layers.iter().zip(&made).filter_map(|(o, n)| Some((o.id, n.as_ref()?.id))).collect();
            let mut v: Vec<_> = made.into_iter().flatten().collect();
            v.iter_mut().for_each(|l| relink(Arc::make_mut(l), &ids));
            if v.iter().all(|l| l.folder) {
                vec![Arc::new(Layer::new("Layer 1"))]
            } else {
                v
            }
        };
        let (a, b) = (halves(0, frame), halves(frame, len));
        // Sounds carry on where they were; the first half just ends earlier.
        let sounds = self.sounds.iter().map(|s| Sound { start: s.start - frame as i64, ..s.copy() }).collect();
        self.layers = a;
        self.last_for(frame);
        // Both halves keep all keys, so that a move that is cut goes on as if
        // it was not.
        let mut camera = self.camera.clone();
        camera.shift(-(frame as i32));
        let mut tail = Shot {
            id: new_id(),
            key: new_key(),
            name: self.name.clone(),
            layers: b,
            marks: None,
            sounds,
            camera,
            look: self.look,
            guide: self.guide,
            home: self.home,
        };
        tail.last_for(len - frame);
        Some(tail)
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
    /// Sounds that run on across shots. Frame 0 is the first one that plays.
    pub sounds: Vec<Sound>,
    pub groups: Vec<Group>,
    pub looks: Vec<Arc<Look>>,
    /// The look that goes on top of every shot, whatever its own is.
    pub film_look: Option<u64>,
    /// Set-ups of nodes that looks can use, by any name.
    pub node_groups: Vec<Arc<Look>>,
    /// Versions of the film. None as long as it is just all shots in a row.
    pub cuts: Vec<Arc<Cut>>,
    /// The version that is being worked on.
    pub cut: usize,
    /// Files that were imported for the film.
    pub media: Vec<crate::film::Source>,
    /// What there is to say about shots, those of scenes included.
    pub notes: Vec<Arc<crate::film::Note>>,
    /// What was said to letters from films that show this project.
    pub answers: Vec<crate::film::Answer>,
    /// Scenes know a film by this, whatever its file is called. See
    /// [`crate::film::letter::film_key`].
    pub film_key: u64,
}

/// Longest side of the largest sheet that can be shown.
static LARGEST: AtomicI32 = AtomicI32::new(Project::MAX_SIZE as i32);

/// Allows for more paper around large canvases, where the graphics card can
/// show it.
pub fn set_largest_sheet(side: u32) {
    LARGEST.store((side as i32).max(Project::MAX_SIZE as i32), Ordering::Relaxed);
}

/// As much as can be painted on around a canvas.
fn sheet_around(canvas: IRect) -> IRect {
    let large = LARGEST.load(Ordering::Relaxed);
    let more = |v: i32| {
        // In 4K there is as much room for a pan as in HD.
        let all = (v / 15 * 64).clamp(Project::MAX_SIZE as i32, large);
        let v = (all - v).max(0) / 2;
        v - v % TILE
    };
    let (x, y) = (more(canvas.width()), more(canvas.height()));
    IRect::new(canvas.x0 - x, canvas.y0 - y, canvas.x1 + x, canvas.y1 + y)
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
            sounds: Vec::new(),
            groups: Group::usual(),
            looks: Vec::new(),
            film_look: None,
            node_groups: Vec::new(),
            cuts: Vec::new(),
            cut: 0,
            media: Vec::new(),
            notes: Vec::new(),
            answers: Vec::new(),
            film_key: 0,
        }
    }

    pub fn canvas(&self) -> IRect {
        IRect::from_size(self.width, self.height)
    }

    /// The area that can be painted on: past the canvas on every side, as far
    /// as graphics memory allows.
    pub fn sheet(&self) -> IRect {
        sheet_around(self.canvas())
    }

    /// The canvas and everything else the camera of a shot sees. Filling an
    /// area and colouring in lines end here.
    pub fn stage(&self, shot: &Shot) -> IRect {
        if shot.camera.is_untouched() {
            return self.canvas();
        }
        self.canvas().union(&self.seen_in(shot).inflate(2)).intersect(&self.sheet())
    }

    /// The same without the little more that hides seams.
    pub fn seen(&self, shot: &Shot) -> IRect {
        if shot.camera.is_untouched() {
            return self.canvas();
        }
        self.canvas().union(&self.seen_in(shot)).intersect(&self.sheet())
    }

    fn seen_in(&self, shot: &Shot) -> IRect {
        camera::seen(&shot.camera, self.canvas(), 0..shot.len(), &self.depths(shot))
    }

    /// The depths the groups of a shot have, other than the usual one.
    fn depths(&self, shot: &Shot) -> Vec<f32> {
        let used: Vec<u64> = shot.layers.iter().filter_map(|l| l.group).collect();
        self.groups.iter().filter(|g| g.depth != 1.0 && used.contains(&g.id)).map(|g| g.depth).collect()
    }

    pub fn group(&self, id: u64) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }
    /// Takes a group out of the project and all layers out of the group.
    pub fn remove_group(&mut self, id: u64) {
        self.groups.retain(|g| g.id != id);
        for s in self.shots.iter_mut().filter(|s| s.layers.iter().any(|l| l.group == Some(id))) {
            for l in Arc::make_mut(s).layers.iter_mut().filter(|l| l.group == Some(id)) {
                Arc::make_mut(l).group = None;
            }
        }
    }

    pub fn look(&self, id: u64) -> Option<&Arc<Look>> {
        self.looks.iter().find(|l| l.id == id)
    }
    /// The look a shot uses.
    pub fn look_of(&self, shot: &Shot) -> Option<&Arc<Look>> {
        self.look(shot.look?)
    }
    /// The look of the whole film.
    pub fn look_of_film(&self) -> Option<&Arc<Look>> {
        self.look(self.film_look?)
    }
    pub fn look_mut(&mut self, id: u64) -> Option<&mut Look> {
        self.looks.iter_mut().find(|l| l.id == id).map(Arc::make_mut)
    }
    /// Name for a new look that is not in use yet.
    pub fn free_look_name(&self, stem: &str) -> String {
        let free = |n: &String| self.looks.iter().all(|l| l.name != *n);
        std::iter::once(stem.to_owned()).chain((2..).map(|i| format!("{stem} {i}"))).find(free).unwrap()
    }
    pub fn remove_look(&mut self, id: u64) {
        self.looks.retain(|l| l.id != id);
        for s in self.shots.iter_mut().filter(|s| s.look == Some(id)) {
            Arc::make_mut(s).look = None;
        }
        self.film_look = self.film_look.filter(|l| *l != id);
    }

    /// The project frame a shot starts at, when everything is played in order.
    pub fn shot_start(&self, idx: usize) -> u32 {
        self.shots[..idx].iter().map(|s| s.range().len() as u32).sum()
    }

    pub fn shot_mut(&mut self, idx: usize) -> &mut Shot {
        Arc::make_mut(&mut self.shots[idx])
    }

    /// Cuts a shot in two. Keys of its look stay where they are on screen,
    /// which takes a look of its own for the second half.
    pub fn split_shot(&mut self, idx: usize, frame: u32) -> bool {
        let Some(mut tail) = self.shot_mut(idx).split_at(frame) else { return false };
        if let Some(look) = self.look_of(&tail).filter(|l| self.has_look_keys(l)).cloned() {
            let own = self.shifted_look(&look, self.free_look_name(&look.name), -(frame as i32));
            tail.look = Some(own.id);
            self.looks.push(Arc::new(own));
        }
        for cut in &mut self.cuts {
            Arc::make_mut(cut).shot_was_split(self.shots[idx].id, frame, tail.id);
        }
        if let Some(name) = self.number_like(&tail.name, idx + 1) {
            tail.name = name;
        } else {
            tail.name += " (2)";
        }
        let key = self.shots[idx].key;
        for n in &mut self.notes {
            if n.scene.is_none() && n.shot.key == key && n.frame >= frame {
                let n = Arc::make_mut(n);
                n.frame -= frame;
                n.shot = crate::film::Which { key: tail.key, nth: 0, name: tail.name.clone() };
            }
        }
        self.shots.insert(idx + 1, Arc::new(tail));
        true
    }

    /// Next name in the studio convention 010, 020, 030...
    pub fn free_shot_name(&self) -> String {
        (1..).map(|i| format!("Shot {:03}", i * 10)).find(|n| self.shots.iter().all(|s| s.name != *n)).unwrap()
    }

    /// Changes the picture size, keeping the drawings centred.
    pub fn resize_canvas(&mut self, w: u32, h: u32) {
        let (dx, dy) = ((w as i32 - self.width as i32) / 2, (h as i32 - self.height as i32) / 2);
        (self.width, self.height) = (w, h);
        if (dx, dy) == (0, 0) {
            return;
        }
        let mut done: HashMap<u64, Arc<Image>> = Default::default();
        for s in 0..self.shots.len() {
            let shot = self.shot_mut(s);
            if let Some(g) = &mut shot.guide {
                g.move_by(dx as f32, dy as f32);
            }
            for l in 0..shot.layers.len() {
                shot.layer_mut(l).motion.move_paper(dx, dy);
                for inst in &mut shot.layer_mut(l).instances {
                    let moved = done.entry(inst.image.rev()).or_insert_with(|| Arc::new(inst.image.translated(dx, dy)));
                    inst.image = moved.clone();
                }
            }
        }
    }

    pub fn remove_shot(&mut self, idx: usize) {
        let gone = self.shots.remove(idx).id;
        self.cuts.iter_mut().for_each(|c| Arc::make_mut(c).forget_shot(gone));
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
    const CANVAS: IRect = IRect { x0: 0, y0: 0, x1: 8, y1: 8 };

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
    fn a_look_with_keys_is_split_with_its_shot() {
        use crate::comp::{Kind, Node, Value};
        let mut p = Project::new("p", 8, 8, 24.0);
        p.shot_mut(0).layers = vec![Arc::new(layer(0, &[4, 4, 4]))];
        let mut look = Look::new("Look");
        let blur = look.add(Node::new(Kind::Blur, [0.0; 2]));
        p.shot_mut(0).look = Some(look.id);
        p.looks.push(Arc::new(look));
        let mut plain = p.clone();
        assert!(plain.split_shot(0, 5) && !plain.clone().split_shot(0, 0));
        assert_eq!((plain.looks.len(), plain.shots[0].look), (1, plain.shots[1].look), "both share it");

        let n = p.looks[0].id;
        let n = p.look_mut(n).unwrap().node_mut(blur).unwrap();
        let i = n.kind.spec().params.iter().position(|p| p.key == "size").unwrap();
        let Value::Number(k) = &mut n.values[i] else { panic!() };
        k.add_key(0, 0.0);
        k.add_key(10, 100.0);
        assert!(p.split_shot(0, 5));
        assert_ne!(p.shots[0].look, p.shots[1].look);
        let sizes = p.look_of(&p.shots[1]).unwrap().key_frames(&[]);
        assert_eq!((sizes, p.looks[0].key_frames(&[])), (vec![-5, 5], vec![0, 10]));
        assert_eq!(p.looks[1].name, "Look 2");
    }

    #[test]
    fn stacks_keep_their_folders() {
        let mut s = Shot::new("s");
        s.group(0, "Folder");
        let inner = Layer { depth: 1, ..Layer::new("in") };
        let at = s.insert_stack(1, vec![Layer::new("low"), inner, Layer::folder("f")]);
        let got: Vec<_> = s.layers.iter().map(|l| (l.name.as_str(), l.depth)).collect();
        assert_eq!(got, [("Layer 1", 1), ("low", 1), ("in", 2), ("f", 1), ("Folder", 0)]);
        assert_eq!(at, 3);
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
        assert!(shot.clone().split_layer(0, 1).is_none());
        assert!(shot.clone().split_layer(0, 5).is_none());
        assert_eq!(shot.split_layer(0, 4), Some(1));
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
    fn marks_stay_with_their_drawing() {
        let mut l = layer(0, &[4, 1]);
        l.instances[0].mark = Mark::Key;
        assert!(l.split_instance(2));
        let marks = |l: &Layer| l.instances.iter().map(|i| i.mark).collect::<Vec<_>>();
        assert_eq!(marks(&l), [Mark::Key, Mark::None, Mark::None]);
        l.duplicate_instance(0);
        assert_eq!(marks(&l)[..2], [Mark::Key, Mark::None]);
        assert_eq!(marks(&l.duplicate()), marks(&l));
        assert_eq!(marks(&l.bake(0, 7).unwrap()), marks(&l));
        assert_eq!(marks(&l.bake(1, 7).unwrap())[0], Mark::None, "cut off before its head");
    }

    #[test]
    fn colouring_follows_copied_and_split_lines() {
        let mut s = Shot::new("s");
        s.layers = vec![Arc::new(layer(2, &[2, 2]))];
        assert_eq!(s.insert_coloring(0, "Colour"), 0);
        assert_eq!((s.layers[0].start, s.layers[0].len()), (2, 4));
        let lines = |s: &Shot| s.layers[0].coloring.as_ref().unwrap().lines.clone();
        assert_eq!(lines(&s), [s.layers[1].id]);
        let copy = s.duplicate();
        assert_eq!(lines(&copy), [copy.layers[1].id]);
        assert_eq!(s.split_layer(1, 4), Some(2));
        assert_eq!(lines(&s), [s.layers[1].id, s.layers[2].id]);
        let mut first = copy.clone();
        let second = first.split_at(4).unwrap();
        assert_eq!(lines(&second), [second.layers[1].id]);
        assert_eq!(lines(&first), [first.layers[1].id]);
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
        assert!(shot.merge_down(1, CANVAS));
        assert_eq!(shot.layers.len(), 1);
        assert_eq!(sheet(&shot.layers[0], 5), [1, 1, 2, 1, 0]);
        assert_eq!(shot.layers[0].instances.len(), 4);
        assert!(!shot.merge_down(0, CANVAS));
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

    /// `(a b)c` notation: a and b are inside folder c, listed bottom to top.
    fn tree(s: &Shot) -> String {
        s.layers.iter().map(|l| format!("{}{}", l.name, l.depth)).collect::<Vec<_>>().join(" ")
    }
    fn named(names: &[(&str, u8, bool)]) -> Shot {
        let mut s = Shot::new("s");
        s.layers = names.iter().map(|(n, d, f)| Arc::new(Layer { depth: *d, folder: *f, ..Layer::new(*n) })).collect();
        s
    }

    #[test]
    fn folders_move_as_one_and_nesting_stays_valid() {
        let s = named(&[("a", 0, false), ("b", 1, false), ("c", 1, false), ("F", 0, true), ("d", 0, false)]);
        assert_eq!(s.span(3), 1..4);
        assert_eq!((s.parent(1), s.parent(0)), (Some(3), None));

        let mut t = s.clone();
        assert_eq!(t.move_layer(3, 0, 0), 2);
        assert_eq!(tree(&t), "b1 c1 F0 a0 d0");
        let mut t = s.clone();
        assert_eq!(t.move_layer(3, 5, 0), 4);
        assert_eq!(tree(&t), "a0 d0 b1 c1 F0");
        // Between the folder's contents a layer can only go inside it.
        let mut t = s.clone();
        assert_eq!(t.move_layer(4, 2, 0), 2);
        assert_eq!(tree(&t), "a0 b1 d1 c1 F0");
        // Right under the last one, both are possible.
        assert_eq!(s.gap_depths(1), (0, 1));
        let mut t = s.clone();
        t.move_layer(4, 1, 1);
        assert_eq!(tree(&t), "a0 d1 b1 c1 F0");
        let mut t = s.clone();
        t.move_layer(4, 1, 0);
        assert_eq!(tree(&t), "a0 d0 b1 c1 F0");
        // Dropping a folder into itself does nothing.
        let mut t = s.clone();
        t.move_layer(3, 2, 0);
        assert_eq!(tree(&t), tree(&s));

        let mut t = s.clone();
        assert_eq!(t.group(0, "G"), 1);
        assert_eq!(t.group(4, "H"), 5);
        assert_eq!(tree(&t), "a1 G0 b2 c2 F1 H0 d0");
        assert!(t.ungroup(5) && t.ungroup(1) && !t.ungroup(0));
        assert_eq!(tree(&t), tree(&s));
        t.remove_layer(3);
        assert_eq!(tree(&t), "a0 d0");
        t.remove_layer(1);
        t.remove_layer(0);
        assert_eq!(tree(&t), "Layer 10");
    }

    #[test]
    fn new_layers_go_into_open_folders() {
        let mut s = named(&[("a", 1, false), ("F", 0, true)]);
        assert_eq!(s.insert_above(1, Layer::new("n")), 1);
        assert_eq!(tree(&s), "a1 n1 F0");
        s.layer_mut(2).open = false;
        assert!(!s.unfolded(0) && s.unfolded(2));
        assert_eq!(s.insert_above(2, Layer::new("m")), 3);
        assert_eq!(tree(&s), "a1 n1 F0 m0");
        s.layer_mut(2).visible = false;
        assert!(!s.shown(0) && s.shown(3));
    }

    #[test]
    fn flattened_folder_keeps_timing_and_look() {
        let mut s = Shot::new("s");
        let a = Layer { depth: 1, ..layer(1, &[2, 2]) };
        let b = Layer { depth: 1, ..layer(4, &[2]) };
        s.layers = vec![Arc::new(a), Arc::new(b), Arc::new(Layer { opacity: 0.5, ..Layer::folder("F") })];
        assert!(s.flatten_folder(2, CANVAS));
        assert_eq!(s.layers.len(), 1);
        assert_eq!(sheet(&s.layers[0], 7), [0, 1, 1, 2, 1, 1, 0]);
        assert_eq!((s.layers[0].opacity, s.layers[0].blend), (0.5, BlendMode::Normal));
    }
}

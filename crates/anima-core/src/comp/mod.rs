//! The node compositor. A [`Look`] is a set of nodes joined by links that
//! turns the layers of a shot, seen through its camera, into the finished
//! picture. Looks belong to the project, and several shots can use the same.
//!
//! * [`kinds`]  what nodes there are
//! * [`group`]  nodes that are used together, like a single one
//! * [`stage`]  layers seen through the camera
//! * [`eval`]   working out a look for one frame
//! * `nodes`    what each node does with its pictures
//!
//! There is one implementation, on the processor, for the preview and for
//! exports. The preview works at a smaller scale; everything given in pixels
//! is scaled with it.

pub mod eval;
pub mod group;
pub mod kinds;
mod nodes;
pub mod retouch;
pub mod stage;
pub mod starters;
pub mod table;

pub use eval::{final_px, picture, stamp, Memo, Scene};
pub use group::{Dial, Use};
pub use kinds::{Family, Input, Kind, Param, Spec, Unit, What, SPECS};
pub use nodes::hints::hints;
pub use nodes::{curve_at, gradient_at};

use crate::blend::BlendMode;
use crate::doc::{new_id, Project, Shot};
use crate::image::Px;
use crate::keyed::{Ease, Key, Keyed};
use rayon::prelude::*;
use std::sync::{Arc, LazyLock, Mutex};

/// What a "Layers" node shows.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub enum Source {
    /// Everything.
    #[default]
    Shot,
    /// All layers of a group, by its id.
    Group(u64),
    /// Layers that are in no group.
    Rest,
    /// The layers or folders of this name, so that it fits other shots too.
    Layer(String),
}

/// Points of a curve from (0, 0) to (1, 1), from left to right.
pub type Curve = Vec<(f32, f32)>;

/// Stops from dark to light: position and colour.
pub type Gradient = Vec<(f32, [f32; 3])>;

/// One paint colour and what it becomes.
pub type Swap = ([u8; 3], [u8; 3]);

/// A decoded picture: width, height and premultiplied pixels.
pub type Decoded = (u32, u32, Vec<Px>);

/// A picture file that is kept in the project.
pub struct File {
    pub id: u64,
    pub name: String,
    pub bytes: Vec<u8>,
    /// Held while the file is being read, so that it is read only once.
    reading: Mutex<()>,
}

/// The pictures used last, newest at the end.
static RECENT: LazyLock<Mutex<Vec<(u64, Arc<Decoded>)>>> = LazyLock::new(Default::default);
/// Memory they may take.
const RECENT_BYTES: usize = 256 << 20;

impl File {
    pub fn new(name: impl Into<String>, bytes: Vec<u8>) -> Self {
        File { id: new_id(), name: name.into(), bytes, reading: Mutex::new(()) }
    }

    /// A picture from disk that Anima can show.
    pub fn read(path: &std::path::Path) -> Result<Self, String> {
        let name = path.file_name().unwrap_or_default().to_string_lossy().into_owned();
        let file = File::new(name, std::fs::read(path).map_err(|e| e.to_string())?);
        match file.pixels().0 {
            0 => Err("this is not a picture that Anima can read".into()),
            _ => Ok(file),
        }
    }

    /// Whether there is nothing see-through in it.
    pub fn is_solid(&self) -> bool {
        let pixels = self.pixels();
        !pixels.2.is_empty() && pixels.2.par_iter().all(|p| p[3] == 255)
    }

    /// The pixels, or a picture without any if the file cannot be read.
    pub fn pixels(&self) -> Arc<Decoded> {
        let known = || {
            let mut recent = RECENT.lock().unwrap();
            let i = recent.iter().position(|r| r.0 == self.id)?;
            let r = recent.remove(i);
            recent.push(r.clone());
            Some(r.1)
        };
        if let Some(p) = known() {
            return p;
        }
        let _one = self.reading.lock();
        if let Some(p) = known() {
            return p;
        }
        let read = || {
            let pic = crate::export::decode(&self.bytes).ok()?.to_rgba8();
            let (w, h) = pic.dimensions();
            (w > 0 && h > 0).then(|| (w, h, pic.pixels().map(|p| crate::color::premultiply(p.0)).collect()))
        };
        let p: Arc<Decoded> = Arc::new(read().unwrap_or((0, 0, Vec::new())));
        let mut recent = RECENT.lock().unwrap();
        recent.push((self.id, p.clone()));
        let mut bytes: usize = recent.iter().map(|r| r.1 .2.len() * 4).sum();
        while bytes > RECENT_BYTES && recent.len() > 1 {
            bytes -= recent.remove(0).1 .2.len() * 4;
        }
        p
    }
}

impl PartialEq for File {
    fn eq(&self, o: &Self) -> bool {
        self.id == o.id
    }
}

impl std::fmt::Debug for File {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "File({}, {} bytes)", self.name, self.bytes.len())
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// Numbers, switches (0 or 1) and choices (their place in the list).
    Number(Keyed<f32>),
    /// Red, green and blue, 0..=1.
    Colour(Keyed<[f32; 3]>),
    Source(Source),
    Pictures(Vec<Arc<File>>),
    /// For all colours, then red, green and blue.
    Curves(Box<[Curve; 4]>),
    Gradient(Gradient),
    Palette(Vec<Swap>),
}

impl Value {
    pub fn default_for(what: &What) -> Value {
        let line = || vec![(0.0, 0.0), (1.0, 1.0)];
        match what {
            What::Number { default, .. } => Value::Number(Keyed::new(*default)),
            What::Choice { default, .. } => Value::Number(Keyed::new(*default as f32)),
            What::Switch(on) => Value::Number(Keyed::new(*on as u8 as f32)),
            What::Blend(b) => Value::Number(Keyed::new(b.index() as f32)),
            What::Colour(c) => Value::Colour(Keyed::new(*c)),
            What::Source => Value::Source(Source::Shot),
            What::Pictures | What::Table => Value::Pictures(Vec::new()),
            What::Curves => Value::Curves(Box::new([line(), line(), line(), line()])),
            What::Gradient => {
                Value::Gradient(vec![(0.0, [0.12, 0.08, 0.28]), (0.5, [0.8, 0.36, 0.38]), (1.0, [1.0, 0.92, 0.7])])
            }
            What::Palette => Value::Palette(Vec::new()),
        }
    }

    /// The value as this kind of parameter allows it, with everything out of
    /// bounds repaired. The default if it is something else altogether.
    pub fn sane(self, what: &What) -> Value {
        let within = |v: f32, lo: f32, hi: f32, or: f32| if v.is_finite() { v.clamp(lo, hi) } else { or };
        let numbers = |k: Keyed<f32>, lo, hi, or| {
            let fix = |v| within(v, lo, hi, or);
            let keys = k.keys().iter().map(|k| Key { value: fix(k.value), ..k.clone() }).collect();
            Value::Number(Keyed::with_keys(fix(k.value), keys))
        };
        let unit = |v: f32| within(v, 0.0, 1.0, 0.0);
        match (self, what) {
            (Value::Number(k), What::Number { default, min, max, .. }) => numbers(k, *min, *max, *default),
            (Value::Number(k), What::Choice { default, names }) => {
                numbers(k, 0.0, names.len() as f32 - 1.0, *default as f32)
            }
            (Value::Number(k), What::Switch(on)) => numbers(k, 0.0, 1.0, *on as u8 as f32),
            (Value::Number(k), What::Blend(b)) => numbers(k, 0.0, BlendMode::ALL.len() as f32 - 1.0, b.index() as f32),
            (Value::Colour(k), What::Colour(_)) => {
                let keys = k.keys().iter().map(|k| Key { value: k.value.map(unit), ..k.clone() }).collect();
                Value::Colour(Keyed::with_keys(k.value.map(unit), keys))
            }
            (Value::Curves(mut c), What::Curves) => {
                for line in c.iter_mut() {
                    line.iter_mut().for_each(|p| *p = (unit(p.0), unit(p.1)));
                    line.sort_by(|a, b| a.0.total_cmp(&b.0));
                    line.truncate(64);
                    if line.is_empty() {
                        *line = vec![(0.0, 0.0), (1.0, 1.0)];
                    }
                }
                Value::Curves(c)
            }
            (Value::Gradient(mut g), What::Gradient) if !g.is_empty() => {
                g.iter_mut().for_each(|s| *s = (unit(s.0), s.1.map(unit)));
                g.sort_by(|a, b| a.0.total_cmp(&b.0));
                g.truncate(64);
                Value::Gradient(g)
            }
            (Value::Palette(mut p), What::Palette) => {
                p.truncate(256);
                Value::Palette(p)
            }
            (v @ Value::Source(_), What::Source) => v,
            (v @ Value::Pictures(_), What::Pictures | What::Table) => v,
            _ => Value::default_for(what),
        }
    }

    /// Repairs numbers that are none, where nothing says what they are for.
    fn be_finite(&mut self) {
        let fix = |v: f32| if v.is_finite() { v.clamp(-1e6, 1e6) } else { 0.0 };
        match self {
            Value::Number(k) => {
                let keys = k.keys().iter().map(|k| Key { value: fix(k.value), ..k.clone() }).collect();
                *k = Keyed::with_keys(fix(k.value), keys);
            }
            Value::Colour(k) => {
                let keys = k.keys().iter().map(|k| Key { value: k.value.map(fix), ..k.clone() }).collect();
                *k = Keyed::with_keys(k.value.map(fix), keys);
            }
            Value::Curves(c) => c.iter_mut().flatten().for_each(|p| *p = (fix(p.0), fix(p.1))),
            Value::Gradient(g) => g.iter_mut().for_each(|s| *s = (fix(s.0), s.1.map(fix))),
            _ => {}
        }
    }

    /// Whether there are keys. None if this value cannot have any.
    pub fn is_keyed(&self) -> Option<bool> {
        match self {
            Value::Number(k) => Some(k.is_keyed()),
            Value::Colour(k) => Some(k.is_keyed()),
            _ => None,
        }
    }

    /// The frames that have keys.
    pub fn key_frames(&self) -> Vec<i32> {
        match self {
            Value::Number(k) => k.keys().iter().map(|k| k.frame).collect(),
            Value::Colour(k) => k.keys().iter().map(|k| k.frame).collect(),
            _ => Vec::new(),
        }
    }

    pub fn move_key(&mut self, from: i32, to: i32) {
        match self {
            Value::Number(k) => k.move_key(from, to),
            Value::Colour(k) => k.move_key(from, to),
            _ => {}
        }
    }
    pub fn has_key(&self, frame: i32) -> bool {
        self.ease_at(frame).is_some()
    }
    /// Sets a key with the value there is at `frame`, or takes the key away.
    pub fn toggle_key(&mut self, frame: i32) {
        if self.has_key(frame) {
            return self.remove_key(frame);
        }
        match self {
            Value::Number(k) => k.add_key(frame, k.at(frame)),
            Value::Colour(k) => k.add_key(frame, k.at(frame)),
            _ => {}
        }
    }
    /// Takes all keys away, keeping what there is at `frame`.
    pub fn clear_keys(&mut self, frame: i32) {
        match self {
            Value::Number(k) => k.clear_keys(frame),
            Value::Colour(k) => k.clear_keys(frame),
            _ => {}
        }
    }
    /// How it goes on from the key at `frame`.
    pub fn ease_at(&self, frame: i32) -> Option<Ease> {
        match self {
            Value::Number(k) => k.key_at(frame).map(|k| k.ease),
            Value::Colour(k) => k.key_at(frame).map(|k| k.ease),
            _ => None,
        }
    }
    pub fn set_ease(&mut self, frame: i32, ease: Ease) {
        match self {
            Value::Number(k) => k.set_ease(frame, ease),
            Value::Colour(k) => k.set_ease(frame, ease),
            _ => {}
        }
    }
    pub fn remove_key(&mut self, frame: i32) {
        match self {
            Value::Number(k) => drop(k.remove_key(frame)),
            Value::Colour(k) => drop(k.remove_key(frame)),
            _ => {}
        }
    }
}

/// Values that jump instead of passing through what lies between.
pub fn jumps(what: &What) -> bool {
    matches!(what, What::Choice { .. } | What::Switch(_) | What::Blend(_))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: u64,
    pub kind: Kind,
    /// Place in the editor.
    pub pos: [f32; 2],
    /// Lets its first picture pass as it is.
    pub muted: bool,
    /// Shows only its title in the editor.
    pub folded: bool,
    /// The person's own name for it.
    pub name: String,
    /// One for each entry of the kind's `params`. For a node group, those that
    /// were set for this use of it.
    pub values: Vec<Value>,
    /// Only for a "Group" node.
    pub group: Option<Use>,
}

impl Node {
    pub fn new(kind: Kind, pos: [f32; 2]) -> Node {
        let values = kind.spec().params.iter().map(|p| Value::default_for(&p.what)).collect();
        Node { id: new_id(), kind, pos, muted: false, folded: false, name: String::new(), values, group: None }
    }
    /// A node that stands for a node group.
    pub fn group(id: u64, pos: [f32; 2]) -> Node {
        Node { group: Some(Use { id, keys: Vec::new() }), ..Node::new(Kind::Group, pos) }
    }
    /// A "Layers" node. Everything together includes the paper.
    pub fn layers(source: Source, pos: [f32; 2]) -> Node {
        let mut n = Node::new(Kind::Layers, pos);
        n.set("paper", Value::Number(Keyed::new((source == Source::Shot) as u8 as f32)));
        n.set("source", Value::Source(source));
        n
    }
    /// A "Layers" node with the paper and nothing on it: there is no such group.
    pub fn paper(pos: [f32; 2]) -> Node {
        let mut n = Node::layers(Source::Group(0), pos);
        n.set_number("paper", 1.0);
        n.name = "Paper".into();
        n
    }
    pub fn title(&self) -> &str {
        if self.name.is_empty() {
            self.kind.spec().name
        } else {
            &self.name
        }
    }
    fn index(&self, key: &str) -> Option<usize> {
        if let Some(g) = &self.group {
            return g.keys.iter().position(|k| k == key);
        }
        self.kind.spec().params.iter().position(|p| p.key == key)
    }
    pub fn value(&self, key: &str) -> Option<&Value> {
        self.values.get(self.index(key)?)
    }
    pub fn set(&mut self, key: &str, value: Value) {
        if let Some(g) = &mut self.group {
            match g.keys.iter().position(|k| k == key) {
                Some(i) => self.values[i] = value,
                None => {
                    g.keys.push(key.to_owned());
                    self.values.push(value);
                }
            }
            return;
        }
        if let Some(i) = self.index(key) {
            self.values[i] = value.sane(&self.kind.spec().params[i].what);
        }
    }
    /// Goes back to what the node group has, or to what is usual.
    pub fn reset(&mut self, key: &str) {
        let Some(i) = self.index(key) else { return };
        if let Some(g) = &mut self.group {
            g.keys.remove(i);
            self.values.remove(i);
        } else {
            self.values[i] = Value::default_for(&self.kind.spec().params[i].what);
        }
    }
    pub fn set_number(&mut self, key: &str, v: f32) {
        self.set(key, Value::Number(Keyed::new(v)));
    }
    pub fn set_colour(&mut self, key: &str, c: [f32; 3]) {
        self.set(key, Value::Colour(Keyed::new(c)));
    }
}

/// From the output of one node into a socket of another.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Link {
    pub from: u64,
    pub to: u64,
    pub input: usize,
}

/// A frame around nodes that belong together.
#[derive(Clone, Debug, PartialEq)]
pub struct Backdrop {
    pub id: u64,
    pub name: String,
    /// Left, top, width, height.
    pub rect: [f32; 4],
    pub colour: [u8; 3],
}

impl Backdrop {
    pub fn new(name: impl Into<String>) -> Backdrop {
        Backdrop { id: new_id(), name: name.into(), rect: [0.0, 0.0, 300.0, 200.0], colour: [70, 80, 100] }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Look {
    pub id: u64,
    pub name: String,
    /// The last is drawn on top.
    pub nodes: Vec<Node>,
    pub links: Vec<Link>,
    pub backdrops: Vec<Backdrop>,
    /// Only for the inside of a node group: the values each use can set.
    pub dials: Vec<Dial>,
}

/// What an outline followed when it was all there was: all that is painted.
pub(crate) const OLD_OUTLINE: f32 = 1.0;

/// Space from one node to the next in new looks.
const STEP: [f32; 2] = [230.0, 150.0];

impl Look {
    pub fn empty(name: impl Into<String>) -> Look {
        let (id, name) = (new_id(), name.into());
        Look { id, name, nodes: Vec::new(), links: Vec::new(), backdrops: Vec::new(), dials: Vec::new() }
    }

    /// The whole shot, going straight to the output.
    pub fn new(name: impl Into<String>) -> Look {
        let mut l = Look::empty(name);
        let from = l.add(Node::layers(Source::Shot, [0.0, 0.0]));
        let to = l.add(Node::new(Kind::Output, [STEP[0] * 2.0, 0.0]));
        l.connect(from, to, 0);
        l
    }

    /// The paper, and one branch for every group in the shot, put together again
    /// in the order of the layers. Looks like the shot without a look. With the
    /// paper by itself each branch is only what is painted, while what comes
    /// after them reaches all of the frame.
    pub fn for_shot(name: impl Into<String>, shot: &Shot) -> Look {
        let mut sources: Vec<Source> = Vec::new();
        for i in (0..shot.layers.len()).filter(|i| !shot.layers[*i].folder && shot.shown(*i)) {
            let s = shot.group_of(i).map_or(Source::Rest, Source::Group);
            if !sources.contains(&s) {
                sources.push(s);
            }
        }
        if sources.iter().all(|s| *s == Source::Rest) {
            return Look::new(name);
        }
        let mut l = Look::empty(name);
        let mut below = None;
        let mut column = 1.0;
        let paper = std::iter::once(Node::paper([0.0; 2]));
        let sources = sources.into_iter().enumerate().map(|(i, s)| Node::layers(s, [0.0, (i + 1) as f32 * STEP[1]]));
        for (i, n) in paper.chain(sources).enumerate() {
            let node = l.add(n);
            below = Some(match below {
                None => node,
                Some(b) => {
                    let mix = l.add(Node::new(Kind::Mix, [column * STEP[0], (i as f32 - 0.5) * STEP[1]]));
                    column += 1.0;
                    l.connect(b, mix, 0);
                    l.connect(node, mix, 1);
                    mix
                }
            });
        }
        let out = l.add(Node::new(Kind::Output, [(column + 0.3) * STEP[0], (column - 1.5).max(0.0) * STEP[1]]));
        l.connect(below.unwrap(), out, 0);
        l
    }

    /// The same look with ids of its own.
    pub fn duplicate(&self, name: impl Into<String>) -> Look {
        let mut l = Look::empty(name);
        let ids = l.insert(self.nodes.clone(), &self.links, self.backdrops.clone(), [0.0; 2]);
        // Nothing is left out, as there is no output in it yet.
        let new = |id: u64| Some(ids[self.nodes.iter().position(|n| n.id == id)?]);
        l.dials = self.dials.iter().filter_map(|d| Some(Dial { node: new(d.node)?, ..d.clone() })).collect();
        l
    }

    pub fn node(&self, id: u64) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }
    pub fn node_mut(&mut self, id: u64) -> Option<&mut Node> {
        self.nodes.iter_mut().find(|n| n.id == id)
    }
    pub fn output(&self) -> Option<&Node> {
        self.nodes.iter().find(|n| n.kind == Kind::Output)
    }

    pub fn add(&mut self, node: Node) -> u64 {
        let id = node.id;
        self.nodes.push(node);
        id
    }

    /// Adds copies of nodes, with the links between them and those that come
    /// into them from nodes of this look. Returns the new ids.
    pub fn insert(&mut self, nodes: Vec<Node>, links: &[Link], backdrops: Vec<Backdrop>, by: [f32; 2]) -> Vec<u64> {
        let mut ids: Vec<(u64, u64)> = Vec::new();
        for mut n in nodes {
            if n.kind == Kind::Output && self.output().is_some() {
                continue; // there is one at most
            }
            let id = new_id();
            ids.push((n.id, id));
            n.id = id;
            n.pos = [n.pos[0] + by[0], n.pos[1] + by[1]];
            self.nodes.push(n);
        }
        let new = |id: u64| ids.iter().find(|i| i.0 == id).map(|i| i.1);
        for l in links {
            let from = new(l.from).or(self.node(l.from).map(|n| n.id));
            if let (Some(from), Some(to)) = (from, new(l.to)) {
                self.links.push(Link { from, to, input: l.input });
            }
        }
        let mut out: Vec<u64> = ids.into_iter().map(|i| i.1).collect();
        for mut b in backdrops {
            b.id = new_id();
            b.rect = [b.rect[0] + by[0], b.rect[1] + by[1], b.rect[2], b.rect[3]];
            out.push(b.id);
            self.backdrops.push(b);
        }
        out
    }

    /// The link that ends in a socket.
    pub fn input(&self, to: u64, input: usize) -> Option<&Link> {
        self.links.iter().find(|l| l.to == to && l.input == input)
    }

    /// True if `node` needs the result of `other`, directly or not.
    pub fn depends(&self, node: u64, other: u64) -> bool {
        let mut todo = vec![node];
        let mut seen = std::collections::HashSet::new();
        while let Some(n) = todo.pop() {
            if n == other {
                return true;
            }
            if seen.insert(n) {
                todo.extend(self.links.iter().filter(|l| l.to == n).map(|l| l.from));
            }
        }
        false
    }

    /// Joins an output with a socket, replacing what went into it. False if
    /// that is not possible, for example because it would go round in circles.
    pub fn connect(&mut self, from: u64, to: u64, input: usize) -> bool {
        let gives = self.node(from).is_some_and(|n| n.kind != Kind::Output);
        let takes = self.node(to).is_some_and(|n| input < n.kind.spec().inputs.len());
        if !gives || !takes || self.depends(from, to) {
            return false;
        }
        self.links.retain(|l| !(l.to == to && l.input == input));
        self.links.push(Link { from, to, input });
        true
    }

    /// [`Look::connect`] by hand: a depth picture is there to be used.
    pub fn join(&mut self, from: u64, to: u64, input: usize) -> bool {
        let done = self.connect(from, to, input);
        if let Some(n) = self.node_mut(to).filter(|n| done && input == 1 && matches!(n.kind, Kind::Focus | Kind::Haze))
        {
            n.set_number("type", 2.0);
        }
        done
    }

    /// Removes nodes and frames. With `mend`, what went into a removed node
    /// goes on to where it led.
    pub fn remove(&mut self, ids: &[u64], mend: bool) {
        for id in ids {
            if mend {
                let from = self.links.iter().filter(|l| l.to == *id).min_by_key(|l| l.input).map(|l| l.from);
                let to: Vec<Link> = self.links.iter().filter(|l| l.from == *id).copied().collect();
                for l in from.iter().flat_map(|_| &to) {
                    self.connect(from.unwrap(), l.to, l.input);
                }
            }
            self.links.retain(|l| l.from != *id && l.to != *id);
            self.nodes.retain(|n| n.id != *id);
            self.backdrops.retain(|b| b.id != *id);
        }
    }

    /// Puts a node into a link: what led to one socket now goes through it.
    pub fn insert_in(&mut self, link: Link, node: u64) -> bool {
        self.insert_at(link, node, 0)
    }
    /// The same through another socket than the first.
    pub fn insert_at(&mut self, link: Link, node: u64, input: usize) -> bool {
        let takes = self.node(node).is_some_and(|n| n.kind != Kind::Output && !n.kind.spec().inputs.is_empty());
        if !takes || !self.links.contains(&link) || link.from == node || link.to == node {
            return false;
        }
        if self.links.iter().any(|l| l.from == node || (l.to == node && l.input == input)) {
            return false; // already in use
        }
        self.connect(link.from, node, input) && self.connect(node, link.to, link.input)
    }

    /// Repairs what a damaged file could contain.
    pub fn sane(mut self) -> Look {
        for n in &mut self.nodes {
            n.pos = n.pos.map(|v| if v.is_finite() { v.clamp(-1e5, 1e5) } else { 0.0 });
            if n.kind == Kind::Group {
                let g = n.group.get_or_insert_with(Use::default);
                let len = g.keys.len().min(n.values.len());
                g.keys.truncate(len);
                n.values.truncate(len);
                n.values.iter_mut().for_each(Value::be_finite);
                continue;
            }
            n.group = None;
            let spec = n.kind.spec();
            n.values.truncate(spec.params.len());
            for (i, p) in spec.params.iter().enumerate() {
                match n.values.get_mut(i) {
                    Some(v) => *v = std::mem::replace(v, Value::Palette(Vec::new())).sane(&p.what),
                    None => n.values.push(Value::default_for(&p.what)),
                }
            }
        }
        self.number_inputs();
        let mut out = false;
        self.nodes.retain(|n| n.kind != Kind::Output || !std::mem::replace(&mut out, true));
        for b in &mut self.backdrops {
            b.rect = b.rect.map(|v| if v.is_finite() { v.clamp(-1e5, 1e5) } else { 0.0 });
            (b.rect[2], b.rect[3]) = (b.rect[2].max(40.0), b.rect[3].max(40.0));
        }
        let links = std::mem::take(&mut self.links);
        for l in links {
            self.connect(l.from, l.to, l.input);
        }
        let mut dials: Vec<Dial> = Vec::new();
        for d in std::mem::take(&mut self.dials) {
            if self.node(d.node).is_some() && dials.iter().all(|o| o.key != d.key) {
                dials.push(d);
            }
        }
        self.dials = dials;
        self
    }

    /// Each input of a group has a number of its own. Those there is no number
    /// left for go.
    pub(crate) fn number_inputs(&mut self) {
        let mut slots: Vec<usize> = Vec::new();
        self.nodes.retain_mut(|n| {
            if n.kind != Kind::Entry {
                return true;
            }
            let ok = |s: &usize| *s < group::SOCKETS && !slots.contains(s);
            let Some(slot) = Some(group::slot(n)).filter(ok).or_else(|| (0..group::SOCKETS).find(ok)) else {
                return false;
            };
            if slot != group::slot(n) {
                n.set_number("slot", slot as f32);
            }
            slots.push(slot);
            true
        });
    }

    /// Moves all keys in time.
    pub fn shift_keys(&mut self, by: i32) {
        for v in self.nodes.iter_mut().flat_map(|n| &mut n.values) {
            match v {
                Value::Number(k) => k.shift(by),
                Value::Colour(k) => k.shift(by),
                _ => {}
            }
        }
    }

    /// The values of these nodes, or of all.
    fn values<'a>(&'a self, nodes: &'a [u64]) -> impl Iterator<Item = &'a Value> {
        self.nodes.iter().filter(move |n| nodes.is_empty() || nodes.contains(&n.id)).flat_map(|n| &n.values)
    }
    fn values_mut<'a>(&'a mut self, nodes: &'a [u64]) -> impl Iterator<Item = &'a mut Value> {
        self.nodes.iter_mut().filter(move |n| nodes.is_empty() || nodes.contains(&n.id)).flat_map(|n| &mut n.values)
    }

    /// Frames with keys, of these nodes or of all.
    pub fn key_frames(&self, nodes: &[u64]) -> Vec<i32> {
        let mut out: Vec<i32> = self.values(nodes).flat_map(|v| v.key_frames()).collect();
        out.sort();
        out.dedup();
        out
    }
    pub fn move_keys(&mut self, nodes: &[u64], from: i32, to: i32) {
        self.values_mut(nodes).for_each(|v| v.move_key(from, to));
    }
    pub fn remove_keys(&mut self, nodes: &[u64], frame: i32) {
        self.values_mut(nodes).for_each(|v| v.remove_key(frame));
    }
    /// Whether a key eases in a way that older versions do not know.
    pub(crate) fn has_new_easing(&self) -> bool {
        self.values(&[]).any(|v| v.key_frames().iter().any(|f| v.ease_at(*f).is_some_and(Ease::is_new)))
    }
    /// Whether there are values that came with version 10 of the files.
    pub(crate) fn has_new_outline(&self) -> bool {
        let old = Value::Number(Keyed::new(OLD_OUTLINE));
        self.nodes.iter().any(|n| n.kind == Kind::Outline && n.value("follow") != Some(&old))
    }
    /// Whether there are nodes or values that came with version 9 of the files.
    /// Older versions of the program would leave them out.
    pub(crate) fn has_new_nodes(&self) -> bool {
        self.nodes.iter().any(|n| {
            let usual = |key: &str| {
                let what = n.kind.spec().params.iter().find(|p| p.key == key).map(|p| &p.what);
                n.value(key) == what.map(Value::default_for).as_ref()
            };
            let most = |key: &str| match n.value(key) {
                Some(Value::Number(k)) => k.keys().iter().map(|k| k.value).fold(k.value, f32::max),
                _ => 0.0,
            };
            match n.kind {
                Kind::LensBlur => most("shape") > 2.0 || !["round", "stretch", "rim"].into_iter().all(usual),
                Kind::Glow => most("type") > 1.0,
                k => k.is_new(),
            }
        })
    }
    pub fn ease_at(&self, nodes: &[u64], frame: i32) -> Option<Ease> {
        self.values(nodes).find_map(|v| v.ease_at(frame))
    }
    pub fn set_ease(&mut self, nodes: &[u64], frame: i32, ease: Ease) {
        self.values_mut(nodes).for_each(|v| v.set_ease(frame, ease));
    }
}

/// Whether a shot is simply its layers on the canvas.
pub fn is_plain(project: &Project, shot: &Shot) -> bool {
    shot.camera.is_untouched() && project.look_of(shot).is_none() && project.look_of_film().is_none()
}

#[cfg(test)]
mod tests;

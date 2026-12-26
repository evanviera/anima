//! Works out the finished picture of a frame.

use super::nodes::{self, Ctx};
use super::{stage, Kind, Look, Source};
use crate::doc::{Project, Shot};
use crate::geom::{Affine, IRect};
use crate::image::{Image, Px};
use crate::pic::{mix, Pic, CLEAR};
use crate::regions::{self, Request};
use crate::render;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

/// One frame to work out, and how.
#[derive(Clone, Copy)]
pub struct Scene<'a> {
    pub project: &'a Project,
    pub shot: &'a Shot,
    pub frame: u32,
    /// 1 is the size of the project. The preview uses less.
    pub scale: f32,
    /// With the paper colour, or on nothing.
    pub paper: bool,
    /// Shows the result of this node instead of the output.
    pub node: Option<u64>,
    /// Gives up when this becomes true.
    pub cancel: Option<&'a AtomicBool>,
    /// Remembers what nodes made of the same pictures before.
    pub memo: Option<&'a Mutex<Memo>>,
}

impl<'a> Scene<'a> {
    pub fn new(project: &'a Project, shot: &'a Shot, frame: u32) -> Self {
        Scene { project, shot, frame, scale: 1.0, paper: true, node: None, cancel: None, memo: None }
    }

    /// Size of the finished picture.
    pub fn size(&self) -> (u32, u32) {
        let s = |v: u32| (v as f32 * self.scale).round().max(1.0) as u32;
        (s(self.project.width), s(self.project.height))
    }
    pub fn rect(&self) -> IRect {
        let (w, h) = self.size();
        IRect::from_size(w, h)
    }
    /// Nodes ask for more than the frame, for blurs and moves. This is as much
    /// of it as memory should be spent on.
    fn afford(&self, need: IRect) -> IRect {
        let r = self.rect();
        let more = r.width().max(r.height());
        let need = need.intersect(&r.inflate(more * 3 / 2));
        if need.area() <= 5 * r.area() {
            need
        } else {
            need.intersect(&r.inflate(more / 2))
        }
    }
    pub fn seconds(&self) -> f32 {
        self.frame as f32 / self.project.fps
    }
    fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }
    pub fn paper_rgba(&self) -> [f32; 4] {
        render::paper_rgba(self.project.background.filter(|_| self.paper))
    }

    /// From the paper to the result, for things that move with the camera as
    /// much as `depth` says.
    pub fn camera(&self, depth: f32) -> Affine {
        let canvas = self.project.canvas();
        let pose = self.shot.camera.at(self.frame as i32);
        pose.to_frame(canvas, depth).then(&Affine::scale(self.scale, self.scale))
    }

    /// Whether a layer belongs to what a "Layers" node shows.
    fn keeps(&self, source: &Source, idx: usize) -> bool {
        match source {
            Source::Shot => true,
            Source::Group(id) => self.shot.group_of(idx) == Some(*id),
            Source::Rest => self.shot.group_of(idx).is_none(),
            Source::Layer(name) => {
                let mut at = Some(self.shot.clip_base(idx).unwrap_or(idx));
                while let Some(i) = at {
                    if self.shot.layers[i].name == *name {
                        return true;
                    }
                    at = self.shot.parent(i);
                }
                false
            }
        }
    }

    fn depth_of(&self, idx: usize) -> f32 {
        self.shot.group_of(idx).and_then(|g| self.project.group(g)).map_or(1.0, |g| g.depth)
    }

    /// Layers in place, for `rect` of the result.
    pub(super) fn layers(&self, source: &Source, paper: bool, camera: bool, rect: IRect) -> Pic {
        let layers = &self.shot.layers;
        let area = self.project.stage(self.shot);
        let colored = |i: usize| -> Option<Arc<Image>> { regions::colored(layers, i, self.frame, area) };
        let steps = render::steps_of(layers, self.frame, None, &colored, &|i| self.keeps(source, i));
        let places: Vec<Affine> = (0..layers.len()).map(|i| self.place(i, camera)).collect();
        stage::view(&steps, &|i| places[i], rect, if paper { self.paper_rgba() } else { CLEAR })
    }

    fn place(&self, idx: usize, camera: bool) -> Affine {
        if camera {
            self.camera(self.depth_of(idx))
        } else {
            Affine::scale(self.scale, self.scale)
        }
    }

    /// A number that is the same for frames that show the same layers in the
    /// same place.
    pub(super) fn layers_stamp(&self, source: &Source, paper: bool, camera: bool) -> u64 {
        let mut h = DefaultHasher::new();
        let area = self.project.stage(self.shot);
        let layers = &self.shot.layers;
        for (i, l) in layers.iter().enumerate() {
            (l.visible, l.opacity.to_bits(), l.blend, l.clip, l.depth, l.folder).hash(&mut h);
            if l.folder || !self.shot.shown(i) || !self.keeps(source, i) {
                continue;
            }
            match &l.coloring {
                Some(_) => Request::new(layers, i, self.frame, area).map(|r| r.key()).hash(&mut h),
                None => l.resolve(self.frame).map(|n| l.instances[n].image.rev()).hash(&mut h),
            }
            hash_affine(&self.place(i, camera), &mut h);
        }
        (paper && self.paper, self.project.background).hash(&mut h);
        h.finish()
    }
}

pub(super) fn hash_affine(m: &Affine, h: &mut DefaultHasher) {
    [m.a, m.b, m.c, m.d, m.e, m.f].map(f32::to_bits).hash(h);
}

/// Results of nodes, up to a fixed amount of memory.
pub struct Memo {
    items: HashMap<u64, (u64, Arc<Pic>)>,
    clock: u64,
    bytes: usize,
    limit: usize,
}

impl Memo {
    pub fn new(limit: usize) -> Self {
        Memo { items: HashMap::new(), clock: 0, bytes: 0, limit }
    }
    fn get(&mut self, key: u64) -> Option<Arc<Pic>> {
        self.clock += 1;
        let item = self.items.get_mut(&key)?;
        item.0 = self.clock;
        Some(item.1.clone())
    }
    fn put(&mut self, key: u64, pic: Arc<Pic>) {
        let size = |p: &Pic| p.px.len() * 16;
        self.clock += 1;
        self.bytes += size(&pic);
        if let Some(old) = self.items.insert(key, (self.clock, pic)) {
            self.bytes -= size(&old.1);
        }
        while self.bytes > self.limit && !self.items.is_empty() {
            let oldest = *self.items.iter().min_by_key(|i| i.1 .0).unwrap().0;
            self.bytes -= size(&self.items.remove(&oldest).unwrap().1);
        }
    }
}

/// A node that takes part, with everything known before any pixel is made.
struct Part {
    /// Place in the look.
    node: usize,
    /// For each socket the part that feeds it.
    inputs: Vec<Option<usize>>,
    /// What others need of it.
    rect: IRect,
    /// Same number, same result.
    stamp: u64,
}

/// The node whose result arrives over a link from `id`, past muted nodes and
/// bends.
fn source_of(look: &Look, mut id: u64) -> Option<usize> {
    for _ in 0..look.nodes.len() + 1 {
        let at = look.nodes.iter().position(|n| n.id == id)?;
        let n = &look.nodes[at];
        if !n.muted && n.kind != Kind::Reroute {
            return Some(at);
        }
        // Masks are not pictures to pass on.
        let last = n.kind.spec().inputs.len() - (n.kind.spec().fades || n.kind == Kind::Mix) as usize;
        id = (0..last).find_map(|i| look.input(id, i))?.from;
    }
    None
}

/// Lists the parts that `target` needs, each after its inputs.
fn parts(look: &Look, target: usize) -> Vec<Part> {
    let mut out: Vec<Part> = Vec::new();
    let mut done: HashMap<usize, usize> = HashMap::new();
    let mut open = std::collections::HashSet::new();
    let sources = |at: usize| -> Vec<Option<usize>> {
        let n = &look.nodes[at];
        (0..n.kind.spec().inputs.len()).map(|i| source_of(look, look.input(n.id, i)?.from)).collect()
    };
    let mut todo = vec![target];
    while let Some(&at) = todo.last() {
        if done.contains_key(&at) {
            todo.pop();
            continue;
        }
        let from = sources(at);
        if open.insert(at) {
            // Links that would go round in circles count as not there.
            todo.extend(from.iter().flatten().filter(|i| !done.contains_key(i) && !open.contains(i)));
            continue;
        }
        todo.pop();
        let inputs = from.iter().map(|i| done.get(&(*i)?).copied()).collect();
        done.insert(at, out.len());
        out.push(Part { node: at, inputs, rect: IRect::new(0, 0, 0, 0), stamp: 0 });
    }
    out
}

/// Works out what each part has to deliver and gives it its number.
fn prepare(scene: &Scene, look: &Look, parts: &mut [Part]) {
    if let Some(last) = parts.last_mut() {
        last.rect = scene.rect();
    }
    for i in (0..parts.len()).rev() {
        let ctx = Ctx { node: &look.nodes[parts[i].node], scene, rect: parts[i].rect };
        for (socket, from) in parts[i].inputs.clone().into_iter().enumerate() {
            if let Some(from) = from {
                let need = nodes::needs(&ctx, socket);
                parts[from].rect = scene.afford(parts[from].rect.union(&need));
            }
        }
    }
    for i in 0..parts.len() {
        let ctx = Ctx { node: &look.nodes[parts[i].node], scene, rect: parts[i].rect };
        let mut h = DefaultHasher::new();
        (ctx.node.kind, ctx.rect, scene.size()).hash(&mut h);
        ctx.hash_values(&mut h);
        nodes::stamp(&ctx).hash(&mut h);
        for from in &parts[i].inputs {
            from.map(|f| parts[f].stamp).hash(&mut h);
        }
        parts[i].stamp = h.finish();
    }
}

/// The look and the place of the node to show, if there is anything to do.
fn target<'a>(scene: &Scene<'a>) -> Option<(&'a Look, usize)> {
    let look: &'a Look = scene.project.look_of(scene.shot)?;
    let id = match scene.node.filter(|n| look.node(*n).is_some()) {
        Some(n) => n,
        None => look.output()?.id,
    };
    // A look without an output shows the plain picture, but one with an
    // output that nothing leads to shows nothing.
    let at = source_of(look, id).or_else(|| look.nodes.iter().position(|n| n.id == id))?;
    Some((look, at))
}

/// A number that is the same for frames with the same finished picture. It
/// takes next to no time to work out.
pub fn stamp(scene: &Scene) -> u64 {
    let mut h = DefaultHasher::new();
    (scene.size(), scene.paper, scene.project.background).hash(&mut h);
    match target(scene) {
        Some((look, at)) => {
            let mut parts = parts(look, at);
            prepare(scene, look, &mut parts);
            parts.last().map(|p| p.stamp).hash(&mut h);
        }
        None => scene.layers_stamp(&Source::Shot, true, true).hash(&mut h),
    }
    h.finish()
}

/// The finished picture. None if it was cancelled.
pub fn picture(scene: &Scene) -> Option<Pic> {
    let Some((look, at)) = target(scene) else {
        return (!scene.cancelled()).then(|| scene.layers(&Source::Shot, true, true, scene.rect()));
    };
    let mut parts = parts(look, at);
    prepare(scene, look, &mut parts);

    // What is needed, starting from the end: nothing beyond what is known.
    let mut ready: Vec<Option<Arc<Pic>>> = vec![None; parts.len()];
    let mut uses = vec![0u32; parts.len()];
    *uses.last_mut()? = 1;
    for i in (0..parts.len()).rev() {
        if uses[i] == 0 {
            continue;
        }
        ready[i] = scene.memo.and_then(|m| m.lock().unwrap().get(parts[i].stamp));
        if ready[i].is_none() {
            parts[i].inputs.iter().flatten().for_each(|f| uses[*f] += 1);
        }
    }
    for (i, part) in parts.iter().enumerate() {
        if uses[i] == 0 || ready[i].is_some() {
            continue;
        }
        if scene.cancelled() {
            return None;
        }
        let inputs: Vec<Option<Arc<Pic>>> =
            part.inputs.iter().map(|f| ready[(*f)?].clone().filter(|p| !p.rect.is_empty())).collect();
        for f in part.inputs.iter().flatten() {
            uses[*f] -= 1;
            if uses[*f] == 0 {
                ready[*f] = None;
            }
        }
        let ctx = Ctx { node: &look.nodes[part.node], scene, rect: part.rect };
        let pic = Arc::new(run(&ctx, inputs));
        if let Some(m) = scene.memo {
            m.lock().unwrap().put(part.stamp, pic.clone());
        }
        ready[i] = Some(pic);
    }
    if scene.cancelled() {
        return None;
    }
    let last = ready.pop()??;
    let paper = scene.paper_rgba();
    let last = Arc::try_unwrap(last).unwrap_or_else(|p| (*p).clone());
    if paper[3] == 0.0 {
        return Some(last);
    }
    Some(last.map(|p| {
        let k = 1.0 - p[3];
        std::array::from_fn(|i| p[i] + paper[i] * k)
    }))
}

/// A node with the fading that many of them have in common.
fn run(ctx: &Ctx, inputs: Vec<Option<Arc<Pic>>>) -> Pic {
    if ctx.rect.is_empty() {
        return Pic::new(ctx.rect);
    }
    let spec = ctx.node.kind.spec();
    if !spec.fades {
        return nodes::run(ctx, &inputs);
    }
    let Some(before) = inputs[0].clone() else { return Pic::new(ctx.rect) };
    let (strength, mask) = (ctx.part("strength"), inputs.last().cloned().flatten());
    if strength <= 0.0 {
        return before.cropped(ctx.rect);
    }
    let after = nodes::run(ctx, &inputs);
    if strength >= 1.0 && mask.is_none() {
        return after;
    }
    let mut out = after;
    let rect = out.rect;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate() {
            let x = rect.x0 + i as i32;
            let k = strength * mask.as_ref().map_or(1.0, |m| m.at(x, y)[3]);
            *p = mix(before.at(x, y), *p, k);
        }
    });
    out
}

/// The finished picture in the size of the project, the way it is exported.
pub fn final_px(project: &Project, shot: &Shot, frame: u32, paper: bool) -> Vec<Px> {
    if super::is_plain(project, shot) {
        return render::compose(project, shot, frame, paper);
    }
    let scene = Scene { paper, ..Scene::new(project, shot, frame) };
    picture(&scene).expect("nobody can cancel it").to_px()
}

//! Works out the finished picture of a frame.

use super::nodes::{self, Ctx, Moment, Times};
use super::{group, stage, Kind, Look, Looks, Source};
use crate::doc::{Project, Shot};
use crate::geom::{Affine, IRect};
use crate::image::{Image, Px};
use crate::motion;
use crate::pic::{limited, mix, Pic, Rgba, CLEAR};
use crate::regions::{self, Request};
use crate::render::{self, Step};
use std::borrow::Cow;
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
    /// What part of a frame before or after that things are where they are, for
    /// what happens while a shutter is open. The drawings stay the same.
    pub off: f32,
    /// 1 is the size of the project. The preview uses less.
    pub scale: f32,
    /// With the paper colour, or on nothing.
    pub paper: bool,
    pub looks: Looks,
    /// Shows the result of this node instead of the output. For a node in a
    /// node group see [`group::inside`].
    pub node: Option<u64>,
    /// Gives up when this becomes true.
    pub cancel: Option<&'a AtomicBool>,
    /// Remembers what nodes made of the same pictures before.
    pub memo: Option<&'a Mutex<Memo>>,
}

impl<'a> Scene<'a> {
    pub fn new(project: &'a Project, shot: &'a Shot, frame: u32) -> Self {
        let looks = Looks::All;
        Scene { project, shot, frame, off: 0.0, scale: 1.0, paper: true, looks, node: None, cancel: None, memo: None }
    }

    /// Size of the finished picture.
    pub fn size(&self) -> (u32, u32) {
        let s = |v: u32| (v as f32 * self.scale).round().max(1.0) as u32;
        (s(self.project.width), s(self.project.height))
    }
    /// From pixels of the project to those of the result. It fills whole
    /// pixels, so that the last row is not covered in part only.
    pub fn reduce(&self) -> Affine {
        let (w, h) = self.size();
        Affine::scale(w as f32 / self.project.width as f32, h as f32 / self.project.height as f32)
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
    pub(super) fn cancelled(&self) -> bool {
        self.cancel.is_some_and(|c| c.load(Ordering::Relaxed))
    }
    pub fn paper_rgba(&self) -> [f32; 4] {
        render::paper_rgba(self.project.background.filter(|_| self.paper))
    }

    /// From the paper to the result, for things that move with the camera as
    /// much as `depth` says.
    pub fn camera(&self, depth: f32) -> Affine {
        let canvas = self.project.canvas();
        let pose = self.shot.camera.near(self.frame as i32, self.off);
        pose.to_frame(canvas, depth).then(&self.reduce())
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

    /// Layers in place, for `rect` of the result. Of that `seen` is what can
    /// end up in the picture.
    pub(super) fn layers(&self, source: &Source, paper: bool, camera: bool, rect: IRect, seen: IRect) -> Pic {
        let layers = &self.shot.layers;
        let area = self.project.stage(self.shot);
        let colored = |i: usize| -> Option<Arc<Image>> { regions::colored(layers, i, self.frame, area) };
        let steps = render::steps_of(layers, (self.frame, self.off), &[], &colored, &|i| self.keeps(source, i));
        let places: Vec<Affine> = (0..layers.len()).map(|i| self.place(i, camera)).collect();
        let place = |i: usize| places[i];
        let paper = if paper { self.paper_rgba() } else { CLEAR };
        let pic = stage::view(&steps, &place, rect, paper);
        if paper[3] == 0.0 {
            return go_on(pic, seen, None);
        }
        // Paper is not paint, so look again where there is any.
        let ends = stage::places(&steps, &place);
        let paint = |strip: IRect| {
            let near = |(s, end): (&Step, &Affine)| match s {
                Step::Draw { image, .. } => !end.map_rect(&image.tile_bounds()).inflate(4).intersect(&strip).is_empty(),
                _ => false,
            };
            steps.iter().zip(&ends).any(near).then(|| stage::view(&steps, &place, strip, CLEAR))
        };
        go_on(pic, seen, Some((paper, &paint)))
    }

    /// Takes what is drawn on a layer to where it is seen.
    pub(super) fn on_screen(&self, idx: usize) -> Affine {
        let own = motion::place_near(&self.shot.layers, idx, self.frame, self.off);
        own.unwrap_or(Affine::IDENTITY).then(&self.place(idx, true))
    }

    fn place(&self, idx: usize, camera: bool) -> Affine {
        if camera {
            self.camera(self.depth_of(idx))
        } else {
            self.reduce()
        }
    }

    /// A number that is the same for frames that show the same layers in the
    /// same place.
    pub(super) fn layers_stamp(&self, source: &Source, paper: bool, camera: bool) -> u64 {
        let mut h = DefaultHasher::new();
        let area = self.project.stage(self.shot);
        let layers = &self.shot.layers;
        for (i, l) in layers.iter().enumerate() {
            let opacity = l.opacity * motion::of(layers, i).opacity(self.frame as i32);
            (l.visible, opacity.to_bits(), l.blend, l.clip, l.depth, l.folder).hash(&mut h);
            if l.folder || !self.shot.shown(i) || !self.keeps(source, i) {
                continue;
            }
            match &l.coloring {
                Some(_) => Request::new(layers, i, self.frame, area).map(|r| r.key()).hash(&mut h),
                None => l.resolve(self.frame).map(|n| l.instances[n].image.rev()).hash(&mut h),
            }
            hash_affine(&self.place(i, camera), &mut h);
            if let Some(m) = motion::place_near(layers, i, self.frame, self.off) {
                hash_affine(&m, &mut h);
            }
        }
        (paper && self.paper, self.project.background).hash(&mut h);
        h.finish()
    }
}

/// The colour of the paper, and what is painted on it in a part.
type Paint<'a> = (Rgba, &'a dyn Fn(IRect) -> Option<Pic>);

/// Lets a picture go on past what is seen of it where nothing is painted there,
/// with the colours at the edge. Most drawings end where the frame does, and
/// without this a blur or a glow would bring paper or nothing in from outside.
/// `paint` is needed if `pic` has paper in it.
pub(super) fn go_on(mut pic: Pic, seen: IRect, paint: Option<Paint>) -> Pic {
    let r = pic.rect;
    let s = seen.intersect(&r);
    if s == r || s.is_empty() {
        return pic;
    }
    let strips = [
        IRect::new(r.x0, r.y0, r.x1, s.y0),
        IRect::new(r.x0, s.y1, r.x1, r.y1),
        IRect::new(r.x0, s.y0, s.x0, s.y1),
        IRect::new(s.x1, s.y0, r.x1, s.y1),
    ];
    // In reduced pictures the outermost row is mixed with what is outside, so
    // take the next one.
    let near = |v: i32, a: i32, b: i32| if b - a > 2 { v.clamp(a + 1, b - 2) } else { v.clamp(a, b - 1) };
    let on_paper = paint.is_some();
    for strip in strips.into_iter().filter(|s| !s.is_empty()) {
        let bare = paint.and_then(|f| f.1(strip));
        let paper = paint.map_or(CLEAR, |f| f.0);
        let new = Pic::from_fn(strip, |x, y| {
            let (p, edge) = (pic.at(x, y), pic.at(near(x, s.x0, s.x1), near(y, s.y0, s.y1)));
            let a = match &bare {
                Some(b) => b.at(x, y)[3],
                None if on_paper => 0.0,
                None => p[3],
            };
            let k = (1.0 - a).clamp(0.0, 1.0);
            std::array::from_fn(|i| p[i] + (edge[i] - paper[i]) * k)
        });
        let (from, w) = ((strip.x0 - r.x0) as usize, strip.width() as usize);
        pic.rows(|y, row| {
            if (strip.y0..strip.y1).contains(&y) {
                row[from..from + w].copy_from_slice(new.row(y));
            }
        });
    }
    pic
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
    pub(crate) fn get(&mut self, key: u64) -> Option<Arc<Pic>> {
        self.clock += 1;
        let item = self.items.get_mut(&key)?;
        item.0 = self.clock;
        Some(item.1.clone())
    }
    pub(crate) fn put(&mut self, key: u64, pic: Arc<Pic>) {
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

/// A node at some moment. For a node that looks at several of them also one
/// step on the way of putting them together.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
struct Spot {
    /// Place in the look.
    node: usize,
    frame: u32,
    /// The bits of the part of a frame.
    off: u32,
    step: Option<usize>,
}

impl Spot {
    fn scene<'a>(&self, scene: &Scene<'a>) -> Scene<'a> {
        Scene { frame: self.frame, off: f32::from_bits(self.off), ..*scene }
    }
}

/// A node that takes part, with everything known before any pixel is made.
struct Part {
    spot: Spot,
    /// For each socket the part that feeds it. After those what was gathered
    /// from other moments. A step has the step before it and one picture.
    inputs: Vec<Option<usize>>,
    /// For a step, when its picture is from, and how many there are.
    of: (Moment, usize),
    /// What others need of it.
    rect: IRect,
    /// What of it can end up in the picture. The rest only has an influence.
    seen: IRect,
    /// Something that needs it goes by what is painted: see [`nodes::paper`].
    apart: bool,
    /// Same number, same result.
    stamp: u64,
}

impl Part {
    /// `scene` is the one of its moment.
    fn ctx<'a>(&self, scene: &'a Scene<'a>, look: &'a Look) -> Ctx<'a> {
        Ctx { node: &look.nodes[self.spot.node], scene, rect: self.rect, seen: self.seen, apart: self.apart }
    }
}

const NOTHING: IRect = IRect::new(0, 0, 0, 0);

/// The node whose result arrives over a link from `id`, past muted nodes and
/// bends.
pub(super) fn source_of(look: &Look, mut id: u64) -> Option<usize> {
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

/// For each node that `target` needs, what feeds its sockets. Links that would
/// go round in circles count as not there.
fn feeds(look: &Look, target: usize) -> HashMap<usize, Vec<Option<usize>>> {
    let mut done: HashMap<usize, Vec<Option<usize>>> = HashMap::new();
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
            todo.extend(from.iter().flatten().filter(|i| !done.contains_key(i) && !open.contains(i)));
            continue;
        }
        todo.pop();
        let from = from.into_iter().map(|i| i.filter(|i| done.contains_key(i))).collect();
        done.insert(at, from);
    }
    done
}

/// When nodes that look at many moments feed each other, there is no end to it.
/// From here on they only look at one.
const MANY: usize = 4000;

/// Lists the parts that `target` needs, each after its inputs.
fn parts(scene: &Scene, look: &Look, target: usize) -> Vec<Part> {
    let feeds = feeds(look, target);
    let mut out: Vec<Part> = Vec::new();
    let mut done: HashMap<Spot, usize> = HashMap::new();
    // What is on its way, with its inputs.
    type Way = (Vec<Option<Spot>>, (Moment, usize));
    let mut open: HashMap<Spot, Way> = HashMap::new();
    let times = |s: &Spot| {
        let scene = s.scene(scene);
        let node = &look.nodes[s.node];
        nodes::times(&Ctx { node, scene: &scene, rect: NOTHING, seen: NOTHING, apart: false }, look)
    };
    let sources = |s: Spot, full: bool| -> Way {
        let now = (s.frame, f32::from_bits(s.off));
        let there = |node: usize, at: Moment| Spot { node, frame: at.0, off: at.1.to_bits(), step: None };
        let from = &feeds[&s.node];
        match (times(&s), s.step) {
            (Times::Several(all), Some(step)) => {
                let before = step.checked_sub(1).map(|i| Spot { step: Some(i), ..s });
                (vec![before, from[0].map(|n| there(n, all[step]))], (all[step], all.len()))
            }
            (times, _) => {
                let at = if let Times::At(at) = times { at } else { now };
                let own = from.iter().enumerate();
                let mut own: Vec<_> = own.map(|(i, n)| n.map(|n| there(n, if i == 0 { at } else { now }))).collect();
                if let (Times::Several(all), false) = (times, full) {
                    own.push(all.len().checked_sub(1).map(|i| Spot { step: Some(i), ..s }));
                }
                (own, (now, 1))
            }
        }
    };
    let mut todo = vec![Spot { node: target, frame: scene.frame, off: scene.off.to_bits(), step: None }];
    while let Some(&at) = todo.last() {
        if done.contains_key(&at) {
            todo.pop();
            continue;
        }
        if let Some((from, of)) = open.get(&at) {
            todo.pop();
            let inputs = from.iter().map(|i| done.get(&(*i)?).copied()).collect();
            done.insert(at, out.len());
            out.push(Part { spot: at, inputs, of: *of, rect: NOTHING, seen: NOTHING, apart: false, stamp: 0 });
            continue;
        }
        let way = sources(at, open.len() > MANY);
        // The step before comes before the next picture, so that only one of
        // these has to be kept at a time.
        todo.extend(way.0.iter().rev().flatten().filter(|i| !done.contains_key(i)));
        open.insert(at, way);
    }
    out
}

/// Works out what each part has to deliver and gives it its number.
/// `apart` is for a result that names its paper instead of having it in it.
fn prepare(scene: &Scene, look: &Look, parts: &mut [Part], apart: bool) {
    if let Some(last) = parts.last_mut() {
        (last.rect, last.seen, last.apart) = (scene.rect(), scene.rect(), apart);
    }
    for i in (0..parts.len()).rev() {
        let scene = parts[i].spot.scene(scene);
        let ctx = parts[i].ctx(&scene, look);
        let plain = if parts[i].spot.step.is_some() { 0 } else { ctx.node.kind.spec().inputs.len() };
        let inputs = parts[i].inputs.clone();
        let linked = |socket: usize| inputs.get(socket).is_some_and(|f| f.is_some());
        for (socket, from) in inputs.iter().enumerate() {
            if let Some(from) = *from {
                let ask = socket < plain;
                let apart = match ask {
                    true => nodes::paper::way(&ctx, socket, &linked).asks(ctx.apart),
                    // Copies are of what is painted, everything else is as wanted.
                    false => ctx.apart || ctx.node.kind == Kind::Echo,
                };
                let need = if ask { nodes::needs(&ctx, socket) } else { ctx.rect };
                let seen = if ask { nodes::seen(&ctx, socket) } else { ctx.seen };
                parts[from].rect = scene.afford(parts[from].rect.union(&need));
                parts[from].seen = parts[from].seen.union(&seen);
                parts[from].apart |= apart;
            }
        }
    }
    // Moments that turn out to be alike are worked out only once.
    let mut same: HashMap<u64, usize> = HashMap::new();
    for i in 0..parts.len() {
        let scene = parts[i].spot.scene(scene);
        let ctx = parts[i].ctx(&scene, look);
        let mut h = DefaultHasher::new();
        (ctx.node.kind, ctx.rect, ctx.seen.intersect(&ctx.rect), ctx.apart, scene.size()).hash(&mut h);
        ctx.hash_values(&mut h);
        match parts[i].spot.step {
            // How far away it is decides about its strength.
            Some(step) => (step, parts[i].of.1, parts[i].of.0 .0.abs_diff(scene.frame)).hash(&mut h),
            None => nodes::stamp(&ctx).hash(&mut h),
        }
        for from in &parts[i].inputs {
            from.map(|f| parts[f].stamp).hash(&mut h);
        }
        let stamp = h.finish();
        parts[i].stamp = stamp;
        same.entry(stamp).or_insert(i);
    }
    for i in 0..parts.len() {
        let inputs = parts[i].inputs.iter().map(|f| f.map(|f| same[&parts[f].stamp])).collect();
        parts[i].inputs = inputs;
    }
}

/// The look and the place of the node to show, if there is anything to do.
pub(super) fn target<'a>(scene: &Scene<'a>) -> Option<(Cow<'a, Look>, usize)> {
    let look = group::shown_with(scene.project, scene.shot, scene.looks)?;
    let id = match scene.node.filter(|n| look.node(*n).is_some()) {
        Some(n) => n,
        None => look.output()?.id,
    };
    // A look without an output shows the plain picture, but one with an
    // output that nothing leads to shows nothing.
    let at = source_of(&look, id).or_else(|| look.nodes.iter().position(|n| n.id == id))?;
    Some((look, at))
}

/// A number that is the same for frames with the same finished picture. It
/// takes next to no time to work out.
pub fn stamp(scene: &Scene) -> u64 {
    let mut h = DefaultHasher::new();
    (scene.size(), scene.paper, scene.project.background).hash(&mut h);
    match target(scene) {
        Some((look, at)) => {
            let mut parts = parts(scene, &look, at);
            prepare(scene, &look, &mut parts, false);
            parts.last().map(|p| p.stamp).hash(&mut h);
        }
        None => scene.layers_stamp(&Source::Shot, true, true).hash(&mut h),
    }
    h.finish()
}

/// The finished picture. None if it was cancelled.
pub fn picture(scene: &Scene) -> Option<Pic> {
    let Some((look, at)) = target(scene) else {
        return (!scene.cancelled()).then(|| scene.layers(&Source::Shot, true, true, scene.rect(), scene.rect()));
    };
    let last = result(scene, &look, at, false)?;
    let paper = scene.paper_rgba();
    let last = Arc::try_unwrap(last).unwrap_or_else(|p| (*p).clone());
    if paper[3] == 0.0 {
        return Some(last.map(limited));
    }
    Some(last.map(|p| {
        let (p, k) = (limited(p), 1.0 - p[3]);
        std::array::from_fn(|i| p[i] + paper[i] * k)
    }))
}

/// What a node makes, as it goes into others.
pub(super) fn result(scene: &Scene, look: &Look, at: usize, apart: bool) -> Option<Arc<Pic>> {
    let mut parts = parts(scene, look, at);
    prepare(scene, look, &mut parts, apart);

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
        let now = part.spot.scene(scene);
        let ctx = part.ctx(&now, look);
        let pic = Arc::new(if part.spot.step.is_some() { gather(&ctx, part.of, inputs) } else { run(&ctx, inputs) });
        // What is only a step on the way will not be asked for again.
        if let Some(m) = scene.memo.filter(|_| part.spot.step.is_none() && now.off == 0.0) {
            m.lock().unwrap().put(part.stamp, pic.clone());
        }
        ready[i] = Some(pic);
    }
    if scene.cancelled() {
        return None;
    }
    ready.pop()?
}

/// One step of putting several moments together.
fn gather(ctx: &Ctx, (at, n): (Moment, usize), mut inputs: Vec<Option<Arc<Pic>>>) -> Pic {
    let before = inputs[0].take().map(|p| Arc::try_unwrap(p).unwrap_or_else(|p| (*p).clone()));
    let mut pic = inputs[1].take();
    if !ctx.apart {
        pic = pic.map(nodes::paper::together);
    }
    // Copies have no paper of their own.
    let paper = pic.as_ref().and_then(|p| p.paper).filter(|_| ctx.node.kind != Kind::Echo);
    let mut out = nodes::gather(ctx, at, n, before, pic.as_deref());
    out.paper = paper;
    out
}

fn run(ctx: &Ctx, inputs: Vec<Option<Arc<Pic>>>) -> Pic {
    if ctx.rect.is_empty() {
        return Pic::new(ctx.rect);
    }
    nodes::paper::around(ctx, inputs, faded)
}

/// A node with the fading that many of them have in common.
fn faded(ctx: &Ctx, inputs: &[Option<Arc<Pic>>]) -> Pic {
    let spec = ctx.node.kind.spec();
    if !spec.fades {
        return nodes::run(ctx, inputs);
    }
    let Some(before) = inputs[0].clone() else { return Pic::new(ctx.rect) };
    let (strength, mask) = (ctx.part("strength"), inputs[spec.inputs.len() - 1].clone());
    if strength <= 0.0 {
        return before.cropped(ctx.rect);
    }
    let after = nodes::run(ctx, inputs);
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
    final_px_with(project, shot, frame, paper, Looks::All)
}

/// The same with fewer looks.
pub fn final_px_with(project: &Project, shot: &Shot, frame: u32, paper: bool, looks: Looks) -> Vec<Px> {
    if super::is_plain_with(project, shot, looks) {
        return render::compose(project, shot, frame, paper);
    }
    let scene = Scene { paper, looks, ..Scene::new(project, shot, frame) };
    picture(&scene).expect("nobody can cancel it").to_px()
}

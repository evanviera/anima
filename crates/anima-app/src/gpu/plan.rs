//! Decides how a picture is put together on the graphics card.
//!
//! Folders are drawn on sheets of their own, as large as the canvas. Starting
//! to draw on another sheet is expensive for a graphics card, so all folders
//! that do not get in each other's way are drawn before the canvas is, and
//! those that do not overlap share a sheet. This goes on until something needs
//! what is on a sheet so far: then everything collected is drawn first, the
//! innermost folders before those around them.
//!
//! Only places with paint count, and what lies below a tile that nothing can be
//! seen through is left out.

use super::atlas::Slot;
use super::{Job, Op, Stats};
use anima_core::geom::Affine;
use anima_core::image::{tile_rect, Tile, TileKey};
use anima_core::{BlendMode, IRect};
use bytemuck::{Pod, Zeroable};
use std::collections::HashMap;
use std::sync::Arc;

/// So many sheets before the ones in use have to be freed.
const SHEETS: usize = 5;
const NONE: IRect = IRect::new(0, 0, 0, 0);
const ALL: IRect = IRect::new(i32::MIN / 4, i32::MIN / 4, i32::MAX / 4, i32::MAX / 4);

/// Must match the constants in the shader.
const ATOP: u32 = 256;
const MOVED: u32 = 512;
const SOLID: u32 = 1024;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Inst {
    dst: [f32; 2],
    src: [f32; 2],
    size: [f32; 2],
    tint: [f32; 4],
    opacity: f32,
    mode: u32,
    /// From the canvas to a source that is moved, or the only colour.
    back: [f32; 6],
}

/// Ways to combine what is drawn with what is there. All but the last are done
/// by the blend unit, which is a lot faster than reading a copy.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pipe {
    /// Premultiplied "over".
    Normal,
    /// The same, limited to where there is paint.
    Atop,
    /// Limited to where there is paint, or on a sheet that is full of it.
    Multiply,
    Screen,
    ScreenAtop,
    /// Erases, and reveals nothing.
    Remove,
    /// Cross-fade by a constant.
    Fade,
    /// Everything else, computed in the shader from a copy of the target.
    Blend,
}

impl Pipe {
    pub const COUNT: usize = 8;
    /// In the order of their numbers.
    pub const ALL: [Pipe; Pipe::COUNT] = [
        Pipe::Normal,
        Pipe::Atop,
        Pipe::Multiply,
        Pipe::Screen,
        Pipe::ScreenAtop,
        Pipe::Remove,
        Pipe::Fade,
        Pipe::Blend,
    ];

    /// `full` if there is paint everywhere on the sheet, `floor` is what
    /// erasing reveals.
    fn of(blend: BlendMode, atop: bool, full: bool, floor: [f32; 4]) -> Pipe {
        match blend {
            BlendMode::PassThrough => Pipe::Fade,
            BlendMode::Normal if atop => Pipe::Atop,
            BlendMode::Normal => Pipe::Normal,
            BlendMode::Multiply if atop || full => Pipe::Multiply,
            BlendMode::Screen if atop => Pipe::ScreenAtop,
            BlendMode::Screen => Pipe::Screen,
            BlendMode::Erase if floor[3] == 0.0 => Pipe::Remove,
            // The same as painting with the colour of the paper.
            BlendMode::Erase if floor[3] == 1.0 => Pipe::Normal,
            _ => Pipe::Blend,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Source {
    /// It does not matter.
    Any,
    Page(u32),
    Sheet(usize),
}

pub struct Draw {
    pub pipe: Pipe,
    pub source: Source,
    pub range: std::ops::Range<u32>,
    /// Nothing outside of this is touched.
    pub clip: IRect,
    pub fade: f32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Start {
    /// Fills the dirty area with paper.
    Paper,
    /// A sheet without anything on it.
    Clear,
    /// Copies a part of another sheet first.
    Copy(usize, IRect),
    /// Copies a part of this sheet to its backdrop first, for a `Blend` draw.
    Backdrop(IRect),
    Load,
}

/// Everything that is drawn on a sheet in one go.
pub struct Pass {
    pub start: Start,
    pub sheet: usize,
    pub draws: Vec<Draw>,
    depth: usize,
}

#[derive(Default)]
pub struct Plan {
    pub passes: Vec<Pass>,
    pub inst: Vec<Inst>,
    /// How many are needed. The first one is the canvas.
    pub sheets: usize,
}

/// A folder that is being drawn, or the canvas.
struct Open {
    sheet: usize,
    /// What erasing reveals on it, where there is paper.
    floor: [f32; 4],
    /// Whether there is paint everywhere that counts.
    full: bool,
    /// The part that is worked on.
    dirty: IRect,
    /// Where it goes when it is done.
    place: Option<Affine>,
    /// Where there may be anything.
    paint: IRect,
}

/// What a sheet holds that is still needed.
enum Use {
    Free,
    /// Started empty, and folders of this depth have these parts of it.
    Shared(usize, Vec<IRect>),
    Taken,
}

struct Sheet {
    /// Folders on it that are not done yet.
    open: usize,
    state: Use,
}

struct Planner {
    plan: Plan,
    /// What is collected, one for each sheet.
    batch: Vec<Pass>,
    open: Vec<Open>,
    sheets: Vec<Sheet>,
}

impl Planner {
    /// Everything collected so far gets drawn.
    fn flush(&mut self) {
        self.batch.sort_by_key(|p| std::cmp::Reverse(p.depth));
        self.plan.passes.append(&mut self.batch);
        for s in &mut self.sheets {
            s.state = if s.open > 0 { Use::Taken } else { Use::Free };
        }
    }

    /// The sheet for a new folder.
    fn sheet(&mut self, part: IRect, start: Start) -> usize {
        let depth = self.open.len();
        let free = |s: &Sheet| matches!(s.state, Use::Free);
        let mut at = None;
        if start == Start::Clear {
            at = self.sheets.iter().position(|s| match &s.state {
                Use::Shared(d, parts) => *d == depth && parts.iter().all(|p| p.intersect(&part).is_empty()),
                _ => false,
            });
        }
        let shared = at.is_some();
        at = at.or_else(|| self.sheets.iter().position(free));
        if at.is_none() && self.sheets.len() >= SHEETS {
            self.flush();
            at = self.sheets.iter().position(free);
        }
        let at = at.unwrap_or_else(|| {
            self.sheets.push(Sheet { open: 0, state: Use::Free });
            self.sheets.len() - 1
        });
        let s = &mut self.sheets[at];
        s.open += 1;
        match &mut s.state {
            Use::Shared(_, parts) => parts.push(part),
            state if start == Start::Clear => *state = Use::Shared(depth, vec![part]),
            state => *state = Use::Taken,
        }
        if !shared {
            self.batch.push(Pass { start, sheet: at, draws: Vec::new(), depth });
        }
        at
    }

    /// What is collected for the sheet that is drawn on now.
    fn pass(&mut self) -> &mut Pass {
        let (sheet, depth) = (self.top().sheet, self.open.len() - 1);
        let at = self.batch.iter().position(|p| p.sheet == sheet).unwrap_or_else(|| {
            self.batch.push(Pass { start: Start::Load, sheet, draws: Vec::new(), depth });
            self.batch.len() - 1
        });
        &mut self.batch[at]
    }

    fn top(&self) -> &Open {
        self.open.last().expect("the canvas is always open")
    }

    /// Gets a copy of `part` ready for the shader to read.
    fn backdrop(&mut self, part: IRect) {
        if self.batch.iter().any(|p| p.sheet == self.top().sheet) {
            self.flush();
        }
        self.pass().start = Start::Backdrop(part);
    }

    fn draw(&mut self, pipe: Pipe, source: Source, fade: f32, inst: Inst) {
        let clip = self.top().dirty;
        let at = self.plan.inst.len() as u32;
        self.plan.inst.push(inst);
        let draws = &mut self.pass().draws;
        match draws.last_mut() {
            Some(d)
                if (d.pipe, d.clip, d.fade, d.range.end) == (pipe, clip, fade, at)
                    && (d.source == source || d.source == Source::Any || source == Source::Any) =>
            {
                if d.source == Source::Any {
                    d.source = source;
                }
                d.range.end = at + 1;
            }
            _ => draws.push(Draw { pipe, source, range: at..at + 1, clip, fade }),
        }
    }
}

/// What is known before anything is drawn.
struct Overview {
    /// For each `Push`: where the folder ends, and where there is paint on it.
    folders: Vec<(usize, IRect)>,
    /// The last op that covers a tile of the canvas.
    covered: HashMap<TileKey, usize>,
}

impl Overview {
    fn new(job: &Job, dirty: IRect) -> Overview {
        let mut covered = HashMap::new();
        let mut depth = 0;
        for (i, op) in job.ops.iter().enumerate() {
            match op {
                Op::Push { .. } => depth += 1,
                Op::Pop { .. } => depth -= 1,
                Op::Draw(d) if depth == 0 && d.blend == BlendMode::Normal && !d.atop && d.opacity >= 1.0 => {
                    let covers =
                        |(k, t): &(TileKey, &Arc<Tile>)| t.is_opaque() && !tile_rect(*k).intersect(&dirty).is_empty();
                    covered.extend(d.image.tiles().filter(covers).map(|(k, _)| (k, i)));
                }
                Op::Draw(_) => {}
            }
        }
        let mut out = Overview { folders: vec![(0, NONE); job.ops.len()], covered };
        let mut open: Vec<(usize, bool, IRect)> = Vec::new();
        for (i, op) in job.ops.iter().enumerate() {
            match op {
                Op::Push { place, .. } => {
                    let moved = place.is_some() || open.last().is_some_and(|o| o.1);
                    open.push((i, moved, NONE));
                }
                Op::Draw(d) => {
                    let Some((_, moved, r)) = open.last_mut() else { continue };
                    let keys = d.image.tiles().map(|(k, _)| k).filter(|k| *moved || !out.hidden(*k, i));
                    *r = keys.fold(*r, |r, k| r.union(&tile_rect(k)));
                }
                Op::Pop { .. } => {
                    let (at, _, r) = open.pop().expect("groups are complete");
                    let r = r.intersect(&job.area);
                    out.folders[at] = (i, r);
                    let Op::Push { place, .. } = &job.ops[at] else { unreachable!() };
                    if let Some(below) = open.last_mut() {
                        below.2 = below.2.union(&place.map_or(r, |m| target_of(&m, r)));
                    }
                }
            }
        }
        out
    }

    fn hidden(&self, key: TileKey, op: usize) -> bool {
        self.covered.get(&key).is_some_and(|by| *by > op)
    }
}

/// `slot` tells where in the atlas a tile is.
pub fn plan(job: &Job, dirty: IRect, slot: &mut dyn FnMut(&Arc<Tile>) -> Slot) -> Plan {
    let known = Overview::new(job, dirty);
    let origin = (job.area.x0, job.area.y0);
    let place =
        |r: IRect| ([(r.x0 - origin.0) as f32, (r.y0 - origin.1) as f32], [r.width() as f32, r.height() as f32]);
    let full = job.paper[3] == 1.0 && dirty.intersect(&job.sheet) == dirty;
    let mut p = Planner {
        plan: Plan::default(),
        batch: vec![Pass { start: Start::Paper, sheet: 0, draws: Vec::new(), depth: 0 }],
        open: vec![Open { sheet: 0, floor: job.paper, full, dirty, place: None, paint: job.area }],
        sheets: vec![Sheet { open: 1, state: Use::Taken }],
    };
    let mut at = 0;
    while at < job.ops.len() {
        let i = at;
        at += 1;
        match &job.ops[i] {
            Op::Push { copy, place } => {
                let (end, paint) = known.folders[i];
                let below = p.top();
                let part = place.map_or(below.dirty, |m| m.invert().map_or(NONE, |b| source(&b, below.dirty)));
                let part = part.intersect(&paint);
                if part.is_empty() {
                    at = end + 1;
                    continue;
                }
                let (floor, full) = if *copy { (below.floor, below.full) } else { ([0.0; 4], false) };
                let sheet = if *copy {
                    let from = below.sheet;
                    if p.batch.iter().any(|p| p.sheet == from) {
                        p.flush();
                    }
                    p.sheet(part, Start::Copy(from, part))
                } else {
                    // Something moved looks past its edges.
                    p.sheet(if place.is_some() { ALL } else { part }, Start::Clear)
                };
                p.open.push(Open { sheet, floor, full, dirty: part, place: *place, paint });
            }
            Op::Pop { opacity, blend, atop } => {
                let done = p.open.pop().expect("groups are complete");
                let below = p.top();
                let (mut to, mut back, mut mode) = (done.dirty, [0.0; 6], blend.index());
                if *atop {
                    mode |= ATOP;
                }
                if let Some(m) = done.place {
                    to = target_of(&m, done.paint).intersect(&job.area);
                    let (x, y) = (origin.0 as f32, origin.1 as f32);
                    let local = Affine::translate(x, y).then(&m).then(&Affine::translate(-x, -y));
                    match local.invert() {
                        Some(b) => back = [b.a, b.c, b.e, b.b, b.d, b.f],
                        None => to = NONE,
                    }
                    mode |= MOVED;
                }
                let to = to.intersect(&below.dirty);
                let (floor, full) = (below.floor, below.full);
                if !to.is_empty() {
                    let pieces = parts(to, job.sheet, *blend);
                    let pipe = |bare: bool| Pipe::of(*blend, *atop, full, if bare { [0.0; 4] } else { floor });
                    if pieces.iter().any(|(_, bare)| pipe(*bare) == Pipe::Blend) {
                        p.backdrop(to);
                    }
                    for (r, bare) in pieces {
                        let (dst, size) = place(r);
                        let tint = revealed(*blend, if bare { [0.0; 4] } else { floor }).unwrap_or([0.0; 4]);
                        let inst = Inst { dst, src: dst, size, tint, opacity: *opacity, mode, back };
                        p.draw(pipe(bare), Source::Sheet(done.sheet), *opacity, inst);
                    }
                }
                p.sheets[done.sheet].open -= 1;
            }
            Op::Draw(item) => {
                let (dirty, floor, full) = (p.top().dirty, p.top().floor, p.top().full);
                let free = p.open.iter().any(|o| o.place.is_some());
                let mut seen = NONE;
                let tiles = item.image.tiles().filter(|(k, _)| free || !known.hidden(*k, i));
                let mut tiles: Vec<(Option<Slot>, TileKey, &Arc<Tile>)> = tiles
                    .filter(|(k, _)| !tile_rect(*k).intersect(&dirty).is_empty())
                    .map(|(k, t)| {
                        seen = seen.union(&tile_rect(k));
                        (t.color().is_none().then(|| slot(t)), k, t)
                    })
                    .collect();
                if tiles.is_empty() {
                    continue;
                }
                tiles.sort_by_key(|(s, ..)| s.map_or(u32::MAX, |s| s.page));
                let pipe = |bare: bool| Pipe::of(item.blend, item.atop, full, if bare { [0.0; 4] } else { floor });
                if pipe(false) == Pipe::Blend {
                    p.backdrop(seen.intersect(&dirty));
                }
                for (slot, key, t) in tiles {
                    let tile = tile_rect(key);
                    for (r, bare) in parts(tile, job.sheet, item.blend) {
                        let (dst, size) = place(r);
                        let mut mode = item.blend.index() | if item.atop { ATOP } else { 0 };
                        let (mut src, mut back) = ([0.0; 2], [0.0; 6]);
                        if let Some(s) = slot {
                            let [x, y] = s.origin();
                            src = [x + (r.x0 - tile.x0) as f32, y + (r.y0 - tile.y0) as f32];
                        } else {
                            let c = t.color().unwrap_or_default().map(|c| c as f32 / 255.0);
                            back[..4].copy_from_slice(&c);
                            mode |= SOLID;
                        }
                        let tint = revealed(item.blend, if bare { [0.0; 4] } else { floor }).unwrap_or(item.tint);
                        let inst = Inst { dst, src, size, tint, opacity: item.opacity, mode, back };
                        p.draw(pipe(bare), slot.map_or(Source::Any, |s| Source::Page(s.page)), 1.0, inst);
                    }
                }
            }
        }
    }
    p.flush();
    p.plan.passes.retain(|p| !(p.draws.is_empty() && p.start == Start::Load));
    p.plan.sheets = p.sheets.len();
    p.plan
}

/// For erasing: the colour to paint with instead.
fn revealed(blend: BlendMode, floor: [f32; 4]) -> Option<[f32; 4]> {
    (blend == BlendMode::Erase).then_some(floor)
}

impl Plan {
    pub fn count(&self, stats: &mut Stats) {
        stats.tiles_drawn = self.inst.len();
        stats.passes = self.passes.len();
        for p in &self.passes {
            if let Start::Copy(_, r) | Start::Backdrop(r) = p.start {
                stats.copied += r.area();
            }
            for d in &p.draws {
                let size = |i: &Inst| (i.size[0] * i.size[1]) as usize;
                let all: usize = self.inst[d.range.start as usize..d.range.end as usize].iter().map(size).sum();
                stats.filled += all.min(d.clip.area() * d.range.len());
            }
        }
    }
}

/// Where the matching `Pop` is.
fn end_of(ops: &[Op], push: usize) -> usize {
    let mut depth = 0;
    let after = ops[push..].iter().position(|op| {
        depth += match op {
            Op::Push { .. } => 1,
            Op::Pop { .. } => -1,
            Op::Draw(_) => 0,
        };
        depth == 0
    });
    push + after.expect("groups are complete")
}

/// Where there may be paint on the sheet that these are drawn on.
fn painted(ops: &[Op]) -> IRect {
    let mut open: Vec<Option<Affine>> = vec![None];
    ops.iter().fold(NONE, |out, op| {
        match op {
            Op::Push { place, .. } => open.push(anima_core::motion::join(*place, open[open.len() - 1])),
            Op::Pop { .. } => _ = open.pop(),
            Op::Draw(d) => {
                let r = d.image.tile_bounds();
                return out.union(&open[open.len() - 1].map_or(r, |m| target_of(&m, r)));
            }
        }
        out
    })
}

/// Union of all tiles that differ between two frames, where they are seen.
pub fn changed_area(a: &[Op], b: &[Op], canvas: IRect) -> IRect {
    let mut out = NONE;
    // The way from each open sheet to the canvas.
    let mut open: Vec<Option<Affine>> = vec![None];
    let mut at = 0;
    while at < a.len().max(b.len()) {
        let i = at;
        at += 1;
        let seen = |r: IRect| open[open.len() - 1].map_or(r, |m| target_of(&m, r));
        match (a.get(i), b.get(i)) {
            (Some(Op::Draw(a)), Some(Op::Draw(b)))
                if (a.opacity, a.blend, a.atop, a.tint) == (b.opacity, b.blend, b.atop, b.tint) =>
            {
                if a.image.rev() == b.image.rev() {
                    continue;
                }
                // Both are sorted by key: walk them together.
                let (mut old, mut new) = (a.image.tiles().peekable(), b.image.tiles().peekable());
                loop {
                    let key = match (old.peek(), new.peek()) {
                        (Some(x), Some(y)) => x.0.min(y.0),
                        (Some(x), None) | (None, Some(x)) => x.0,
                        (None, None) => break,
                    };
                    let (x, y) = (old.next_if(|x| x.0 == key), new.next_if(|y| y.0 == key));
                    if x.map(|x| x.1.id()) != y.map(|y| y.1.id()) {
                        out = out.union(&seen(tile_rect(key)));
                    }
                }
            }
            (Some(Op::Push { copy: c, place: p }), Some(Op::Push { copy, place })) if c == copy => {
                let (end, other) = (end_of(a, i), end_of(b, i));
                let mixes = |op: &Op| match op {
                    Op::Pop { opacity, blend, atop } => Some((*opacity, *blend, *atop)),
                    _ => None,
                };
                if p == place && end == other && mixes(&a[end]) == mixes(&b[end]) {
                    open.push(anima_core::motion::join(*place, open[open.len() - 1]));
                } else if !copy && end == other {
                    // All of it moves or looks different, but nothing else.
                    out = out.union(&seen(painted(&a[i..=end]))).union(&seen(painted(&b[i..=end])));
                    at = end + 1;
                } else {
                    return canvas;
                }
            }
            (Some(Op::Pop { .. }), Some(Op::Pop { .. })) => _ = open.pop(),
            (a, b) => {
                for op in [a, b].into_iter().flatten() {
                    // A folder changed; its area is not tracked.
                    let Op::Draw(d) = op else { return canvas };
                    out = out.union(&seen(d.image.tile_bounds()));
                }
            }
        }
    }
    out.intersect(&canvas)
}

/// Everything that counts for the pixels in `to`. `back` leads to the source.
fn source(back: &Affine, to: IRect) -> IRect {
    let shrink = back.a.hypot(back.c).max(back.b.hypot(back.d)).clamp(1.0, 1e4);
    back.map_rect(&to).inflate(4 * shrink.ceil() as i32 + 2)
}

/// Where the pixels in `from` end up, with all that they have an effect on.
fn target_of(m: &Affine, from: IRect) -> IRect {
    m.map_rect(&from.inflate(2)).inflate(3)
}

/// The part of the paper that has to be worked on for all that is drawn, and
/// for what is seen of it in `view`.
pub fn needed(ops: &[Op], view: IRect) -> IRect {
    let none = IRect::new(0, 0, 0, 0);
    let mut out = none;
    let mut open: Vec<(IRect, Option<Affine>)> = vec![(none, None)];
    for op in ops {
        match op {
            Op::Draw(d) => {
                let r = d.image.tile_bounds();
                let top = open.last_mut().expect("there is always one");
                top.0 = top.0.union(&r);
                out = out.union(&r);
            }
            Op::Push { place, .. } => open.push((none, *place)),
            Op::Pop { .. } => {
                let (r, place) = open.pop().expect("groups are complete");
                let last = open.last_mut().expect("groups are complete");
                let to = place.map_or(r, |m| target_of(&m, r).intersect(&view));
                last.0 = last.0.union(&to);
                out = out.union(&to);
            }
        }
    }
    out
}

/// Splits what is erased where the paper ends, as something else shows on the
/// other side. True for parts without paper.
fn parts(r: IRect, sheet: IRect, blend: BlendMode) -> Vec<(IRect, bool)> {
    let paper = r.intersect(&sheet);
    if blend != BlendMode::Erase || paper == r {
        return vec![(r, false)];
    }
    if paper.is_empty() {
        return vec![(r, true)];
    }
    let around = [
        IRect::new(r.x0, r.y0, r.x1, paper.y0),
        IRect::new(r.x0, paper.y1, r.x1, r.y1),
        IRect::new(r.x0, paper.y0, paper.x0, paper.y1),
        IRect::new(paper.x1, paper.y0, r.x1, paper.y1),
    ];
    let mut out: Vec<_> = around.into_iter().filter(|r| !r.is_empty()).map(|r| (r, true)).collect();
    out.push((paper, false));
    out
}

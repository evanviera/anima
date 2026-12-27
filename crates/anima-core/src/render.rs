//! CPU compositor: exports, fills, thumbnails and layer merges. The viewport
//! uses the GPU version in the app crate; both implement the same maths.

use crate::blend::{over, over_row, BlendMode};
use crate::color::to_u8;
use crate::comp;
use crate::doc::{Layer, Project, Shot};
use crate::geom::{Affine, IRect};
use crate::image::{tile_rect, tiles_in, Image, Look, Px, TileKey, CELL, SMALL, TILE, TILE_LEN, TILE_US};
use crate::motion;
use crate::pic::{self, Pic};
use crate::regions;
use rayon::prelude::*;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::Arc;

/// One instruction of the compositing program for a frame. Folders and
/// clipping are expressed with `Push` / `Pop`, so that the compositors (this
/// one and the GPU one) only need a stack of canvases.
#[derive(Clone, Debug)]
pub enum Step {
    Draw {
        layer: usize,
        image: Arc<Image>,
        opacity: f32,
        blend: BlendMode,
        atop: bool,
    },
    /// Start a new canvas: empty, or a copy of the current one. With a place,
    /// what is put on it moves there before it goes onto the one below.
    Push {
        copy: bool,
        place: Option<Affine>,
    },
    /// Composite the top canvas onto the one below it. `PassThrough` fades
    /// between the two, which is only used after a copying push.
    Pop {
        opacity: f32,
        blend: BlendMode,
        atop: bool,
    },
}

/// The compositing program for `frame`. `live` replaces the drawings of some
/// layers, for a stroke in progress. `colored` is asked for the picture of
/// layers that colour in lines; see [`colors`].
pub fn steps(
    layers: &[Arc<Layer>],
    frame: u32,
    live: &[(usize, &Arc<Image>)],
    colored: &dyn Fn(usize) -> Option<Arc<Image>>,
) -> Vec<Step> {
    steps_of(layers, (frame, 0.0), live, colored, &|_| true)
}

/// The same with only the layers that `keep` lets through. What they are
/// blended with inside their folders is left out with the others. Moves can be
/// asked for a part of a frame before or after it.
pub fn steps_of(
    layers: &[Arc<Layer>],
    (frame, off): (u32, f32),
    live: &[(usize, &Arc<Image>)],
    colored: &dyn Fn(usize) -> Option<Arc<Image>>,
    keep: &dyn Fn(usize) -> bool,
) -> Vec<Step> {
    let depth = layers.iter().map(|l| l.depth).min().unwrap_or(0);
    let mut p = Program { layers, frame, off, live, colored, keep, out: Vec::new(), open: None };
    p.run(0..layers.len(), depth, None);
    p.out
}

/// Works out coloured in layers on the spot, for [`steps`].
pub fn colors(layers: &[Arc<Layer>], frame: u32, canvas: IRect) -> impl Fn(usize) -> Option<Arc<Image>> + '_ {
    move |idx| regions::colored(layers, idx, frame, canvas)
}

struct Program<'a> {
    layers: &'a [Arc<Layer>],
    frame: u32,
    off: f32,
    live: &'a [(usize, &'a Arc<Image>)],
    colored: &'a dyn Fn(usize) -> Option<Arc<Image>>,
    keep: &'a dyn Fn(usize) -> bool,
    out: Vec<Step>,
    /// The last step ends a group of moved layers that others with the same
    /// place can join: where that step is, and the place.
    open: Option<(usize, Affine)>,
}

impl Program<'_> {
    /// `place` is where the folders around these layers take them.
    fn run(&mut self, range: Range<usize>, depth: u8, place: Option<Affine>) {
        // Each sibling together with the start of its contents.
        let mut start = range.start;
        let mut siblings: Vec<(usize, usize)> = Vec::new();
        for i in range {
            if self.layers[i].depth <= depth {
                siblings.push((start, i));
                start = i + 1;
            }
        }
        let mut at = 0;
        while at < siblings.len() {
            let base = siblings[at];
            let mut end = at + 1;
            while end < siblings.len() && self.layers[siblings[end].1].clip {
                end += 1;
            }
            let clipped = &siblings[at + 1..end];
            at = end;
            let l = &self.layers[base.1];
            let opacity = self.opacity(base.1);
            if opacity <= 0.0 {
                continue;
            }
            let clipped: Vec<_> =
                clipped.iter().map(|c| (*c, self.opacity(c.1), self.place(c.1, place))).filter(|c| c.1 > 0.0).collect();
            let own = self.place(base.1, place);
            // What moves together is put together first.
            let all = own.filter(|p| clipped.iter().all(|c| c.2 == Some(*p)));
            let apart = |p: Option<Affine>| if all.is_some() { None } else { p };
            let (top, open) = (self.out.len(), self.open);
            self.out.push(Step::Push { copy: false, place: all });
            if self.emit(base, 1.0, BlendMode::Normal, false, apart(own)) {
                let bare = self.out.len();
                for (c, opacity, place) in &clipped {
                    self.emit(*c, *opacity, self.layers[c.1].blend, true, apart(*place));
                }
                if self.out.len() > bare {
                    let blend = if l.blend == BlendMode::PassThrough { BlendMode::Normal } else { l.blend };
                    self.out.push(Step::Pop { opacity, blend, atop: false });
                    continue;
                }
            }
            // Nothing clipped to it: no canvas of its own needed.
            self.out.truncate(top);
            self.open = open;
            self.emit(base, opacity, l.blend, false, own);
        }
    }

    /// 0 if it is hidden.
    fn opacity(&self, idx: usize) -> f32 {
        let l = &self.layers[idx];
        if l.visible {
            l.opacity * motion::of(self.layers, idx).opacity(self.frame as i32)
        } else {
            0.0
        }
    }

    fn place(&self, idx: usize, around: Option<Affine>) -> Option<Affine> {
        motion::join(motion::of(self.layers, idx).place_near(self.frame as i32, self.off), around)
    }

    /// Adds a layer or folder that is seen at `place`. False if it shows
    /// nothing.
    fn emit(
        &mut self,
        (start, idx): (usize, usize),
        opacity: f32,
        blend: BlendMode,
        atop: bool,
        place: Option<Affine>,
    ) -> bool {
        let l = &self.layers[idx];
        let top = self.out.len();
        if !l.folder {
            if !(self.keep)(idx) {
                return false;
            }
            let image = match self.live.iter().find(|(i, _)| *i == idx) {
                _ if l.coloring.is_some() => (self.colored)(idx),
                Some((_, image)) => Some((*image).clone()),
                None => l.resolve(self.frame).map(|i| l.instances[i].image.clone()),
            };
            let Some(image) = image else { return false };
            if image.is_blank() {
                return false;
            }
            let Some(place) = place else {
                self.out.push(Step::Draw { layer: idx, image, opacity, blend, atop });
                return true;
            };
            // As sharp edges ring a little, it has to fade after it is moved.
            if blend != BlendMode::Normal || atop || opacity < 1.0 {
                self.out.push(Step::Push { copy: false, place: Some(place) });
                self.out.push(Step::Draw { layer: idx, image, opacity: 1.0, blend: BlendMode::Normal, atop: false });
                self.out.push(Step::Pop { opacity, blend, atop });
                return true;
            }
            if self.open.is_some_and(|(at, there)| at + 1 == top && there == place) {
                self.out.pop();
            } else {
                self.out.push(Step::Push { copy: false, place: Some(place) });
            }
            self.out.push(Step::Draw { layer: idx, image, opacity, blend, atop });
            self.open = Some((self.out.len(), place));
            self.out.push(Step::Pop { opacity: 1.0, blend, atop });
            return true;
        }
        let through = blend == BlendMode::PassThrough && !atop;
        if through && opacity >= 1.0 {
            let before = self.out.len();
            self.run(start..idx, l.depth + 1, place);
            // It may have joined the group before.
            return self.out.len() > before;
        }
        // What it lets through is moved one by one.
        let (inner, own) = if through { (place, None) } else { (None, place) };
        self.out.push(Step::Push { copy: through, place: own });
        self.run(start..idx, l.depth + 1, inner);
        if self.out.len() == top + 1 {
            self.out.truncate(top);
            return false;
        }
        let blend = if blend == BlendMode::PassThrough && !through { BlendMode::Normal } else { blend };
        self.out.push(Step::Pop { opacity, blend, atop });
        true
    }
}

/// `image` moved to `place`, as far as it lands inside `area`. Whole pixels
/// are moved without any loss, everything else is as sharp as can be.
pub fn moved(image: &Image, place: &Affine, area: IRect) -> Image {
    let whole = |v: f32| (v - v.round()).abs() < 1e-3;
    if motion::same_place(place, &Affine::translate(place.e, place.f)) && whole(place.e) && whole(place.f) {
        return image.translated(place.e.round() as i32, place.f.round() as i32);
    }
    let bounds = image.content_bounds();
    let rect = place.map_rect(&bounds).inflate(2).intersect(&area);
    let Some(back) = place.invert().filter(|_| !bounds.is_empty() && !rect.is_empty()) else { return Image::new() };
    // Only what ends up inside, with some around it for the resampling.
    let k = back.a.hypot(back.c).max(back.b.hypot(back.d)).clamp(1.0, 1024.0);
    let from = back.map_rect(&rect).inflate(4 * k.ceil() as i32).intersect(&bounds);
    let pic = pic::warp(&Pic::from_px(from, &image.read_rect(from)), place, rect);
    Image::from_pixels(rect, &pic.to_px())
}

/// Puts everything that moves in place, as far as it is seen in `area`. What is
/// left can be drawn without moving anything.
fn settle(steps: &[Step], area: IRect) -> Cow<'_, [Step]> {
    if !steps.iter().any(|s| matches!(s, Step::Push { place: Some(_), .. })) {
        return Cow::Borrowed(steps);
    }
    let mut out = Vec::new();
    let mut at = 0;
    while at < steps.len() {
        let Step::Push { place: Some(place), .. } = &steps[at] else {
            out.push(steps[at].clone());
            at += 1;
            continue;
        };
        let end = group_end(steps, at);
        let (inner, last) = (&steps[at + 1..end], &steps[end]);
        at = end + 1;
        let image = match inner {
            [Step::Draw { image, opacity: 1.0, blend: BlendMode::Normal, .. }] => image.clone(),
            // Inside, no more is needed than what comes into view.
            _ => {
                let seen = place.invert().map_or(IRect::new(0, 0, 0, 0), |m| m.map_rect(&area).inflate(16));
                Arc::new(flatten_image(inner, seen))
            }
        };
        let layer = inner.iter().find_map(|s| if let Step::Draw { layer, .. } = s { Some(*layer) } else { None });
        let (Some(layer), Step::Pop { opacity, blend, atop }) = (layer, last) else { continue };
        let image = Arc::new(moved(&image, place, area));
        out.push(Step::Draw { layer, image, opacity: *opacity, blend: *blend, atop: *atop });
    }
    Cow::Owned(out)
}

/// The step that ends the group that begins at `at`.
pub(crate) fn group_end(steps: &[Step], at: usize) -> usize {
    let mut depth = 0;
    for (i, s) in steps.iter().enumerate().skip(at) {
        match s {
            Step::Draw { .. } => {}
            Step::Push { .. } => depth += 1,
            Step::Pop { .. } => depth -= 1,
        }
        if depth == 0 {
            return i;
        }
    }
    steps.len() - 1
}

/// The program as someone on a moved layer sees it: everything goes to `back`,
/// and what moves along with that layer is where it was drawn.
pub fn seen_from(steps: &[Step], back: &Affine) -> Vec<Step> {
    let mut out = Vec::new();
    let mut at = 0;
    while at < steps.len() {
        let end = group_end(steps, at);
        let group = &steps[at..=end];
        at = end + 1;
        match &group[0] {
            Step::Push { copy: false, place } => {
                let place = Some(place.map_or(*back, |p| p.then(back)));
                let place = place.filter(|p| !motion::same_place(p, &Affine::IDENTITY));
                out.push(Step::Push { copy: false, place });
                out.extend_from_slice(&group[1..]);
            }
            Step::Push { copy: true, .. } => {
                out.push(group[0].clone());
                out.extend(seen_from(&group[1..group.len() - 1], back));
                out.push(group[group.len() - 1].clone());
            }
            Step::Draw { layer, image, opacity, blend, atop } => {
                let (layer, image) = (*layer, image.clone());
                out.push(Step::Push { copy: false, place: Some(*back) });
                out.push(Step::Draw { layer, image, opacity: 1.0, blend: BlendMode::Normal, atop: false });
                out.push(Step::Pop { opacity: *opacity, blend: *blend, atop: *atop });
            }
            Step::Pop { .. } => {}
        }
    }
    out
}

type Canvas = Vec<[f32; 4]>;

/// How closely a tile is looked at.
#[derive(Clone, Copy, PartialEq)]
enum Detail {
    Full,
    /// One pixel for each cell of a [`Digest`](crate::image::Digest).
    Small,
}

/// The first step that counts for a tile: what lies under a drawing that
/// covers all of it does not. None if nothing is drawn.
fn first_step(steps: &[Step], key: TileKey) -> Option<usize> {
    let (mut depth, mut first) = (0, None);
    for (i, s) in steps.iter().enumerate() {
        match s {
            Step::Push { .. } => depth += 1,
            Step::Pop { .. } => depth -= 1,
            Step::Draw { image, opacity, blend, atop, .. } => {
                let Some(t) = image.tile(key) else { continue };
                if depth == 0 && *opacity >= 1.0 && *blend == BlendMode::Normal && !atop && t.is_opaque() {
                    first = Some(i);
                }
                first = first.or(Some(0));
            }
        }
    }
    first
}

/// Runs the program for one tile into `stack[0]`. False if nothing was drawn.
/// Places do not count here, see [`settle`].
fn run_tile(steps: &[Step], key: TileKey, paper: [f32; 4], stack: &mut Vec<Canvas>, detail: Detail) -> bool {
    let Some(first) = first_step(steps, key) else { return false };
    let steps = &steps[first..];
    let size = if detail == Detail::Full { TILE_LEN } else { SMALL * SMALL };
    // What erasing reveals: the paper, or nothing inside an isolated folder.
    let mut floor = vec![paper];
    let mut sp = 0;
    if stack.is_empty() {
        stack.push(vec![paper; size]);
    }
    stack[0].fill(paper);
    let mut rest = steps.iter().enumerate();
    while let Some((at, step)) = rest.next() {
        match step {
            Step::Draw { image, opacity, blend, atop, .. } => {
                let (opacity, blend, atop) = (*opacity, *blend, *atop);
                let Some(t) = image.tile(key) else { continue };
                let full = (detail == Detail::Full && t.look() != Look::Blank).then(|| t.px());
                let px = full.as_deref().unwrap_or_else(|| &t.digest().small);
                over_row(&mut stack[sp], px, opacity, blend, atop);
                if blend == BlendMode::Erase && floor[sp][3] > 0.0 {
                    for (d, s) in stack[sp].iter_mut().zip(px) {
                        let k = s[3] as f32 / 255.0 * opacity;
                        (0..4).for_each(|i| d[i] += floor[sp][i] * k);
                    }
                }
            }
            &Step::Push { copy, .. } => {
                if !copy {
                    // Folders that have nothing here can be left out.
                    let end = group_end(steps, at);
                    let here = |s: &Step| matches!(s, Step::Draw { image, .. } if image.tile(key).is_some());
                    if !steps[at..end].iter().any(here) {
                        rest.nth(end - at - 1);
                        continue;
                    }
                }
                sp += 1;
                if stack.len() == sp {
                    stack.push(vec![[0.0; 4]; size]);
                }
                let (low, top) = stack.split_at_mut(sp);
                if copy {
                    top[0].copy_from_slice(&low[sp - 1]);
                } else {
                    top[0].fill([0.0; 4]);
                }
                floor.push(if copy { floor[sp - 1] } else { [0.0; 4] });
            }
            &Step::Pop { opacity, blend, atop } => {
                let (low, top) = stack.split_at_mut(sp);
                let base = floor[sp - 1];
                for (d, s) in low[sp - 1].iter_mut().zip(&top[0]) {
                    if blend == BlendMode::PassThrough {
                        *d = std::array::from_fn(|i| d[i] + (s[i] - d[i]) * opacity);
                        continue;
                    }
                    let s = s.map(|c| c * opacity);
                    *d = over(*d, s, blend, atop);
                    if blend == BlendMode::Erase {
                        (0..4).for_each(|i| d[i] += base[i] * s[3]);
                    }
                }
                floor.pop();
                sp -= 1;
            }
        }
    }
    true
}

/// Flattens one frame to premultiplied pixels of canvas size.
pub fn compose(project: &Project, shot: &Shot, frame: u32, background: bool) -> Vec<Px> {
    let steps = steps(&shot.layers, frame, &[], &colors(&shot.layers, frame, project.canvas()));
    flatten(&steps, project.canvas(), project.background.filter(|_| background))
}

/// Colour of a single pixel.
pub fn sample(steps: &[Step], x: i32, y: i32, paper: Option<[u8; 3]>) -> Px {
    let paper = paper_rgba(paper);
    // Of each canvas its colour here, what erasing reveals and where on it this
    // pixel is.
    let mut stack = vec![(paper, paper, Some((x as f32 + 0.5, y as f32 + 0.5)))];
    for step in steps {
        let (now, floor, at) = *stack.last().expect("there is always one");
        match step {
            Step::Draw { image, opacity, blend, atop, .. } => {
                let Some((x, y)) = at else { continue };
                let px = image.get(x.floor() as i32, y.floor() as i32).map(|c| c as f32 / 255.0 * opacity);
                stack.last_mut().unwrap().0 = put(now, px, *blend, *atop, floor);
            }
            Step::Push { copy: true, .. } => stack.push((now, floor, at)),
            Step::Push { place, .. } => {
                let at = match place {
                    Some(m) => at.zip(m.invert()).map(|(p, m)| m.apply(p.0, p.1)),
                    None => at,
                };
                stack.push(([0.0; 4], [0.0; 4], at));
            }
            Step::Pop { opacity, blend, atop } => {
                stack.pop();
                let low = stack.last_mut().expect("groups are complete");
                low.0 = match blend {
                    BlendMode::PassThrough => std::array::from_fn(|i| low.0[i] + (now[i] - low.0[i]) * opacity),
                    _ => put(low.0, now.map(|c| c * opacity), *blend, *atop, low.1),
                };
            }
        }
    }
    stack[0].0.map(to_u8)
}

/// The topmost layer with paint within `reach` pixels of a point.
pub fn layer_at(steps: &[Step], x: f32, y: f32, reach: i32) -> Option<usize> {
    let mut found = None;
    let mut places = vec![Some(Affine::IDENTITY)];
    for s in steps {
        let now = places[places.len() - 1];
        match s {
            Step::Push { place, .. } => {
                let back = place.map_or(Some(Affine::IDENTITY), |m| m.invert());
                places.push(now.zip(back).map(|(a, b)| a.then(&b)));
            }
            Step::Pop { .. } => _ = places.pop(),
            Step::Draw { layer, image, .. } => {
                let paint = |m: Affine| {
                    let hit = |(dx, dy)| {
                        let p = m.apply(x.floor() + 0.5 + dx as f32, y.floor() + 0.5 + dy as f32);
                        image.get(p.0.floor() as i32, p.1.floor() as i32)[3] > 40
                    };
                    (-reach..=reach).any(|dy| (-reach..=reach).any(|dx| hit((dx, dy))))
                };
                if now.is_some_and(paint) {
                    found = Some(*layer);
                }
            }
        }
    }
    found
}

/// Blends one colour onto another. Erasing reveals `floor`.
fn put(low: [f32; 4], top: [f32; 4], blend: BlendMode, atop: bool, floor: [f32; 4]) -> [f32; 4] {
    let out = over(low, top, blend, atop);
    if blend == BlendMode::Erase {
        std::array::from_fn(|i| out[i] + floor[i] * top[3])
    } else {
        out
    }
}

/// Paper colour as the compositors use it.
pub fn paper_rgba(paper: Option<[u8; 3]>) -> [f32; 4] {
    match paper {
        Some(c) => [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, 1.0],
        None => [0.0; 4],
    }
}

/// Runs a compositing program over an area.
pub fn flatten(steps: &[Step], area: IRect, paper: Option<[u8; 3]>) -> Vec<Px> {
    let steps = &*settle(steps, area);
    let paper = paper_rgba(paper);
    let w = area.width() as usize;
    let mut out = vec![paper.map(to_u8); area.area()];
    if out.is_empty() {
        return out;
    }
    // Bands of tiles: the first one may be cut off at its top.
    let top = area.y0.rem_euclid(TILE) as usize;
    let mut bands = Vec::new();
    let mut rest = &mut out[..];
    let mut y = area.y0;
    while !rest.is_empty() {
        let h = if y == area.y0 { TILE_US - top } else { TILE_US }.min(rest.len() / w);
        let (band, more) = rest.split_at_mut(h * w);
        bands.push((y, band));
        rest = more;
        y += h as i32;
    }
    bands.into_par_iter().for_each(|(y0, rows)| {
        let mut stack = Vec::new();
        let band = IRect::new(area.x0, y0, area.x1, y0 + (rows.len() / w) as i32);
        for key in tiles_in(band) {
            if !run_tile(steps, key, paper, &mut stack, Detail::Full) {
                continue;
            }
            let t = tile_rect(key);
            let r = t.intersect(&band);
            let n = r.width() as usize;
            for y in r.y0..r.y1 {
                let d = (y - y0) as usize * w + (r.x0 - area.x0) as usize;
                let s = ((y - t.y0) * TILE + r.x0 - t.x0) as usize;
                for (o, a) in rows[d..d + n].iter_mut().zip(&stack[0][s..s + n]) {
                    *o = a.map(to_u8);
                }
            }
        }
    });
    out
}

/// Bounds of all tiles a program draws, where they end up.
pub fn painted(steps: &[Step]) -> IRect {
    let nothing = IRect::new(0, 0, 0, 0);
    let mut stack = vec![(nothing, None)];
    for s in steps {
        match s {
            Step::Draw { image, .. } => {
                let r = &mut stack.last_mut().expect("there is always one").0;
                *r = r.union(&image.tile_bounds());
            }
            Step::Push { place, .. } => stack.push((nothing, *place)),
            Step::Pop { .. } => {
                let (r, place) = stack.pop().expect("groups are complete");
                let r = place.map_or(r, |m: Affine| m.map_rect(&r));
                let low = &mut stack.last_mut().expect("groups are complete").0;
                *low = low.union(&r);
            }
        }
    }
    stack[0].0
}

/// Bounds of all tiles a program draws, where they were drawn.
pub(crate) fn drawn(steps: &[Step]) -> IRect {
    steps.iter().fold(IRect::new(0, 0, 0, 0), |r, s| match s {
        Step::Draw { image, .. } => r.union(&image.tile_bounds()),
        _ => r,
    })
}

/// Runs a compositing program over all tiles that touch `area`, reduced
/// `2^level` times. Pixel `(0, 0)` of the result covers the first `2^level`
/// pixels in each direction.
pub(crate) fn flatten_reduced(steps: &[Step], area: IRect, level: u32, paper: [f32; 4]) -> Pic {
    if area.is_empty() {
        return Pic::new(IRect::new(0, 0, 0, 0));
    }
    let size = TILE_US >> level;
    let (a, b) = (tiles_in(area).next().unwrap(), tiles_in(area).last().unwrap());
    let tiles = IRect::new(a.0, a.1, b.0 + 1, b.1 + 1);
    let s = size as i32;
    let mut out = Pic::filled(IRect::new(tiles.x0 * s, tiles.y0 * s, tiles.x1 * s, tiles.y1 * s), paper);
    let w = out.width();
    out.px.par_chunks_mut(w * size).enumerate().for_each(|(band, rows)| {
        let mut stack = Vec::new();
        for tx in 0..tiles.width() {
            if !run_tile(steps, (tiles.x0 + tx, tiles.y0 + band as i32), paper, &mut stack, Detail::Full) {
                continue;
            }
            let top = &mut stack[0];
            for l in 0..level {
                halve(top, TILE_US >> l);
            }
            for y in 0..size {
                let d = y * w + tx as usize * size;
                rows[d..d + size].copy_from_slice(&top[y * size..(y + 1) * size]);
            }
        }
    });
    out
}

/// Averages a square of `n` x `n` pixels to half its size, in place.
fn halve(px: &mut [[f32; 4]], n: usize) {
    let h = n / 2;
    for y in 0..h {
        for x in 0..h {
            let at = y * 2 * n + x * 2;
            let (a, b, c, d) = (px[at], px[at + 1], px[at + n], px[at + n + 1]);
            px[y * h + x] = std::array::from_fn(|i| (a[i] + b[i] + c[i] + d[i]) * 0.25);
        }
    }
}

/// Flattens a compositing program into a new drawing, including anything
/// outside the canvas. What moves is cut off at the edges of `area`.
pub fn flatten_image(steps: &[Step], area: IRect) -> Image {
    let steps = &*settle(steps, area);
    let mut out = Image::new();
    out.update_tiles(drawn(steps), |key, px| {
        let mut stack = Vec::new();
        if run_tile(steps, key, [0.0; 4], &mut stack, Detail::Full) {
            px.iter_mut().zip(&stack[0]).for_each(|(p, a)| *p = a.map(to_u8));
        }
    });
    out
}

/// The part of the paper for the thumbnail of a drawing: the canvas, or more
/// if most of the drawing is somewhere else.
pub fn thumbnail_area(image: &Image, canvas: IRect) -> IRect {
    let tiles = image.tile_bounds();
    if tiles.intersect(&canvas).area() * 2 >= tiles.area() {
        return canvas;
    }
    let all = image.content_bounds();
    if all.intersect(&canvas).area() * 2 >= all.area() {
        return canvas;
    }
    // In the proportions of the canvas, or it would look squashed.
    let all = all.union(&canvas);
    let k = (all.width() as f32 / canvas.width() as f32).max(all.height() as f32 / canvas.height() as f32);
    let (w, h) = ((canvas.width() as f32 * k).ceil() as i32, (canvas.height() as f32 * k).ceil() as i32);
    let (x, y) = ((all.x0 + all.x1 - w) / 2, (all.y0 + all.y1 - h) / 2);
    IRect::new(x, y, x + w, y + h)
}

/// Box-filtered reduction of a drawing's `canvas` area to `tw` x `th`.
/// Averages every pixel, so thin line art stays visible.
pub fn thumbnail(image: &Image, canvas: IRect, tw: usize, th: usize) -> Vec<Px> {
    let (cw, ch) = (canvas.width().max(1) as usize, canvas.height().max(1) as usize);
    if cw < tw || ch < th {
        // Tiny canvases are enlarged instead.
        let at = |i: usize| image.get(canvas.x0 + (i % tw * cw / tw) as i32, canvas.y0 + (i / tw * ch / th) as i32);
        return (0..tw * th).map(at).collect();
    }
    if cw >= tw * CELL && ch >= th * CELL {
        return reduce(canvas, tw, th, |key| image.tile(key).map(|t| t.digest().small));
    }
    let mut sum = vec![[0u32; 4]; tw * th];
    let column: Vec<u32> = (0..cw).map(|x| (x * tw / cw) as u32).collect();
    let mut counts_x = vec![0u32; tw];
    column.iter().for_each(|c| counts_x[*c as usize] += 1);
    for key in tiles_in(canvas) {
        let Some(t) = image.tile(key) else { continue };
        let tr = tile_rect(key);
        let r = tr.intersect(&canvas);
        let px = t.px();
        for y in r.y0..r.y1 {
            let row = (y - canvas.y0) as usize * th / ch * tw;
            let s = ((y - tr.y0) * TILE + r.x0 - tr.x0) as usize;
            let cols = &column[(r.x0 - canvas.x0) as usize..];
            for (p, c) in px[s..s + r.width() as usize].iter().zip(cols) {
                if p[3] != 0 {
                    let b = &mut sum[row + *c as usize];
                    (0..4).for_each(|i| b[i] += p[i] as u32);
                }
            }
        }
    }
    let mut counts_y = vec![0u32; th];
    (0..ch).for_each(|y| counts_y[y * th / ch] += 1);
    sum.iter()
        .enumerate()
        .map(|(i, s)| {
            let n = (counts_x[i % tw] * counts_y[i / tw]).max(1);
            [s[0], s[1], s[2], s[3]].map(|v| (v / n) as u8)
        })
        .collect()
}

/// The same from tiles that are cells already, which is a lot less to look at.
/// Counts a cell where its middle is.
fn reduce(canvas: IRect, tw: usize, th: usize, tile: impl Fn(TileKey) -> Option<[Px; SMALL * SMALL]>) -> Vec<Px> {
    const HALF: i32 = CELL as i32 / 2;
    let ends = |from: i32, len: i32, n: usize| {
        // Where a cell ends up, by its place in the first tile and all that follow.
        let first = from.div_euclid(TILE) * TILE;
        let cells = (from + len - first + TILE) as usize / CELL;
        let to: Vec<Option<usize>> = (0..cells)
            .map(|c| first + (c * CELL) as i32 + HALF - from)
            .map(|at| (0..len).contains(&at).then(|| at as usize * n / len as usize))
            .collect();
        let mut count = vec![0u32; n];
        to.iter().flatten().for_each(|t| count[*t] += 1);
        (first, to, count)
    };
    let (x0, columns, count_x) = ends(canvas.x0, canvas.width(), tw);
    let (y0, rows, count_y) = ends(canvas.y0, canvas.height(), th);
    let mut sum = vec![[0u32; 4]; tw * th];
    for key in tiles_in(canvas) {
        let Some(small) = tile(key) else { continue };
        let r = tile_rect(key);
        let (cx, cy) = ((r.x0 - x0) as usize / CELL, (r.y0 - y0) as usize / CELL);
        for (cells, row) in small.chunks_exact(SMALL).zip(&rows[cy..]) {
            let Some(row) = row else { continue };
            for (p, column) in cells.iter().zip(&columns[cx..]) {
                if let (Some(c), true) = (column, p[3] != 0) {
                    let b = &mut sum[row * tw + c];
                    (0..4).for_each(|i| b[i] += p[i] as u32);
                }
            }
        }
    }
    let n = |i: usize| (count_x[i % tw] * count_y[i / tw]).max(1);
    sum.iter().enumerate().map(|(i, s)| s.map(|v| (v / n(i)) as u8)).collect()
}

/// Thumbnail of a whole finished frame.
pub fn shot_thumbnail(project: &Project, shot: &Shot, frame: u32, tw: usize, th: usize) -> Vec<Px> {
    if !comp::is_plain(project, shot) {
        let scale = 2.0 * (tw as f32 / project.width as f32).max(th as f32 / project.height as f32);
        let scene = comp::Scene { scale: scale.min(1.0), ..comp::Scene::new(project, shot, frame) };
        let pic = comp::picture(&scene).expect("nobody can cancel it");
        return thumbnail(&Image::from_pixels(pic.rect, &pic.to_px()), pic.rect, tw, th);
    }
    let canvas = project.canvas();
    if canvas.width() as usize >= tw * CELL && canvas.height() as usize >= th * CELL {
        let steps = steps(&shot.layers, frame, &[], &colors(&shot.layers, frame, canvas));
        let steps = &*settle(&steps, canvas);
        let paper = paper_rgba(project.background);
        let stack = std::cell::RefCell::new(Vec::new());
        return reduce(canvas, tw, th, |key| {
            let mut stack = stack.borrow_mut();
            let drawn = run_tile(steps, key, paper, &mut stack, Detail::Small);
            Some(if drawn { std::array::from_fn(|i| stack[0][i].map(to_u8)) } else { [paper.map(to_u8); _] })
        });
    }
    let img = Image::from_pixels(canvas, &compose(project, shot, frame, true));
    thumbnail(&img, canvas, tw, th)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Instance, Layer};

    fn solid(c: Px, r: IRect) -> Arc<Image> {
        Arc::new(Image::from_pixels(r, &vec![c; r.area()]))
    }

    #[test]
    fn compose_stacks_layers_over_paper() {
        let mut p = Project::new("p", 300, 200, 24.0);
        let low =
            Layer::with_instances("a", 0, vec![Instance::new(solid([255, 0, 0, 255], IRect::new(0, 0, 200, 200)), 1)]);
        let mut top = Layer::with_instances(
            "b",
            0,
            vec![Instance::new(solid([0, 0, 255, 255], IRect::new(100, 0, 300, 200)), 1)],
        );
        top.opacity = 0.5;
        p.shot_mut(0).layers = vec![Arc::new(low), Arc::new(top)];
        let px = compose(&p, &p.shots[0], 0, true);
        assert_eq!(px.len(), 60000);
        assert_eq!(px[0], [255, 0, 0, 255]);
        assert_eq!(px[150], [128, 0, 128, 255]);
        assert_eq!(px[250], [128, 128, 255, 255]);
        assert_eq!(compose(&p, &p.shots[0], 0, false)[250], [0, 0, 128, 128]);
        assert_eq!(compose(&p, &p.shots[0], 1, true)[0], [255; 4]);
    }

    #[test]
    fn thumbnail_averages() {
        let img = solid([0, 0, 0, 255], IRect::new(0, 0, 100, 200));
        let t = thumbnail(&img, IRect::from_size(200, 200), 4, 4);
        assert_eq!(t[0], [0, 0, 0, 255]);
        assert_eq!(t[3], [0; 4]);
        let t = thumbnail(&img, IRect::from_size(101, 2), 202, 2);
        assert_eq!((t[199], t[200]), ([0, 0, 0, 255], [0; 4]));
    }

    #[test]
    fn thumbnails_show_drawings_off_the_canvas() {
        let canvas = IRect::from_size(200, 100);
        let area = |r: IRect| thumbnail_area(&solid([0, 0, 0, 255], r), canvas);
        assert_eq!(area(IRect::new(-10, 0, 100, 100)), canvas);
        assert_eq!(area(IRect::new(190, 10, 230, 90)), IRect::new(0, -7, 230, 108));
        assert_eq!(thumbnail_area(&Image::default(), canvas), canvas);
    }

    #[test]
    fn the_layer_under_a_point_is_found_where_it_was_moved_to() {
        let mut p = Project::new("p", 100, 100, 24.0);
        let low = paint("low", RED, IRect::new(0, 0, 100, 100));
        let mut top = paint("top", BLUE, IRect::new(0, 0, 10, 10));
        top.motion.set_pose(0, &motion::Pose { x: 50.0, ..motion::Pose::default() });
        p.shot_mut(0).layers = vec![Arc::new(low), Arc::new(top)];
        let steps = steps(&p.shots[0].layers, 0, &[], &|_| None);
        assert_eq!(layer_at(&steps, 55.0, 5.0, 0), Some(1));
        assert_eq!(layer_at(&steps, 5.0, 5.0, 0), Some(0), "it is not there any more");
        assert_eq!(layer_at(&steps, 61.0, 5.0, 2), Some(1), "just beside it");
        assert_eq!(layer_at(&steps, 150.0, 5.0, 0), None);
    }

    fn paint(name: &str, c: Px, r: IRect) -> Layer {
        Layer::with_instances(name, 0, vec![Instance::new(solid(c, r), 1)])
    }

    /// Colours of a one-pixel-high picture, one per listed x.
    fn row(layers: Vec<Layer>, xs: &[usize]) -> Vec<Px> {
        let mut p = Project::new("p", 400, 1, 24.0);
        p.shot_mut(0).layers = layers.into_iter().map(Arc::new).collect();
        let px = compose(&p, &p.shots[0], 0, true);
        xs.iter().map(|x| px[*x]).collect()
    }
    const RED: Px = [255, 0, 0, 255];
    const BLUE: Px = [0, 0, 255, 255];
    const WHITE: Px = [255; 4];

    fn span(a: i32, b: i32) -> IRect {
        IRect::new(a, 0, b, 1)
    }

    #[test]
    fn clipping_stays_inside_the_base() {
        let base = paint("base", RED, span(0, 200));
        let mut shade = paint("shade", BLUE, span(100, 300));
        assert_eq!(row(vec![base.clone(), shade.clone()], &[50, 150, 250]), [RED, BLUE, BLUE]);
        shade.clip = true;
        assert_eq!(row(vec![base.clone(), shade.clone()], &[50, 150, 250]), [RED, BLUE, WHITE]);
        let mut half = base.clone();
        half.opacity = 0.5;
        assert_eq!(row(vec![half, shade.clone()], &[150]), [[128, 128, 255, 255]]);
        let mut off = base;
        off.visible = false;
        assert_eq!(row(vec![off, shade.clone()], &[150]), [WHITE], "hiding the base hides what is clipped to it");
        assert_eq!(row(vec![shade], &[150]), [BLUE], "nothing to clip to");
    }

    #[test]
    fn folders_isolate_or_pass_through() {
        let bg = paint("bg", RED, span(0, 400));
        let mut child = paint("child", BLUE, span(0, 200));
        child.depth = 1;
        let mut over_child = paint("over", RED, span(100, 200));
        over_child.depth = 1;
        let mut folder = Layer::folder("f");
        let go = |child: &Layer, folder: &Layer| {
            row(vec![bg.clone(), child.clone(), over_child.clone(), folder.clone()], &[50, 150, 250])
        };
        assert_eq!(go(&child, &folder), [BLUE, RED, RED]);
        folder.opacity = 0.5;
        // Fading a folder never lets its lower layers shine through its upper ones.
        assert_eq!(go(&child, &folder), [[128, 0, 128, 255], RED, RED]);
        folder.blend = BlendMode::Normal;
        assert_eq!(go(&child, &folder), [[128, 0, 128, 255], RED, RED]);
        folder.opacity = 1.0;
        child.blend = BlendMode::Multiply;
        assert_eq!(go(&child, &folder)[0], BLUE, "isolated: nothing to multiply with");
        folder.blend = BlendMode::PassThrough;
        assert_eq!(go(&child, &folder)[0], [0, 0, 0, 255], "pass-through: multiplies the red");
        folder.visible = false;
        assert_eq!(go(&child, &folder), [RED; 3]);
    }

    #[test]
    fn erase_reveals_paper_or_what_is_under_the_folder() {
        let mut eraser = paint("e", BLUE, span(0, 200));
        eraser.blend = BlendMode::Erase;
        assert_eq!(row(vec![paint("a", RED, span(0, 400)), eraser.clone()], &[50, 250]), [WHITE, RED]);
        let mut inner = paint("i", BLUE, span(0, 400));
        inner.depth = 1;
        eraser.depth = 1;
        let mut folder = Layer::folder("f");
        folder.blend = BlendMode::Normal;
        let l = vec![paint("a", RED, span(0, 400)), inner, eraser, folder];
        assert_eq!(row(l, &[50, 250]), [RED, BLUE]);
    }

    #[test]
    fn live_drawing_replaces_the_stored_one() {
        let l = vec![Arc::new(Layer::new("a"))];
        assert!(steps(&l, 0, &[], &|_| None).is_empty());
        let img = solid(RED, span(0, 5));
        assert_eq!(steps(&l, 0, &[(0, &img)], &|_| None).len(), 1);
    }
}

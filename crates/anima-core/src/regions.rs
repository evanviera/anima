//! Colouring in line art: finds the areas between the lines and gives each
//! the colour of the rough strokes ("marks") painted on it.
//!
//! The document only stores the marks. What comes out is worked out when it is
//! needed and remembered for a while, so changing a line or a mark never
//! leaves an old fill behind.

use crate::color::unpremultiply;
use crate::doc::Layer;
use crate::geom::IRect;
use crate::image::{tile_rect, tiles_in, Image, Px, Tile, TILE, TILE_LEN};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock, Mutex};

/// The layers whose lines hold back the colour of layer `idx`.
pub fn sources(layers: &[Arc<Layer>], idx: usize) -> Vec<usize> {
    let Some(c) = &layers[idx].coloring else { return Vec::new() };
    let mut out = Vec::new();
    for (i, l) in layers.iter().enumerate().filter(|(_, l)| c.lines.contains(&l.id)) {
        let mut at = i;
        if l.folder {
            while at > 0 && layers[at - 1].depth > l.depth {
                at -= 1;
            }
        }
        out.extend((at..=i).filter(|i| !layers[*i].folder && *i != idx && layers[*i].coloring.is_none()));
    }
    out.sort();
    out.dedup();
    out
}

/// The line drawings that layer `idx` is held back by at `frame`.
pub fn lines_at(layers: &[Arc<Layer>], idx: usize, frame: u32) -> Vec<Arc<Image>> {
    let shown = |i: usize| layers[i].resolve(frame).map(|n| layers[i].instances[n].image.clone());
    sources(layers, idx).into_iter().filter_map(shown).filter(|i| !i.is_blank()).collect()
}

/// Everything the colours of one frame depend on.
#[derive(Clone)]
pub struct Request {
    pub marks: Arc<Image>,
    pub lines: Vec<Arc<Image>>,
    pub gaps: u32,
    pub threshold: f32,
    pub canvas: IRect,
}

type Key = (u64, Vec<u64>, u32, u32, IRect);

impl Request {
    /// What layer `idx` needs to show `frame`. None if it shows nothing.
    pub fn new(layers: &[Arc<Layer>], idx: usize, frame: u32, canvas: IRect) -> Option<Request> {
        let l = &layers[idx];
        let c = l.coloring.as_ref()?;
        let marks = l.instances[l.resolve(frame)?].image.clone();
        let lines = lines_at(layers, idx, frame);
        if lines.is_empty() && !sources(layers, idx).is_empty() {
            return None; // before or after the lines, colour would run everywhere
        }
        let r = Request { marks, lines, gaps: c.gaps, threshold: c.threshold, canvas };
        (!r.marks.is_blank()).then_some(r)
    }

    fn key(&self) -> Key {
        let lines = self.lines.iter().map(|i| i.rev()).collect();
        (self.marks.rev(), lines, self.gaps, self.threshold.to_bits(), self.canvas)
    }

    /// The colours, if they were worked out before.
    pub fn known(&self) -> Option<Arc<Image>> {
        CACHE.lock().unwrap().get(&self.key())
    }

    pub fn result(&self) -> Arc<Image> {
        if let Some(i) = self.known() {
            return i;
        }
        let areas = Areas::new(&self.lines, self.gaps, self.threshold, self.canvas);
        let image = Arc::new(areas.fill(&self.marks).image());
        CACHE.lock().unwrap().put(self.key(), image.clone());
        image
    }
}

/// The colours layer `idx` shows at `frame`.
pub fn colored(layers: &[Arc<Layer>], idx: usize, frame: u32, canvas: IRect) -> Option<Arc<Image>> {
    Some(Request::new(layers, idx, frame, canvas)?.result())
}

/// Recent results, up to a fixed amount of memory.
#[derive(Default)]
struct Cache {
    items: HashMap<Key, (u64, Arc<Image>)>,
    clock: u64,
    bytes: usize,
}

const CACHE_BYTES: usize = 768 << 20;
static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Default::default);

impl Cache {
    fn get(&mut self, key: &Key) -> Option<Arc<Image>> {
        self.clock += 1;
        let item = self.items.get_mut(key)?;
        item.0 = self.clock;
        Some(item.1.clone())
    }

    fn put(&mut self, key: Key, image: Arc<Image>) {
        self.clock += 1;
        self.bytes += image.byte_size();
        if let Some(old) = self.items.insert(key, (self.clock, image)) {
            self.bytes -= old.1.byte_size();
        }
        while self.bytes > CACHE_BYTES && self.items.len() > 1 {
            let oldest = self.items.iter().min_by_key(|i| i.1 .0).map(|i| i.0.clone()).unwrap();
            self.bytes -= self.items.remove(&oldest).unwrap().1.byte_size();
        }
    }
}

/// Pixels that belong to a line.
const WALL: u32 = 0;

/// The areas between the lines of one drawing.
pub struct Areas {
    canvas: IRect,
    w: usize,
    h: usize,
    /// Area of every pixel, from 1; `WALL` on lines.
    label: Vec<u32>,
    /// Pixels in each area. Entry 0 is unused.
    size: Vec<u32>,
}

/// Colours for every pixel, as indices into `colors`; 0 is no colour.
pub struct Fill {
    canvas: IRect,
    w: usize,
    index: Vec<u16>,
    colors: Vec<[u8; 3]>,
}

/// Calls `f` for the direct neighbours of pixel `i`.
#[inline]
fn around(i: usize, w: usize, n: usize, mut f: impl FnMut(usize)) {
    let x = i % w;
    if x > 0 {
        f(i - 1);
    }
    if x + 1 < w {
        f(i + 1);
    }
    if i >= w {
        f(i - w);
    }
    if i + w < n {
        f(i + w);
    }
}

/// Spreads values outwards from where they are set, evenly in all directions.
/// `todo` lists the pixels to start from.
fn spread<T: Copy>(v: &mut [T], w: usize, mut todo: Vec<u32>, mut enter: impl FnMut(&[T], usize, usize) -> bool) {
    let n = v.len();
    let mut next = Vec::new();
    while !todo.is_empty() {
        for i in &todo {
            let i = *i as usize;
            around(i, w, n, |j| {
                if enter(v, i, j) {
                    v[j] = v[i];
                    next.push(j as u32);
                }
            });
        }
        todo.clear();
        std::mem::swap(&mut todo, &mut next);
    }
}

/// Distance to the nearest `true`, in thirds of a pixel.
fn distance(walls: &[bool], w: usize) -> Vec<u16> {
    let n = walls.len();
    let mut d: Vec<u16> = walls.iter().map(|v| if *v { 0 } else { u16::MAX - 8 }).collect();
    let relax = |d: &mut [u16], i: usize, j: usize, k: u16| d[i] = d[i].min(d[j] + k);
    for i in 0..n {
        if d[i] == 0 {
            continue;
        }
        let x = i % w;
        if x > 0 {
            relax(&mut d, i, i - 1, 3);
        }
        if i >= w {
            relax(&mut d, i, i - w, 3);
            if x > 0 {
                relax(&mut d, i, i - w - 1, 4);
            }
            if x + 1 < w {
                relax(&mut d, i, i - w + 1, 4);
            }
        }
    }
    for i in (0..n).rev() {
        if d[i] == 0 {
            continue;
        }
        let x = i % w;
        if x + 1 < w {
            relax(&mut d, i, i + 1, 3);
        }
        if i + w < n {
            relax(&mut d, i, i + w, 3);
            if x > 0 {
                relax(&mut d, i, i + w - 1, 4);
            }
            if x + 1 < w {
                relax(&mut d, i, i + w + 1, 4);
            }
        }
    }
    d
}

impl Areas {
    pub fn new(lines: &[Arc<Image>], gaps: u32, threshold: f32, canvas: IRect) -> Areas {
        let (w, h) = (canvas.width().max(1) as usize, canvas.height().max(1) as usize);
        let limit = (threshold.clamp(0.01, 1.0) * 255.0) as u8;
        let mut walls = vec![false; w * h];
        for image in lines {
            walls.par_chunks_mut(w * 64).enumerate().for_each(|(band, rows)| {
                let y0 = canvas.y0 + band as i32 * 64;
                let r = IRect::new(canvas.x0, y0, canvas.x0 + w as i32, y0 + (rows.len() / w) as i32);
                for key in tiles_in(r) {
                    let Some(t) = image.tile(key) else { continue };
                    let tr = tile_rect(key);
                    let c = tr.intersect(&r);
                    for y in c.y0..c.y1 {
                        let s = ((y - tr.y0) * TILE + c.x0 - tr.x0) as usize;
                        let d = (y - y0) as usize * w + (c.x0 - r.x0) as usize;
                        let n = c.width() as usize;
                        rows[d..d + n].iter_mut().zip(&t.px()[s..s + n]).for_each(|(o, p)| *o |= p[3] >= limit);
                    }
                }
            });
        }

        // Areas start from their roomy parts, which an opening in the line
        // does not connect, and then grow back towards the lines. Two of them
        // meet in the middle of the opening.
        let mut label = vec![WALL; w * h];
        let mut size = vec![0u32];
        if gaps > 0 {
            let near = distance(&walls, w);
            let reach = (gaps * 3 / 2 + 1).min(60_000) as u16;
            flood_all(&mut label, &mut size, w, |i| near[i] > reach);
            let start = (0..w * h).filter(|i| label[*i] != WALL && near[*i] <= reach + 4).map(|i| i as u32).collect();
            spread(&mut label, w, start, |v, _, j| v[j] == WALL && !walls[j]);
        }
        // What is left are areas narrower than an opening.
        let grown = label.clone();
        flood_all(&mut label, &mut size, w, |i| grown[i] == WALL && !walls[i]);
        size.fill(0);
        label.iter().for_each(|l| size[*l as usize] += 1);
        Areas { canvas, w, h, label, size }
    }

    /// Gives every area the colour of the marks on it.
    pub fn fill(&self, marks: &Image) -> Fill {
        let (w, n) = (self.w, self.w * self.h);
        let (index, colors) = read_marks(marks, self.canvas);
        // How much of each stroke lies in which area.
        let mut blob = vec![0u32; n];
        let mut blobs = vec![(0u16, 0u32)];
        for i in 0..n {
            if index[i] == 0 || blob[i] != 0 {
                continue;
            }
            let id = blobs.len() as u32;
            let (color, mut count) = (index[i], 0);
            let mut todo = vec![i];
            blob[i] = id;
            while let Some(i) = todo.pop() {
                count += 1;
                around(i, w, n, |j| {
                    if index[j] == color && blob[j] == 0 {
                        blob[j] = id;
                        todo.push(j);
                    }
                });
            }
            blobs.push((color, count));
        }
        let mut touches: HashMap<(u32, u32), u32> = HashMap::new();
        for i in (0..n).filter(|i| blob[*i] != 0 && self.label[*i] != WALL) {
            *touches.entry((self.label[i], blob[i])).or_default() += 1;
        }
        // A stroke that only just slips over a line does not count there.
        touches.retain(|(area, blob), count| {
            *count * 20 >= blobs[*blob as usize].1 || *count * 20 >= self.size[*area as usize]
        });
        let mut per_area: HashMap<u32, Vec<(u16, u32)>> = HashMap::new();
        for ((area, blob), count) in &touches {
            let list = per_area.entry(*area).or_default();
            let color = blobs[*blob as usize].0;
            match list.iter_mut().find(|c| c.0 == color) {
                Some(c) => c.1 += count,
                None => list.push((color, *count)),
            }
        }

        const OPEN: u16 = u16::MAX;
        let mut out = vec![0u16; n];
        let mut whole = vec![0u16; self.size.len()];
        for (area, list) in &per_area {
            whole[*area as usize] = if list.len() == 1 { list[0].0 } else { OPEN };
        }
        out.iter_mut().zip(&self.label).for_each(|(o, l)| *o = whole[*l as usize]);
        // Several colours in one area share it: every pixel takes the nearest.
        let mut seeds = Vec::new();
        for i in 0..n {
            if out[i] == OPEN && blob[i] != 0 && touches.contains_key(&(self.label[i], blob[i])) {
                out[i] = index[i];
                seeds.push(i as u32);
            }
        }
        spread(&mut out, w, seeds, |v, _, j| v[j] == OPEN);
        // Colour goes up to the middle of the line.
        let mut edge = Vec::new();
        for i in 0..n {
            if self.label[i] != WALL {
                let mut near = false;
                around(i, w, n, |j| near |= self.label[j] == WALL);
                if near {
                    edge.push(i as u32);
                }
            } else {
                out[i] = OPEN;
            }
        }
        spread(&mut out, w, edge, |v, _, j| v[j] == OPEN);
        out.iter_mut().filter(|v| **v == OPEN).for_each(|v| *v = 0);
        Fill { canvas: self.canvas, w, index: out, colors }
    }

    /// Marks changed so that the area at (x, y) gets one colour, or none.
    /// None if there is no area here.
    pub fn give(&self, marks: &Image, x: i32, y: i32, color: Option<[u8; 3]>) -> Option<Image> {
        let (cx, cy) = (x - self.canvas.x0, y - self.canvas.y0);
        let at = |x: i32, y: i32| {
            let inside = x >= 0 && y >= 0 && x < self.w as i32 && y < self.h as i32;
            inside.then(|| self.label[y as usize * self.w + x as usize]).filter(|l| *l != WALL)
        };
        // A click on a line means the area next to it.
        let near = (0..=6i32).find_map(|r| {
            let ring = (-r..=r).flat_map(|d| [(d, -r), (d, r), (-r, d), (r, d)]);
            ring.map(|(dx, dy)| (cx + dx, cy + dy)).find(|p| at(p.0, p.1).is_some())
        });
        let (cx, cy) = near?;
        let area = at(cx, cy);
        // The dot must not reach over the line.
        let fits =
            |r: i32| (-r..=r).all(|dy| (-r..=r).all(|dx| dx * dx + dy * dy > r * r || at(cx + dx, cy + dy) == area));
        let r = (0..=5).rev().find(|r| fits(*r)).unwrap_or(0);
        let mut out = marks.clone();
        out.update_tiles(self.canvas, |key, px| {
            let tr = tile_rect(key);
            for (i, p) in px.iter_mut().enumerate() {
                let x = tr.x0 + i as i32 % TILE - self.canvas.x0;
                let y = tr.y0 + i as i32 / TILE - self.canvas.y0;
                if p[3] == 0 && (x - cx).abs() > r {
                    continue;
                }
                if at(x, y) != area {
                    continue;
                }
                *p = [0; 4];
                if let Some(c) = color.filter(|_| (x - cx).pow(2) + (y - cy).pow(2) <= r * r) {
                    *p = [c[0], c[1], c[2], 255];
                }
            }
        });
        Some(out)
    }

    /// Marks for this drawing that give it the colours of a similar one: every
    /// area gets a dot of the colour that was there before.
    pub fn marks_like(&self, before: &Fill) -> Image {
        let n = self.w * self.h;
        let areas = self.size.len();
        let same_size = before.index.len() == n;
        if !same_size || areas < 2 {
            return Image::new();
        }
        let mut votes: Vec<HashMap<u16, u32>> = vec![HashMap::new(); areas];
        for (l, c) in self.label.iter().zip(&before.index) {
            if *l != WALL {
                *votes[*l as usize].entry(*c).or_default() += 1;
            }
        }
        let mut color: Vec<u16> = votes
            .iter()
            .map(|v| v.iter().max_by_key(|(c, n)| (**n, std::cmp::Reverse(**c))).map_or(0, |v| *v.0))
            .collect();

        // Small parts can move by more than their own size. Those that landed
        // on no colour look for a coloured part of the same size nearby.
        let old = before.parts();
        let mut center = vec![(0f64, 0f64); areas];
        for (i, l) in self.label.iter().enumerate() {
            let c = &mut center[*l as usize];
            (c.0, c.1) = (c.0 + (i % self.w) as f64, c.1 + (i / self.w) as f64);
        }
        // Parts whose colour has already arrived in an area are not missing.
        let mut arrived = vec![false; old.len()];
        for (l, c) in self.label.iter().zip(&before.part_of(&old)) {
            if *l != WALL && *c != 0 {
                let part = &old[*c as usize - 1];
                if color[*l as usize] == part.color {
                    arrived[*c as usize - 1] = true;
                }
            }
        }
        for l in 1..areas {
            let size = self.size[l] as f64;
            if color[l] != 0 || size < 12.0 || size > n as f64 / 8.0 {
                continue;
            }
            let at = (center[l].0 / size, center[l].1 / size);
            let near = old.iter().enumerate().filter(|(i, _)| !arrived[*i]).map(|(_, p)| {
                let far = (p.center.0 - at.0).hypot(p.center.1 - at.1) / size.sqrt().max(4.0);
                (p.color, far + 2.0 * (p.size as f64 / size).ln().abs())
            });
            if let Some((c, cost)) = near.min_by(|a, b| a.1.total_cmp(&b.1)) {
                if cost < 4.0 {
                    color[l] = c;
                }
            }
        }

        // The roomiest spot of each area gets the dot.
        let walls: Vec<bool> = self.edges();
        let near = distance(&walls, self.w);
        let mut spot = vec![(0u16, 0u32); areas];
        for (i, l) in self.label.iter().enumerate() {
            if *l != WALL && near[i] > spot[*l as usize].0 {
                spot[*l as usize] = (near[i], i as u32);
            }
        }
        let mut dots = Vec::new();
        for l in 1..areas {
            if color[l] != 0 && spot[l].0 > 0 {
                let r = (spot[l].0 as f32 / 3.0 * 0.6).clamp(1.0, 14.0);
                let (x, y) = (spot[l].1 as i32 % self.w as i32, spot[l].1 as i32 / self.w as i32);
                dots.push((x + self.canvas.x0, y + self.canvas.y0, r, before.colors[color[l] as usize - 1]));
            }
        }
        let area = dots.iter().fold(IRect::new(0, 0, 0, 0), |a, (x, y, r, _)| {
            let r = r.ceil() as i32;
            a.union(&IRect::new(x - r, y - r, x + r + 1, y + r + 1))
        });
        let mut out = Image::new();
        out.update_tiles(area, |key, px| {
            let tr = tile_rect(key);
            for (x, y, r, c) in &dots {
                let n = r.ceil() as i32;
                let b = IRect::new(x - n, y - n, x + n + 1, y + n + 1).intersect(&tr);
                for py in b.y0..b.y1 {
                    for pxx in b.x0..b.x1 {
                        if ((pxx - x) as f32).hypot((py - y) as f32) <= *r {
                            px[((py - tr.y0) * TILE + pxx - tr.x0) as usize] = [c[0], c[1], c[2], 255];
                        }
                    }
                }
            }
        });
        out
    }

    /// Lines, and the seams where two areas meet in an opening.
    fn edges(&self) -> Vec<bool> {
        let (w, n) = (self.w, self.label.len());
        (0..n)
            .into_par_iter()
            .map(|i| {
                let l = self.label[i];
                let mut edge = l == WALL;
                around(i, w, n, |j| edge |= self.label[j] != l && self.label[j] != WALL);
                edge
            })
            .collect()
    }
}

/// Numbers all connected areas for which `open` holds, going on from the ones
/// in `size`.
fn flood_all(label: &mut [u32], size: &mut Vec<u32>, w: usize, open: impl Fn(usize) -> bool) {
    let n = label.len();
    let mut todo: Vec<u32> = Vec::new();
    for start in 0..n {
        if label[start] != WALL || !open(start) {
            continue;
        }
        let id = size.len() as u32;
        let mut count = 0;
        label[start] = id;
        todo.push(start as u32);
        while let Some(i) = todo.pop() {
            count += 1;
            around(i as usize, w, n, |j| {
                if label[j] == WALL && open(j) {
                    label[j] = id;
                    todo.push(j as u32);
                }
            });
        }
        size.push(count);
    }
}

/// Finds the plain colours in a picture of rough strokes.
fn read_marks(marks: &Image, canvas: IRect) -> (Vec<u16>, Vec<[u8; 3]>) {
    let px = marks.read_rect(canvas);
    let mut colors: Vec<[u8; 3]> = Vec::new();
    let mut last = ([0u8; 4], 0u16);
    let mut index = Vec::with_capacity(px.len());
    for p in px {
        // The soft edge of a stroke is not a colour of its own.
        if p[3] < 128 {
            index.push(0);
            continue;
        }
        if p != last.0 {
            let c = unpremultiply(p);
            let near = |o: &[u8; 3]| (0..3).all(|i| o[i].abs_diff(c[i]) <= 6);
            let at = match colors.iter().position(near) {
                Some(i) => i,
                None if colors.len() < 4000 => {
                    colors.push([c[0], c[1], c[2]]);
                    colors.len() - 1
                }
                None => 0,
            };
            last = (p, at as u16 + 1);
        }
        index.push(last.1);
    }
    (index, colors)
}

struct Region {
    color: u16,
    size: u32,
    center: (f64, f64),
    first: u32,
}

impl Fill {
    /// Connected areas of one colour.
    fn parts(&self) -> Vec<Region> {
        let n = self.index.len();
        let mut seen = vec![false; n];
        let mut out = Vec::new();
        let mut todo = Vec::new();
        for start in 0..n {
            let color = self.index[start];
            if seen[start] || color == 0 {
                continue;
            }
            seen[start] = true;
            todo.push(start as u32);
            let (mut size, mut sum) = (0u32, (0f64, 0f64));
            while let Some(i) = todo.pop() {
                let i = i as usize;
                size += 1;
                sum = (sum.0 + (i % self.w) as f64, sum.1 + (i / self.w) as f64);
                around(i, self.w, n, |j| {
                    if !seen[j] && self.index[j] == color {
                        seen[j] = true;
                        todo.push(j as u32);
                    }
                });
            }
            let center = (sum.0 / size as f64, sum.1 / size as f64);
            out.push(Region { color, size, center, first: start as u32 });
        }
        out
    }

    /// For every pixel, which of `parts` it is in, from 1.
    fn part_of(&self, parts: &[Region]) -> Vec<u32> {
        let mut out = vec![0u32; self.index.len()];
        for (k, p) in parts.iter().enumerate() {
            out[p.first as usize] = k as u32 + 1;
            spread(&mut out, self.w, vec![p.first], |v, _, j| v[j] == 0 && self.index[j] == p.color);
        }
        out
    }

    pub fn image(&self) -> Image {
        // Tiles of a single colour are common, and shared.
        let plain: Vec<OnceTile> = self.colors.iter().map(|_| OnceTile::new()).collect();
        let w = self.w as i32;
        let h = (self.index.len() / self.w) as i32;
        let area = IRect::new(self.canvas.x0, self.canvas.y0, self.canvas.x0 + w, self.canvas.y0 + h);
        let keys: Vec<_> = tiles_in(area).collect();
        let tiles: Vec<_> = keys
            .into_par_iter()
            .filter_map(|key| {
                let tr = tile_rect(key);
                let r = tr.intersect(&area);
                let row = |y: i32| {
                    let s = ((y - area.y0) * w + r.x0 - area.x0) as usize;
                    &self.index[s..s + r.width() as usize]
                };
                let first = row(r.y0)[0];
                let color = |i: u16| -> Px {
                    match i {
                        0 => [0; 4],
                        i => {
                            let c = self.colors[i as usize - 1];
                            [c[0], c[1], c[2], 255]
                        }
                    }
                };
                if (r.y0..r.y1).all(|y| row(y).iter().all(|i| *i == first)) {
                    if first == 0 {
                        return None;
                    }
                    if r == tr {
                        let make = || Arc::new(Tile::new(vec![color(first); TILE_LEN]));
                        return Some((key, plain[first as usize - 1].get_or_init(make).clone()));
                    }
                }
                let mut px = vec![[0u8; 4]; TILE_LEN];
                for y in r.y0..r.y1 {
                    let d = ((y - tr.y0) * TILE + r.x0 - tr.x0) as usize;
                    px[d..].iter_mut().zip(row(y)).for_each(|(p, i)| *p = color(*i));
                }
                Some((key, Arc::new(Tile::new(px))))
            })
            .collect();
        let mut out = Image::new();
        tiles.into_iter().for_each(|(key, t)| out.set_tile(key, Some(t)));
        out
    }
}

type OnceTile = std::sync::OnceLock<Arc<Tile>>;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Behavior, Instance, Shot};

    const CANVAS: IRect = IRect::new(0, 0, 400, 300);
    const RED: Px = [220, 30, 30, 255];
    const BLUE: Px = [30, 60, 220, 255];

    fn draw(px: &mut [Px], r: IRect, c: Px) {
        for y in r.y0..r.y1 {
            px[(y * 400 + r.x0) as usize..(y * 400 + r.x1) as usize].fill(c);
        }
    }
    /// Boxes with a 4 px outline, and a hole of `gap` in the right side.
    fn boxes(list: &[IRect], gap: i32) -> Arc<Image> {
        let mut px = vec![[0; 4]; CANVAS.area()];
        for r in list {
            draw(&mut px, *r, [0, 0, 0, 255]);
            draw(&mut px, r.inflate(-4), [0; 4]);
            let y = (r.y0 + r.y1) / 2;
            draw(&mut px, IRect::new(r.x1 - 4, y, r.x1, y + gap), [0; 4]);
        }
        Arc::new(Image::from_pixels(CANVAS, &px))
    }
    fn dabs(list: &[(IRect, Px)]) -> Image {
        let mut px = vec![[0; 4]; CANVAS.area()];
        list.iter().for_each(|(r, c)| draw(&mut px, *r, *c));
        Image::from_pixels(CANVAS, &px)
    }
    const A: IRect = IRect::new(20, 20, 150, 200);
    const B: IRect = IRect::new(146, 20, 300, 200); // shares a side with A

    #[test]
    fn areas_take_the_colour_of_their_mark() {
        let a = Areas::new(&[boxes(&[A, B], 0)], 0, 0.5, CANVAS);
        // The first mark slips over the line between the boxes a little.
        let marks = dabs(&[(IRect::new(40, 50, 153, 60), RED), (IRect::new(200, 100, 220, 110), BLUE)]);
        let i = a.fill(&marks).image();
        assert_eq!((i.get(30, 30), i.get(130, 190)), (RED, RED));
        assert_eq!((i.get(160, 50), i.get(290, 190)), (BLUE, BLUE));
        assert_eq!(i.get(10, 10), [0; 4], "outside nothing was marked");
        // Colour reaches under the line, about up to its middle.
        assert_eq!((i.get(21, 100)[3], i.get(20, 100)[3], i.get(19, 100)[3]), (0, 0, 0));
        assert_eq!(i.get(22, 100), RED);
        assert_eq!((i.get(147, 100), i.get(148, 100)), (RED, BLUE));
    }

    #[test]
    fn openings_are_closed_and_their_area_is_shared_out() {
        let lines = boxes(&[A], 10);
        let marks = dabs(&[(IRect::new(60, 60, 90, 70), RED)]);
        let leaky = Areas::new(std::slice::from_ref(&lines), 4, 0.5, CANVAS).fill(&marks).image();
        assert_eq!(leaky.get(380, 280), RED);
        let tight = Areas::new(std::slice::from_ref(&lines), 14, 0.5, CANVAS).fill(&marks).image();
        assert_eq!((tight.get(380, 280), tight.get(26, 26), tight.get(140, 114)), ([0; 4], RED, RED));
        assert_eq!(tight.get(153, 114), [0; 4]);
        // Two colours in one area each take the part that is closer.
        let two = dabs(&[(IRect::new(30, 60, 40, 70), RED), (IRect::new(120, 60, 130, 70), BLUE)]);
        let i = Areas::new(&[lines], 14, 0.5, CANVAS).fill(&two).image();
        assert_eq!((i.get(30, 180), i.get(140, 180)), (RED, BLUE));
    }

    #[test]
    fn clicking_gives_an_area_another_colour() {
        let a = Areas::new(&[boxes(&[A, B], 0)], 0, 0.5, CANVAS);
        let marks = dabs(&[(IRect::new(40, 50, 60, 60), RED), (IRect::new(200, 100, 220, 110), RED)]);
        let marks = a.give(&marks, 24, 100, Some([30, 60, 220])).unwrap();
        let i = a.fill(&marks).image();
        assert_eq!((i.get(100, 100), i.get(250, 100), i.get(5, 5)), (BLUE, RED, [0; 4]));
        // On the line between them, and taking the colour away.
        let marks = a.give(&marks, 147, 100, None).unwrap();
        let i = a.fill(&marks).image();
        assert_eq!([i.get(100, 100)[3], i.get(250, 100)[3]].iter().filter(|a| **a > 0).count(), 1);
    }

    #[test]
    fn plain_tiles_are_shared() {
        let marks = dabs(&[(IRect::new(60, 60, 90, 70), RED)]);
        let i = Areas::new(&[], 0, 0.5, CANVAS).fill(&marks).image();
        assert_eq!(i.content_bounds(), CANVAS);
        assert_eq!(i.tile((0, 0)).unwrap().id(), i.tile((1, 1)).unwrap().id());
    }

    #[test]
    fn marks_are_carried_to_the_next_drawing() {
        let first = Areas::new(&[boxes(&[A, IRect::new(320, 40, 345, 60)], 0)], 0, 0.5, CANVAS);
        let marks = dabs(&[(IRect::new(60, 60, 90, 70), RED), (IRect::new(328, 48, 336, 52), BLUE)]);
        let before = first.fill(&marks);
        // The big box moves a bit, the small one by more than its own size.
        let next = Areas::new(&[boxes(&[A.translate(15, 9), IRect::new(349, 70, 374, 90)], 0)], 0, 0.5, CANVAS);
        let made = next.marks_like(&before);
        let i = next.fill(&made).image();
        assert_eq!((i.get(100, 100), i.get(360, 80), i.get(10, 10)), (RED, BLUE, [0; 4]));
    }

    #[test]
    fn layers_colour_in_what_they_are_linked_to() {
        let mut s = Shot::new("s");
        let held = |v: Vec<Arc<Image>>| v.into_iter().map(|i| Instance::new(i, 2)).collect::<Vec<_>>();
        s.layers = vec![Arc::new(Layer::with_instances(
            "lines",
            1,
            held(vec![boxes(&[A], 0), boxes(&[A.translate(100, 50)], 0)]),
        ))];
        let at = s.insert_coloring(0, "colour");
        s.layer_mut(at).instances[0].image = Arc::new(dabs(&[(IRect::new(130, 90, 140, 100), RED)]));
        let look = |s: &Shot, f| colored(&s.layers, at, f, CANVAS).map(|i| (i.get(30, 30), i.get(240, 240)));
        assert_eq!(look(&s, 1), Some((RED, [0; 4])));
        assert_eq!(look(&s, 3), Some(([0; 4], RED)));
        assert_eq!((look(&s, 0), look(&s, 5)), (None, None), "no lines, no colour");
        // Lines in a folder work as well, and are found when it is renamed or moved.
        let folder = s.group(1, "f");
        let id = s.layers[folder].id;
        s.layer_mut(at).coloring.as_mut().unwrap().lines = vec![id];
        assert_eq!(look(&s, 1), Some((RED, [0; 4])));
        // Without lines the whole picture is one area.
        let mut plain = s.clone();
        plain.layer_mut(at).coloring.as_mut().unwrap().lines.clear();
        assert_eq!(look(&plain, 1), Some((RED, RED)));
        assert!(s.bake_coloring(at, CANVAS));
        let l = &s.layers[at];
        assert_eq!((l.coloring.is_none(), l.post), (true, Behavior::None));
        assert_eq!((l.start, l.instances.iter().map(|i| i.len).collect::<Vec<_>>()), (1, vec![2, 2]));
        assert_eq!(l.instances[1].image.get(240, 240), RED);
    }
}

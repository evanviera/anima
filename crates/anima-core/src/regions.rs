//! Colouring in line art: finds the areas between the lines and gives each
//! the colour of the rough strokes ("marks") painted on it.
//!
//! The document only stores the marks. What comes out is worked out when it is
//! needed and remembered for a while, so changing a line or a mark never
//! leaves an old fill behind.

use crate::bits::Bits;
use crate::color::unpremultiply;
use crate::doc::Layer;
use crate::geom::IRect;
use crate::image::{tile_rect, tiles_in, Image, Px, Tile, TILE, TILE_LEN};
use crate::motion;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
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

pub(crate) type Key = (u64, Vec<u64>, u32, u32, IRect);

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
        // Lines that move can bring paint into view from anywhere.
        let all = |r: IRect, i: &Arc<Image>| r.union(&i.tile_bounds());
        let canvas = if motion::moves(layers, idx) { lines.iter().fold(canvas, all) } else { canvas };
        let r = Request { marks, lines, gaps: c.gaps, threshold: c.threshold, canvas };
        (!r.marks.is_blank()).then_some(r)
    }

    pub(crate) fn key(&self) -> Key {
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

/// Distance to the nearest wall, in thirds of a pixel. Not exact beyond `most`,
/// but larger.
fn distance(walls: &Bits, most: u16) -> Vec<u16> {
    const BAND: usize = 128;
    let (w, h) = (walls.w, walls.h);
    // What is further away than this does not matter to a band.
    let around = most as usize / 3 + 1;
    if around >= h {
        return distance_in(walls, 0..h);
    }
    let mut out = vec![0; w * h];
    out.par_chunks_mut(w * BAND).enumerate().for_each(|(i, band)| {
        let from = i * BAND;
        let first = from.saturating_sub(around);
        let d = distance_in(walls, first..(from + BAND + around).min(h));
        band.copy_from_slice(&d[(from - first) * w..][..band.len()]);
    });
    out
}

/// The same in one go, as if there were no other rows.
fn distance_in(walls: &Bits, rows: std::ops::Range<usize>) -> Vec<u16> {
    let w = walls.w;
    let mut d: Vec<u16> = Vec::with_capacity(rows.len() * w);
    for y in rows {
        d.extend((0..w).map(|x| if walls.get(x, y) { 0 } else { u16::MAX - 8 }));
    }
    let n = d.len();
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
        let area = IRect::new(canvas.x0, canvas.y0, canvas.x0 + w as i32, canvas.y0 + h as i32);
        // Tiles by row, with their pixels at hand.
        let mut tiles: HashMap<i32, Vec<_>> = HashMap::new();
        for image in lines {
            let seen: Vec<_> = image.tiles().filter(|(k, _)| !tile_rect(*k).intersect(&area).is_empty()).collect();
            let ready: Vec<_> = seen.into_par_iter().map(|(k, t)| (tile_rect(k), t.px())).collect();
            ready.into_iter().for_each(|(r, px)| tiles.entry(r.y0).or_default().push((r, px)));
        }
        let walls = Bits::from_rows(w, h, |y, out| {
            let y = canvas.y0 + y as i32;
            for (r, px) in tiles.get(&(y.div_euclid(TILE) * TILE)).into_iter().flatten() {
                let row = &px[((y - r.y0) * TILE) as usize..][..TILE as usize];
                for x in r.x0.max(area.x0)..r.x1.min(area.x1) {
                    let at = (x - area.x0) as usize;
                    out[at / 64] |= ((row[(x - r.x0) as usize][3] >= limit) as u64) << (at % 64);
                }
            }
        });
        let free = walls.not();
        let bits = |f: &(dyn Fn(usize, usize) -> bool + Sync)| {
            Bits::from_rows(w, h, |y, out| {
                let set = |x: usize| (f(x, y * w + x) as u64) << (x % 64);
                out.iter_mut().enumerate().for_each(|(k, o)| *o = (k * 64..(k * 64 + 64).min(w)).map(set).sum());
            })
        };

        // Areas start from their roomy parts, which an opening in the line
        // does not connect, and then grow back towards the lines. Two of them
        // meet in the middle of the opening.
        let mut label = vec![WALL; w * h];
        let mut size = vec![0u32];
        if gaps > 0 {
            let reach = (gaps * 3 / 2 + 1).min(60_000) as u16;
            let near = distance(&walls, reach + 4);
            flood_all(&mut label, &mut size, &bits(&|_, i| near[i] > reach));
            let start = filtered(w * h, |i| label[i] != WALL && near[i] <= reach + 4);
            spread(&mut label, w, start, |v, _, j| v[j] == WALL && free.get(j % w, j / w));
            // What is left are areas narrower than an opening.
            let left = bits(&|x, i| label[i] == WALL && free.get(x, i / w));
            flood_all(&mut label, &mut size, &left);
        } else {
            flood_all(&mut label, &mut size, &free);
        }
        let size = label
            .par_chunks(w * 64)
            .fold(
                || vec![0u32; size.len()],
                |mut sum, labels| {
                    // Neighbours are mostly the same.
                    labels.chunk_by(|a, b| a == b).for_each(|run| sum[run[0] as usize] += run.len() as u32);
                    sum
                },
            )
            .reduce_with(|a, b| a.iter().zip(&b).map(|(a, b)| a + b).collect())
            .unwrap_or(size);
        Areas { canvas, w, h, label, size }
    }

    /// Gives every area the colour of the marks on it.
    pub fn fill(&self, marks: &Image) -> Fill {
        let (w, n) = (self.w, self.w * self.h);
        let (index, colors) = read_marks(marks, self.canvas);
        // How much of each stroke lies in which area.
        let mut blob = vec![0u32; n];
        let mut blobs = vec![(0u16, 0u32)];
        let marked: Vec<usize> = filtered(n, |i| index[i] != 0).into_iter().map(|i| i as usize).collect();
        for i in marked.iter().copied() {
            if blob[i] != 0 {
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
        let pair = |i: &usize| (self.label[*i], blob[*i]);
        for same in marked.chunk_by(|a, b| pair(a) == pair(b)).filter(|s| self.label[s[0]] != WALL) {
            *touches.entry(pair(&same[0])).or_default() += same.len() as u32;
        }
        // Areas at the edge of the picture are mostly what is behind it all.
        let rim = self.rim();
        // A stroke that only just slips over a line does not count there. To
        // fill the background, most of it has to be there: marks that are held
        // while the drawing moves on often stick out a little.
        touches.retain(|(area, blob), count| {
            let all = blobs[*blob as usize].1;
            match rim.contains(area) {
                true => *count * 2 >= all,
                false => *count * 20 >= all || *count * 20 >= self.size[*area as usize],
            }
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
        out.par_iter_mut().zip(&self.label).with_min_len(1 << 16).for_each(|(o, l)| *o = whole[*l as usize]);
        // Several colours in one area share it: every pixel takes the nearest.
        let mut seeds = Vec::new();
        for i in marked {
            if out[i] == OPEN && touches.contains_key(&(self.label[i], blob[i])) {
                out[i] = index[i];
                seeds.push(i as u32);
            }
        }
        spread(&mut out, w, seeds, |v, _, j| v[j] == OPEN);
        // Colour goes up to the middle of the line.
        let edge = filtered(n, |i| {
            let mut near = false;
            if self.label[i] != WALL {
                around(i, w, n, |j| near |= self.label[j] == WALL);
            }
            near
        });
        let both = |out: &mut [u16], f: &(dyn Fn(&mut u16, u32) + Sync)| {
            out.par_iter_mut().zip(&self.label).with_min_len(1 << 16).for_each(|(o, l)| f(o, *l));
        };
        both(&mut out, &|o, l| *o = if l == WALL { OPEN } else { *o });
        spread(&mut out, w, edge, |v, _, j| v[j] == OPEN);
        both(&mut out, &|o, _| *o = if *o == OPEN { 0 } else { *o });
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

    /// Areas that reach the edge of the picture.
    fn rim(&self) -> HashSet<u32> {
        let (w, h) = (self.w, self.h);
        let rim = (0..w).flat_map(|x| [x, x + (h - 1) * w]).chain((0..h).flat_map(|y| [y * w, y * w + w - 1]));
        rim.map(|i| self.label[i]).collect()
    }

    /// How far the drawing as a whole has moved since `before`, judging by
    /// how well the coloured parts then cover the closed areas now.
    fn moved_since(&self, before: &Fill) -> (i32, i32) {
        const STEP: usize = 4;
        let (gw, gh, rim) = (self.w / STEP, self.h / STEP, self.rim());
        let at = |x: usize, y: usize| y * STEP * self.w + x * STEP;
        let (mut then, mut now) = (Vec::new(), vec![false; gw * gh]);
        // Sums and extent of both.
        let mut sums = [(0i64, 0i64, 0i64, i32::MAX, i32::MAX, i32::MIN, i32::MIN); 2];
        for y in 0..gh {
            for x in 0..gw {
                let l = self.label[at(x, y)];
                let (a, b) = (before.index[at(x, y)] != 0, l != WALL && !rim.contains(&l));
                if a {
                    then.push((x as i32, y as i32));
                }
                now[y * gw + x] = b;
                for (s, _) in sums.iter_mut().zip([a, b]).filter(|s| s.1) {
                    let (x, y) = (x as i32, y as i32);
                    *s = (s.0 + 1, s.1 + x as i64, s.2 + y as i64, s.3.min(x), s.4.min(y), s.5.max(x), s.6.max(y));
                }
            }
        }
        let [a, b] = sums;
        if a.0 == 0 || b.0 == 0 {
            return (0, 0);
        }
        let score = |(dx, dy): (i32, i32)| {
            let hit = |(x, y): &&(i32, i32)| {
                let (x, y) = (x + dx, y + dy);
                x >= 0 && y >= 0 && x < gw as i32 && y < gh as i32 && now[y as usize * gw + x as usize]
            };
            then.iter().filter(hit).count()
        };
        let middle = |s: (i64, i64, i64, i32, i32, i32, i32)| ((s.3 + s.5) / 2, (s.4 + s.6) / 2);
        let (ma, mb) = (middle(a), middle(b));
        let centroid = ((b.1 / b.0 - a.1 / a.0) as i32, (b.2 / b.0 - a.2 / a.0) as i32);
        // Staying in place wins unless something else is clearly better.
        let still = score((0, 0));
        let mut best = ((0, 0), still + still / 20);
        for d in [centroid, (mb.0 - ma.0, mb.1 - ma.1)] {
            let n = score(d);
            if n > best.1 {
                best = (d, n);
            }
        }
        for s in [16, 8, 4, 2, 1] {
            for _ in 0..12 {
                let (x, y) = best.0;
                let around = [(x + s, y), (x - s, y), (x, y + s), (x, y - s)].map(|d| (d, score(d)));
                match around.into_iter().max_by_key(|a| a.1).filter(|a| a.1 > best.1) {
                    Some(better) => best = better,
                    None => break,
                }
            }
        }
        (best.0 .0 * STEP as i32, best.0 .1 * STEP as i32)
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
        let (dx, dy) = self.moved_since(before);
        // Where a pixel of this drawing was in the other one.
        let was = |i: usize| {
            let (x, y) = ((i % self.w) as i32 - dx, (i / self.w) as i32 - dy);
            let inside = x >= 0 && y >= 0 && x < self.w as i32 && y < self.h as i32;
            inside.then(|| y as usize * self.w + x as usize)
        };
        let mut votes: Vec<HashMap<u16, u32>> = vec![HashMap::new(); areas];
        for (i, l) in self.label.iter().enumerate() {
            let c = &was(i).map_or(0, |i| before.index[i]);
            if *l != WALL {
                *votes[*l as usize].entry(*c).or_default() += 1;
            }
        }
        // Usually one colour each. An area with an opening in its lines can be
        // shared by several.
        let mut color: Vec<Vec<u16>> = votes
            .iter()
            .enumerate()
            .map(|(l, v)| match v.iter().max_by_key(|(c, n)| (**n, std::cmp::Reverse(**c))) {
                None | Some((0, _)) => Vec::new(),
                Some((main, _)) => {
                    let large = |c: &&u16| **c != 0 && (*c == main || v[*c] * 6 >= self.size[l]);
                    v.keys().filter(large).copied().collect()
                }
            })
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
        let part = before.part_of(&old);
        for (i, l) in self.label.iter().enumerate() {
            let c = &was(i).map_or(0, |i| part[i]);
            if *l != WALL && *c != 0 {
                let part = &old[*c as usize - 1];
                if color[*l as usize].contains(&part.color) {
                    arrived[*c as usize - 1] = true;
                }
            }
        }
        for l in 1..areas {
            let size = self.size[l] as f64;
            if !color[l].is_empty() || size < 12.0 || size > n as f64 / 8.0 {
                continue;
            }
            let at = (center[l].0 / size, center[l].1 / size);
            let near = old.iter().enumerate().filter(|(i, _)| !arrived[*i]).map(|(_, p)| {
                let (x, y) = (p.center.0 + dx as f64, p.center.1 + dy as f64);
                let far = (x - at.0).hypot(y - at.1) / size.sqrt().max(4.0);
                (p.color, far + 2.0 * (p.size as f64 / size).ln().abs())
            });
            if let Some((c, cost)) = near.min_by(|a, b| a.1.total_cmp(&b.1)) {
                if cost < 4.0 {
                    color[l].push(c);
                }
            }
        }

        // The roomiest spot of each area gets the dot.
        let near = distance(&self.edges(), u16::MAX);
        let mut spots: HashMap<(usize, u16), (u16, u32)> = HashMap::new();
        for (i, l) in self.label.iter().enumerate() {
            let list = &color[*l as usize];
            if *l == WALL || list.is_empty() {
                continue;
            }
            let c = match list[..] {
                [one] => one,
                _ => was(i).map_or(0, |i| before.index[i]),
            };
            if list.contains(&c) {
                let spot = spots.entry((*l as usize, c)).or_default();
                if near[i] > spot.0 {
                    *spot = (near[i], i as u32);
                }
            }
        }
        let mut dots = Vec::new();
        for ((_, c), (room, i)) in spots {
            if room > 0 {
                let r = (room as f32 / 3.0 * 0.6).clamp(1.0, 14.0);
                let (x, y) = (i as i32 % self.w as i32, i as i32 / self.w as i32);
                dots.push((x + self.canvas.x0, y + self.canvas.y0, r, before.colors[c as usize - 1]));
            }
        }
        dots.sort_by_key(|d| (d.1, d.0));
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
    fn edges(&self) -> Bits {
        let (w, n) = (self.w, self.label.len());
        let mut out = Bits::new(w, self.h);
        out.put(0, 0, w, self.h, |i| {
            let l = self.label[i];
            let mut edge = l == WALL;
            around(i, w, n, |j| edge |= self.label[j] != l && self.label[j] != WALL);
            edge
        });
        out
    }
}

/// The numbers up to `n` for which something holds, in order.
fn filtered(n: usize, f: impl Fn(usize) -> bool + Sync) -> Vec<u32> {
    const PART: usize = 1 << 16;
    let part = |k: usize| (k * PART..(k * PART + PART).min(n)).filter(|i| f(*i)).map(|i| i as u32).collect();
    let parts: Vec<Vec<u32>> = (0..n.div_ceil(PART)).into_par_iter().map(part).collect();
    parts.concat()
}

/// Numbers all connected areas of `open`, going on from the ones in `size`.
fn flood_all(label: &mut [u32], size: &mut Vec<u32>, open: &Bits) {
    let (runs, w) = (open.runs(), open.w);
    // Every run points to one it is connected with, and in the end to the first
    // one of its area.
    let mut to: Vec<u32> = (0..runs.all.len() as u32).collect();
    fn first(to: &mut [u32], mut i: u32) -> u32 {
        while to[i as usize] != i {
            to[i as usize] = to[to[i as usize] as usize];
            i = to[i as usize];
        }
        i
    }
    for y in 1..open.h {
        // Both rows go from left to right.
        let (mut above, end) = (runs.row(y - 1).start, runs.row(y - 1).end);
        for i in runs.row(y) {
            let run = runs.all[i];
            while above < end && runs.all[above].1 <= run.0 {
                above += 1;
            }
            let mut k = above;
            while k < end && runs.all[k].0 < run.1 {
                let (a, b) = (first(&mut to, i as u32), first(&mut to, k as u32));
                to[a.max(b) as usize] = a.min(b);
                k += 1;
            }
        }
    }
    let mut id = vec![0u32; to.len()];
    for i in 0..to.len() {
        let one = first(&mut to, i as u32) as usize;
        if one == i {
            id[i] = size.len() as u32;
            size.push(0);
        } else {
            id[i] = id[one];
        }
    }
    label.par_chunks_mut(w).enumerate().with_min_len(16).for_each(|(y, row)| {
        runs.row(y).for_each(|i| row[runs.all[i].0 as usize..runs.all[i].1 as usize].fill(id[i]));
    });
}

/// Finds the plain colours in a picture of rough strokes.
fn read_marks(marks: &Image, canvas: IRect) -> (Vec<u16>, Vec<[u8; 3]>) {
    let mut colors: Vec<[u8; 3]> = Vec::new();
    let mut last = ([0u8; 4], 0u16);
    let mut index = vec![0; canvas.area()];
    let mut see = |p: Px| {
        // The soft edge of a stroke is not a colour of its own.
        if p[3] < 128 {
            return 0;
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
        last.1
    };
    // Row by row, but only where there is paint.
    let mut tiles: Vec<_> = marks.tiles().map(|(k, t)| (tile_rect(k), t)).collect();
    tiles.sort_by_key(|(r, _)| (r.y0, r.x0));
    for row in tiles.chunk_by(|a, b| a.0.y0 == b.0.y0) {
        let part = |(r, t): &(IRect, &Arc<Tile>)| (*r, t.bounds().translate(r.x0, r.y0).intersect(&canvas), t.px());
        let row: Vec<_> = row.iter().map(part).filter(|p| !p.1.is_empty()).collect();
        for y in row.iter().map(|p| p.1.y0).min().unwrap_or(0)..row.iter().map(|p| p.1.y1).max().unwrap_or(0) {
            for (r, seen, px) in row.iter().filter(|p| (p.1.y0..p.1.y1).contains(&y)) {
                let from = ((y - r.y0) * TILE + seen.x0 - r.x0) as usize;
                let to = ((y - canvas.y0) * canvas.width() + seen.x0 - canvas.x0) as usize;
                let n = seen.width() as usize;
                index[to..to + n].iter_mut().zip(&px[from..from + n]).for_each(|(i, p)| *i = see(*p));
            }
        }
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
    fn the_background_needs_a_mark_of_its_own() {
        let a = Areas::new(&[boxes(&[A], 0)], 0, 0.5, CANVAS);
        // A third of the mark is outside of the box.
        let i = a.fill(&dabs(&[(IRect::new(5, 50, 50, 60), RED)])).image();
        assert_eq!((i.get(100, 100), i.get(300, 100)), (RED, [0; 4]));
        let i = a.fill(&dabs(&[(IRect::new(5, 50, 50, 60), RED), (IRect::new(250, 50, 260, 60), BLUE)])).image();
        assert_eq!((i.get(100, 100), i.get(300, 100), i.get(5, 55)), (RED, BLUE, BLUE));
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
    fn colours_follow_a_drawing_that_jumps() {
        // Two boxes side by side move by the width of one of them.
        let (a, b) = (IRect::new(20, 40, 100, 120), IRect::new(96, 40, 176, 120));
        let small = IRect::new(110, 60, 130, 80);
        let first = Areas::new(&[boxes(&[a, b, small], 0)], 0, 0.5, CANVAS);
        let marks = [(IRect::new(40, 60, 60, 70), RED), (IRect::new(150, 60, 160, 70), BLUE)];
        let before = first.fill(&dabs(&[marks[0], marks[1], (IRect::new(116, 66, 122, 72), RED)]));
        let to = |r: IRect| r.translate(78, 90);
        let next = Areas::new(&[boxes(&[to(a), to(b), to(small)], 0)], 0, 0.5, CANVAS);
        assert_eq!(next.moved_since(&before), (76, 88));
        let i = next.fill(&next.marks_like(&before)).image();
        let at = |x: i32, y: i32| i.get(x + 78, y + 90);
        assert_eq!((at(50, 100), at(150, 100), at(120, 70), i.get(5, 5)), (RED, BLUE, RED, [0; 4]));
    }

    #[test]
    fn colours_that_share_an_area_are_both_carried() {
        let areas = |r: IRect| Areas::new(&[boxes(&[r], 0)], 0, 0.5, CANVAS);
        let before = areas(A).fill(&dabs(&[(IRect::new(30, 60, 40, 70), RED), (IRect::new(120, 60, 130, 70), BLUE)]));
        let next = areas(A.translate(12, 8));
        let i = next.fill(&next.marks_like(&before)).image();
        assert_eq!((i.get(45, 180), i.get(150, 180), i.get(300, 100)), (RED, BLUE, [0; 4]));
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

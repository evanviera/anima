//! Areas whose colour is not quite the same everywhere: it goes up and down in
//! hue, saturation and brightness, in the way that a texture says.
//!
//! The texture lies on the canvas and does not depend on the outline of the
//! area. So nothing swims while the area is still being drawn, and tiles in the
//! middle of it are made only once.

use crate::between::{self, Across};
use crate::brush::{Pattern, StrokeMode, StrokeParams};
use crate::color::{hsv_to_rgb, rgb_to_hsv, to_u8, Rgb};
use crate::geom::IRect;
use crate::gradient::noises;
use crate::image::{tile_rect, Image, Px, Tile, TileKey, TILE, TILE_LEN, TILE_US};
use crate::mask::Mask;
use crate::paint::{self, covered};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Where the colour changes, and how suddenly.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Texture {
    /// It does not.
    #[default]
    Plain,
    /// The whole area has one colour, but each area another one.
    Even,
    /// Soft patches.
    Clouds,
    /// Pools with edges, as of watercolour that has dried.
    Wash,
    /// Short dabs of a flat brush, one over the other.
    Strokes,
    /// Long fine lines, as of a dry brush.
    Streaks,
    /// Shards with straight edges.
    Facets,
    /// Fine speckles.
    Grain,
    /// A pattern, for example one that came with Photoshop brushes.
    Pattern,
}

impl Texture {
    pub const ALL: [Texture; 9] = [
        Texture::Plain,
        Texture::Even,
        Texture::Clouds,
        Texture::Wash,
        Texture::Strokes,
        Texture::Streaks,
        Texture::Facets,
        Texture::Grain,
        Texture::Pattern,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Texture::Plain => "Plain",
            Texture::Even => "Even",
            Texture::Clouds => "Clouds",
            Texture::Wash => "Wash",
            Texture::Strokes => "Strokes",
            Texture::Streaks => "Streaks",
            Texture::Facets => "Facets",
            Texture::Grain => "Grain",
            Texture::Pattern => "Pattern",
        }
    }

    /// Whether it is of any size.
    pub fn has_size(self) -> bool {
        !matches!(self, Texture::Plain | Texture::Even)
    }

    /// Whether it looks different when it is turned.
    pub fn has_direction(self) -> bool {
        matches!(self, Texture::Strokes | Texture::Streaks | Texture::Pattern)
    }
}

/// How much the colour changes. All amounts are 0..=1.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Variation {
    pub texture: Texture,
    /// 1 goes once around the colour circle.
    pub hue: f32,
    pub saturation: f32,
    pub brightness: f32,
    /// Up to this much of the background colour is mixed in.
    pub background: f32,
    /// Of what the texture is made of, in pixels.
    pub size: f32,
    /// Degrees, counter-clockwise.
    pub angle: f32,
    /// Each area has a direction of its own.
    pub turned: bool,
}

impl Default for Variation {
    fn default() -> Self {
        Variation {
            texture: Texture::Plain,
            hue: 0.06,
            saturation: 0.15,
            brightness: 0.12,
            background: 0.0,
            size: 160.0,
            angle: 25.0,
            turned: false,
        }
    }
}

/// What the texture says about a pixel, for hue, saturation, brightness and
/// background: -1..=1.
type Way = [f32; 4];

const STILL: Way = [0.0; 4];

/// The colours of an area.
pub struct Varied {
    how: Variation,
    hsv: [f32; 3],
    color: Rgb,
    background: Rgb,
    seed: u64,
    pattern: Option<Weave>,
    /// The direction of the texture.
    turn: (f32, f32),
    /// Every pixel is like this.
    even: Option<Rgb>,
    /// The ones that were needed so far, painted all over.
    tiles: Mutex<HashMap<TileKey, Arc<Tile>>>,
    /// What the texture says about each of their pixels, for colours that are
    /// not the same everywhere.
    ways: Mutex<HashMap<TileKey, Arc<Vec<[i8; 4]>>>>,
}

/// A pattern, and what is ordinary about it.
struct Weave {
    of: Arc<Pattern>,
    mean: f32,
    reach: f32,
}

impl Weave {
    fn new(of: Arc<Pattern>) -> Option<Weave> {
        if of.w == 0 || of.h == 0 || of.data.len() != of.w * of.h {
            return None;
        }
        let mean = of.data.iter().map(|v| *v as f64).sum::<f64>() / of.data.len() as f64;
        let spread = of.data.iter().map(|v| (*v as f64 - mean).powi(2)).sum::<f64>() / of.data.len() as f64;
        // Nearly all of it is within twice of that.
        Some(Weave { of, mean: mean as f32, reach: (spread.sqrt() as f32 * 2.0).max(1.0) })
    }

    fn at(&self, x: f32, y: f32) -> f32 {
        let (w, h) = (self.of.w as i64, self.of.h as i64);
        let (fx, fy) = (x.floor(), y.floor());
        let (ax, ay, ix, iy) = (x - fx, y - fy, fx as i64, fy as i64);
        let get = |x: i64, y: i64| self.of.data[(y.rem_euclid(h) * w + x.rem_euclid(w)) as usize] as f32;
        let top = mix(get(ix, iy), get(ix + 1, iy), ax);
        let v = mix(top, mix(get(ix, iy + 1), get(ix + 1, iy + 1), ax), ay);
        ((v - self.mean) / self.reach).clamp(-1.0, 1.0)
    }
}

#[inline(always)]
fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

#[inline(always)]
fn blend(a: Way, b: Way, t: f32) -> Way {
    std::array::from_fn(|i| mix(a[i], b[i], t))
}

#[inline(always)]
fn ease(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Anything random goes by the place alone, so tiles fit together.
#[inline(always)]
fn hash(x: i32, y: i32, seed: u64) -> u64 {
    let mut v = seed ^ (x as u32 as u64 | (y as u32 as u64) << 32).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    v = (v ^ (v >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    v = (v ^ (v >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    v ^ (v >> 31)
}

/// Four numbers from -1 to 1.
#[inline(always)]
fn random(x: i32, y: i32, seed: u64) -> Way {
    let h = hash(x, y, seed);
    std::array::from_fn(|i| (h >> (i * 16)) as u16 as f32 * (2.0 / 65535.0) - 1.0)
}

/// Smooth noise. Neighbouring pixels are mostly between the same four points,
/// so these are kept.
struct Noise {
    seed: u64,
    cell: (i32, i32),
    corners: [Way; 4],
}

impl Noise {
    fn new(seed: u64) -> Noise {
        Noise { seed, cell: (i32::MIN, 0), corners: [STILL; 4] }
    }

    #[inline]
    fn at(&mut self, x: f32, y: f32) -> Way {
        let (fx, fy) = (x.floor(), y.floor());
        let cell = (fx as i32, fy as i32);
        if cell != self.cell {
            let get = |dx, dy| random(cell.0.wrapping_add(dx), cell.1.wrapping_add(dy), self.seed);
            (self.cell, self.corners) = (cell, [get(0, 0), get(1, 0), get(0, 1), get(1, 1)]);
        }
        let (ax, ay) = (ease(x - fx), ease(y - fy));
        let [a, b, c, d] = self.corners;
        blend(blend(a, b, ax), blend(c, d, ax), ay)
    }
}

/// Noise with finer and finer parts.
struct Clouds<const N: usize>([Noise; N]);

impl<const N: usize> Clouds<N> {
    fn new(seed: u64) -> Self {
        Clouds(std::array::from_fn(|i| Noise::new(seed.wrapping_add(i as u64 * 0x51_7C_C1))))
    }

    fn at(&mut self, x: f32, y: f32) -> Way {
        let (mut sum, mut all, mut part, mut fine) = (STILL, 0.0, 1.0, 1.0);
        let (mut x, mut y) = (x, y);
        for n in &mut self.0 {
            let v = n.at(x * fine, y * fine);
            // Turned a little each time, which hides that they are grids.
            (x, y) = (x * 0.8 - y * 0.6, x * 0.6 + y * 0.8);
            (0..4).for_each(|i| sum[i] += v[i] * part);
            all += part;
            (part, fine) = (part * 0.5, fine * 2.0);
        }
        // The middle is much more frequent than the ends.
        sum.map(|v| (v * 1.7 / all).clamp(-1.0, 1.0))
    }
}

impl Varied {
    /// `color` and `background` are those of `p`. Areas with the same seed have
    /// the same texture, so they fit together.
    pub fn new(how: &Variation, p: &StrokeParams, seed: u64, pattern: Option<Arc<Pattern>>) -> Varied {
        let mut how = how.clone();
        let pattern = pattern.filter(|_| how.texture == Texture::Pattern).and_then(Weave::new);
        if how.texture == Texture::Pattern && pattern.is_none() {
            how.texture = Texture::Clouds;
        }
        how.size = how.size.clamp(2.0, 10_000.0);
        let seed = hash(0x5EED, 0, seed);
        let own = if how.turned { random(1, 2, seed)[0] * 180.0 } else { 0.0 };
        let turn = (-(how.angle + own)).to_radians().sin_cos();
        let mut out = Varied {
            hsv: rgb_to_hsv(p.color),
            color: p.color,
            background: p.background,
            seed,
            pattern,
            turn,
            even: None,
            tiles: Mutex::default(),
            ways: Mutex::default(),
            how,
        };
        out.even = match out.how.texture {
            Texture::Plain => Some(p.color),
            Texture::Even => Some(out.color(random(3, 4, seed))),
            _ => None,
        };
        out
    }

    /// The colour where the texture says this.
    #[inline]
    fn color(&self, way: Way) -> Rgb {
        self.vary(self.color, self.hsv, way)
    }

    /// The same for any colour.
    #[inline]
    fn vary(&self, color: Rgb, mut hsv: [f32; 3], way: Way) -> Rgb {
        if self.how.background > 0.0 {
            let t = self.how.background * (way[3] * 0.5 + 0.5);
            hsv = rgb_to_hsv(std::array::from_fn(|i| mix(color[i], self.background[i], t)));
        }
        let [h, s, v] = hsv;
        // Grey has no hue that could come out.
        let s = if s > 0.0 { (s + self.how.saturation * way[1]).clamp(0.0, 1.0) } else { 0.0 };
        hsv_to_rgb([h + self.how.hue * 0.5 * way[0], s, (v + self.how.brightness * way[2]).clamp(0.0, 1.0)])
    }

    /// From the canvas to the texture, whose lines go along x.
    #[inline(always)]
    fn turned(&self, x: f32, y: f32) -> (f32, f32) {
        let (sin, cos) = self.turn;
        (x * cos + y * sin, y * cos - x * sin)
    }

    fn ways(&self, tr: IRect) -> Vec<Way> {
        let (seed, size) = (self.seed, self.how.size);
        let each = |f: &mut dyn FnMut(f32, f32) -> Way| -> Vec<Way> {
            let mut out = Vec::with_capacity(TILE_LEN);
            for y in tr.y0..tr.y1 {
                out.extend((tr.x0..tr.x1).map(|x| f(x as f32 + 0.5, y as f32 + 0.5)));
            }
            out
        };
        match self.how.texture {
            Texture::Plain => vec![STILL; TILE_LEN],
            Texture::Even => vec![random(3, 4, seed); TILE_LEN],
            Texture::Clouds => {
                let mut n = Clouds::<3>::new(seed);
                each(&mut |x, y| n.at(x / size, y / size))
            }
            Texture::Wash => {
                let (mut bend, mut n) = (Clouds::<3>::new(seed ^ 0xB), Noise::new(seed));
                let steps = |v: f32| (v * 0.5 + 0.5) * 5.0;
                each(&mut |x, y| {
                    let (x, y) = (x / size, y / size);
                    let b = bend.at(x * 1.5, y * 1.5);
                    let v = n.at(x * 0.8 + b[0] * 0.22, y * 0.8 + b[1] * 0.22);
                    let level = steps(v[0]);
                    let (i, t) = (level.floor(), level.fract());
                    let pool = |i: f32| random(i as i32, 77, seed).map(|v| v * 0.8);
                    let mut out = blend(pool(i), pool(i + 1.0), ease(((t - 0.9) * 10.0).clamp(0.0, 1.0)));
                    // The paint gathers at the edge, and thins out behind it.
                    out[2] -= 0.45 * ((t - 0.72) / 0.2).clamp(0.0, 1.0) * ((1.0 - t) / 0.08).clamp(0.0, 1.0);
                    out[2] += b[2] * 0.2;
                    out
                })
            }
            Texture::Strokes => self.strokes(tr),
            Texture::Streaks => {
                let (mut long, mut fine) =
                    ([Noise::new(seed), Noise::new(!seed)], [Noise::new(seed ^ 0xF), Noise::new(!seed ^ 0xF)]);
                // Finer ones in the same direction.
                let both = |n: &mut [Noise; 2], u: f32, v: f32| {
                    let (a, b) = (n[0].at(u, v), n[1].at(u * 2.0, v * 2.0));
                    std::array::from_fn::<f32, 4, _>(|i| ((a[i] + b[i] * 0.5) * 1.13).clamp(-1.0, 1.0))
                };
                let thin = (size * 0.05).max(1.0);
                each(&mut |x, y| {
                    let (u, v) = self.turned(x, y);
                    // Lines drawn by hand are not quite straight.
                    let v = v + (u / size).sin() * thin * 0.6;
                    let (a, b) =
                        (both(&mut long, u / (size * 3.0), v / (thin * 4.0)), both(&mut fine, u / size, v / thin));
                    std::array::from_fn(|i| (a[i] * 0.6 + b[i] * 0.6).clamp(-1.0, 1.0))
                })
            }
            Texture::Facets => {
                let size = size * 0.6;
                let near = |x: f32, y: f32| {
                    let (x, y) = (x / size, y / size);
                    let (cx, cy) = (x.floor() as i32, y.floor() as i32);
                    let (mut first, mut second) = ((f32::MAX, (0, 0)), (f32::MAX, (0, 0)));
                    for j in cy - 1..=cy + 1 {
                        for i in cx - 1..=cx + 1 {
                            let r = random(i, j, seed ^ 0xFACE);
                            let (px, py) = (i as f32 + 0.5 + r[0] * 0.42, j as f32 + 0.5 + r[1] * 0.42);
                            let d = ((px - x).powi(2) + (py - y).powi(2)).sqrt();
                            if d < first.0 {
                                (second, first) = (first, (d, (i, j)));
                            } else if d < second.0 {
                                second = (d, (i, j));
                            }
                        }
                    }
                    let of = |(i, j): (i32, i32)| random(i, j, seed);
                    // Half of each on the edge, over about a pixel.
                    let t = (0.5 - (second.0 - first.0) * size * 0.5).max(0.0);
                    if t > 0.0 {
                        blend(of(first.1), of(second.1), t)
                    } else {
                        of(first.1)
                    }
                };
                each(&mut |x, y| near(x, y))
            }
            Texture::Grain => {
                let grain = (size * 0.02).max(1.0);
                let (mut n, mut patch) = (Clouds::<2>::new(seed), Noise::new(seed ^ 0x6));
                each(&mut |x, y| {
                    // Not along the pixels, or one sees squares.
                    let (u, v) = (x * 0.8 - y * 0.6, x * 0.6 + y * 0.8);
                    let (a, b) = (n.at(u / grain, v / grain), patch.at(u / (grain * 7.0), v / (grain * 7.0)));
                    let dot = random(x as i32, y as i32, seed);
                    std::array::from_fn(|i| (a[i] * 0.75 + b[i] * 0.3 + dot[i] * 0.3).clamp(-1.0, 1.0))
                })
            }
            Texture::Pattern => {
                let Some(p) = &self.pattern else { return vec![STILL; TILE_LEN] };
                let (w, h) = (p.of.w as f32, p.of.h as f32);
                let k = w / size;
                let from = random(5, 6, seed);
                each(&mut |x, y| {
                    let (u, v) = self.turned(x, y);
                    let (u, v) = (u * k + from[0] * w, v * k + from[1] * h);
                    // Somewhere else for each, or all would change alike.
                    let there = |i: f32| p.at(u + w * 0.37 * i, v + h * 0.61 * i);
                    let of = |on: f32, i: f32| if on > 0.0 { there(i) } else { 0.0 };
                    [of(self.how.hue, 1.0), of(self.how.saturation, 2.0), there(0.0), of(self.how.background, 3.0)]
                })
            }
        }
    }

    /// Each cell of a grid along the direction has one dab, somewhere near.
    fn strokes(&self, tr: IRect) -> Vec<Way> {
        let (seed, long) = (self.seed, self.how.size);
        let wide = (long * 0.24).max(2.0);
        let (step_u, step_v) = (long * 0.5, wide * 0.6);
        let half = TILE as f32 * 0.5;
        let (cx, cy) = (tr.x0 as f32 + half, tr.y0 as f32 + half);
        let (cu, cv) = self.turned(cx, cy);
        // As far from the middle of the tile as its corners.
        let far = half * std::f32::consts::SQRT_2;
        let reach = far + long * 0.75;
        let cells = |c: f32, step: f32| ((c - reach) / step).floor() as i32..=((c + reach) / step).ceil() as i32;
        let mut dabs = Vec::new();
        for j in cells(cv, step_v) {
            for i in cells(cu, step_u) {
                let r = random(i, j, seed ^ 0x57A);
                let u = (i as f32 + 0.5 + r[0] * 0.5) * step_u;
                let v = (j as f32 + 0.5 + r[1] * 0.5) * step_v;
                let (sin, cos) = (r[2] * 0.2).sin_cos();
                let (du, dv) = (cu - u, cv - v);
                let (along, across) = (du * cos + dv * sin, dv * cos - du * sin);
                if along.abs() < long * 0.5 + far && across.abs() < wide * 0.5 + far {
                    dabs.push((hash(i, j, seed ^ 0x0DE), (i, j), (u, v), (sin, cos), r[3]));
                }
            }
        }
        dabs.sort_unstable_by_key(|d| (d.0, d.1));
        let mut out = vec![STILL; TILE_LEN];
        let (sin, cos) = self.turn;
        for (order, (i, j), (u, v), (s, c), more) in dabs {
            let way = random(i, j, seed);
            let (long, wide) = (long * (0.8 + 0.2 * more) * 0.5, wide * 0.5);
            let mut hairs = Noise::new(order);
            // From the canvas right to the dab.
            let (a, b) = (cos * c - sin * s, sin * c + cos * s);
            for y in 0..TILE {
                let (px, py) = (tr.x0 as f32 + 0.5, (tr.y0 + y) as f32 + 0.5);
                let (tu, tv) = self.turned(px, py);
                let (du, dv) = (tu - u, tv - v);
                let (along, across) = (du * c + dv * s, dv * c - du * s);
                // Where this row of pixels can be on the dab.
                let span = |at: f32, way: f32, most: f32| match way.abs() < 1e-5 {
                    true if at.abs() > most => (0.0, 0.0),
                    true => (0.0, TILE as f32),
                    false => {
                        let (p, q) = ((-most - at) / way, (most - at) / way);
                        (p.min(q), p.max(q))
                    }
                };
                let (one, two) = (span(along, a, long + 1.0), span(across, -b, wide + 1.0));
                let from = one.0.max(two.0).floor().max(0.0) as i32;
                let to = one.1.min(two.1).ceil().min(TILE as f32) as i32;
                for x in from..to {
                    let (l, w) = (along + a * x as f32, across - b * x as f32);
                    let hair = hairs.at(w / wide * 5.0, l / long * 0.6);
                    // Hairs do not all begin and end in one line.
                    let end = long * (0.86 + 0.14 * hair[3]) - l.abs();
                    let cover = (end.min(wide - w.abs()) + 0.5).clamp(0.0, 1.0);
                    if cover > 0.0 {
                        let to = &mut out[(y * TILE + x) as usize];
                        let new = std::array::from_fn(|i| way[i] * 0.75 + hair[i] * 0.25);
                        *to = blend(*to, new, cover);
                    }
                }
            }
        }
        out
    }

    /// The tile as it is where all of it is painted.
    fn tile(&self, key: TileKey) -> Arc<Tile> {
        let known = || self.tiles.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(t) = known().get(&key) {
            return t.clone();
        }
        let tr = tile_rect(key);
        // Slow changes would be seen as steps.
        let soft = matches!(self.how.texture, Texture::Clouds | Texture::Wash);
        let mut up = [0.5; TILE as usize];
        let mut px: Vec<Px> = Vec::with_capacity(TILE_LEN);
        for (y, row) in (tr.y0..).zip(self.ways(tr).chunks_exact(TILE as usize)) {
            if soft {
                noises(tr.x0, y, &mut up);
            }
            px.extend(row.iter().zip(&up).map(|(way, up)| {
                let [r, g, b] = self.color(*way).map(|c| (c * 255.0 + up).clamp(0.0, 255.0) as u8);
                [r, g, b, 255]
            }));
        }
        let new = Arc::new(Tile::new(px));
        known().entry(key).or_insert(new).clone()
    }

    /// Paints the area in the mask with this. Tiles in the middle of it are the
    /// very same ones each time.
    pub fn paint(&self, image: &Image, mask: &Mask, opacity: f32, p: &StrokeParams) -> Image {
        let mode = p.mode.of_one_color();
        if let (Some(color), true) = (self.even, opacity >= 1.0) {
            return paint::through(image, mask, &StrokeParams { color, ..p.clone() });
        }
        let mut out = image.clone();
        out.replace_tiles(mask.rect.intersect(&p.clip), |key, old| {
            if old.is_none() && matches!(mode, StrokeMode::Erase | StrokeMode::Recolor) {
                return None;
            }
            let (mut cover, all) = covered(mask, tile_rect(key), p)?;
            if all && opacity >= 1.0 && mode == StrokeMode::Color {
                return Some(self.tile(key));
            }
            if opacity < 1.0 {
                cover.iter_mut().for_each(|c| *c *= opacity.max(0.0));
            }
            let mut px = old.map_or_else(|| vec![[0; 4]; TILE_LEN], |t| t.px().to_vec());
            let rows = px.chunks_exact_mut(TILE as usize).zip(cover.chunks_exact(TILE as usize));
            if let Some(color) = self.even {
                rows.for_each(|(px, cover)| paint::run(mode, px, color, cover));
                return Some(Arc::new(Tile::new(px)));
            }
            let colors = self.tile(key);
            let (colors, up) = (colors.px(), [0.5; TILE as usize]);
            for ((px, cover), colors) in rows.zip(colors.chunks_exact(TILE as usize)) {
                if cover.iter().all(|c| *c <= 0.0) {
                    continue;
                }
                let mut new = [[0.0; 4]; TILE as usize];
                for ((n, c), a) in new.iter_mut().zip(colors).zip(cover) {
                    *n = [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, *a];
                }
                paint::shades(mode, px, &new, &up);
            }
            Some(Arc::new(Tile::new(px)))
        });
        out
    }

    fn known_ways(&self, key: TileKey) -> Arc<Vec<[i8; 4]>> {
        let known = || self.ways.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(w) = known().get(&key) {
            return w.clone();
        }
        let ways = self.ways(tile_rect(key));
        let new = Arc::new(ways.iter().map(|w| w.map(|v| (v * 127.0).round() as i8)).collect());
        known().entry(key).or_insert(new).clone()
    }

    /// Paints the area in colours that go from one place to another. They vary
    /// in the same way as a single one would.
    pub fn paint_across(&self, image: &Image, mask: &Mask, opacity: f32, p: &StrokeParams, a: &Across) -> Image {
        let plain = self.how.texture == Texture::Plain;
        let soft = matches!(self.how.texture, Texture::Clouds | Texture::Wash);
        let noise = soft || a.ends.has_steps(a.len());
        let mut out = image.clone();
        out.replace_tiles(mask.rect.intersect(&p.clip), |key, old| {
            let tr = tile_rect(key);
            let (mut cover, _) = covered(mask, tr, p)?;
            if opacity < 1.0 {
                cover.iter_mut().for_each(|c| *c *= opacity.max(0.0));
            }
            let mut px = old.map_or_else(|| vec![[0; 4]; TILE_LEN], |t| t.px().to_vec());
            let ways = (!plain).then(|| self.known_ways(key));
            let (mut t, mut new, mut up) = ([0.0; TILE_US], [[0.0; 4]; TILE_US], [0.5; TILE_US]);
            let rows = px.chunks_exact_mut(TILE_US).zip(cover.chunks_exact(TILE_US)).enumerate();
            for (row, (px, cover)) in rows {
                if cover.iter().all(|c| *c <= 0.0) {
                    continue;
                }
                let at = (tr.x0, tr.y0 + row as i32);
                a.ways(at, &mut t);
                let Some(ways) = &ways else {
                    between::lay(&a.ends, at, px, &t, cover, p.lock_alpha, noise);
                    continue;
                };
                a.ends.row(&t, &mut new);
                let ways = &ways[row * TILE_US..][..TILE_US];
                for ((c, way), _) in new.iter_mut().zip(ways).zip(cover).filter(|c| c.0 .0[3] > 0.0 && *c.1 > 0.0) {
                    let rgb = [c[0] / c[3], c[1] / c[3], c[2] / c[3]];
                    let [r, g, b] = self.vary(rgb, rgb_to_hsv(rgb), way.map(|v| v as f32 * (1.0 / 127.0)));
                    *c = [r * c[3], g * c[3], b * c[3], c[3]];
                }
                match noise {
                    true => between::rounding(at, &[0.5; TILE_US], true, &mut up),
                    false => up.fill(0.5),
                }
                paint::towards(px, &new, cover, p.lock_alpha, &up);
            }
            Some(Arc::new(Tile::new(px)))
        });
        out
    }

    /// The colours of an area as they are, for little pictures of a texture.
    pub fn swatch(&self, area: IRect) -> Vec<Px> {
        if let Some(c) = self.even {
            let [r, g, b] = c.map(to_u8);
            return vec![[r, g, b, 255]; area.area()];
        }
        let mut all = Image::new();
        crate::image::tiles_in(area).for_each(|key| all.set_tile(key, Some(self.tile(key))));
        all.read_rect(area)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const AREA: IRect = IRect::new(0, 0, 512, 384);
    const ROUND: [(f32, f32); 5] = [(20.0, 30.0), (480.0, 12.0), (500.0, 360.0), (250.0, 300.0), (30.0, 370.0)];

    fn params() -> StrokeParams {
        StrokeParams::new([0.8, 0.4, 0.2], AREA)
    }

    fn how(texture: Texture) -> Variation {
        Variation { texture, background: 0.1, ..Default::default() }
    }

    fn pattern() -> Option<Arc<Pattern>> {
        let data = (0..64 * 48).map(|i| (i * 37 % 251) as u8).collect();
        Some(Arc::new(Pattern { id: "p".into(), name: "p".into(), w: 64, h: 48, data }))
    }

    #[test]
    fn every_texture_varies_around_the_colour() {
        for t in Texture::ALL {
            let v = Varied::new(&how(t), &params(), 7, pattern());
            let px = v.swatch(AREA);
            let mean = |c: usize| px.iter().map(|p| p[c] as f64).sum::<f64>() / px.len() as f64;
            let green = mean(1);
            let spread = px.iter().map(|p| (p[1] as f64 - green).powi(2)).sum::<f64>() / px.len() as f64;
            match t.has_size() {
                true => assert!(spread.sqrt() > 4.0, "{t:?} hardly varies: {}", spread.sqrt()),
                false => assert_eq!(spread, 0.0, "{t:?}"),
            }
            let far = (0..3).map(|c| (mean(c) - params().color[c] as f64 * 255.0).abs()).fold(0.0, f64::max);
            assert!(far < 45.0, "{t:?} is another colour on the whole: {far}");
            assert!(px.iter().all(|p| p[3] == 255));
        }
    }

    #[test]
    fn tiles_fit_together() {
        // Steps between tiles are no larger than those within them.
        for t in Texture::ALL.into_iter().filter(|t| t.has_size()) {
            let v = Varied::new(&how(t), &params(), 3, pattern());
            let px = v.swatch(AREA);
            let w = AREA.width() as usize;
            let step = |x: usize| -> f64 {
                let one = |y: usize| (px[y * w + x][1] as f64 - px[y * w + x - 1][1] as f64).abs();
                (0..AREA.height() as usize).map(one).sum::<f64>() / AREA.height() as f64
            };
            let within = (1..w).filter(|x| x % TILE as usize != 0).map(step).fold(0.0, f64::max);
            for x in [128, 256, 384] {
                assert!(step(x) <= within * 1.3 + 0.5, "{t:?}: {} at {x}, {within} elsewhere", step(x));
            }
        }
    }

    #[test]
    fn it_stays_in_place_while_the_area_grows() {
        for t in Texture::ALL {
            let v = Varied::new(&how(t), &params(), 5, pattern());
            let small = v.paint(&Image::new(), &Mask::enclosed(AREA, &ROUND[..4]), 1.0, &params());
            let large = v.paint(&Image::new(), &Mask::enclosed(AREA, &ROUND), 1.0, &params());
            let mut same = 0;
            for (a, b) in small.read_rect(AREA).into_iter().zip(large.read_rect(AREA)) {
                if a[3] == 255 && b[3] == 255 {
                    assert_eq!(a, b, "{t:?}");
                    same += 1;
                }
            }
            assert!(same > 30_000);
            if t.has_size() {
                let inside = (2, 1);
                assert!(Arc::ptr_eq(small.tile(inside).unwrap(), large.tile(inside).unwrap()), "{t:?} made it twice");
            }
        }
    }

    #[test]
    fn a_seed_decides_what_it_looks_like() {
        for t in Texture::ALL.into_iter().filter(|t| *t != Texture::Plain) {
            let of = |seed| Varied::new(&how(t), &params(), seed, pattern()).swatch(AREA);
            assert!(of(1) == of(1), "{t:?}");
            assert!(of(1) != of(2), "{t:?}");
        }
    }

    #[test]
    fn plain_is_what_a_mask_paints() {
        let mask = Mask::enclosed(AREA, &ROUND);
        let base = paint::through(&Image::new(), &Mask::full(IRect::new(100, 0, 300, 384)), &params());
        for mode in [StrokeMode::Color, StrokeMode::Behind, StrokeMode::Recolor, StrokeMode::Shade] {
            let p = StrokeParams { mode, color: [0.2, 0.3, 0.9], ..params() };
            let v = Varied::new(&Variation::default(), &p, 1, None).paint(&base, &mask, 1.0, &p);
            assert!(v.same_pixels(&paint::through(&base, &mask, &p)), "{mode:?}");
        }
    }

    #[test]
    fn it_goes_from_one_colour_to_another() {
        use crate::between::Ends;
        let mask = Mask::full(AREA);
        let ends = Ends([0.8, 0.2, 0.2, 1.0], [0.1, 0.2, 0.4, 0.5]);
        let a = Across { from: (100.0, 0.0), to: (400.0, 0.0), ends };
        let of = |t| Varied::new(&how(t), &params(), 7, pattern());
        let plain = of(Texture::Plain).paint_across(&Image::new(), &mask, 1.0, &params(), &a);
        for x in 0..AREA.x1 {
            let t = ((x as f32 + 0.5 - 100.0) / 300.0).clamp(0.0, 1.0);
            let is = plain.get(x, 200);
            for c in 0..4 {
                let want = (ends.0[c] + (ends.1[c] - ends.0[c]) * t) * 255.0;
                assert!((is[c] as f32 - want).abs() <= 1.0, "{is:?} at {x}, not {want}");
            }
        }
        for t in Texture::ALL.into_iter().filter(|t| t.has_size()) {
            let v = of(t).paint_across(&Image::new(), &mask, 1.0, &params(), &a);
            assert_eq!((v.get(10, 10)[3], v.get(500, 10)[3]), (255, 128), "{t:?}");
            // It varies around it, on both sides.
            for r in [IRect::new(0, 0, 100, 384), IRect::new(400, 0, 512, 384)] {
                let mean = |i: &Image| i.read_rect(r).iter().map(|p| p[1] as f64).sum::<f64>() / r.area() as f64;
                assert!((mean(&v) - mean(&plain)).abs() < 45.0, "{t:?}: {} for {}", mean(&v), mean(&plain));
                assert!(!v.read_rect(r).iter().zip(plain.read_rect(r)).all(|(a, b)| *a == b), "{t:?}");
            }
            let p = StrokeParams { lock_alpha: true, ..params() };
            assert!(of(t).paint_across(&Image::new(), &mask, 1.0, &p, &a).is_blank());
        }
    }

    #[test]
    fn modes_opacity_and_limits_hold() {
        let mask = Mask::enclosed(AREA, &ROUND);
        let left = IRect::new(0, 0, 200, 384);
        let base = paint::through(&Image::new(), &Mask::full(left), &params());
        let v = Varied::new(&how(Texture::Strokes), &params(), 1, None);
        let p = StrokeParams { mode: StrokeMode::Recolor, ..params() };
        let out = v.paint(&base, &mask, 1.0, &p);
        assert_eq!((out.get(100, 200)[3], out.get(300, 200)[3]), (255, 0), "paints only what is there");
        let half = v.paint(&Image::new(), &mask, 0.5, &params());
        assert!((126..=129).contains(&half.get(200, 200)[3]));
        let p = StrokeParams { selection: Some(Arc::new(Mask::full(left))), ..params() };
        let out = v.paint(&Image::new(), &mask, 1.0, &p);
        assert_eq!((out.get(150, 200)[3], out.get(250, 200)[3]), (255, 0), "stays in the selection");
        let p = StrokeParams { hard: true, ..params() };
        let out = v.paint(&Image::new(), &mask, 1.0, &p);
        assert!(out.read_rect(AREA).iter().all(|p| p[3] == 0 || p[3] == 255));
    }

    #[test]
    fn grey_stays_grey() {
        let p = StrokeParams::new([0.5; 3], AREA);
        let how = Variation { texture: Texture::Clouds, hue: 1.0, saturation: 1.0, ..Default::default() };
        let px = Varied::new(&how, &p, 1, None).swatch(AREA);
        // Each part is rounded in the same way.
        assert!(px.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
    }
}

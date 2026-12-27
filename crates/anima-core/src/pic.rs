//! Pictures in floating point, for the camera and the compositor: dense,
//! premultiplied, all values within 0..=1. Only what a "Lamps" node
//! makes shine has colours of more than its opacity: see [`shine`].

use crate::color::to_u8;
use crate::geom::{Affine, IRect};
use crate::image::Px;
use rayon::prelude::*;
use std::borrow::Cow;
use std::sync::Mutex;

pub type Rgba = [f32; 4];
pub const CLEAR: Rgba = [0.0; 4];

#[derive(Debug, PartialEq)]
pub struct Pic {
    pub rect: IRect,
    pub px: Vec<Rgba>,
    /// Paper that lies under all of it and is not in the pixels, for nodes that
    /// go by what is painted.
    pub paper: Option<[f32; 3]>,
    /// Made from something that has nothing see-through in it, such as a photo.
    pub solid: bool,
}

/// Memory of pictures that are gone, for the ones to come. To get new memory
/// from the system for each can take longer than all the rest.
static SPARE: Mutex<Vec<Vec<Rgba>>> = Mutex::new(Vec::new());
/// Pixels to keep, 128 MB.
const SPARE_MOST: usize = 8 << 20;
/// Smaller ones are quick to get.
const SPARE_LEAST: usize = 16 << 10;

/// Memory for `n` pixels, with anything in it.
fn buffer(n: usize) -> Vec<Rgba> {
    let mut found = None;
    if let (true, Ok(mut spare)) = (n >= SPARE_LEAST, SPARE.lock()) {
        let fits = |v: &Vec<Rgba>| v.capacity() >= n && v.capacity() / 4 <= n;
        let best = (0..spare.len()).filter(|i| fits(&spare[*i])).min_by_key(|i| spare[*i].capacity());
        found = best.map(|i| spare.remove(i));
    }
    let mut px = found.unwrap_or_default();
    if px.capacity() < n {
        return vec![CLEAR; n];
    }
    px.resize(n, CLEAR);
    px
}

impl Drop for Pic {
    fn drop(&mut self) {
        let px = std::mem::take(&mut self.px);
        if px.capacity() < SPARE_LEAST || px.capacity() > SPARE_MOST {
            return;
        }
        let Ok(mut spare) = SPARE.lock() else { return };
        spare.push(px);
        while spare.iter().map(Vec::capacity).sum::<usize>() > SPARE_MOST {
            spare.remove(0);
        }
    }
}

impl Clone for Pic {
    fn clone(&self) -> Pic {
        let mut px = buffer(self.px.len());
        px.par_chunks_mut(CHUNK).zip(self.px.par_chunks(CHUNK)).for_each(|(d, s)| d.copy_from_slice(s));
        Pic { rect: self.rect, px, paper: self.paper, solid: self.solid }
    }
}

/// Rows handled together by one thread.
const BAND: usize = 16;
/// Pixels handled together by one thread.
const CHUNK: usize = 16 << 10;

impl Pic {
    pub fn new(rect: IRect) -> Pic {
        Pic::filled(rect, CLEAR)
    }
    /// From one pixel for each place in `rect`.
    pub fn of(rect: IRect, px: Vec<Rgba>) -> Pic {
        Pic { rect, px, paper: None, solid: false }
    }
    pub fn filled(rect: IRect, c: Rgba) -> Pic {
        let mut px = buffer(rect.area());
        px.par_chunks_mut(CHUNK).for_each(|p| p.fill(c));
        Pic::of(rect, px)
    }
    pub fn width(&self) -> usize {
        self.rect.width() as usize
    }

    /// Fills rows in parallel through `f(y, pixels)`.
    pub fn rows(&mut self, f: impl Fn(i32, &mut [Rgba]) + Sync) {
        let (w, y0) = (self.width(), self.rect.y0);
        if w == 0 {
            return;
        }
        self.px.par_chunks_mut(w * BAND).enumerate().for_each(|(band, rows)| {
            for (i, row) in rows.chunks_mut(w).enumerate() {
                f(y0 + (band * BAND + i) as i32, row);
            }
        });
    }

    /// A picture from a function of pixel positions.
    pub fn from_fn(rect: IRect, f: impl Fn(i32, i32) -> Rgba + Sync) -> Pic {
        let mut out = Pic::new(rect);
        out.rows(|y, row| row.iter_mut().enumerate().for_each(|(i, p)| *p = f(rect.x0 + i as i32, y)));
        out
    }

    /// Transparent outside.
    #[inline]
    pub fn at(&self, x: i32, y: i32) -> Rgba {
        if self.rect.contains(x, y) {
            self.px[(y - self.rect.y0) as usize * self.width() + (x - self.rect.x0) as usize]
        } else {
            CLEAR
        }
    }

    pub fn row(&self, y: i32) -> &[Rgba] {
        let (w, at) = (self.width(), (y - self.rect.y0) as usize);
        &self.px[at * w..(at + 1) * w]
    }

    /// Changes every pixel by itself.
    pub fn map(mut self, f: impl Fn(Rgba) -> Rgba + Sync) -> Pic {
        self.rows(|_, row| row.iter_mut().for_each(|p| *p = f(*p)));
        self
    }

    /// Combines with another picture, pixel by pixel. Outside of `other` it
    /// is taken to be transparent.
    pub fn with(mut self, other: &Pic, f: impl Fn(Rgba, Rgba) -> Rgba + Sync) -> Pic {
        let r = self.rect;
        let c = r.intersect(&other.rect);
        self.rows(|y, row| {
            let inside = !c.is_empty() && y >= c.y0 && y < c.y1;
            let (a, b) = if inside { ((c.x0 - r.x0) as usize, (c.x1 - r.x0) as usize) } else { (0, 0) };
            row[..a].iter_mut().for_each(|p| *p = f(*p, CLEAR));
            row[b..].iter_mut().for_each(|p| *p = f(*p, CLEAR));
            if inside {
                let from = (c.x0 - other.rect.x0) as usize;
                let src = &other.row(y)[from..from + b - a];
                row[a..b].iter_mut().zip(src).for_each(|(p, o)| *p = f(*p, *o));
            }
        });
        self
    }

    /// The part inside `rect`, with nothing where there is no picture.
    pub fn cropped(&self, rect: IRect) -> Pic {
        if rect == self.rect {
            return self.clone();
        }
        Pic::new(rect).with(self, |_, o| o)
    }

    /// Bounds of everything that is not fully transparent.
    pub fn content(&self) -> IRect {
        let w = self.width().max(1);
        let row = |(i, row): (usize, &[Rgba])| {
            let a = row.iter().position(|p| p[3] > 0.0)?;
            let b = row.iter().rposition(|p| p[3] > 0.0)?;
            let y = self.rect.y0 + i as i32;
            Some(IRect::new(self.rect.x0 + a as i32, y, self.rect.x0 + b as i32 + 1, y + 1))
        };
        self.px.par_chunks(w).enumerate().filter_map(row).reduce(|| IRect::new(0, 0, 0, 0), |a, b| a.union(&b))
    }

    pub fn from_px(rect: IRect, px: &[Px]) -> Pic {
        assert_eq!(px.len(), rect.area());
        let mut out = buffer(px.len());
        out.par_iter_mut().zip(px).for_each(|(d, p)| *d = p.map(|c| c as f32 / 255.0));
        Pic::of(rect, out)
    }
    pub fn to_px(&self) -> Vec<Px> {
        self.px.par_iter().map(|p| limited(*p).map(to_u8)).collect()
    }
    /// Whether anything in it is brighter than white.
    pub fn shines(&self) -> bool {
        // More than what gets lost in rounding.
        self.px.par_chunks(CHUNK).any(|c| c.iter().any(|p| p[0].max(p[1]).max(p[2]) > p[3] + 1e-3))
    }
    /// With nothing in it that is brighter than white.
    pub fn limited(&self) -> Cow<'_, Pic> {
        if self.shines() {
            Cow::Owned(self.clone().map(limited))
        } else {
            Cow::Borrowed(self)
        }
    }

    /// Half the size. Pixel `(0, 0)` of the result covers `(0..2, 0..2)`.
    pub fn half(&self) -> Pic {
        self.halved(Outside::Nothing)
    }

    pub fn halved(&self, outside: Outside) -> Pic {
        self.halved_in((true, true), outside)
    }

    /// Half as wide, half as high or both.
    fn halved_in(&self, (wide, high): (bool, bool), outside: Outside) -> Pic {
        let r = self.rect;
        let (kx, ky) = (1 + wide as i32, 1 + high as i32);
        let rect = IRect::new(
            r.x0.div_euclid(kx),
            r.y0.div_euclid(ky),
            (r.x1 + kx - 1).div_euclid(kx),
            (r.y1 + ky - 1).div_euclid(ky),
        );
        Pic::from_fn(rect, |x, y| {
            let p = [(0, 0), (kx - 1, 0), (0, ky - 1), (kx - 1, ky - 1)].map(|(i, j)| match outside {
                Outside::Nothing => self.at(x * kx + i, y * ky + j),
                Outside::Frame => self.at((x * kx + i).clamp(r.x0, r.x1 - 1), (y * ky + j).clamp(r.y0, r.y1 - 1)),
            });
            std::array::from_fn(|c| (p[0][c] + p[1][c] + p[2][c] + p[3][c]) * 0.25)
        })
    }

    fn transposed(&self) -> Pic {
        let r = self.rect;
        let (w, h) = (self.width(), r.height() as usize);
        let mut px = buffer(self.px.len());
        if w > 0 && h > 0 {
            // In blocks, to stay within the cache.
            px.par_chunks_mut(h * BAND).enumerate().for_each(|(band, rows)| {
                let n = rows.len() / h;
                for block in (0..h).step_by(BAND) {
                    for i in 0..n {
                        let x = band * BAND + i;
                        for y in block..(block + BAND).min(h) {
                            rows[i * h + y] = self.px[y * w + x];
                        }
                    }
                }
            });
        }
        Pic { rect: IRect::new(r.y0, r.x0, r.y1, r.x1), px, paper: self.paper, solid: self.solid }
    }
}

/// Keeps a premultiplied colour in bounds. What is not a number becomes 0.
#[inline]
pub fn bounded(p: Rgba) -> Rgba {
    let up_to = |v: f32, max: f32| if v > 0.0 { v.min(max) } else { 0.0 };
    let a = up_to(p[3], 1.0);
    [up_to(p[0], a), up_to(p[1], a), up_to(p[2], a), a]
}

/// How many times as bright as it could be on paper a pixel is: 1 for all that
/// does not shine.
#[inline]
pub fn shine(p: Rgba) -> f32 {
    let most = p[0].max(p[1]).max(p[2]);
    if most > p[3] && p[3] > 0.0 {
        most / p[3]
    } else {
        1.0
    }
}

/// As it is seen. What is brighter than white keeps its hue: a yellow lamp is
/// yellow and not white.
#[inline]
pub fn limited(p: Rgba) -> Rgba {
    let k = shine(p);
    if k > 1.0 {
        [p[0] / k, p[1] / k, p[2] / k, p[3]]
    } else {
        p
    }
}

/// Colour without the opacity in it, and without [`shine`].
#[inline]
pub fn straight(p: Rgba) -> [f32; 3] {
    if p[3] <= 0.0 {
        return [0.0; 3];
    }
    let most = p[0].max(p[1]).max(p[2]).max(p[3]);
    [p[0] / most, p[1] / most, p[2] / most]
}

/// Colour without the opacity in it, as bright as it is.
#[inline]
pub fn light(p: Rgba) -> [f32; 3] {
    if p[3] <= 0.0 {
        return [0.0; 3];
    }
    [p[0] / p[3], p[1] / p[3], p[2] / p[3]]
}

#[inline]
pub fn with_alpha(c: [f32; 3], a: f32) -> Rgba {
    [c[0] * a, c[1] * a, c[2] * a, a]
}

#[inline]
pub fn mix(a: Rgba, b: Rgba, t: f32) -> Rgba {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

/// Catmull-Rom: sharp, and exact where pixels meet pixels.
#[inline]
fn kernel(x: f32) -> f32 {
    let x = x.abs();
    if x < 1.0 {
        (1.5 * x - 2.5) * x * x + 1.0
    } else if x < 2.0 {
        ((-0.5 * x + 2.5) * x - 4.0) * x + 2.0
    } else {
        0.0
    }
}

/// Most source pixels that count for one result pixel, in one direction.
const TAPS: usize = 9;

/// First source pixel and the weights for the source position `at` (in pixel
/// edges), with the kernel stretched `wide` times.
#[inline]
fn weights(at: f32, wide: f32, out: &mut [f32; TAPS]) -> (i32, usize) {
    let c = at - 0.5;
    let first = (c - 2.0 * wide).floor() as i32 + 1;
    let n = (((c + 2.0 * wide).ceil() as i32) - first).clamp(1, TAPS as i32) as usize;
    let mut sum = 0.0;
    for (i, w) in out[..n].iter_mut().enumerate() {
        *w = kernel((first + i as i32) as f32 / wide - c / wide);
        sum += *w;
    }
    out[..n].iter_mut().for_each(|w| *w /= sum);
    (first, n)
}

/// What is meant to be around a picture.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Outside {
    /// Nothing, as around a drawing.
    Nothing,
    /// The picture was cut there, as at the edge of a photo or a movie. Its
    /// colours reach right up to the edge, which is sharp.
    Frame,
}

/// Moves weights for places outside of `from..to` to its first or last place.
fn fold((first, n): (i32, usize), w: &mut [f32; TAPS], from: i32, to: i32) -> (i32, usize) {
    if first >= from && first + n as i32 <= to {
        return (first, n);
    }
    let (a, b) = (first.clamp(from, to - 1), (first + n as i32 - 1).clamp(from, to - 1));
    let mut out = [0.0; TAPS];
    for (i, w) in w[..n].iter().enumerate() {
        out[((first + i as i32).clamp(a, b) - a) as usize] += w;
    }
    *w = out;
    (a, (b - a + 1) as usize)
}

/// How much of a pixel is between two edges. `at` is its middle and `k` its
/// size, in the units of the edges.
#[inline]
fn cover(at: f32, k: f32, from: i32, to: i32) -> f32 {
    let k = k.max(1e-6);
    ((at - from as f32) / k + 0.5).clamp(0.0, 1.0) * ((to as f32 - at) / k + 0.5).clamp(0.0, 1.0)
}

/// Moves, scales and turns a picture: `m` takes its positions to those of the
/// result, which covers `rect`. Outside the picture there is nothing.
pub fn warp(src: &Pic, m: &Affine, rect: IRect) -> Pic {
    warp_as(src, m, rect, Outside::Nothing)
}

pub fn warp_as(src: &Pic, m: &Affine, rect: IRect, outside: Outside) -> Pic {
    let whole = |v: f32| v == v.round() && v.abs() < 1e6;
    if (m.a, m.b, m.c, m.d) == (1.0, 0.0, 0.0, 1.0) && whole(m.e) && whole(m.f) {
        let r = src.rect.translate(m.e as i32, m.f as i32);
        let mut out = Pic::new(rect);
        let c = rect.intersect(&r);
        if !c.is_empty() {
            let (n, from, to) = (c.width() as usize, (c.x0 - r.x0) as usize, (c.x0 - rect.x0) as usize);
            out.rows(|y, row| {
                if y >= c.y0 && y < c.y1 {
                    row[to..to + n].copy_from_slice(&src.row(y - m.f as i32)[from..from + n]);
                }
            });
        }
        return out;
    }
    if src.shines() {
        // Next to a lamp a sharp picture would get a dark edge. So the light
        // goes separately from the colours.
        const MOST: f32 = 64.0;
        let more = src.clone().map(|p| [((shine(p) - 1.0) / MOST).min(1.0), 0.0, 0.0, 1.0]);
        let (seen, more) = (warp_as(&src.limited(), m, rect, outside), warp_as(&more, m, rect, outside));
        return seen.with(&more, |p, l| {
            let k = 1.0 + MOST * if l[3] > 0.0 { l[0] / l[3] } else { 0.0 };
            [p[0] * k, p[1] * k, p[2] * k, p[3]]
        });
    }
    let Some(inv) = m.invert().filter(|i| i.e.is_finite() && i.f.is_finite()) else { return Pic::new(rect) };
    // How many pixels of the source one of the result is made of. A picture
    // that is only squashed stays sharp the other way.
    let half = (inv.a.hypot(inv.c) >= 2.0 && src.width() > 1, inv.b.hypot(inv.d) >= 2.0 && src.rect.height() > 1);
    if half.0 || half.1 {
        let size = |half: bool| if half { 2.0 } else { 1.0 };
        let m = Affine::scale(size(half.0), size(half.1)).then(m);
        return warp_as(&src.halved_in(half, outside), &m, rect, outside);
    }
    if src.rect.is_empty() || m.map_rect(&src.rect).inflate(2).intersect(&rect).is_empty() {
        return Pic::new(rect);
    }
    if inv.b.abs() < 1e-7 && inv.c.abs() < 1e-7 {
        return warp_straight(src, &inv, rect, outside);
    }
    let framed = outside == Outside::Frame;
    let (kx, ky) = (inv.a.hypot(inv.c).max(1.0), inv.b.hypot(inv.d).max(1.0));
    let s = src.rect;
    Pic::from_fn(rect, |x, y| {
        let (px, py) = inv.apply(x as f32 + 0.5, y as f32 + 0.5);
        if px < s.x0 as f32 - 2.0 * kx
            || px > s.x1 as f32 + 2.0 * kx
            || py < s.y0 as f32 - 2.0 * ky
            || py > s.y1 as f32 + 2.0 * ky
        {
            return CLEAR;
        }
        let (mut wx, mut wy) = ([0.0; TAPS], [0.0; TAPS]);
        let (mut x0, mut nx) = weights(px, kx, &mut wx);
        let (mut y0, mut ny) = weights(py, ky, &mut wy);
        let mut part = 1.0;
        if framed {
            part = cover(px, inv.a.hypot(inv.c), s.x0, s.x1) * cover(py, inv.b.hypot(inv.d), s.y0, s.y1);
            if part <= 0.0 {
                return CLEAR;
            }
            (x0, nx) = fold((x0, nx), &mut wx, s.x0, s.x1);
            (y0, ny) = fold((y0, ny), &mut wy, s.y0, s.y1);
        }
        let mut out = CLEAR;
        let inside = x0 >= s.x0 && x0 + nx as i32 <= s.x1;
        for (j, wy) in wy[..ny].iter().enumerate() {
            let y = y0 + j as i32;
            if y < s.y0 || y >= s.y1 {
                continue;
            }
            let mut line = CLEAR;
            if inside {
                let from = (x0 - s.x0) as usize;
                for (p, w) in src.row(y)[from..from + nx].iter().zip(&wx) {
                    (0..4).for_each(|c| line[c] += p[c] * w);
                }
            } else {
                for (i, w) in wx[..nx].iter().enumerate() {
                    let p = src.at(x0 + i as i32, y);
                    (0..4).for_each(|c| line[c] += p[c] * w);
                }
            }
            (0..4).for_each(|c| out[c] += line[c] * wy);
        }
        let out = bounded(out);
        if part < 1.0 {
            out.map(|v| v * part)
        } else {
            out
        }
    })
}

/// The colour at a place between pixels, as sharp as [`warp`] makes it.
pub fn sample(src: &Pic, x: f32, y: f32) -> Rgba {
    let s = src.rect;
    if !(x > s.x0 as f32 - 2.0 && x < s.x1 as f32 + 2.0 && y > s.y0 as f32 - 2.0 && y < s.y1 as f32 + 2.0) {
        return CLEAR;
    }
    let (mut wx, mut wy) = ([0.0; TAPS], [0.0; TAPS]);
    let (x0, nx) = weights(x, 1.0, &mut wx);
    let (y0, ny) = weights(y, 1.0, &mut wy);
    let (mut out, mut more) = (CLEAR, 0.0);
    for (j, wy) in wy[..ny].iter().enumerate() {
        for (i, wx) in wx[..nx].iter().enumerate() {
            let p = src.at(x0 + i as i32, y0 + j as i32);
            let k = shine(p);
            more += (k - 1.0) * wx * wy;
            (0..3).for_each(|c| out[c] += p[c] / k * wx * wy);
            out[3] += p[3] * wx * wy;
        }
    }
    let (p, k) = (bounded(out), 1.0 + more.max(0.0));
    [p[0] * k, p[1] * k, p[2] * k, p[3]]
}

/// The colour at a place between pixels, simply in proportion.
#[inline]
pub fn blend_at(src: &Pic, x: f32, y: f32) -> Rgba {
    let (x, y) = (x - 0.5, y - 0.5);
    let (fx, fy) = (x.floor(), y.floor());
    let (ix, iy) = (fx as i32, fy as i32);
    let at = |dx: i32, dy: i32| src.at(ix.saturating_add(dx), iy.saturating_add(dy));
    mix(mix(at(0, 0), at(1, 0), x - fx), mix(at(0, 1), at(1, 1), x - fx), y - fy)
}

/// [`warp`] without turning: one direction after the other.
fn warp_straight(src: &Pic, inv: &Affine, rect: IRect, outside: Outside) -> Pic {
    // Where to read, the weights, and how much of the pixel is covered.
    type Read = (i32, usize, [f32; TAPS], f32);
    let framed = outside == Outside::Frame;
    let plan = |(from, to): (i32, i32), k: f32, off: f32, (s0, s1): (i32, i32)| -> Vec<Read> {
        let wide = k.abs().max(1.0);
        let one = |i: i32| {
            let mut w = [0.0; TAPS];
            let at = (i as f32 + 0.5) * k + off;
            let (mut first, mut n) = weights(at, wide, &mut w);
            let part = if framed { cover(at, k.abs(), s0, s1) } else { 1.0 };
            if framed && part > 0.0 {
                (first, n) = fold((first, n), &mut w, s0, s1);
            }
            (first, if part > 0.0 { n } else { 0 }, w, part)
        };
        (from..to).map(one).collect()
    };
    let s = src.rect;
    let across = plan((rect.x0, rect.x1), inv.a, inv.e, (s.x0, s.x1));
    let down = plan((rect.y0, rect.y1), inv.d, inv.f, (s.y0, s.y1));
    // The rows of the source that are needed, already at their new width.
    let first = down.iter().map(|d| d.0).min().unwrap_or(0).clamp(s.y0, s.y1);
    let last = down.iter().map(|d| d.0 + d.1 as i32).max().unwrap_or(0).clamp(first, s.y1);
    let mut mid = Pic::new(IRect::new(rect.x0, first, rect.x1, last));
    mid.rows(|y, row| {
        let line = src.row(y);
        for (p, (x0, n, w, _)) in row.iter_mut().zip(&across) {
            let (a, b) = (*x0.max(&s.x0), (x0 + *n as i32).min(s.x1));
            if a >= b {
                continue;
            }
            let w = &w[(a - x0) as usize..];
            let mut sum = CLEAR;
            for (v, w) in line[(a - s.x0) as usize..(b - s.x0) as usize].iter().zip(w) {
                sum = [sum[0] + v[0] * w, sum[1] + v[1] * w, sum[2] + v[2] * w, sum[3] + v[3] * w];
            }
            *p = sum;
        }
    });
    let mut out = Pic::new(rect);
    out.rows(|y, row| {
        let (y0, n, w, part) = &down[(y - rect.y0) as usize];
        for (j, w) in w[..*n].iter().enumerate() {
            let y = y0 + j as i32;
            if y >= first && y < last {
                for (d, s) in row.as_flattened_mut().iter_mut().zip(mid.row(y).as_flattened()) {
                    *d += s * w;
                }
            }
        }
        row.iter_mut().for_each(|p| *p = bounded(*p));
        if framed {
            for (p, x) in row.iter_mut().zip(&across) {
                let part = part * x.3;
                if part < 1.0 {
                    *p = p.map(|v| v * part);
                }
            }
        }
    });
    out
}

/// Gaussian blur; `sigma` in pixels, for each direction. What lies outside the
/// picture counts as transparent.
pub fn blur(src: &Pic, sx: f32, sy: f32) -> Pic {
    let mut out = src.clone();
    if sx > 0.05 {
        blur_rows(&mut out, sx);
    }
    if sy > 0.05 {
        let mut t = out.transposed();
        blur_rows(&mut t, sy);
        out = t.transposed();
    }
    out
}

fn blur_rows(pic: &mut Pic, sigma: f32) {
    if sigma < 2.0 {
        // The real thing, where the approximation would show.
        let r = (sigma * 3.5).ceil() as usize;
        let w: Vec<f32> = (0..=r).map(|i| (-0.5 * (i as f32 / sigma).powi(2)).exp()).collect();
        let sum = w[0] + 2.0 * w[1..].iter().sum::<f32>();
        let w: Vec<f32> = w.iter().map(|v| v / sum).collect();
        pic.rows(|_, row| {
            let src = row.to_vec();
            let n = src.len();
            for (i, d) in row.iter_mut().enumerate() {
                let mut p = src[i].map(|c| c * w[0]);
                for (k, w) in w.iter().enumerate().skip(1) {
                    let a = if i >= k { src[i - k] } else { CLEAR };
                    let b = if i + k < n { src[i + k] } else { CLEAR };
                    (0..4).for_each(|c| p[c] += (a[c] + b[c]) * w);
                }
                *d = p;
            }
        });
        return;
    }
    // Three box blurs come close to a gaussian and take the same time for any
    // size. The ends of the box count partly, so that sizes are continuous.
    let half = ((4.0 * sigma * sigma + 1.0).sqrt() - 1.0) / 2.0;
    let r = half.floor() as usize;
    // Of the pixels at each end, so that the variance comes out right.
    let part = {
        let r = r as f32;
        let s = sigma * sigma / 3.0;
        (2.0 * r + 1.0) * (r * (r + 1.0) / 3.0 - s) / (2.0 * (s - (r + 1.0) * (r + 1.0)))
    };
    let part = part.clamp(0.0, 1.0);
    let norm = 1.0 / (2.0 * r as f32 + 1.0 + 2.0 * part);
    pic.rows(|_, row| {
        let n = row.len();
        let mut src = vec![CLEAR; n];
        for _ in 0..3 {
            src.copy_from_slice(row);
            let get = |i: isize| if i >= 0 && (i as usize) < n { src[i as usize] } else { CLEAR };
            let mut sum = [0f32; 4];
            for p in src.iter().take(r) {
                (0..4).for_each(|c| sum[c] += p[c]);
            }
            for (i, d) in row.iter_mut().enumerate() {
                let i = i as isize;
                let r = r as isize;
                let (add, sub, far, near) = (get(i + r), get(i - r - 1), get(i + r + 1), get(i - r - 1));
                (0..4).for_each(|c| {
                    sum[c] += add[c] - sub[c];
                    d[c] = ((sum[c] + (far[c] + near[c]) * part) * norm).max(0.0);
                });
            }
        }
    });
}

/// How far a blur of this strength reaches.
pub fn blur_reach(sigma: f32) -> i32 {
    if sigma <= 0.05 {
        0
    } else {
        (sigma * 3.5).ceil() as i32 + 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_framed_picture_has_sharp_edges_and_full_colour() {
        // Odd sizes too, turned or not, larger and smaller.
        for (w, h) in [(8, 6), (41, 27)] {
            let src = Pic::from_fn(IRect::from_size(w, h), |x, _| [x as f32 / w as f32, 0.5, 0.25, 1.0]);
            for (k, turn) in [(3.0, 0.0), (0.7, 0.0), (1.3, 0.2), (0.3, 0.0), (0.2, 1.0), (1.0, 0.0)] {
                let middle = Affine::translate(w as f32 / -2.0, h as f32 / -2.0);
                let m =
                    middle.then(&Affine::scale(k, k)).then(&Affine::rotate(turn)).then(&Affine::translate(100.3, 90.6));
                let out = warp_as(&src, &m, IRect::from_size(200, 180), Outside::Frame);
                let whole: f32 = out.px.iter().map(|p| p[3]).sum();
                let want = w as f32 * h as f32 * k * k;
                assert!(
                    (whole - want).abs() < want * 0.02 + (w + h) as f32 * k * 0.5,
                    "{w} {k} {turn}: {whole} {want}"
                );
                // As opaque as it is coloured, so there is no dark line around it.
                for p in out.px.iter().filter(|p| p[3] > 0.01) {
                    assert!((p[1] / p[3] - 0.5).abs() < 0.01 && (p[2] / p[3] - 0.25).abs() < 0.01, "{k} {turn}: {p:?}");
                }
            }
        }
        // It fits exactly: nothing is lost at the edges.
        let src = Pic::filled(IRect::from_size(10, 10), [1.0; 4]);
        let out = warp_as(&src, &Affine::scale(3.2, 3.2), IRect::from_size(32, 32), Outside::Frame);
        assert!(out.px.iter().all(|p| p.iter().all(|v| (v - 1.0).abs() < 1e-3)));
    }

    const R: IRect = IRect::new(-20, -10, 60, 50);

    /// A red block on nothing.
    #[test]
    fn used_memory_leaves_no_traces() {
        for i in 0..30 {
            let r = IRect::from_size(300 + i % 7 * 20, 200);
            let p = Pic::filled(r, [1.0; 4]);
            let copy = p.clone();
            assert!(copy == p && p.px.len() == r.area());
            drop(p);
            assert!(Pic::new(r).px.iter().all(|p| *p == CLEAR));
            let from = Pic::from_px(r, &vec![[0, 255, 0, 255]; r.area()]);
            assert!(from.px.len() == r.area() && from.px.iter().all(|p| *p == [0.0, 1.0, 0.0, 1.0]));
        }
        assert!(SPARE.lock().unwrap().iter().map(Vec::capacity).sum::<usize>() <= SPARE_MOST);
    }

    fn block() -> Pic {
        Pic::from_fn(R, |x, y| if (0..20).contains(&x) && (5..25).contains(&y) { [1.0, 0.0, 0.0, 1.0] } else { CLEAR })
    }
    fn mass(p: &Pic) -> f32 {
        p.px.iter().map(|p| p[3]).sum()
    }
    fn centre(p: &Pic) -> (f32, f32) {
        let mut c = (0.0, 0.0);
        for y in p.rect.y0..p.rect.y1 {
            for x in p.rect.x0..p.rect.x1 {
                let a = p.at(x, y)[3];
                c = (c.0 + (x as f32 + 0.5) * a, c.1 + (y as f32 + 0.5) * a);
            }
        }
        (c.0 / mass(p), c.1 / mass(p))
    }

    #[test]
    fn whole_moves_are_exact() {
        let out = warp(&block(), &Affine::translate(3.0, -2.0), IRect::new(0, 0, 30, 30));
        assert_eq!((out.at(3, 3)[3], out.at(2, 3)[3], out.at(22, 22)[3], out.at(23, 22)[3]), (1.0, 0.0, 1.0, 0.0));
        assert_eq!(warp(&block(), &Affine::IDENTITY, R), block());
    }

    #[test]
    fn scaling_and_turning_keep_position_and_amount() {
        let wide = IRect::new(-150, -150, 200, 200);
        let big = warp(&block(), &Affine::scale(3.0, 3.0), wide);
        assert!((mass(&big) - 3600.0).abs() < 20.0, "{}", mass(&big));
        assert!((centre(&big).0 - 30.0).abs() < 0.05 && (centre(&big).1 - 45.0).abs() < 0.05);
        for k in [0.8, 0.5, 0.3, 0.11] {
            let small = warp(&block(), &Affine::scale(k, k), wide);
            let want = 400.0 * k * k;
            assert!((mass(&small) - want).abs() < want * 0.03, "{k}: {} for {want}", mass(&small));
            assert!((centre(&small).0 - 10.0 * k).abs() < 0.1, "{k}: {:?}", centre(&small));
        }
        let turn = Affine::translate(-10.0, -15.0).then(&Affine::rotate(0.5)).then(&Affine::translate(10.0, 15.0));
        let out = warp(&block(), &turn, wide);
        assert!((mass(&out) - 400.0).abs() < 4.0);
        assert!((centre(&out).0 - 10.0).abs() < 0.05 && (centre(&out).1 - 15.0).abs() < 0.05);
        assert!(out.px.iter().all(|p| *p == bounded(*p)));
        // Turning by nearly nothing is the same as not turning.
        let (a, b) = (Affine::scale(0.7, 0.7), Affine::rotate(1e-5).then(&Affine::scale(0.7, 0.7)));
        let (a, b) = (warp(&block(), &a, R), warp(&block(), &b, R));
        assert!(a.px.iter().zip(&b.px).all(|(a, b)| (a[3] - b[3]).abs() < 0.01));
    }

    #[test]
    fn flips_and_dead_transforms_work() {
        let out = warp(&block(), &Affine::scale(-1.0, 1.0), IRect::new(-30, 0, 10, 30));
        assert_eq!((out.at(-1, 10)[3], out.at(-20, 10)[3], out.at(0, 10)[3]), (1.0, 1.0, 0.0));
        assert_eq!(mass(&warp(&block(), &Affine::scale(0.0, 1.0), R)), 0.0);
        assert_eq!(mass(&warp(&block(), &Affine::translate(f32::NAN, 0.0), R)), 0.0);
        assert_eq!(warp(&block(), &Affine::scale(2.0, 2.0), IRect::new(3, 3, 3, 9)).px.len(), 0);
    }

    #[test]
    fn blurs_keep_the_amount_and_spread_evenly() {
        let r = IRect::new(0, 0, 201, 201);
        let dot = Pic::from_fn(r, |x, y| if (x, y) == (100, 100) { [1.0; 4] } else { CLEAR });
        for s in [0.6, 1.9, 2.0, 2.1, 5.0, 12.3] {
            let b = blur(&dot, s, s);
            assert!((mass(&b) - 1.0).abs() < 0.01, "{s}: {}", mass(&b));
            let row: Vec<f32> = (0..201).map(|x| (0..201).map(|y| b.at(x, y)[3]).sum()).collect();
            let var: f32 = row.iter().enumerate().map(|(x, v)| v * (x as f32 - 100.0).powi(2)).sum();
            assert!((var.sqrt() - s).abs() < s * 0.04, "{s}: {}", var.sqrt());
            assert!((b.at(90, 100)[3] - b.at(110, 100)[3]).abs() < 1e-5 && b.at(100, 100)[3] >= b.at(101, 100)[3]);
        }
        assert_eq!(blur(&dot, 0.0, 0.0), dot);
        let across = blur(&dot, 4.0, 0.0);
        assert_eq!((across.at(100, 101)[3], across.at(103, 100)[3] > 0.0), (0.0, true));
        // An even area stays even.
        let flat = blur(&Pic::filled(r, [0.5, 0.5, 0.5, 1.0]), 9.0, 9.0);
        assert!((flat.at(100, 100)[0] - 0.5).abs() < 1e-3);
    }

    #[test]
    fn combining_and_cropping_reach_past_the_edges() {
        let a = block().cropped(IRect::new(-40, 0, 5, 10));
        assert_eq!((a.at(-30, 6), a.at(2, 6)[0], a.at(6, 6)), (CLEAR, 1.0, CLEAR));
        let both = a.with(&Pic::filled(IRect::new(0, 0, 100, 100), [0.0, 0.0, 1.0, 1.0]), |a, b| mix(a, b, 0.5));
        assert_eq!((both.at(-1, 5), both.at(4, 5)), (CLEAR, [0.5, 0.0, 0.5, 1.0]));
        assert_eq!(block().content(), IRect::new(0, 5, 20, 25));
        assert!(Pic::new(R).content().is_empty());
        assert_eq!(block().half().content(), IRect::new(0, 2, 10, 13));
    }
}

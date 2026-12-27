//! Nodes that turn a picture into print and drawing: screentone, steps instead
//! of shades, and lines around shapes.

use super::color::luma;
use super::noise::smooth;
use super::shape::{distances, ramp_to};
use super::{luma_scaled, Ctx};
use crate::geom::IRect;
use crate::pic::{blur, blur_reach, straight, with_alpha, Pic, CLEAR};
use rayon::prelude::*;
use std::f32::consts::TAU;

/// A pattern as heights: ink runs into the lowest places first.
#[derive(Clone, Copy, PartialEq)]
enum Screen {
    Dots,
    Lines,
    Crossed,
    Specks,
}

impl Screen {
    fn height(self, u: f32, v: f32) -> f32 {
        let line = |u: f32| (2.0 * (u - u.floor()) - 1.0).abs();
        match self {
            Screen::Dots => 0.5 - 0.25 * ((u * TAU).cos() + (v * TAU).cos()),
            Screen::Lines => line(v),
            Screen::Crossed => line(u).min(line(v)),
            Screen::Specks => {
                let n = smooth(u * 1.9, v * 1.9, 0.5, 7) + 0.6 * smooth(u * 3.7, v * 3.7, 0.5, 8);
                (n * 0.55 + 0.5).clamp(0.0, 1.0)
            }
        }
    }
}

impl Screen {
    /// How much the height changes on the way to the next pixel, if the pattern
    /// repeats after one.
    fn slope(self, u: f32, v: f32) -> f32 {
        match self {
            Screen::Dots => 0.25 * TAU * (u * TAU).sin().hypot((v * TAU).sin()),
            Screen::Lines | Screen::Crossed => 2.0,
            // Nobody sees whether the edge of a speck is quite even.
            Screen::Specks => 1.6,
        }
    }
}

/// What is known about a pattern before it is printed.
struct Plate {
    /// What part of the pattern lies lower than some height. With it, a shade
    /// gets just as much ink as it is dark.
    below: Vec<f32>,
    /// For each shade, how much of the pattern an edge takes up that is as wide
    /// as the pattern.
    edges: Vec<f32>,
}

const FINE: usize = 1024;
const SHADES: usize = 64;

impl Plate {
    fn new(screen: Screen) -> Self {
        // Specks do not repeat, so more of them are looked at.
        let (n, span) = if screen == Screen::Specks { (400, 40.0) } else { (256, 1.0) };
        let place = |i: usize| (i as f32 + 0.5) / n as f32 * span;
        let all = (0..n * n).map(|i| (place(i % n), place(i / n)));
        let heights: Vec<(usize, f32)> =
            all.map(|(u, v)| ((screen.height(u, v) * FINE as f32) as usize, screen.slope(u, v))).collect();
        let mut count = vec![0usize; FINE + 1];
        heights.iter().for_each(|(h, _)| count[*h] += 1);
        let mut sum = 0;
        let part = |c: &usize| {
            sum += c;
            (sum as f32 - *c as f32 / 2.0) / (n * n) as f32
        };
        let below: Vec<f32> = count.iter().map(part).collect();

        let mut edges = vec![(0.0, 0.0); SHADES + 1];
        for (h, slope) in heights {
            let (a, b) = (h.saturating_sub(4), (h + 4).min(FINE));
            let steep = (below[b] - below[a]) * FINE as f32 / (b - a) as f32;
            let e = &mut edges[(below[h] * SHADES as f32).round() as usize];
            *e = (e.0 + steep * slope, e.1 + 1.0);
        }
        let edges = edges.iter().map(|(sum, n): &(f32, f32)| sum / n.max(1.0)).collect();
        Plate { below, edges }
    }

    /// How much ink is where the pattern has this height, for a shade `d`. The
    /// edges are a pixel wide, and as much wider as `soft` says.
    fn ink(&self, height: f32, d: f32, size: f32, soft: f32) -> f32 {
        let at = d * SHADES as f32;
        let i = (at as usize).min(SHADES - 1);
        let edge = self.edges[i] + (self.edges[i + 1] - self.edges[i]) * (at - i as f32);
        let e = (edge / size + soft).clamp(1.0 / (size * size).max(1.0), 1.0);
        // How high ink has to stand to cover just this much with such edges. A
        // dot smaller than a pixel is a pale pixel.
        let level = if d < e / 2.0 {
            (2.0 * e * d).sqrt() - e / 2.0
        } else if d > 1.0 - e / 2.0 {
            1.0 + e / 2.0 - (2.0 * e * (1.0 - d)).sqrt()
        } else {
            d
        };
        ((level - self.below[(height * FINE as f32) as usize]) / e + 0.5).clamp(0.0, 1.0)
    }
}

/// Cyan, magenta, yellow and black: how each is turned, and what light it
/// lets through.
const PRINT: [(f32, [f32; 3]); 4] =
    [(15.0, [0.06, 0.66, 0.90]), (75.0, [0.90, 0.10, 0.53]), (0.0, [1.0, 0.92, 0.08]), (45.0, [0.12, 0.11, 0.13])];

pub fn halftone(c: &Ctx, src: &Pic) -> Pic {
    let screen = [Screen::Dots, Screen::Lines, Screen::Crossed, Screen::Specks][c.choice("type").min(3)];
    let plate = Plate::new(screen);
    let size = c.px("size").max(0.2);
    let turn = c.number("turn");
    let mode = c.choice("mode");
    let (ink, paper) = (c.colour("ink"), c.colour("paper"));
    // Over how much of the pattern soft dots go from paper to ink.
    let soft = c.part("soft") * 0.98;
    let (dark, contrast) = (c.part("dark"), c.part("contrast"));
    let contrast = if contrast >= 0.0 { 1.0 + contrast * 3.0 } else { 1.0 + contrast };
    let shade = |d: f32| ((d - 0.5) * contrast + 0.5 + dark * 0.6).clamp(0.0, 1.0);
    let (w, h) = c.frame_size();
    let turned = |degrees: f32| {
        let (s, co) = (turn + degrees).to_radians().sin_cos();
        move |x: f32, y: f32| {
            let (x, y) = (x - w / 2.0, y - h / 2.0);
            ((x * co + y * s) / size, (y * co - x * s) / size)
        }
    };
    // Patterns that are finer than pixels turn into an even shade.
    let drawn = ((size - 2.0) / 2.5).clamp(0.0, 1.0);
    let ink_at = |(u, v): (f32, f32), d: f32| d + (plate.ink(screen.height(u, v), d, size, soft) - d) * drawn;
    let plain = turned(0.0);
    let print = PRINT.map(|(angle, _)| turned(angle - 45.0));
    let mix = |a: [f32; 3], b: [f32; 3], t: f32| std::array::from_fn::<f32, 3, _>(|i| a[i] + (b[i] - a[i]) * t);

    let mut out = src.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate().filter(|(_, p)| p[3] > 0.0) {
            let (fx, fy) = ((x0 + i as i32) as f32 + 0.5, y as f32 + 0.5);
            let v = straight(*p);
            let new = match mode {
                0 => mix(paper, ink, ink_at(plain(fx, fy), shade(1.0 - luma(v)))),
                1 => mix(v, ink, ink_at(plain(fx, fy), shade(1.0 - luma(v)))),
                2 => {
                    // Ink in the colour of the place, but with nothing pale in it.
                    let (low, high) = (v[0].min(v[1]).min(v[2]), v[0].max(v[1]).max(v[2]));
                    let pale = low * 0.75;
                    let own = v.map(|v| (v - pale) / (high - pale).max(1e-3) * (0.25 + 0.75 * high));
                    let d = shade(1.0 - low * 0.8 - luma(v) * 0.2);
                    mix(paper, own, ink_at(plain(fx, fy), d))
                }
                _ => {
                    let light = v[0].max(v[1]).max(v[2]);
                    // Black replaces only a part of what is grey anyway.
                    let black = (1.0 - light).powf(1.5);
                    let rest = (1.0 - black).max(1e-3);
                    let parts =
                        [1.0 - v[0].min(rest) / rest, 1.0 - v[1].min(rest) / rest, 1.0 - v[2].min(rest) / rest, black];
                    let mut new = paper;
                    for ((d, at), (_, through)) in parts.iter().zip(&print).zip(PRINT) {
                        let a = ink_at(at(fx, fy), shade(*d));
                        (0..3).for_each(|i| new[i] *= 1.0 - a * (1.0 - through[i]));
                    }
                    new
                }
            };
            *p = with_alpha(new, p[3]);
        }
    });
    out
}

pub fn posterise_needs(c: &Ctx) -> IRect {
    c.rect.inflate(blur_reach(c.px("smooth") / 2.0))
}

pub fn posterise(c: &Ctx, src: &Pic) -> Pic {
    let sigma = c.px("smooth") / 2.0;
    let mut out = if sigma > 0.05 { blur(src, sigma, sigma).cropped(c.rect) } else { src.cropped(c.rect) };
    let steps = (c.number("steps").round().max(2.0)) - 1.0;
    let soft = c.part("soft").max(0.02);
    let step = |v: f32| {
        let v = v * steps;
        let t = ((v - v.floor() - 0.5) / soft + 0.5).clamp(0.0, 1.0);
        (v.floor() + t * t * (3.0 - 2.0 * t)) / steps
    };
    let each = c.choice("by") == 1;
    out.rows(|_, row| {
        for p in row.iter_mut().filter(|p| p[3] > 0.0) {
            let v = straight(*p);
            let new = if each { v.map(step) } else { luma_scaled(v, step(luma(v))) };
            *p = with_alpha(new, p[3]);
        }
    });
    out
}

pub fn outline_needs(c: &Ctx) -> IRect {
    let far = c.px("width") * (1.0 + c.part("rough")) + c.px("soft") + 3.0;
    // What is inside of a shape only shows with all of it.
    let r = if c.choice("follow") == 0 { c.rect.union(&c.scene.rect()) } else { c.rect };
    r.inflate(far.min(1e6) as i32)
}

pub fn outline(c: &Ctx, src: &Pic) -> Pic {
    let (w, h) = (src.width(), src.rect.height() as usize);
    let (width, soft) = (c.px("width"), c.px("soft"));
    let only = c.choice("show") == 1;
    if w == 0 || h == 0 || width <= 0.0 {
        return if only { Pic::new(c.rect) } else { src.cropped(c.rect) };
    }
    let colour = c.colour("colour");
    let line = |a: f32| [colour[0] * a, colour[1] * a, colour[2] * a, a];
    let rough = c.part("rough");
    let step = (c.scene.frame / c.number("hold").round().max(1.0) as u32) as f32 * 5.37 + 0.5;
    let seed = c.number("seed").round() as u32;
    // The hand presses more and less along a line that is some widths long.
    let long = (c.number("width") * 5.0 + 6.0) * c.scene.scale;
    let hand = |x: i32, y: i32| {
        if rough <= 0.0 {
            return 1.0;
        }
        let n = smooth(x as f32 / long, y as f32 / long, step, seed)
            + 0.5 * smooth(x as f32 / long * 2.3, y as f32 / long * 2.3, step, seed + 1);
        (1.0 + n * 1.3 * rough).max(0.0)
    };
    let index = |x: i32, y: i32| (y - src.rect.y0) as usize * w + (x - src.rect.x0) as usize;

    if c.choice("follow") == 2 {
        let near = distances(w, h, {
            let edges = edges(c, src);
            move |i| edges[i]
        });
        return Pic::from_fn(c.rect, |x, y| {
            if !src.rect.contains(x, y) {
                return CLEAR;
            }
            let i = index(x, y);
            let far = near[i].1 == u32::MAX;
            let a = if far { 0.0 } else { ramp_to(near[i].0.sqrt(), width / 2.0 * hand(x, y), soft) };
            let new = line(a);
            let keep = if only { 0.0 } else { 1.0 - a };
            std::array::from_fn(|c| src.px[i][c] * keep + new[c])
        });
    }

    // On both sides each gets a half.
    let (out, into) = [(width, 0.0), (0.0, width), (width / 2.0, width / 2.0)][c.choice("place").min(2)];
    let shape: Vec<f32> = match c.choice("follow") {
        0 => filled(src, c.px("gap") / 2.0),
        _ => src.px.par_iter().map(|p| p[3]).collect(),
    };
    let outer = (out > 0.0).then(|| distances(w, h, |i| shape[i] >= 0.5));
    let inner = (into > 0.0).then(|| distances(w, h, |i| shape[i] < 0.5));
    Pic::from_fn(c.rect, |x, y| {
        if !src.rect.contains(x, y) {
            return CLEAR;
        }
        let i = index(x, y);
        let (p, full) = (src.px[i], shape[i]);
        let press = hand(x, y);
        // The edge of a pixel that is only partly painted lies further in.
        let reach = |all: &[(f32, u32)], painted: bool| {
            let (d, at) = all[i];
            if at == u32::MAX {
                return f32::MAX;
            }
            let a = shape[at as usize];
            d.sqrt() + if painted { 1.0 - a } else { a } - 0.5
        };
        let behind = outer.as_ref().map_or(0.0, |o| ramp_to(reach(o, true), out * press, soft)) * (1.0 - full);
        let over = inner.as_ref().map_or(0.0, |o| ramp_to(reach(o, false), into * press, soft));
        if only {
            return line(behind.max(over * full));
        }
        let (behind, over_line) = (line(behind), line(over * full));
        std::array::from_fn(|c| (p[c] * (1.0 - over) + over_line[c] + behind[c]).min(1.0))
    })
}

/// How much of each pixel belongs to the shape as a whole: what is painted, and
/// what that encloses. Lines that end within twice `gap` of each other enclose
/// something as well.
fn filled(src: &Pic, gap: f32) -> Vec<f32> {
    let (w, h) = (src.width(), src.rect.height() as usize);
    // Thin lines are faint in a small picture, and still hold.
    let painted = |i: usize| src.px[i][3] >= 0.1;
    let to_paint = distances(w, h, painted);
    let blocked: Vec<bool> = to_paint.par_iter().map(|d| d.1 != u32::MAX && d.0 <= gap * gap).collect();
    let around = |i: usize| {
        let (x, y) = (i % w, i / w);
        [(x > 0).then(|| i - 1), (x + 1 < w).then(|| i + 1), (y > 0).then(|| i - w), (y + 1 < h).then(|| i + w)]
    };
    // From the corners. The sides will not do: somebody who is cut off by the
    // frame is not hollow.
    let mut todo: Vec<usize> = [0, w - 1, (h - 1) * w, h * w - 1].into_iter().filter(|i| !blocked[*i]).collect();
    if todo.is_empty() {
        let sides = (0..w).flat_map(|x| [x, (h - 1) * w + x]).chain((0..h).flat_map(|y| [y * w, y * w + w - 1]));
        todo = sides.filter(|i| !blocked[*i]).collect();
    }
    let mut outside = vec![false; w * h];
    todo.iter().for_each(|i| outside[*i] = true);
    while let Some(i) = todo.pop() {
        for n in around(i).into_iter().flatten().filter(|n| !blocked[*n]) {
            if !std::mem::replace(&mut outside[n], true) {
                todo.push(n);
            }
        }
    }
    // Up to the paint again. What cannot be reached from there lies either in a
    // corner of the shape, or inside.
    let to_outside = distances(w, h, |i| outside[i]);
    let open = |i: usize| to_outside[i].1 != u32::MAX && to_outside[i].0.sqrt() <= gap + 0.75;
    let mut hole = vec![false; w * h];
    let mut seen = vec![false; w * h];
    let mut part = Vec::new();
    for start in 0..w * h {
        if seen[start] || painted(start) || open(start) {
            continue;
        }
        seen[start] = true;
        part.clear();
        part.push(start);
        let (mut at, mut inside, mut touches) = (0, false, false);
        while at < part.len() {
            let i = part[at];
            at += 1;
            inside |= !blocked[i];
            for n in around(i).into_iter().flatten().filter(|n| !painted(*n)) {
                if open(n) {
                    touches = true;
                } else if !std::mem::replace(&mut seen[n], true) {
                    part.push(n);
                }
            }
        }
        if inside || !touches {
            part.iter().for_each(|i| hole[*i] = true);
        }
    }
    // The soft side of a line that faces the inside is inside.
    let full = |i: usize| {
        let a = src.px[i][3];
        if hole[i] {
            return 1.0;
        }
        if a >= 1.0 || !painted(i) {
            return a;
        }
        let (x, y) = (i % w, i / w);
        let (mut inside, mut outside) = (false, false);
        for y in y.saturating_sub(1)..(y + 2).min(h) {
            for n in (x.saturating_sub(1)..(x + 2).min(w)).map(|x| y * w + x) {
                inside |= hole[n];
                outside |= !hole[n] && !painted(n);
            }
        }
        if inside && !outside {
            1.0
        } else {
            a
        }
    };
    (0..w * h).into_par_iter().map(full).collect()
}

/// Where one colour meets another: in the middle of each change, one pixel
/// wide.
fn edges(c: &Ctx, src: &Pic) -> Vec<bool> {
    let (w, h) = (src.width() as i32, src.rect.height());
    // Fine grain and the threads of paper are no shapes.
    let sigma = (1.2 * c.scene.scale).max(0.6);
    let even = blur(src, sigma, sigma);
    // As far apart in a preview as in the real thing, so that a slow change
    // stays one.
    let by = (2.0 * c.scene.scale).round().max(1.0) as i32;
    let least = 0.02 + 0.6 * (1.0 - c.part("detail")).powi(2);
    let at = |x: i32, y: i32| even.px[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize];
    let slopes: Vec<(f32, f32, f32)> = (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let (l, r, u, d) = (at(x - by, y), at(x + by, y), at(x, y - by), at(x, y + by));
            let each = (0..4).map(|k| (r[k] - l[k], d[k] - u[k])).map(|(a, b)| (a.hypot(b), a, b));
            each.max_by(|a, b| a.0.total_cmp(&b.0)).expect("there are four")
        })
        .collect();
    let steep = |x: i32, y: i32| slopes[(y.clamp(0, h - 1) * w + x.clamp(0, w - 1)) as usize].0;
    (0..w * h)
        .into_par_iter()
        .map(|i| {
            let (s, dx, dy) = slopes[i as usize];
            if s < least {
                return false;
            }
            // The steepest of its neighbours up and down the slope. Always the
            // same way round: where red ends and green begins, one falls while
            // the other rises.
            let (x, y) = (i % w, i / w);
            let (dx, dy) = ((dx / s).round() as i32, (dy / s).round() as i32);
            let (dx, dy) = if (dx, dy) < (0, 0) { (-dx, -dy) } else { (dx, dy) };
            s >= steep(x - dx, y - dy) && s > steep(x + dx, y + dy)
        })
        .collect()
}

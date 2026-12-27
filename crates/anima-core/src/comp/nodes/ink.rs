//! Nodes that turn a picture into print and drawing: screentone, steps instead
//! of shades, and lines around shapes.

use super::color::luma;
use super::noise::smooth;
use super::shape::{distances, ramp_to};
use super::{luma_scaled, Ctx};
use crate::geom::IRect;
use crate::pic::{blur, blur_reach, straight, with_alpha, Pic, CLEAR};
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
    c.rect.inflate(far.min(1e6) as i32)
}

pub fn outline(c: &Ctx, src: &Pic) -> Pic {
    let (w, h) = (src.width(), src.rect.height() as usize);
    let place = c.choice("place");
    let (width, soft) = (c.px("width"), c.px("soft"));
    let only = c.choice("show") == 1;
    if w == 0 || h == 0 || width <= 0.0 {
        return if only { Pic::new(c.rect) } else { src.cropped(c.rect) };
    }
    let colour = c.colour("colour");
    // On both sides each gets a half.
    let (out, into) = [(width, 0.0), (0.0, width), (width / 2.0, width / 2.0)][place.min(2)];
    let outer = (out > 0.0).then(|| distances(w, h, |i| src.px[i][3] >= 0.5));
    let inner = (into > 0.0).then(|| distances(w, h, |i| src.px[i][3] < 0.5));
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
    Pic::from_fn(c.rect, |x, y| {
        if !src.rect.contains(x, y) {
            return CLEAR;
        }
        let i = (y - src.rect.y0) as usize * w + (x - src.rect.x0) as usize;
        let p = src.px[i];
        let press = hand(x, y);
        // The edge of a pixel that is only partly painted lies further in.
        let reach = |all: &[(f32, u32)], painted: bool| {
            let (d, at) = all[i];
            if at == u32::MAX {
                return f32::MAX;
            }
            let a = src.px[at as usize][3];
            d.sqrt() + if painted { 1.0 - a } else { a } - 0.5
        };
        let behind = outer.as_ref().map_or(0.0, |o| ramp_to(reach(o, true), out * press, soft));
        let over = inner.as_ref().map_or(0.0, |o| ramp_to(reach(o, false), into * press, soft)) * p[3];
        let line = |a: f32| [colour[0] * a, colour[1] * a, colour[2] * a, a];
        if only {
            return line((behind * (1.0 - p[3])).max(over));
        }
        let behind = line(behind * (1.0 - p[3]));
        let over_line = line(over);
        let keep = if p[3] > 0.0 { 1.0 - over / p[3] } else { 1.0 };
        std::array::from_fn(|c| (p[c] * keep + over_line[c] + behind[c]).min(1.0))
    })
}

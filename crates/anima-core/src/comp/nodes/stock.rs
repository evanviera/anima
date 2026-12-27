//! Film grain and the noise of digital cameras. Every stock has its own: how
//! coarse, how much in which colour, where between black and white, and what
//! it does to the picture besides.

use super::color::luma;
use super::noise::hash;
use super::Ctx;
use crate::geom::IRect;
use crate::pic::{blur, blur_reach, shine, straight, with_alpha, Pic};

/// Where between black and white there is most of it.
enum Tones {
    /// In the shadows, a bit below the middle, and in the lights.
    Film([f32; 3]),
    /// A sensor counts light: what it reads out with, and what the light
    /// itself brings. After the brightening for the eye that is most in the
    /// dark.
    Sensor { read: f32, light: f32 },
}

/// Sizes are for a frame 1080 pixels high, because a small frame of film is
/// enlarged more. Amounts are standard deviations of 0..=1.
struct Stock {
    amount: f32,
    size: f32,
    /// How coarse and how strong it is in red, green and blue. In film the
    /// layer for blue has the largest crystals.
    layers: [(f32, f32); 3],
    /// From grey to a layer of its own for each colour.
    chroma: f32,
    /// Crystals gather in heaps.
    clumps: f32,
    /// 0 is soft grain, 1 is hard and gritty.
    hard: f32,
    tones: Tones,
    /// Lines of the sensor that are read out brighter or darker.
    lines: f32,
    /// How much it blurs what is filmed.
    soft: f32,
    /// What it makes of red, green and blue, one row for each.
    mix: [[f32; 3]; 3],
    contrast: f32,
    /// The colours black and white turn to.
    black: [f32; 3],
    white: [f32; 3],
}

const LAYERS: [(f32, f32); 3] = [(1.0, 1.0), (0.9, 0.85), (1.35, 1.3)];
const EVEN: [(f32, f32); 3] = [(1.0, 1.0); 3];
const NEGATIVE: Tones = Tones::Film([0.6, 1.0, 0.45]);

/// Grey for these shares of the colours.
const fn grey(r: f32, g: f32, b: f32) -> [[f32; 3]; 3] {
    [[r, g, b]; 3]
}

/// More or less colour.
fn saturated(k: f32) -> [[f32; 3]; 3] {
    let l = [0.299, 0.587, 0.114];
    std::array::from_fn(|i| std::array::from_fn(|j| l[j] * (1.0 - k) + if i == j { k } else { 0.0 }))
}

fn stock(which: usize) -> Stock {
    // The usual 35 mm of films today, which leaves the colours alone.
    let base = Stock {
        amount: 0.02,
        size: 1.0,
        layers: LAYERS,
        chroma: 0.45,
        clumps: 0.3,
        hard: 0.0,
        tones: NEGATIVE,
        lines: 0.0,
        soft: 0.25,
        mix: saturated(1.0),
        contrast: 0.0,
        black: [0.0; 3],
        white: [1.0; 3],
    };
    match which {
        // 35 mm at night
        1 => Stock {
            amount: 0.036,
            size: 1.35,
            chroma: 0.55,
            clumps: 0.4,
            tones: Tones::Film([0.9, 1.0, 0.4]),
            soft: 0.4,
            mix: saturated(0.94),
            black: [0.012, 0.016, 0.026],
            white: [1.0, 0.985, 0.955],
            ..base
        },
        // 65 mm
        2 => Stock { amount: 0.011, size: 0.7, clumps: 0.2, soft: 0.0, ..base },
        // 16 mm
        3 => Stock {
            amount: 0.038,
            size: 1.8,
            clumps: 0.5,
            hard: 0.15,
            soft: 0.8,
            mix: saturated(0.92),
            contrast: 0.05,
            black: [0.03, 0.027, 0.035],
            white: [0.99, 0.975, 0.935],
            ..base
        },
        // 16 mm, gritty
        4 => Stock {
            amount: 0.056,
            size: 2.2,
            clumps: 0.6,
            hard: 0.25,
            tones: Tones::Film([0.9, 1.0, 0.5]),
            soft: 0.9,
            mix: saturated(0.82),
            contrast: 0.22,
            black: [0.035, 0.032, 0.03],
            white: [0.985, 0.965, 0.91],
            ..base
        },
        // Super 8
        5 => Stock {
            amount: 0.047,
            size: 2.7,
            chroma: 0.45,
            clumps: 0.6,
            hard: 0.1,
            tones: Tones::Film([0.7, 1.0, 0.55]),
            soft: 1.7,
            mix: saturated(1.05),
            contrast: 0.16,
            black: [0.055, 0.032, 0.045],
            white: [1.0, 0.95, 0.82],
            ..base
        },
        // 8 mm home movie, faded
        6 => Stock {
            amount: 0.054,
            size: 3.3,
            chroma: 0.42,
            clumps: 0.8,
            hard: 0.1,
            tones: Tones::Film([0.8, 1.0, 0.6]),
            soft: 2.2,
            mix: saturated(0.72),
            contrast: -0.05,
            black: [0.13, 0.065, 0.07],
            white: [0.985, 0.895, 0.72],
            ..base
        },
        // Colour slides: rich, and fine except in the dark
        7 => Stock {
            amount: 0.02,
            size: 1.1,
            chroma: 0.35,
            tones: Tones::Film([1.0, 0.8, 0.25]),
            soft: 0.2,
            mix: saturated(1.22),
            contrast: 0.28,
            white: [1.0, 0.99, 0.97],
            ..base
        },
        // Two colours: one strip for red, one for what is left
        8 => Stock {
            amount: 0.045,
            size: 1.9,
            layers: [(1.0, 1.0), (1.05, 1.0), (1.05, 1.0)],
            chroma: 0.4,
            clumps: 0.6,
            hard: 0.2,
            soft: 1.1,
            mix: [[0.94, 0.06, 0.0], [0.13, 0.52, 0.35], [0.13, 0.47, 0.40]],
            contrast: 0.12,
            black: [0.05, 0.04, 0.035],
            white: [0.98, 0.95, 0.87],
            ..base
        },
        // Black and white
        9 => Stock {
            amount: 0.034,
            size: 1.4,
            layers: EVEN,
            chroma: 0.0,
            clumps: 0.4,
            hard: 0.3,
            soft: 0.35,
            mix: grey(0.3, 0.55, 0.15),
            contrast: 0.1,
            black: [0.012; 3],
            ..base
        },
        // Black and white, gritty
        10 => Stock {
            amount: 0.056,
            size: 1.8,
            layers: EVEN,
            chroma: 0.0,
            clumps: 0.6,
            hard: 0.3,
            tones: Tones::Film([0.7, 1.0, 0.55]),
            soft: 0.6,
            mix: grey(0.33, 0.5, 0.17),
            contrast: 0.4,
            black: [0.015; 3],
            ..base
        },
        // News reel: sees hardly any red
        11 => Stock {
            amount: 0.055,
            size: 2.3,
            layers: EVEN,
            chroma: 0.0,
            clumps: 0.8,
            hard: 0.15,
            tones: Tones::Film([0.8, 1.0, 0.7]),
            soft: 1.6,
            mix: grey(0.08, 0.42, 0.5),
            contrast: 0.45,
            black: [0.055, 0.053, 0.05],
            white: [0.95, 0.945, 0.925],
            ..base
        },
        // Digital camera
        12 => Stock {
            amount: 0.012,
            size: 1.0,
            layers: [(2.2, 1.0), (1.8, 0.8), (2.4, 1.2)],
            chroma: 0.4,
            clumps: 0.0,
            tones: Tones::Sensor { read: 0.02, light: 0.01 },
            soft: 0.0,
            ..base
        },
        // Digital camera at night
        13 => Stock {
            amount: 0.036,
            size: 1.2,
            layers: [(3.2, 1.2), (2.2, 0.8), (3.6, 1.5)],
            chroma: 0.55,
            clumps: 0.15,
            tones: Tones::Sensor { read: 0.045, light: 0.012 },
            lines: 0.22,
            soft: 0.5,
            mix: saturated(0.9),
            black: [0.022, 0.018, 0.034],
            ..base
        },
        // Camcorder
        14 => Stock {
            amount: 0.03,
            size: 1.9,
            layers: [(3.0, 1.2), (2.0, 0.8), (3.4, 1.4)],
            chroma: 0.6,
            clumps: 0.1,
            tones: Tones::Sensor { read: 0.05, light: 0.02 },
            lines: 0.35,
            soft: 1.5,
            mix: saturated(0.86),
            contrast: 0.12,
            black: [0.045, 0.045, 0.06],
            white: [0.985, 1.0, 1.0],
            ..base
        },
        _ => base,
    }
}

impl Tones {
    fn at(&self, l: f32) -> f32 {
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        match self {
            Tones::Film([dark, mid, light]) => {
                let k = if l < 0.42 {
                    dark + (mid - dark) * ease(l / 0.42)
                } else {
                    mid + (light - mid) * ease((l - 0.42) / 0.58)
                };
                // What is cut off below black would make it brighter.
                k * (0.25 + l / 0.09).min(1.0)
            }
            Tones::Sensor { read, light } => {
                let k = |l: f32| (read * read + light * l.powf(2.2)).sqrt() / l.max(0.16).powf(1.2);
                k(l) / k(0.45) * (0.3 + l / 0.09).min(1.0)
            }
        }
    }
}

/// Noise between points of a grid that is turned by some angle, with 1 as its
/// usual size.
struct Grains {
    cos: f32,
    sin: f32,
    step: i32,
    seed: u32,
}

impl Grains {
    fn new(turn: f32, size: f32, step: i32, seed: u32) -> Grains {
        let (s, c) = turn.sin_cos();
        Grains { cos: c / size, sin: s / size, step, seed }
    }
    fn at(&self, x: f32, y: f32) -> f32 {
        let (x, y) = (x * self.cos - y * self.sin, x * self.sin + y * self.cos);
        let (fx, fy) = (x.floor(), y.floor());
        let (ix, iy) = (fx as i32, fy as i32);
        let ease = |t: f32| t * t * (3.0 - 2.0 * t);
        let (u, v) = (ease(x - fx), ease(y - fy));
        let at = |dx: i32, dy: i32| hash(ix + dx, iy + dy, self.step, self.seed);
        let (a, b, c, d) = (at(0, 0), at(1, 0), at(0, 1), at(1, 1));
        let (top, low) = (a + (b - a) * u, c + (d - c) * u);
        (top + (low - top) * v - 0.5) * 4.66
    }
}

/// One layer of crystals: three grids across each other, so that none shows.
struct Layer {
    coarse: (Grains, f32),
    fine: (Grains, f32),
    finest: (Grains, f32),
    hard: f32,
}

impl Layer {
    /// `size` is in pixels of the result.
    fn new(size: f32, hard: f32, turn: f32, step: i32, seed: u32) -> Layer {
        // What is finer than a pixel evens out in it.
        let left = |size: f32| (size * 1.1).min(1.0);
        let (fine, finest) = (size * 0.64, size * 0.38);
        Layer {
            coarse: (Grains::new(turn, size, step, seed), 0.68 * left(size)),
            fine: (Grains::new(turn + 0.95, fine, step, seed + 53), 0.58 * left(fine)),
            finest: (Grains::new(turn + 2.1, finest, step, seed + 61), 0.45 * left(finest)),
            hard,
        }
    }
    fn at(&self, x: f32, y: f32) -> f32 {
        let n = [&self.coarse, &self.fine, &self.finest].iter().map(|(g, k)| g.at(x, y) * k).sum::<f32>();
        if self.hard <= 0.0 {
            return n;
        }
        // Pressed towards two values: a crystal is there or it is not.
        let n3 = n * 2.2;
        let pressed = n3 / (1.0 + n3 * n3).sqrt() * 1.28;
        n + (pressed - n) * self.hard
    }
}

/// How large a pixel of a frame 1080 high is in the result.
fn unit(c: &Ctx) -> f32 {
    c.frame_size().1 / 1080.0
}

fn softness(c: &Ctx) -> f32 {
    stock(c.choice("stock")).soft * c.part("soft") * unit(c)
}

pub fn needs(c: &Ctx) -> IRect {
    c.rect.inflate(blur_reach(softness(c)))
}

pub fn film_grain(c: &Ctx, src: &Pic) -> Pic {
    let s = stock(c.choice("stock"));
    let one = unit(c);
    let sigma = softness(c);
    let mut out = if sigma > 0.15 { blur(src, sigma, sigma).cropped(c.rect) } else { src.cropped(c.rect) };

    let step = (c.scene.frame / c.number("hold").round().max(1.0) as u32) as i32;
    let seed = (c.number("seed").round() as u32).wrapping_mul(389).wrapping_add(7000);
    let size = s.size * c.part("size") * one;
    let layer = |i: u32, by: f32| Layer::new(size * by, s.hard, 0.45 + i as f32 * 0.5, step, seed + i * 11);
    let shared = layer(0, 1.0);
    let own: [Layer; 3] = std::array::from_fn(|i| layer(1 + i as u32, s.layers[i].0));
    let heaps = Grains::new(0.7, size * 6.0, step, seed + 97);

    let amount = s.amount * c.part("amount");
    let chroma = (s.chroma * c.part("chroma")).min(1.0);
    // Two that are mixed even each other out a little.
    let even = ((1.0 - chroma).powi(2) + chroma * chroma).sqrt();
    let clumps = s.clumps * c.part("clumps");
    let tilt = c.part("tone") * 3.0;
    let tones: Vec<f32> =
        (0..=255).map(|i| i as f32 / 255.0).map(|l| s.tones.at(l) * (tilt * (l - 0.45)).exp()).collect();
    let tone = |v: f32| tones[(v.clamp(0.0, 1.0) * 255.0 + 0.5) as usize];

    let look = c.part("colours");
    let only = c.choice("show") == 1;
    let coloured = |v: [f32; 3]| -> [f32; 3] {
        let after: [f32; 3] = std::array::from_fn(|i| {
            let m = s.mix[i];
            let v = (v[0] * m[0] + v[1] * m[1] + v[2] * m[2]).clamp(0.0, 1.0);
            // A curve like the letter S, or lying on its side.
            let v = v + (v * v * (3.0 - 2.0 * v) - v) * s.contrast * 1.6;
            s.black[i] + (s.white[i] - s.black[i]) * v
        });
        std::array::from_fn(|i| v[i] + (after[i] - v[i]) * look)
    };

    let x0 = c.rect.x0;
    out.rows(|y, row| {
        let fy = y as f32 + 0.5;
        let line = (hash((fy / size.max(1.0)).floor() as i32, 5, step, seed + 131) - 0.5) * 3.46 * s.lines;
        for (i, p) in row.iter_mut().enumerate() {
            if only {
                *p = [0.5, 0.5, 0.5, 1.0];
            } else if p[3] <= 0.0 {
                continue;
            }
            let fx = (x0 + i as i32) as f32 + 0.5;
            let (was, shine) = (straight(*p), shine(*p));
            let v = if only || look <= 0.0 { was } else { coloured(was) };
            let mut n = [shared.at(fx, fy) + line; 3];
            if chroma > 0.0 {
                for (n, (own, by)) in n.iter_mut().zip(own.iter().zip(s.layers)) {
                    *n = (*n * (1.0 - chroma) + own.at(fx, fy) * by.1 * chroma) / even;
                }
            }
            if clumps > 0.0 {
                let h = heaps.at(fx, fy) * clumps;
                n = n.map(|n| n * (1.0 + h * 0.3).max(0.2) + h * 0.3);
            }
            // Film has the density of each layer, a sensor all of the light.
            let l = luma(was);
            let film = matches!(s.tones, Tones::Film(_));
            let v = std::array::from_fn(|i| {
                let k = if film { tone(l * 0.5 + was[i] * 0.5) } else { tone(l) };
                (v[i] + n[i] * k * amount).clamp(0.0, 1.0) * shine
            });
            *p = with_alpha(v, p[3]);
        }
    });
    out
}

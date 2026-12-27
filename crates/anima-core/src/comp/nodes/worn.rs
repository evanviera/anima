//! Pictures that have been through something: worn film, and screens and
//! tapes from the time before flat ones.

use super::color::luma;
use super::noise::{hash, smooth};
use super::Ctx;
use crate::blend::{over, BlendMode};
use crate::geom::IRect;
use crate::pic::{blend_at, blur, blur_reach, sample, Pic, Rgba, CLEAR};
use std::f32::consts::TAU;

/// How large a pixel of a frame 1080 high is in the result.
fn unit(c: &Ctx) -> f32 {
    c.frame_size().1 / 1080.0
}
fn step(c: &Ctx) -> i32 {
    (c.scene.frame / c.number("hold").round().max(1.0) as u32) as i32
}
/// A number, 0..=1, for this moment and something that is counted.
struct Dice(i32, u32);
impl Dice {
    fn at(&self, what: i32, which: i32) -> f32 {
        hash(what, which, self.0, self.1)
    }
}
fn dice(c: &Ctx) -> Dice {
    Dice(step(c), (c.number("seed").round() as u32).wrapping_mul(211).wrapping_add(900))
}

/// How far film is off its place in the gate.
fn weave(c: &Ctx) -> (f32, f32) {
    let by = c.px("weave");
    let d = dice(c);
    let slow = |i: u32| smooth(d.0 as f32 * 0.23 + 0.5, 0.5, 0.5, d.1 + i);
    let quick = |i: i32| d.at(1, i) - 0.5;
    // Now and then a splice jumps.
    let jump = if d.at(2, 0) < 0.012 { 4.0 } else { 0.0 };
    (by * (slow(0) + quick(0) * 0.5), by * (slow(1) * 1.2 + quick(1) * 0.8 + jump))
}

pub fn old_film_needs(c: &Ctx) -> IRect {
    let (dx, dy) = weave(c);
    let r = c.rect;
    r.union(&IRect::new(
        (r.x0 as f32 - dx).floor() as i32 - 3,
        (r.y0 as f32 - dy).floor() as i32 - 3,
        (r.x1 as f32 - dx).ceil() as i32 + 3,
        (r.y1 as f32 - dy).ceil() as i32 + 3,
    ))
}

/// Lays something over a part of the picture.
fn stamp_on(out: &mut Pic, x: (f32, f32), y: (f32, f32), at: impl Fn(f32, f32) -> Rgba) {
    let r = out.rect.intersect(&IRect::new(
        x.0.floor() as i32,
        y.0.floor() as i32,
        x.1.ceil() as i32 + 1,
        y.1.ceil() as i32 + 1,
    ));
    let w = out.width();
    for y in r.y0..r.y1 {
        for x in r.x0..r.x1 {
            let s = at(x as f32 + 0.5, y as f32 + 0.5);
            if s[3] > 0.0 {
                let d = &mut out.px[(y - out.rect.y0) as usize * w + (x - out.rect.x0) as usize];
                *d = over(*d, s, BlendMode::Normal, false);
            }
        }
    }
}

pub fn old_film(c: &Ctx, src: &Pic) -> Pic {
    let one = unit(c);
    let (w, h) = c.frame_size();
    let d = dice(c);
    let (dx, dy) = weave(c);
    let mut out = if dx.abs() + dy.abs() < 0.02 {
        src.cropped(c.rect)
    } else {
        Pic::from_fn(c.rect, |x, y| sample(src, x as f32 + 0.5 - dx, y as f32 + 0.5 - dy))
    };

    // The lamp and the shutter are not quite even.
    let flicker = c.part("flicker");
    if flicker > 0.0 {
        let all = 1.0 + flicker * 0.34 * (d.at(3, 0) - 0.5 + 0.7 * smooth(d.0 as f32 * 0.61, 3.5, 0.5, d.1));
        out.rows(|y, row| {
            let own = smooth(y as f32 / h * 1.7 + 0.3, d.0 as f32 * 0.9 + 0.5, 0.5, d.1 + 5);
            let k = all + flicker * 0.12 * own;
            row.iter_mut().for_each(|p| *p = [p[0] * k, p[1] * k, p[2] * k, p[3]].map(|v| v.min(p[3])));
        });
    }

    let paint = |bright: bool, a: f32| {
        let v = if bright { [0.97, 0.95, 0.90] } else { [0.05, 0.04, 0.035] };
        [v[0] * a, v[1] * a, v[2] * a, a]
    };

    // Scratches stay for a while and wander.
    let scratches = c.part("scratches");
    let now = c.scene.frame as f32;
    for i in 0..8 {
        let long = 10.0 + hash(i, 1, 0, d.1) * 50.0;
        let since = now + hash(i, 2, 0, d.1) * long;
        let which = (since / long).floor();
        let own = |k: i32| hash(i, 10 + k, which as i32, d.1);
        if own(0) >= scratches * 0.85 {
            continue;
        }
        // It comes and goes.
        let t = since / long - which;
        let there = (t.min(1.0 - t) * 8.0).min(1.0) * (0.4 + 0.55 * own(1));
        let (x, wide, bright) = (own(2) * w, one * (1.0 + 2.2 * own(3).powi(2)), own(4) < 0.7);
        let x = x + one * 14.0 * smooth(now * 0.13, own(5) * 50.0, 0.5, d.1);
        let sway = |y: f32| x + one * 3.5 * smooth(y / h * 2.0, now * 0.11, 0.5, d.1 + i as u32);
        stamp_on(&mut out, (x - 9.0 * one - wide, x + 9.0 * one + wide), (0.0, h), |x, y| {
            let off = (x - sway(y)).abs();
            let a = (wide / 2.0 + 0.5 - off).clamp(0.0, 1.0).min(wide);
            if a <= 0.0 {
                return CLEAR;
            }
            let worn = 0.7 + 1.1 * smooth(y / h * 5.0, now * 0.6, 0.5, d.1 + 30 + i as u32);
            paint(bright, a * there * worn.clamp(0.0, 1.0))
        });
    }

    // Specks and hairs are there for one frame.
    let dust = c.part("dust");
    let size = one * c.part("size");
    for i in 0..(dust * 60.0).ceil() as i32 {
        let own = |k: i32| d.at(100 + i, k);
        if own(0) > (dust * 60.0 - i as f32).min(1.0) * 0.55 {
            continue;
        }
        let (x, y) = (own(1) * w, own(2) * h);
        let bright = own(3) < 0.45;
        let a = 0.45 + 0.5 * own(4);
        if own(5) < 0.16 {
            // A hair: a bent line.
            let long = size * (18.0 + 70.0 * own(6));
            let (s, co) = (own(7) * TAU).sin_cos();
            let bend = (own(8) - 0.5) * 1.6 * long;
            let line: Vec<(f32, f32)> = (0..=14)
                .map(|i| i as f32 / 14.0)
                .map(|t| {
                    let (u, v) = ((t - 0.5) * long, bend * (4.0 * t * (1.0 - t) - 0.5) + 0.12 * long * (t * 9.0).sin());
                    (x + u * co - v * s, y + u * s + v * co)
                })
                .collect();
            let wide = size * (0.6 + 0.6 * own(9));
            let reach = long * 1.3 + wide;
            stamp_on(&mut out, (x - reach, x + reach), (y - reach, y + reach), |x, y| {
                let near = line.windows(2).map(|p| to_line((x, y), p[0], p[1])).fold(f32::MAX, f32::min);
                let k = (wide + 0.5 - near).clamp(0.0, 1.0).min(wide * 2.0);
                if k > 0.0 {
                    paint(bright, k * a)
                } else {
                    CLEAR
                }
            });
            continue;
        }
        let r = size * (0.9 + 7.0 * own(6).powi(4) + 1.6 * own(7));
        let (turn, flat) = (own(8) * TAU, 0.55 + 0.45 * own(9));
        let (p2, p3) = (own(10) * TAU, own(11) * TAU);
        let (s, co) = turn.sin_cos();
        stamp_on(&mut out, (x - r * 1.8, x + r * 1.8), (y - r * 1.8, y + r * 1.8), |px, py| {
            let (u, v) = (px - x, py - y);
            let (u, v) = (u * co + v * s, (v * co - u * s) / flat);
            let t = v.atan2(u);
            let edge = r
                * (0.95
                    + 0.16 * (2.0 * t + p2).sin()
                    + 0.12 * (3.0 * t + p3).sin()
                    + 0.10 * (5.0 * t + p2 * 2.0).sin()
                    + 0.07 * (8.0 * t + p3 * 3.0).sin());
            let k = (edge + 0.5 - u.hypot(v)).clamp(0.0, 1.0).min(r * 1.5);
            if k > 0.0 {
                paint(bright, k * a)
            } else {
                CLEAR
            }
        });
    }
    // Nothing of it lies outside of the frame.
    out
}

fn to_line(p: (f32, f32), a: (f32, f32), b: (f32, f32)) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let t = (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0.0, 1.0);
    (p.0 - a.0 - dx * t).hypot(p.1 - a.1 - dy * t)
}

/// How far a tape can push a line aside.
const TAPE: f32 = 46.0;

fn smear(c: &Ctx) -> f32 {
    c.part("smear") * 14.0 * unit(c)
}

pub fn old_screen_needs(c: &Ctx) -> IRect {
    let aside = c.part("tape") * TAPE * unit(c) + c.px("shift") + blur_reach(smear(c)) as f32 + 4.0;
    let r = c.rect;
    // Bent glass shows what is further out.
    let (w, h) = c.frame_size();
    let bent = c.part("bend") * 0.16;
    let (dx, dy) = ((w * bent / 2.0 + aside) as i32, (h * bent / 2.0) as i32 + 4);
    IRect::new(r.x0 - dx, r.y0 - dy, r.x1 + dx, r.y1 + dy)
}

pub fn old_screen(c: &Ctx, src: &Pic) -> Pic {
    let one = unit(c);
    let (w, h) = c.frame_size();
    let d = dice(c);
    let t = c.scene.seconds();
    let (bend, tape, shift) = (c.part("bend") * 0.16, c.part("tape"), c.px("shift"));
    let (lines, dots, noise) = (c.part("lines"), c.part("dots"), c.part("noise"));
    let high = c.px("line").max(0.5);
    // Colour is sent with less detail than brightness, and comes later.
    let sigma = smear(c);
    let colour = (sigma > 0.05).then(|| blur(src, sigma, one * 0.5));
    // Too fine to be seen, patterns turn into an even grey.
    let seen = |size: f32| ((size - 1.6) / 1.6).clamp(0.0, 1.0);
    let (line_seen, dot_seen) = (seen(high), seen(3.0 * one));
    // A band of trouble that moves up over the tape.
    let band = 1.0 - (t * 0.21 + 0.3).fract() * 1.5;

    Pic::from_fn(c.rect, |x, y| {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let (nx, ny) = (fx / w * 2.0 - 1.0, fy / h * 2.0 - 1.0);
        let (ux, uy) = (nx * (1.0 + bend * ny * ny), ny * (1.0 + bend * nx * nx));
        // Dark outside of the glass, with round corners.
        let glass = if bend > 0.0 {
            let round = 0.05 + bend * 0.35;
            let (qx, qy) = ((ux.abs() - 1.0) * w / h + round, uy.abs() - 1.0 + round);
            let out = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - round;
            (0.5 - out * h / 2.0 / (1.0 + 3.0 * one)).clamp(0.0, 1.0)
        } else {
            1.0
        };
        if glass <= 0.0 {
            return [0.0, 0.0, 0.0, 1.0];
        }
        let (mut sx, sy) = ((ux + 1.0) * w / 2.0, (uy + 1.0) * h / 2.0);
        let v = sy / h;
        let row = (sy / high).floor() as i32;
        if tape > 0.0 {
            let slow = smooth(v * 3.0, t * 1.3, 0.5, d.1) * 0.05;
            let quick = (d.at(row, 1) - 0.5) * 0.05;
            let near = (1.0 - (v - band).abs() / 0.045).max(0.0);
            let trouble = near * near * (d.at(row, 2) - 0.25);
            let foot = ((v - 0.972) / 0.028).max(0.0) * (0.55 + 0.3 * d.at(row, 3));
            sx += (slow + quick + trouble * 0.7 + foot).clamp(-1.0, 1.0) * tape * TAPE * one;
        }
        // The colour of a place with what bleeds into it from the left.
        let bled = |x: f32| {
            let p = blend_at(src, x, sy);
            let Some(col) = &colour else { return p };
            let q = blend_at(col, x - sigma * 0.5, sy);
            let more = luma([p[0], p[1], p[2]]) - luma([q[0], q[1], q[2]]);
            [q[0] + more, q[1] + more, q[2] + more, p[3]]
        };
        let mut p = bled(sx);
        if shift > 0.0 {
            let (r, b) = (bled(sx - shift), bled(sx + shift));
            p = [r[0], p[1], b[2], r[3].max(p[3]).max(b[3])];
        }
        let l = luma([p[0], p[1], p[2]]);
        if noise > 0.0 {
            // Longer than high, as it runs along the line.
            let at = (sx / (3.2 * one).max(1.0)).floor() as i32;
            let near = if tape > 0.0 { (1.0 - (v - band).abs() / 0.03).max(0.0) * tape } else { 0.0 };
            let n = (d.at(at, row * 7 + 3) - 0.5) * noise * 0.6;
            let white = if d.at(at / 6, row * 5 + 1) < near * noise.max(0.3) * 0.5 { 0.6 } else { 0.0 };
            (0..3).for_each(|i| p[i] += (n * (0.6 + 0.8 * l) + white) * p[3]);
        }
        // Bright lines are thicker than dark ones.
        let gap = lines * (1.0 - 0.55 * l);
        let wave = 0.5 + 0.5 * ((sy / high) * TAU).cos();
        let line = 1.0 - gap * (0.5 + (wave - 0.5) * line_seen);
        // Red, green and blue next to each other.
        let third = (fx / one).rem_euclid(3.0);
        let light = 1.0 + lines * 0.32 + dots * 0.30;
        std::array::from_fn(|i| {
            if i == 3 {
                return (p[3] * glass + 1.0 - glass).clamp(0.0, 1.0);
            }
            let off = (third - (i as f32 + 0.5)).abs();
            let on = (1.6 - off.min(3.0 - off)).clamp(0.0, 1.0);
            let dot = 1.0 - dots * 0.75 * (0.42 + (0.58 - on) * dot_seen);
            (p[i] * line * dot * light * glass).clamp(0.0, 1.0)
        })
    })
}

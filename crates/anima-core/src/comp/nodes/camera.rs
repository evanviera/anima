//! What the camera and the projector do: shaking, and bars around the picture.

use super::{noise, Ctx};
use crate::blend::{over, BlendMode};
use crate::geom::{Affine, IRect};
use crate::pic::{blend_at, warp, with_alpha, Pic, CLEAR};

/// Whether the picture moves at all.
pub fn shakes(c: &Ctx) -> bool {
    c.number("speed") > 0.0 && ["amount", "turn", "zoom"].iter().any(|k| c.number(k) > 0.0)
}

/// Where the camera is, `frame` frames into the shot.
fn pose(c: &Ctx, frame: f32) -> Affine {
    let t = frame / c.scene.project.fps * c.part("speed");
    let seed = (c.number("seed").round() as u32).wrapping_mul(113);
    let kind = c.choice("type");
    // Each direction has a noise of its own, all within -1..=1.
    let wave = |of: u32, speed: f32| noise::smooth(t * speed, of as f32 * 13.7 + 0.5, 0.0, seed + of);
    let n = |of: u32| {
        let v = match kind {
            // A slow drift, breathing, and a little tremble.
            0 => wave(of, 0.7) * 1.1 + wave(of + 10, 1.9) * 0.45 + wave(of + 20, 6.0) * 0.12,
            1 => wave(of, 11.0) * 1.3 + wave(of + 10, 23.0) * 0.5,
            // Up and down more than sideways, for that is where the film goes.
            _ => (wave(of, 1.1) * 0.6 + wave(of + 10, 13.0) * 0.8) * if of == 0 { 0.4 } else { 1.0 },
        };
        v.clamp(-1.0, 1.0)
    };
    let (w, h) = c.frame_size();
    let (amount, turn, zoom) = (c.px("amount"), c.number("turn").to_radians(), c.part("zoom"));
    let mut k = 1.0 + zoom * n(3);
    if c.is_on("cover") {
        // As much as it takes when everything is at its furthest.
        let (s, co) = turn.sin_cos();
        let tilted = co + s * (w / h).max(h / w);
        k *= (tilted + 2.0 * amount / w.min(h)) / (1.0 - zoom).max(0.5);
    }
    Affine::translate(-w / 2.0, -h / 2.0)
        .then(&Affine::scale(k, k))
        .then(&match turn {
            0.0 => Affine::IDENTITY,
            _ => Affine::rotate(turn * n(2)),
        })
        .then(&Affine::translate(w / 2.0 + amount * n(0), h / 2.0 + amount * n(1)))
}

/// All places the camera is in while the shutter is open: one without motion
/// blur.
fn poses(c: &Ctx) -> Vec<Affine> {
    let hold = c.number("hold").round().max(1.0);
    let frame = (c.scene.frame as f32 / hold).floor() * hold;
    let open = c.part("blur");
    let still = pose(c, frame);
    if open <= 0.0 || !shakes(c) {
        return vec![still];
    }
    let at = |i: usize, n: usize| pose(c, frame + (i as f32 / (n - 1) as f32 - 0.5) * open);
    // One for every two pixels that a corner moves.
    let (w, h) = c.frame_size();
    let way: f32 = [(0.0, 0.0), (w, h)]
        .iter()
        .map(|p| {
            let on: Vec<(f32, f32)> = (0..5).map(|i| at(i, 5).apply(p.0, p.1)).collect();
            on.windows(2).map(|w| (w[0].0 - w[1].0).hypot(w[0].1 - w[1].1)).sum::<f32>()
        })
        .fold(0.0, f32::max);
    if way < 0.7 {
        return vec![still];
    }
    let n = ((way / 2.0).ceil() as usize).clamp(3, 24);
    (0..n).map(|i| at(i, n)).collect()
}

pub fn shake_needs(c: &Ctx) -> IRect {
    let nothing = IRect::new(0, 0, 0, 0);
    poses(c).iter().filter_map(Affine::invert).fold(nothing, |r, m| r.union(&m.map_rect(&c.rect).inflate(6)))
}

pub fn shake(c: &Ctx, src: &Pic) -> Pic {
    let all = poses(c);
    if let [one] = all.as_slice() {
        return warp(src, one, c.rect);
    }
    let back: Vec<Affine> = all.iter().filter_map(Affine::invert).collect();
    Pic::from_fn(c.rect, |x, y| {
        let mut sum = CLEAR;
        for m in &back {
            let (x, y) = m.apply(x as f32 + 0.5, y as f32 + 0.5);
            let p = blend_at(src, x, y);
            (0..4).for_each(|c| sum[c] += p[c]);
        }
        sum.map(|v| v / back.len() as f32)
    })
}

pub fn letterbox(c: &Ctx, src: &Pic) -> Pic {
    let (w, h) = c.frame_size();
    let own = c.number("ratio").max(0.01);
    let ratio = [2.39, 1.85, 16.0 / 9.0, 4.0 / 3.0, 1.0].get(c.choice("format")).copied().unwrap_or(own);
    let closed = c.part("closed");
    // Half of what stays open.
    let (ox, oy) = ((h * ratio).min(w) / 2.0, (w / ratio).min(h) / 2.0);
    let (hx, hy) = (w / 2.0 + (ox - w / 2.0) * closed, h / 2.0 + (oy - h / 2.0) * closed);
    let round = c.px("round").min(hx).min(hy) * closed;
    let soft = (c.px("soft") * closed).max(1.0);
    let bars = with_alpha(c.colour("colour"), c.part("opacity"));
    let mut out = src.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        let v = (y as f32 + 0.5 - h / 2.0).abs() - hy + round;
        for (i, p) in row.iter_mut().enumerate() {
            let u = ((x0 + i as i32) as f32 + 0.5 - w / 2.0).abs() - hx + round;
            // How far it is from the opening, below 0 inside.
            let far = u.max(0.0).hypot(v.max(0.0)) + u.max(v).min(0.0) - round;
            // Soft edges go inwards, so that the sides of the frame are not
            // half open.
            let t = if soft > 1.0 { (far / soft + 1.0).clamp(0.0, 1.0) } else { (far + 0.5).clamp(0.0, 1.0) };
            if t > 0.0 {
                let t = if soft > 1.0 { t * t * (3.0 - 2.0 * t) } else { t };
                *p = over(*p, bars.map(|v| v * t), BlendMode::Normal, false);
            }
        }
    });
    out
}

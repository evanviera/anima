//! Nodes that look at other moments than the one that is shown.

use super::{shape, Ctx};
use crate::blend::{over, BlendMode};
use crate::comp::{Kind, Look};
use crate::pic::Pic;

/// A frame, and what part of one before or after it.
pub type Moment = (u32, f32);

/// When a node wants to see its picture.
pub enum Times {
    Now,
    At(Moment),
    /// Besides now also at these, one after the other. What becomes of them is
    /// up to [`gather`].
    Several(Vec<Moment>),
}

/// More than this is not worth the time.
const MOST: usize = 33;

pub fn times(c: &Ctx, look: &Look) -> Times {
    let s = c.scene;
    let end = s.shot.len().max(1) as i64;
    match c.node.kind {
        Kind::Hold => {
            let (every, late) = (c.number("every").round().max(1.0) as i64, c.number("late").round() as i64);
            let frame = (s.frame as i64 / every * every - late).clamp(0, end - 1);
            // What is held stands still, also while a shutter is open.
            Times::At((frame as u32, if every > 1 { 0.0 } else { s.off }))
        }
        Kind::Echo => {
            let (copies, gap) = (c.number("copies").round().max(0.0) as i64, c.number("gap").round().max(1.0) as i64);
            let (before, after) = [(true, false), (false, true), (true, true)][c.choice("when").min(2)];
            // The faintest first, so that the others lie on top of it.
            let far = (1..=copies).rev().flat_map(|i| [(before, -i), (after, i)]);
            let frames = far.filter(|f| f.0).map(|f| s.frame as i64 + f.1 * gap);
            Times::Several(frames.filter(|f| (0..end).contains(f)).map(|f| (f as u32, 0.0)).collect())
        }
        Kind::MotionBlur => {
            let open = c.part("open");
            let n = (way(c, look, open) / 2.0).ceil() as usize;
            if n < 2 {
                return Times::Now;
            }
            // An odd number, for one of them is the frame itself.
            let n = (n | 1).min(MOST);
            let at = |i: usize| s.off + (i as f32 / (n - 1) as f32 - 0.5) * open;
            Times::Several((0..n).map(|i| (s.frame, if i == n / 2 { s.off } else { at(i) })).collect())
        }
        _ => Times::Now,
    }
}

/// How far anything moves while the shutter is open, in pixels of the result.
fn way(c: &Ctx, look: &Look, open: f32) -> f32 {
    const PARTS: usize = 4;
    let (w, h) = c.frame_size();
    let at = |i: usize| crate::comp::Scene { off: c.scene.off + (i as f32 / PARTS as f32 - 0.5) * open, ..*c.scene };
    let moments: Vec<_> = (0..=PARTS).map(at).collect();
    let long = |place: &dyn Fn(&crate::comp::Scene) -> crate::geom::Affine| {
        let all: Vec<_> = moments.iter().map(place).collect();
        let Some(home) = all[PARTS / 2].invert() else { return 0.0 };
        let corner = |(x, y): (f32, f32)| {
            let from = home.apply(x, y);
            let to: Vec<_> = all.iter().map(|m| m.apply(from.0, from.1)).collect();
            to.windows(2).map(|p| (p[0].0 - p[1].0).hypot(p[0].1 - p[1].1)).sum::<f32>()
        };
        [(0.0, 0.0), (w, 0.0), (w, h), (0.0, h)].map(corner).into_iter().fold(0.0, f32::max)
    };
    let layers = (0..c.scene.shot.layers.len()).filter(|i| c.scene.shot.shown(*i));
    let layers = layers.map(|i| long(&|s| s.on_screen(i))).fold(long(&|s| s.camera(1.0)), f32::max);
    let moved = look.nodes.iter().filter(|n| n.kind == Kind::Transform && !n.muted);
    moved.map(|n| long(&|s| shape::transform(&Ctx { node: n, scene: s, ..*c }))).fold(layers, f32::max)
}

/// Adds the picture of one more moment to what there is of those before it.
/// `n` is how many there are.
pub fn gather(c: &Ctx, at: Moment, n: usize, before: Option<Pic>, pic: Option<&Pic>) -> Pic {
    let mut out = before.unwrap_or_else(|| Pic::new(c.rect));
    let Some(pic) = pic else { return out };
    let x0 = out.rect.x0;
    let nothing = Pic::new(c.rect);
    let pic = if pic.rect.is_empty() { &nothing } else { pic };
    if c.node.kind == Kind::MotionBlur {
        let k = 1.0 / n as f32;
        out.rows(|y, row| {
            for (i, d) in row.iter_mut().enumerate() {
                let p = pic.at(x0 + i as i32, y);
                (0..4).for_each(|c| d[c] += p[c] * k);
            }
        });
        return out;
    }
    let gap = c.number("gap").round().max(1.0);
    let which = ((at.0 as f32 - c.scene.frame as f32).abs() / gap).round() as i32;
    let k = c.part("first") * c.part("keep").powi(which - 1);
    let tint = c.part("tint");
    let colour = c.colour("colour");
    // Light adds up. Other copies cover what is further away.
    let mode = if c.choice("place") == 2 { BlendMode::Screen } else { BlendMode::Normal };
    out.rows(|y, row| {
        for (i, d) in row.iter_mut().enumerate() {
            let p = pic.at(x0 + i as i32, y);
            if p[3] * k > 0.0 {
                let own = |i: usize| if i == 3 { p[3] } else { p[i] + (colour[i] * p[3] - p[i]) * tint };
                *d = over(*d, std::array::from_fn(|i| own(i) * k), mode, false);
            }
        }
    });
    out
}

pub fn echo(c: &Ctx, src: &Pic, ghosts: Option<&Pic>) -> Pic {
    let mut out = src.cropped(c.rect);
    let Some(ghosts) = ghosts else { return out };
    let place = c.choice("place");
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        for (i, d) in row.iter_mut().enumerate() {
            let g = ghosts.at(x0 + i as i32, y);
            if g[3] > 0.0 {
                *d = match place {
                    0 => over(g, *d, BlendMode::Normal, false),
                    1 => over(*d, g, BlendMode::Normal, false),
                    _ => over(*d, g, BlendMode::Screen, false),
                };
            }
        }
    });
    out
}

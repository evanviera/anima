//! Blurs, and what a lens does to a picture.

use super::color::luma;
use super::{tinted, Ctx};
use crate::geom::IRect;
use crate::pic::{self, blend_at, blur_reach, sample, straight, with_alpha, Pic, CLEAR};

/// Furthest corner of a rectangle from a point.
fn furthest(r: IRect, p: (f32, f32)) -> f32 {
    let dx = (r.x0 as f32 - p.0).abs().max((r.x1 as f32 - p.0).abs());
    let dy = (r.y0 as f32 - p.1).abs().max((r.y1 as f32 - p.1).abs());
    dx.hypot(dy)
}

pub fn blur_needs(c: &Ctx) -> IRect {
    let size = c.px("size");
    match c.choice("type") {
        0 => c.rect.inflate(blur_reach(size / 2.0)),
        1 => {
            let (dx, dy) = c.direction("angle");
            let more = |d: f32| (d * size).abs().ceil() as i32 / 2 + 3;
            let (x, y) = (more(dx), more(dy));
            let r = c.rect;
            IRect::new(r.x0 - x, r.y0 - y, r.x1 + x, r.y1 + y)
        }
        _ => {
            let k = zoom_per_pixel(c) / 2.0;
            c.rect.inflate((furthest(c.rect, c.point("x", "y")) * k).min(1e6) as i32 + 3)
        }
    }
}

/// Length of the zoom blur for every pixel away from its centre.
fn zoom_per_pixel(c: &Ctx) -> f32 {
    let (w, h) = c.frame_size();
    (c.px("size") / (w.hypot(h) / 2.0)).min(1.8)
}

pub fn blur(c: &Ctx, src: &Pic) -> Pic {
    let size = c.px("size");
    if size < 0.1 {
        return src.cropped(c.rect);
    }
    match c.choice("type") {
        0 => pic::blur(src, size / 2.0, size / 2.0).cropped(c.rect),
        1 => {
            let (dx, dy) = c.direction("angle");
            along(src, c.rect, size, |x, y, t| (x + dx * size * t, y + dy * size * t))
        }
        _ => {
            let (cx, cy) = c.point("x", "y");
            let k = zoom_per_pixel(c);
            let longest = furthest(src.rect, (cx, cy)) * k;
            along(src, c.rect, longest, |x, y, t| {
                let s = (k * t).exp();
                (cx + (x - cx) * s, cy + (y - cy) * s)
            })
        }
    }
}

/// Averages along a path; `place` gives the point for t from -0.5 to 0.5.
/// First few steps close together, then a few of those far apart: a hundred
/// samples for the price of twenty.
fn along(src: &Pic, rect: IRect, length: f32, place: impl Fn(f32, f32, f32) -> (f32, f32) + Sync) -> Pic {
    let n = length.ceil().clamp(2.0, 900.0);
    let near = n.sqrt().ceil() as i32;
    let far = (n / near as f32).ceil() as i32;
    let pass = |src: &Pic, rect: IRect, count: i32, step: f32| {
        Pic::from_fn(rect, |x, y| {
            let mut sum = CLEAR;
            for i in 0..count {
                let t = (i as f32 - (count - 1) as f32 / 2.0) * step;
                let (sx, sy) = place(x as f32 + 0.5, y as f32 + 0.5, t);
                let p = blend_at(src, sx, sy);
                (0..4).for_each(|c| sum[c] += p[c]);
            }
            sum.map(|v| v / count as f32)
        })
    };
    let step = 1.0 / (near * far) as f32;
    let first = pass(src, src.rect, near, step);
    pass(&first, rect, far, step * near as f32)
}

/// How much further out a pixel looks for its colour, at distance `r` from
/// the middle (1 is the corner).
fn bent(c: &Ctx, r: f32) -> f32 {
    1.0 + 0.35 * c.part("bend") * r * r
}

pub fn lens_needs(c: &Ctx) -> IRect {
    let (w, h) = c.frame_size();
    let half = w.hypot(h) / 2.0;
    let far = furthest(c.rect, (w / 2.0, h / 2.0));
    let r = far / half;
    c.rect.inflate((far * (bent(c, r) - 1.0).max(0.0) + c.px("fringe") * r * r).min(1e6) as i32 + 3)
}

pub fn lens(c: &Ctx, src: &Pic) -> Pic {
    let (w, h) = c.frame_size();
    let (cx, cy) = (w / 2.0, h / 2.0);
    let half = w.hypot(h) / 2.0;
    let fringe = c.px("fringe") / half;
    let bend = c.number("bend") != 0.0;
    let mut out = if bend || fringe > 0.0 {
        Pic::from_fn(c.rect, |x, y| {
            let (dx, dy) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
            let r = dx.hypot(dy) / half;
            let k = bent(c, r);
            let at = |k: f32| sample(src, cx + dx * k, cy + dy * k);
            let mid = at(k);
            if fringe <= 0.0 {
                return mid;
            }
            // Red a little larger, blue a little smaller than the rest.
            let (red, blue) = (at(k - fringe * r), at(k + fringe * r));
            [red[0], mid[1], blue[2], red[3].max(mid[3]).max(blue[3])]
        })
    } else {
        src.cropped(c.rect)
    };
    let dark = c.part("dark");
    if dark > 0.0 {
        let (open, soft) = (c.part("open"), c.part("soft"));
        out.rows(|y, row| {
            for (i, p) in row.iter_mut().enumerate() {
                let (dx, dy) = ((c.rect.x0 + i as i32) as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
                let t = ((dx.hypot(dy) / half - open) / soft + 0.5).clamp(0.0, 1.0);
                let k = 1.0 - dark * t * t * (3.0 - 2.0 * t);
                *p = [p[0] * k, p[1] * k, p[2] * k, p[3]];
            }
        });
    }
    out
}

/// How far the colours come apart at most, in pixels of the result, and at
/// `(x, y)`: the way red goes. Blue goes the other way.
fn apart(c: &Ctx) -> impl Fn(f32, f32) -> (f32, f32) {
    let size = c.px("size");
    let (dx, dy) = c.direction("angle");
    let (cx, cy) = c.point("x", "y");
    let (w, h) = c.frame_size();
    let half = w.hypot(h) / 2.0;
    let aside = c.choice("type") == 1;
    move |x, y| {
        if aside {
            return (dx * size, dy * size);
        }
        let (x, y) = (x - cx, y - cy);
        let r = x.hypot(y) / half;
        // More and more towards the corners, and not without end after them.
        let k = size * r.min(1.5) / half * (1.5 / r.max(1.5));
        (x * k, y * k)
    }
}

pub fn fringes_needs(c: &Ctx) -> IRect {
    c.rect.inflate((c.px("size") * 2.25).ceil() as i32 + 3)
}

pub fn fringes(c: &Ctx, src: &Pic) -> Pic {
    let size = c.px("size");
    if size < 0.05 {
        return src.cropped(c.rect);
    }
    let apart = apart(c);
    if !c.is_on("smooth") {
        return Pic::from_fn(c.rect, |x, y| {
            let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
            let (dx, dy) = apart(x, y);
            let (red, mid, blue) = (sample(src, x - dx, y - dy), sample(src, x, y), sample(src, x + dx, y + dy));
            [red[0], mid[1], blue[2], red[3].max(mid[3]).max(blue[3])]
        });
    }
    // From red over green to blue, each fading into the next.
    let n = (size * 1.5).ceil().clamp(4.0, 24.0) as i32 | 1;
    let steps: Vec<(f32, [f32; 3])> = (0..n)
        .map(|i| {
            let t = 2.0 * i as f32 / (n - 1) as f32 - 1.0;
            (t, [-1.0, 0.0, 1.0].map(|at: f32| (1.0 - (t - at).abs()).max(0.0)))
        })
        .collect();
    let total: [f32; 3] = std::array::from_fn(|c| steps.iter().map(|s| s.1[c]).sum());
    Pic::from_fn(c.rect, |x, y| {
        let (x, y) = (x as f32 + 0.5, y as f32 + 0.5);
        let (dx, dy) = apart(x, y);
        let (mut light, mut cover) = ([0f32; 3], [0f32; 3]);
        for (t, k) in &steps {
            let p = blend_at(src, x + dx * t, y + dy * t);
            for c in 0..3 {
                light[c] += p[c] * k[c];
                cover[c] += p[3] * k[c];
            }
        }
        let a = (0..3).map(|c| cover[c] / total[c]).fold(0.0, f32::max).min(1.0);
        [light[0] / total[0], light[1] / total[1], light[2] / total[2], a]
    })
}

pub fn vignette(c: &Ctx, src: &Pic) -> Pic {
    let (w, h) = c.frame_size();
    let (cx, cy) = c.point("x", "y");
    let (open, soft, mode, colour) = (c.part("open"), c.part("soft"), c.blend("mode"), c.colour("colour"));
    // From the shape of the frame to an oval that touches its sides.
    let power = 2.0 + 10.0 * (1.0 - c.part("round")).powi(2);
    let mut out = src.cropped(c.rect);
    let x0 = c.rect.x0;
    out.rows(|y, row| {
        let v = ((y as f32 + 0.5 - cy) / (h / 2.0)).abs();
        for (i, p) in row.iter_mut().enumerate().filter(|(_, p)| p[3] > 0.0) {
            let u = (((x0 + i as i32) as f32 + 0.5 - cx) / (w / 2.0)).abs();
            let r = if power == 2.0 { u.hypot(v) } else { (u.powf(power) + v.powf(power)).powf(1.0 / power) };
            let t = ((r - open) / soft + 0.5).clamp(0.0, 1.0);
            *p = tinted(*p, colour, t * t * (3.0 - 2.0 * t), mode);
        }
    });
    out
}

/// Spread of the blur that "clarity" compares with.
fn wide(c: &Ctx) -> f32 {
    let (w, h) = c.frame_size();
    w.hypot(h) * 0.018
}

pub fn sharpen_needs(c: &Ctx) -> IRect {
    let far = if c.number("clarity") == 0.0 { 0.0 } else { wide(c) };
    c.rect.inflate(blur_reach(far.max(c.px("size"))))
}

pub fn sharpen(c: &Ctx, src: &Pic) -> Pic {
    let (amount, clarity, skip) = (c.part("amount"), c.part("clarity"), c.part("skip"));
    let mut out = src.cropped(c.rect);
    let x0 = c.rect.x0;
    // Without the opacity, so that nothing happens where paint ends.
    let sigma = c.px("size");
    let fine = (amount > 0.0 && sigma > 0.05).then(|| pic::blur(src, sigma, sigma));
    let far = (clarity != 0.0).then(|| pic::blur(src, wide(c), wide(c)));
    out.rows(|y, row| {
        for (i, p) in row.iter_mut().enumerate().filter(|(_, p)| p[3] > 0.0) {
            let x = x0 + i as i32;
            // By brightness alone, which leaves the colours what they are.
            let (mut new, k) = (straight(*p), pic::shine(*p));
            let l = luma(new);
            if let Some(b) = &fine {
                let d = l - luma(straight(b.at(x, y)));
                let k = if skip > 0.0 { ((d.abs() - skip * 0.5) / skip).clamp(0.0, 1.0) } else { 1.0 };
                new = new.map(|v| v + d * amount * 2.0 * k);
            }
            if let Some(b) = &far {
                // Black and white have nowhere to go.
                let d = (l - luma(straight(b.at(x, y)))) * clarity * 2.4 * l * (1.0 - l);
                new = new.map(|v| v + d);
            }
            *p = with_alpha(new.map(|v| v.clamp(0.0, 1.0) * k), p[3]);
        }
    });
    out
}

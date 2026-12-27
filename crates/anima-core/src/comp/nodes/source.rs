//! Nodes that make a picture out of nothing: files, colours, noise.

use super::{noise, Ctx};
use crate::comp::{File, Value};
use crate::geom::{Affine, IRect};
use crate::pic::{warp, with_alpha, Pic, CLEAR};
use std::sync::Arc;

/// The file a "Picture" node shows at this frame.
pub fn file_at<'a>(c: &Ctx<'a>) -> Option<&'a Arc<File>> {
    let Some(Value::Pictures(files)) = c.node.value("files") else { return None };
    if files.is_empty() {
        return None;
    }
    let at = c.scene.frame as usize / c.number("hold").round().max(1.0) as usize;
    match c.choice("after") {
        0 => files.get(at % files.len()),
        1 => files.get(at.min(files.len() - 1)),
        _ => files.get(at),
    }
}

pub fn picture(c: &Ctx) -> Pic {
    let Some(file) = file_at(c) else { return Pic::new(c.rect) };
    let pixels = file.pixels();
    let (w, h, px) = &*pixels;
    if *w == 0 || *h == 0 {
        return Pic::new(c.rect);
    }
    let rect = IRect::from_size(*w, *h);
    let (w, h) = (*w as f32, *h as f32);
    let (fw, fh) = (c.scene.project.width as f32, c.scene.project.height as f32);
    let fit = match c.choice("fit") {
        0 => (fw / w).max(fh / h),
        1 => (fw / w).min(fh / h),
        _ => 1.0,
    };
    let k = fit * c.part("size");
    let tiles = c.choice("fit") == 3;
    // Tiles start in the corner, everything else is in the middle.
    let (cx, cy) = if tiles { (0.0, 0.0) } else { ((fw - w * k) / 2.0, (fh - h * k) / 2.0) };
    let m = Affine::scale(k, k).then(&Affine::translate(cx + c.number("x"), cy + c.number("y")));
    let m = match c.is_on("camera") {
        true => m.then(&c.scene.camera(1.0)),
        false => m.then(&c.scene.reduce()),
    };
    let pic = Pic::from_px(rect, px);
    let Some(inv) = m.invert() else { return Pic::new(c.rect) };
    if !tiles {
        // The colours at the edge go on, so that enlarging does not make the
        // edge see-through; then what is outside is cut off.
        let more = pic.rect.inflate(if k == 1.0 { 0 } else { 4 });
        let (x1, y1) = (rect.x1 - 1, rect.y1 - 1);
        let pic = match more == rect {
            true => pic,
            false => Pic::from_fn(more, |x, y| pic.at(x.clamp(0, x1), y.clamp(0, y1))),
        };
        let mut out = warp(&pic, &m, c.rect);
        let size = m.a.hypot(m.b);
        let x0 = c.rect.x0;
        out.rows(|y, row| {
            for (i, p) in row.iter_mut().enumerate().filter(|(_, p)| p[3] > 0.0) {
                let (x, y) = inv.apply((x0 + i as i32) as f32 + 0.5, y as f32 + 0.5);
                let (dx, dy) = (x.min(w - x) * size + 0.5, y.min(h - y) * size + 0.5);
                if dx < 1.0 || dy < 1.0 {
                    let k = dx.clamp(0.0, 1.0) * dy.clamp(0.0, 1.0);
                    *p = p.map(|v| v * k);
                }
            }
        });
        return out;
    }
    // As many copies as it takes, side by side so that there are no seams.
    // Reduced first, so that small tiles do not make a huge picture.
    let mut pic = pic;
    let mut inv = inv;
    while inv.a.hypot(inv.b).max(inv.c.hypot(inv.d)) >= 2.0
        && pic.rect.width() % 2 == 0
        && pic.rect.height() % 2 == 0
        && pic.rect.width() > 2
        && pic.rect.height() > 2
    {
        pic = pic.half();
        inv = inv.then(&Affine::scale(0.5, 0.5));
    }
    let (w, h) = (pic.rect.width(), pic.rect.height());
    let shrink = inv.a.hypot(inv.b).max(inv.c.hypot(inv.d));
    let taps = shrink.ceil().clamp(1.0, 4.0) as i32;
    Pic::from_fn(c.rect, |x, y| {
        let mut sum = CLEAR;
        for i in 0..taps * taps {
            let (ox, oy) = ((i % taps) as f32 + 0.5, (i / taps) as f32 + 0.5);
            let (sx, sy) = inv.apply(x as f32 + ox / taps as f32, y as f32 + oy / taps as f32);
            let (sx, sy) = (sx - 0.5, sy - 0.5);
            let (fx, fy) = (sx.floor(), sy.floor());
            let (ax, ay, ix, iy) = (sx - fx, sy - fy, fx as i32, fy as i32);
            for (dx, dy, k) in
                [(0, 0, (1.0 - ax) * (1.0 - ay)), (1, 0, ax * (1.0 - ay)), (0, 1, (1.0 - ax) * ay), (1, 1, ax * ay)]
            {
                let p = pic.at(ix.saturating_add(dx).rem_euclid(w), iy.saturating_add(dy).rem_euclid(h));
                (0..4).for_each(|c| sum[c] += p[c] * k);
            }
        }
        sum.map(|v| v / (taps * taps) as f32)
    })
}

pub fn colour(c: &Ctx) -> Pic {
    let (a, b) = (with_alpha(c.colour("a"), c.part("a_opacity")), with_alpha(c.colour("b"), c.part("b_opacity")));
    if c.choice("type") == 0 {
        return Pic::filled(c.rect, a);
    }
    let (w, h) = c.frame_size();
    let (cx, cy) = c.point("x", "y");
    let (dx, dy) = c.direction("angle");
    // At 100 % the change goes from one edge of the frame to the other, or
    // from the middle to the corners.
    let length =
        c.part("length") * if c.choice("type") == 1 { (dx * w).abs() + (dy * h).abs() } else { w.hypot(h) / 2.0 };
    let round = c.choice("type") == 2;
    Pic::from_fn(c.rect, |x, y| {
        let (x, y) = (x as f32 + 0.5 - cx, y as f32 + 0.5 - cy);
        let t = if round { x.hypot(y) / length } else { (x * dx + y * dy) / length + 0.5 };
        crate::pic::mix(a, b, t.clamp(0.0, 1.0))
    })
}

pub fn clouds(c: &Ctx) -> Pic {
    let colour = c.colour("colour");
    let time = c.scene.seconds();
    let size = c.number("size");
    let (sx, sy) = (1.0 / (size * c.part("stretch")), 1.0 / size);
    let (ox, oy) = (c.number("drift_x") * time, c.number("drift_y") * time);
    let z = c.part("change") * time;
    let seed = (c.number("seed").round() as u32).wrapping_mul(101);
    let (detail, amount) = (c.number("detail"), c.part("amount"));
    // The noise itself is within about -0.6..=0.6.
    let gain = 0.8 + 6.0 * c.part("contrast").powi(2);
    let solid = c.is_on("solid");
    let place = match c.is_on("camera") {
        true => c.scene.camera(1.0),
        false => c.scene.reduce(),
    };
    let Some(inv) = place.invert() else { return Pic::new(c.rect) };
    Pic::from_fn(c.rect, |x, y| {
        let (x, y) = inv.apply(x as f32 + 0.5, y as f32 + 0.5);
        let n = noise::clouds((x - ox) * sx, (y - oy) * sy, z, detail, seed);
        let v = ((n * gain) + 0.5 + (amount - 0.5) * (1.0 + 1.3 * gain)).clamp(0.0, 1.0);
        if solid {
            [colour[0] * v, colour[1] * v, colour[2] * v, 1.0]
        } else {
            with_alpha(colour, v)
        }
    })
}

pub fn shape(c: &Ctx) -> Pic {
    let colour = c.colour("colour");
    let (w, h) = (c.scene.project.width as f32, c.scene.project.height as f32);
    let (cx, cy) = (c.part("x") * w, c.part("y") * h);
    let (rx, ry) = (c.part("width") * w / 2.0, c.part("height") * h / 2.0);
    let (s, co) = c.number("turn").to_radians().sin_cos();
    let oval = c.choice("type") == 0;
    let round = c.part("round") * rx.min(ry);
    let invert = c.is_on("invert");
    let place = match c.is_on("camera") {
        true => c.scene.camera(1.0),
        false => c.scene.reduce(),
    };
    let Some(inv) = place.invert() else { return Pic::new(c.rect) };
    // At least as wide as a pixel of the result.
    let soft = c.number("soft").max(inv.a.hypot(inv.b));
    let empty = rx <= 0.0 || ry <= 0.0;
    Pic::from_fn(c.rect, |x, y| {
        let (x, y) = inv.apply(x as f32 + 0.5, y as f32 + 0.5);
        let (x, y) = (x - cx, y - cy);
        let (x, y) = ((x * co + y * s).abs(), (y * co - x * s).abs());
        // How far it is from the edge, below 0 inside.
        let far = if empty {
            f32::MAX
        } else if oval {
            // Exact on the axes, and close to it everywhere else.
            let k = (x / rx).hypot(y / ry);
            let slope = (x / (rx * rx)).hypot(y / (ry * ry));
            if slope > 0.0 {
                (k * (k - 1.0) / slope).max(-rx.min(ry))
            } else {
                -rx.min(ry)
            }
        } else {
            let (u, v) = (x - rx + round, y - ry + round);
            u.max(0.0).hypot(v.max(0.0)) + u.max(v).min(0.0) - round
        };
        let t = (0.5 - far / soft).clamp(0.0, 1.0);
        let k = t * t * (3.0 - 2.0 * t);
        with_alpha(colour, if invert { 1.0 - k } else { k })
    })
}

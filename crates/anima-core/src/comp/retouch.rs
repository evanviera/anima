//! What nodes do to a picture, done to a drawing for good: the adjustments and
//! filters for painting.

use super::eval::{go_on, Scene};
use super::nodes::{self, Ctx};
use super::{Kind, Node, Value};
use crate::doc::Project;
use crate::geom::IRect;
use crate::image::{tile_rect, Image, Px};
use crate::mask::Mask;
use crate::pic::{straight, with_alpha, Pic};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// Where a drawing is and what of it may change.
#[derive(Clone, Copy)]
pub struct Ground<'a> {
    pub project: &'a Project,
    pub shot: usize,
    pub frame: u32,
    /// All that is seen. What is painted up to its border counts as going on
    /// behind it, so that a blur does not fade there.
    pub stage: IRect,
    pub mask: Option<&'a Mask>,
    /// Paint keeps the shape it has.
    pub lock: bool,
}

impl Node {
    /// The same number for nodes that do the same.
    pub fn settings(&self) -> u64 {
        let mut h = DefaultHasher::new();
        format!("{:?}{:?}", self.kind, self.values).hash(&mut h);
        h.finish()
    }

    fn is_zero(&self, keys: &[&str]) -> bool {
        keys.iter().all(|k| matches!(self.value(k), Some(Value::Number(v)) if v.value.abs() < 1e-4))
    }

    /// Whether it leaves every picture as it is.
    pub fn does_nothing(&self) -> bool {
        match self.kind {
            Kind::Adjust | Kind::Levels | Kind::Curves | Kind::Balance => {
                self.values == Node::new(self.kind, self.pos).values
            }
            Kind::Blur | Kind::LensBlur => self.is_zero(&["size"]),
            Kind::Sharpen => self.is_zero(&["amount", "clarity"]),
            Kind::Grain => self.is_zero(&["amount"]),
            _ => false,
        }
    }

    /// What it makes of a drawing. None if that stays the same.
    pub fn retouch(&self, image: &Image, on: Ground) -> Option<Image> {
        let inked = image.tile_bounds();
        if inked.is_empty() || self.does_nothing() {
            return None;
        }
        let on = Ground { stage: border(image, on.stage), ..on };
        let shot = on.project.shots.get(on.shot)?;
        let scene = Scene { paper: false, ..Scene::new(on.project, shot, on.frame) };
        let ctx = |rect: IRect| Ctx { node: self, scene: &scene, rect, seen: rect, apart: false };
        let made = |rect: IRect, ends: bool| {
            let c = ctx(rect);
            let need = nodes::needs(&c, 0);
            let mut from = Pic::from_px(need, &image.read_rect(need));
            if ends && need != rect {
                from = go_on(from, on.stage, None);
            }
            let sockets = self.kind.spec().inputs.len();
            let inputs: Vec<_> = std::iter::once(Some(Arc::new(from))).chain((1..sockets).map(|_| None)).collect();
            nodes::run(&c, &inputs)
        };
        // Paint gets as far as a pixel looks for it.
        let mut to = nodes::needs(&ctx(inked), 0).intersect(&on.project.sheet().union(&inked));
        if on.lock {
            to = inked;
        }
        if let Some(m) = on.mask {
            to = to.intersect(&m.bounds());
        }
        // What ends with the paper still does, and leaves nothing around it.
        let content = image.content_bounds();
        if content.intersect(&on.stage) == content {
            to = to.intersect(&on.stage);
        }
        let mut out = image.clone();
        let mut put = |rect: IRect, ends: bool| {
            if !rect.is_empty() {
                let pic = made(rect, ends);
                write(&mut out, &pic, &on);
            }
        };
        let seen = to.intersect(&on.stage);
        if seen == to || seen.is_empty() {
            put(to, !seen.is_empty());
        } else {
            put(seen, true);
            // Out there is only what was painted.
            put(IRect::new(to.x0, to.y0, to.x1, seen.y0), false);
            put(IRect::new(to.x0, seen.y1, to.x1, to.y1), false);
            put(IRect::new(to.x0, seen.y0, seen.x0, seen.y1), false);
            put(IRect::new(seen.x1, seen.y0, to.x1, seen.y1), false);
        }
        (!out.same_pixels(image)).then_some(out)
    }
}

/// Where the paper of a drawing ends. A background that is larger than all that
/// is seen ends where it does, on each side that it fills from corner to
/// corner. Around anything else there is still room.
fn border(image: &Image, stage: IRect) -> IRect {
    let c = image.content_bounds();
    if c.intersect(&stage) != stage {
        return stage;
    }
    let full = |r: IRect| (r.y0..r.y1).all(|y| (r.x0..r.x1).all(|x| image.get(x, y)[3] > 0));
    let side = |r: IRect, to: i32, usual: i32| if full(r) { to } else { usual };
    IRect::new(
        side(IRect::new(c.x0, c.y0, c.x0 + 1, c.y1), c.x0, stage.x0),
        side(IRect::new(c.x0, c.y0, c.x1, c.y0 + 1), c.y0, stage.y0),
        side(IRect::new(c.x1 - 1, c.y0, c.x1, c.y1), c.x1, stage.x1),
        side(IRect::new(c.x0, c.y1 - 1, c.x1, c.y1), c.y1, stage.y1),
    )
}

/// Puts a finished part into the drawing, as far as the mask lets it.
fn write(out: &mut Image, pic: &Pic, on: &Ground) {
    let part = pic.rect;
    out.update_tiles(part, |key, px| {
        let tile = tile_rect(key);
        let r = tile.intersect(&part);
        for y in r.y0..r.y1 {
            let from = &pic.row(y)[(r.x0 - part.x0) as usize..];
            let at = ((y - tile.y0) * tile.width() + r.x0 - tile.x0) as usize;
            for (i, (d, p)) in px[at..at + r.width() as usize].iter_mut().zip(from).enumerate() {
                let k = on.mask.map_or(255, |m| m.get(r.x0 + i as i32, y)) as f32 / 255.0;
                if k <= 0.0 {
                    continue;
                }
                let old = d.map(|c| c as f32 / 255.0);
                let new = match on.lock {
                    true if p[3] <= 0.0 => old,
                    true => with_alpha(straight(*p), old[3]),
                    false => crate::pic::limited(*p),
                };
                let to: Px = std::array::from_fn(|c| ((old[c] + (new[c] - old[c]) * k) * 255.0 + 0.5) as u8);
                *d = [to[0].min(to[3]), to[1].min(to[3]), to[2].min(to[3]), to[3]];
            }
        }
    });
}

/// How much paint there is of each brightness, from black to white.
pub fn histogram(image: &Image, mask: Option<&Mask>) -> [f32; 256] {
    let mut out = [0f32; 256];
    for (key, t) in image.tiles() {
        let r = tile_rect(key);
        for (i, p) in t.px().iter().enumerate().filter(|(_, p)| p[3] > 0) {
            let k = mask.map_or(255, |m| m.get(r.x0 + i as i32 % r.width(), r.y0 + i as i32 / r.width()));
            if k > 0 {
                let l = 0.299 * p[0] as f32 + 0.587 * p[1] as f32 + 0.114 * p[2] as f32;
                out[(l * 255.0 / p[3] as f32).min(255.0) as usize] += p[3] as f32 * k as f32 / 65025.0;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::comp::Curve;

    fn ground(p: &Project) -> Ground<'_> {
        Ground { project: p, shot: 0, frame: 0, stage: p.canvas(), mask: None, lock: false }
    }
    fn painted(r: IRect, c: Px) -> Image {
        Image::from_pixels(r, &vec![c; r.area()])
    }

    #[test]
    fn a_colour_change_stays_in_the_paint_and_in_the_selection() {
        let p = Project::new("p", 300, 200, 24.0);
        let i = painted(IRect::new(10, 10, 60, 60), [200, 40, 40, 255]);
        let mut n = Node::new(Kind::Adjust, [0.0; 2]);
        assert!(n.does_nothing() && n.retouch(&i, ground(&p)).is_none());
        n.set_number("saturation", -100.0);
        let grey = n.retouch(&i, ground(&p)).unwrap();
        let [r, g, b, a] = grey.get(20, 20);
        assert!(r == g && g == b && a == 255 && r > 60 && r < 110, "{r} {g} {b}");
        assert_eq!(grey.get(5, 5), [0; 4]);
        let half = Mask::full(IRect::new(0, 0, 30, 200));
        let part = n.retouch(&i, Ground { mask: Some(&half), ..ground(&p) }).unwrap();
        assert_eq!((part.get(20, 20), part.get(40, 20)), (grey.get(20, 20), i.get(40, 20)));
        let away = Mask::full(IRect::new(100, 100, 130, 130));
        assert!(n.retouch(&i, Ground { mask: Some(&away), ..ground(&p) }).is_none());
    }

    #[test]
    fn a_blur_reaches_out_but_does_not_fade_at_the_border() {
        let p = Project::new("p", 300, 200, 24.0);
        let mut n = Node::new(Kind::Blur, [0.0; 2]);
        n.set_number("size", 20.0);
        let blot = painted(IRect::new(100, 80, 140, 120), [0, 0, 200, 255]);
        let soft = n.retouch(&blot, ground(&p)).unwrap();
        let [_, _, b, a] = soft.get(97, 100);
        assert!(a > 20 && a < 235 && b < a, "{b} {a}");
        assert_eq!(soft.get(20, 20), [0; 4]);
        // Its shape stays if that is locked.
        let locked = n.retouch(&painted(IRect::new(100, 80, 140, 120), [9, 0, 200, 255]), {
            Ground { lock: true, ..ground(&p) }
        });
        assert!(locked.is_none_or(|l| l.get(97, 100)[3] == 0 && l.get(100, 100)[3] == 255));
        // A background that ends with the paper goes on being one.
        let all = painted(p.canvas(), [90, 120, 60, 255]);
        let same = n.retouch(&all, ground(&p)).unwrap_or(all);
        assert_eq!((same.get(0, 0), same.get(299, 199)), ([90, 120, 60, 255], [90, 120, 60, 255]));
        assert_eq!(same.get(-3, 50), [0; 4]);
    }

    #[test]
    fn paint_past_the_paper_is_not_cut_off() {
        let p = Project::new("p", 300, 200, 24.0);
        let mut n = Node::new(Kind::Blur, [0.0; 2]);
        n.set_number("size", 16.0);
        let i = painted(IRect::new(-60, 50, 60, 120), [255, 255, 255, 255]);
        let soft = n.retouch(&i, ground(&p)).unwrap();
        assert_eq!((soft.get(-30, 80), soft.get(-1, 80), soft.get(0, 80)), ([255; 4], [255; 4], [255; 4]));
        assert!((20..235).contains(&soft.get(-60, 80)[3]));
    }

    #[test]
    fn a_background_larger_than_the_frame_keeps_its_edges() {
        let p = Project::new("p", 300, 200, 24.0);
        let mut n = Node::new(Kind::Blur, [0.0; 2]);
        n.set_number("size", 16.0);
        let c = [90, 120, 60, 255];
        let wide = painted(IRect::new(-200, 0, 500, 200), c);
        let same = n.retouch(&wide, ground(&p)).unwrap_or(wide);
        assert_eq!([same.get(-200, 100), same.get(0, 0), same.get(499, 199)], [c; 3]);
        assert_eq!((same.get(-203, 100), same.get(502, 100)), ([0; 4], [0; 4]));
        // One that is ragged on the left still fades there, and only there.
        let r = IRect::new(-200, 0, 500, 200);
        let px: Vec<Px> = (0..r.area()).map(|i| if i % 700 < 20 && i / 700 < 90 { [0; 4] } else { c }).collect();
        let soft = n.retouch(&Image::from_pixels(r, &px), ground(&p)).unwrap();
        assert!((20..235).contains(&soft.get(-200, 150)[3]) && (20..235).contains(&soft.get(-180, 40)[3]));
        assert_eq!([soft.get(499, 100), soft.get(499, 199), soft.get(100, 100)], [c; 3]);
    }

    #[test]
    fn a_line_from_top_to_bottom_inverts() {
        let p = Project::new("p", 300, 200, 24.0);
        let mut n = Node::new(Kind::Curves, [0.0; 2]);
        let plain: Curve = vec![(0.0, 0.0), (1.0, 1.0)];
        let down: Curve = vec![(0.0, 1.0), (1.0, 0.0)];
        n.set("curves", Value::Curves(Box::new([down, plain.clone(), plain.clone(), plain])));
        let i = painted(IRect::new(0, 0, 9, 9), [255, 0, 100, 255]);
        let [r, g, b, a] = n.retouch(&i, ground(&p)).unwrap().get(3, 3);
        assert!(r == 0 && g == 255 && (154..=156).contains(&b) && a == 255, "{r} {g} {b}");
    }

    #[test]
    fn brightness_is_counted() {
        let i = painted(IRect::new(0, 0, 10, 10), [255; 4]);
        let h = histogram(&i, None);
        assert!((h[255] - 100.0).abs() < 0.1 && h[..255].iter().all(|v| *v == 0.0));
        let m = Mask::full(IRect::new(0, 0, 5, 10));
        assert!((histogram(&i, Some(&m))[255] - 50.0).abs() < 0.1);
    }
}

//! The line around what is selected. After the magic wand it can have tens of
//! thousands of pieces, and it is on screen for as long as somebody paints in
//! the selection, so it is only made anew when it looks different.

use crate::app::Selection;
use anima_core::geom::Affine;
use anima_core::Mask;
use egui::epaint::tessellator::Tessellator;
use egui::{pos2, Color32, Mesh, Painter, Pos2, Rect, Shape};
use std::cell::RefCell;
use std::sync::Arc;

/// A piece of the line, along the edges of pixels.
pub type Edge = [(i32, i32); 2];

/// Edges between the selected and unselected pixels of a mask, as long as
/// possible.
pub fn outline(m: &Mask) -> Vec<Edge> {
    let r = m.bounds();
    let w = r.width() as usize;
    let (mut lying, mut standing) = (Vec::new(), Vec::new());
    // Which pixels are selected, with one that is not on each side.
    let (mut up, mut row) = (vec![false; w + 2], vec![false; w + 2]);
    // Where the edge to the left of a pixel began, if there is one.
    let mut from: Vec<Option<i32>> = vec![None; w + 1];
    for y in r.y0..=r.y1 {
        match m.row(r.x0, y, w).filter(|_| y < r.y1) {
            Some((_, v)) => row[1..=w].iter_mut().zip(v).for_each(|(on, v)| *on = *v >= 128),
            None => row.fill(false),
        }
        // Most rows are like the one before.
        if row == up {
            continue;
        }
        let mut start = None;
        for i in 0..=w {
            let edge = up[i + 1..].first().is_some_and(|u| *u != row[i + 1]);
            match (edge, start) {
                (true, None) => start = Some(i as i32),
                (false, Some(s)) => {
                    lying.push([(r.x0 + s, y), (r.x0 + i as i32, y)]);
                    start = None;
                }
                _ => {}
            }
        }
        for (i, from) in from.iter_mut().enumerate() {
            let x = r.x0 + i as i32;
            match (row[i] != row[i + 1], *from) {
                (true, None) => *from = Some(y),
                (false, Some(s)) => {
                    standing.push([(x, s), (x, y)]);
                    *from = None;
                }
                _ => {}
            }
        }
        std::mem::swap(&mut up, &mut row);
    }
    // Those that go on are next to each other.
    standing.sort_unstable();
    lying.extend(standing);
    lying
}

/// What was drawn last, and for what.
#[derive(Default)]
pub struct Drawn(RefCell<Option<(Key, Arc<Mesh>)>>);

#[derive(PartialEq)]
struct Key {
    /// Kept, so that nothing else can be in its place.
    mask: Arc<Mask>,
    m: Affine,
    clip: Rect,
    ppp: f32,
}

impl Key {
    fn is(&self, o: &Key) -> bool {
        Arc::ptr_eq(&self.mask, &o.mask) && (self.m, self.clip, self.ppp) == (o.m, o.clip, o.ppp)
    }
}

/// White with black dashes, visible on anything.
pub fn dashed(a: Pos2, b: Pos2, i: usize, mut add: impl FnMut(Shape)) {
    if a.distance(b) > 9.0 {
        add(Shape::line_segment([a, b], (1.0, Color32::WHITE)));
        Shape::dashed_line(&[a, b], (1.0, Color32::BLACK), 4.0, 4.0).into_iter().for_each(add);
    } else {
        add(Shape::line_segment(
            [a, b],
            (1.0, if (i / 3).is_multiple_of(2) { Color32::BLACK } else { Color32::WHITE }),
        ));
    }
}

/// The part of a line that can be seen, give or take a bit. The dashes stay
/// where they are.
fn visible(a: Pos2, b: Pos2, clip: &Rect) -> Option<(Pos2, Pos2)> {
    /// The length of a dash and what follows it.
    const STEP: f32 = 8.0;
    let clip = clip.expand(2.0);
    if !clip.intersects(Rect::from_two_pos(a, b)) {
        return None;
    }
    let (way, long) = (b - a, a.distance(b));
    let (mut t0, mut t1) = (0.0f32, 1.0f32);
    for (at, d, low, high) in [(a.x, way.x, clip.min.x, clip.max.x), (a.y, way.y, clip.min.y, clip.max.y)] {
        if d.abs() > 1e-6 {
            let (p, q) = ((low - at) / d, (high - at) / d);
            (t0, t1) = (t0.max(p.min(q)), t1.min(p.max(q)));
        }
    }
    if t0 >= t1 {
        return None;
    }
    let t0 = if long > 0.0 { (t0 * long / STEP).floor() * STEP / long } else { 0.0 };
    Some((a + way * t0, a + way * t1))
}

impl Drawn {
    /// `m` is from the layer to the screen.
    pub fn paint(&self, painter: &Painter, s: &Selection, m: &Affine) {
        let ctx = painter.ctx();
        let key = Key { mask: s.mask.clone(), m: *m, clip: painter.clip_rect(), ppp: ctx.pixels_per_point() };
        let mut last = self.0.borrow_mut();
        let mesh = match &*last {
            Some((k, mesh)) if k.is(&key) => mesh.clone(),
            _ => {
                let mesh = Arc::new(mesh(&s.outline, m, &key.clip, ctx));
                *last = Some((key, mesh.clone()));
                mesh
            }
        };
        painter.add(Shape::Mesh(mesh));
    }
}

fn mesh(outline: &[Edge], m: &Affine, clip: &Rect, ctx: &egui::Context) -> Mesh {
    let options = ctx.tessellation_options(|o| *o);
    let mut t = Tessellator::new(ctx.pixels_per_point(), options, [1, 1], Vec::new());
    t.set_clip_rect(*clip);
    let at = |p: (i32, i32)| {
        let p = m.apply(p.0 as f32, p.1 as f32);
        pos2(p.0, p.1)
    };
    let mut out = Mesh::default();
    for (i, [a, b]) in outline.iter().enumerate() {
        if let Some((a, b)) = visible(at(*a), at(*b), clip) {
            dashed(a, b, i, |s| t.tessellate_shape(s, &mut out));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::geom::IRect;

    /// How it was found before: every pixel, and the one next to it.
    fn plain(m: &Mask) -> Vec<Edge> {
        let r = m.bounds();
        let on = |x: i32, y: i32| m.get(x, y) >= 128;
        let mut out = Vec::new();
        for y in r.y0..=r.y1 {
            let mut start = None;
            for x in r.x0..=r.x1 {
                match (x < r.x1 && on(x, y - 1) != on(x, y), start) {
                    (true, None) => start = Some(x),
                    (false, Some(s)) => {
                        out.push([(s, y), (x, y)]);
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        for x in r.x0..=r.x1 {
            let mut start = None;
            for y in r.y0..=r.y1 {
                match (y < r.y1 && on(x - 1, y) != on(x, y), start) {
                    (true, None) => start = Some(y),
                    (false, Some(s)) => {
                        out.push([(x, s), (x, y)]);
                        start = None;
                    }
                    _ => {}
                }
            }
        }
        out
    }

    #[test]
    fn a_rectangle_has_four_edges() {
        let mut m = Mask::new(IRect::from_size(20, 20));
        for y in 3..9 {
            for x in 5..11 {
                m.data[y * 20 + x] = 255;
            }
        }
        let mut o = outline(&m);
        o.sort();
        assert_eq!(o, [[(5, 3), (5, 9)], [(5, 3), (11, 3)], [(5, 9), (11, 9)], [(11, 3), (11, 9)]]);
    }

    #[test]
    fn whole_rows_give_the_same_as_one_pixel_at_a_time() {
        let mut m = Mask::new(IRect::new(-7, -5, 90, 71));
        let mut n = 7u32;
        for (i, v) in m.data.iter_mut().enumerate() {
            n = n.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            // Specks above, a block with a hole below.
            let (x, y) = (i % 97, i / 97);
            let block =
                (10..80).contains(&x) && (40..76).contains(&y) && !((30..40).contains(&x) && (50..60).contains(&y));
            *v = if block || (y < 30 && (n >> 28) < 5) { 255 } else { (n >> 26) as u8 };
        }
        assert_eq!(outline(&m), plain(&m));
        for one in
            [Mask::new(IRect::from_size(9, 9)), Mask::full(IRect::new(3, 3, 4, 9)), Mask::new(IRect::from_size(0, 0))]
        {
            assert_eq!(outline(&one), plain(&one));
        }
    }

    #[test]
    fn only_what_can_be_seen_is_drawn() {
        let clip = Rect::from_min_max(pos2(0.0, 0.0), pos2(100.0, 100.0));
        assert!(visible(pos2(-50.0, -10.0), pos2(500.0, -10.0), &clip).is_none());
        assert!(visible(pos2(-50.0, 90.0), pos2(30.0, 400.0), &clip).is_none());
        let (a, b) = visible(pos2(-5000.0, 20.0), pos2(9000.0, 20.0), &clip).unwrap();
        assert!((-10.1..=-2.0).contains(&a.x) && (102.0..110.0).contains(&b.x), "{a:?} {b:?}");
        // The dashes do not move.
        assert!(((a.x + 5000.0) / 8.0).fract() < 1e-3, "{a:?}");
        let whole = (pos2(10.0, 10.0), pos2(20.0, 30.0));
        assert_eq!(visible(whole.0, whole.1, &clip), Some(whole));
    }
}

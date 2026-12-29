//! The layers of a shot as its camera sees them.

use crate::blend::{over, BlendMode};
use crate::geom::{Affine, IRect};
use crate::motion::join;
use crate::pic::{mix, warp_as, Outside, Pic, Rgba, CLEAR};
use crate::render::{drawn, flatten_reduced, group_end, Step};
use std::ops::Range;

/// Runs a compositing program through the camera. `place` takes each layer
/// from the paper to the result, which covers `rect`; layers that are further
/// away have a place of their own.
///
/// Layers that move together are put together first and then moved, which is
/// both quicker and cleaner than moving each and leaves no seams between them.
pub fn view(steps: &[Step], place: &dyn Fn(usize) -> Affine, rect: IRect, paper: Rgba) -> Pic {
    let v = View { steps, places: places(steps, place), rect };
    if let Some(m) = v.common(0..steps.len()) {
        let flat = flat(steps, &m, rect, paper);
        return if paper[3] > 0.0 { flat.map(|p| on(p, paper)) } else { flat };
    }
    let mut out = Pic::filled(rect, paper);
    v.run(0..steps.len(), &mut out, paper);
    out
}

/// Where each step takes what it draws: to its place on the paper, and from
/// there on to the result.
pub fn places(steps: &[Step], place: &dyn Fn(usize) -> Affine) -> Vec<Affine> {
    let mut around: Vec<Option<Affine>> = vec![None];
    let one = |s: &Step| {
        let now = *around.last().expect("groups are complete");
        match s {
            Step::Draw { layer, .. } => return now.map_or(place(*layer), |m| m.then(&place(*layer))),
            Step::Push { place, .. } => around.push(join(*place, now)),
            Step::Pop { .. } => {
                around.pop();
            }
        }
        Affine::IDENTITY
    };
    steps.iter().map(one).collect()
}

fn on(top: Rgba, low: Rgba) -> Rgba {
    let k = 1.0 - top[3];
    std::array::from_fn(|i| top[i] + low[i] * k)
}

/// Puts steps together on the paper and moves the result into place.
fn flat(steps: &[Step], m: &Affine, rect: IRect, paper: Rgba) -> Pic {
    let Some(inv) = m.invert() else { return Pic::new(rect) };
    // Far out, work on a reduced picture right away. It is as sharp as the
    // result can be and takes a fraction of the memory.
    let shrink = inv.a.hypot(inv.b).max(inv.c.hypot(inv.d));
    let level = (shrink.max(1.0).log2() + 1e-4).floor().min(7.0) as u32;
    let (drawn, near) = (drawn(steps), 4 << level);
    if drawn.is_empty() {
        return Pic::new(rect);
    }
    // Paper goes on past everything that is drawn. It has to end somewhere,
    // but not right at the paint, and not with an edge that gets sharpened:
    // that would be seen as a line.
    let (drawn, outside) = match paper[3] > 0.0 {
        true => (drawn.inflate(near), Outside::Frame),
        false => (drawn, Outside::Nothing),
    };
    let area = inv.map_rect(&rect).inflate(near).intersect(&drawn);
    let pic = flatten_reduced(steps, area, level, paper);
    let size = (1u32 << level) as f32;
    warp_as(&pic, &Affine::scale(size, size).then(m), rect, outside)
}

struct View<'a> {
    steps: &'a [Step],
    /// The place of everything that is drawn, by step.
    places: Vec<Affine>,
    rect: IRect,
}

impl View<'_> {
    /// The place of all layers in a range, if it is the same.
    fn common(&self, range: Range<usize>) -> Option<Affine> {
        let mut places = range.filter(|i| matches!(self.steps[*i], Step::Draw { .. })).map(|i| self.places[i]);
        let first = places.next().unwrap_or(Affine::IDENTITY);
        places.all(|p| p == first).then_some(first)
    }

    /// Draws steps onto `out`. `floor` is what erasing reveals.
    fn run(&self, range: Range<usize>, out: &mut Pic, floor: Rgba) {
        // Neighbours that move together and need nothing from below.
        let mut batch: Option<(Range<usize>, Affine)> = None;
        let mut at = range.start;
        while at < range.end {
            let item = at..(group_end(self.steps, at) + 1).min(range.end);
            at = item.end;
            let plain = |b: &BlendMode, atop: &bool| *b == BlendMode::Normal && !atop;
            let simple = match (&self.steps[item.start], &self.steps[item.end - 1]) {
                (Step::Draw { blend, atop, .. }, _) => plain(blend, atop),
                (Step::Push { copy: false, .. }, Step::Pop { blend, atop, .. }) => plain(blend, atop),
                _ => false,
            };
            let common = self.common(item.clone());
            if let (true, Some(m)) = (simple, common) {
                match &mut batch {
                    Some((r, place)) if *place == m => r.end = item.end,
                    _ => {
                        self.flush(batch.take(), out);
                        batch = Some((item, m));
                    }
                }
                continue;
            }
            self.flush(batch.take(), out);
            match (&self.steps[item.start], &self.steps[item.end - 1]) {
                (Step::Draw { layer, image, opacity, blend, atop }, _) => {
                    let alone = Step::Draw {
                        layer: *layer,
                        image: image.clone(),
                        opacity: 1.0,
                        blend: BlendMode::Normal,
                        atop: false,
                    };
                    let top = flat(&[alone], &self.places[item.start], self.rect, CLEAR);
                    combine(out, &top, *opacity, *blend, *atop, floor);
                }
                (Step::Push { copy, .. }, Step::Pop { opacity, blend, atop }) => {
                    let inner = item.start + 1..item.end - 1;
                    let mut top = match (copy, common) {
                        (true, _) => out.clone(),
                        (false, Some(m)) => flat(&self.steps[inner.clone()], &m, self.rect, CLEAR),
                        (false, None) => Pic::new(self.rect),
                    };
                    if *copy || common.is_none() {
                        self.run(inner, &mut top, if *copy { floor } else { CLEAR });
                    }
                    combine(out, &top, *opacity, *blend, *atop, floor);
                }
                _ => {} // not a complete group
            }
        }
        self.flush(batch, out);
    }

    fn flush(&self, batch: Option<(Range<usize>, Affine)>, out: &mut Pic) {
        if let Some((range, m)) = batch {
            let top = flat(&self.steps[range], &m, self.rect, CLEAR);
            combine(out, &top, 1.0, BlendMode::Normal, false, CLEAR);
        }
    }
}

/// Puts `top` on `out` the way a `Pop` step does.
fn combine(out: &mut Pic, top: &Pic, opacity: f32, blend: BlendMode, atop: bool, floor: Rgba) {
    out.rows(|y, row| {
        for (d, s) in row.iter_mut().zip(top.row(y)) {
            if blend == BlendMode::PassThrough {
                *d = mix(*d, *s, opacity);
                continue;
            }
            if s[3] <= 0.0 {
                continue;
            }
            let s = s.map(|c| c * opacity);
            *d = over(*d, s, blend, atop);
            if blend == BlendMode::Erase {
                (0..4).for_each(|i| d[i] += floor[i] * s[3]);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doc::{Instance, Layer, Project};
    use crate::image::{Image, Px};
    use crate::pic::warp;
    use crate::render::{colors, compose, flatten, steps};
    use std::sync::Arc;

    fn paint(c: Px, r: IRect) -> Layer {
        Layer::with_instances("p", 0, vec![Instance::new(Arc::new(Image::from_pixels(r, &vec![c; r.area()])), 1)])
    }

    /// Folders, clipping, fading, erasing: a bit of everything.
    fn busy() -> Project {
        let mut p = Project::new("p", 300, 200, 24.0);
        p.background = Some([200, 210, 90]);
        let mut shade = paint([0, 0, 90, 120], IRect::new(80, 20, 400, 170));
        shade.clip = true;
        shade.blend = BlendMode::Multiply;
        let mut inner = paint([0, 100, 0, 255], IRect::new(-90, 90, 150, 140));
        inner.depth = 1;
        let mut eraser = paint([0, 0, 0, 255], IRect::new(20, 100, 60, 120));
        eraser.depth = 1;
        eraser.blend = BlendMode::Erase;
        let mut folder = Layer::folder("f");
        folder.opacity = 0.6;
        let mut screen = paint([60, 60, 60, 255], IRect::new(130, 0, 200, 400));
        screen.blend = BlendMode::Screen;
        p.shot_mut(0).layers = [
            paint([255, 0, 0, 255], IRect::new(10, 10, 200, 180)),
            paint([0, 0, 200, 200], IRect::new(60, 60, 260, 160)),
            shade,
            inner,
            eraser,
            folder,
            screen,
        ]
        .into_iter()
        .map(Arc::new)
        .collect();
        p
    }

    fn close(a: &[Px], b: &[Px], by: u8) -> bool {
        a.len() == b.len() && a.iter().zip(b).all(|(a, b)| (0..4).all(|i| a[i].abs_diff(b[i]) <= by))
    }

    #[test]
    fn nothing_moved_looks_the_same() {
        let p = busy();
        let s = steps(&p.shots[0].layers, 0, &[], &colors(&p.shots[0].layers, 0, p.canvas()));
        let paper = crate::render::paper_rgba(p.background);
        let want = compose(&p, &p.shots[0], 0, true);
        assert!(view(&s, &|_| Affine::IDENTITY, p.canvas(), paper).to_px() == want);
        // The same one layer at a time, as if they moved differently.
        let far = |i: usize| Affine::translate(if i.is_multiple_of(2) { 0.0 } else { -0.0001 }, 0.0);
        let apart = view(&s, &far, p.canvas(), paper).to_px();
        assert!(close(&apart, &want, 1));
        let bare = view(&s, &far, p.canvas(), CLEAR).to_px();
        assert!(close(&bare, &compose(&p, &p.shots[0], 0, false), 1));
    }

    #[test]
    fn places_past_the_canvas_are_reached() {
        let p = busy();
        let s = steps(&p.shots[0].layers, 0, &[], &colors(&p.shots[0].layers, 0, p.canvas()));
        let area = IRect::new(-130, -40, 420, 390);
        let paper = crate::render::paper_rgba(p.background);
        let want = flatten(&s, area, p.background);
        let m = Affine::translate(130.0, 40.0);
        let got = view(&s, &|_| m, IRect::new(0, 0, 550, 430), paper);
        assert!(got.to_px() == want);
        assert_eq!(want[0], [200, 210, 90, 255]);
        assert_eq!(want[(100 + 40) * 550 + 130 - 80], [80, 144, 36, 255], "green, faded, left of the canvas");
    }

    #[test]
    fn reduced_pictures_match_large_ones() {
        let p = busy();
        let s = steps(&p.shots[0].layers, 0, &[], &colors(&p.shots[0].layers, 0, p.canvas()));
        let paper = crate::render::paper_rgba(p.background);
        for (k, by) in [(0.5, 1), (0.25, 1), (0.125, 1), (0.3, 14)] {
            let r = IRect::new(0, 0, (300.0 * k) as i32, (200.0 * k) as i32);
            let got = view(&s, &|_| Affine::scale(k, k), r, paper).to_px();
            let large = Pic::from_px(p.canvas(), &compose(&p, &p.shots[0], 0, true));
            let want = warp(&large, &Affine::scale(k, k), r).to_px();
            // Away from the edge of the canvas, where the large one ends.
            let w = r.width() as usize;
            for y in 3..r.height() as usize - 3 {
                assert!(close(&got[y * w + 3..(y + 1) * w - 3], &want[y * w + 3..(y + 1) * w - 3], by), "{k} row {y}");
            }
        }
    }

    /// Sharpening the end of what is drawn would show as a line around it.
    #[test]
    fn coloured_paper_has_no_line_around_a_drawing() {
        // Paint in the middle of a drawing that ends far away from it.
        let area = IRect::new(50, 40, 210, 170);
        let spot = IRect::new(110, 90, 140, 120);
        let px: Vec<Px> = (0..area.area() as i32)
            .map(|i| (area.x0 + i % area.width(), area.y0 + i / area.width()))
            .map(|(x, y)| if spot.contains(x, y) { [200, 40, 30, 255] } else { [0; 4] })
            .collect();
        let mut p = Project::new("p", 300, 200, 24.0);
        let layer = Layer::with_instances("p", 0, vec![Instance::new(Arc::new(Image::from_pixels(area, &px)), 1)]);
        p.shot_mut(0).layers = vec![Arc::new(layer)];
        let s = steps(&p.shots[0].layers, 0, &[], &colors(&p.shots[0].layers, 0, p.canvas()));
        let turned = Affine::rotate(0.2).then(&Affine::translate(20.0, -10.0));
        for color in [[250, 244, 230], [90, 110, 90]] {
            let paper = crate::render::paper_rgba(Some(color));
            let color = [color[0], color[1], color[2], 255];
            for k in [0.1, 0.3, 0.5, 0.6547, 0.9, 1.0, 1.31, 2.7] {
                for m in [
                    Affine::scale(k, k),
                    Affine::scale(k, k).then(&Affine::translate(0.3, 0.6)),
                    turned.then(&Affine::scale(k, k)),
                ] {
                    let r = IRect::from_size((300.0 * k) as u32, (200.0 * k) as u32);
                    let got = view(&s, &|_| m, r, paper).to_px();
                    let near = m.map_rect(&spot).inflate(6 + 3 * k.ceil() as i32);
                    for (i, c) in got.iter().enumerate() {
                        let (x, y) = (i as i32 % r.width(), i as i32 / r.width());
                        assert!(near.contains(x, y) || *c == color, "{k}: {c:?} at {x}, {y}");
                    }
                    assert!(got.iter().any(|c| *c != color), "{k}: the paint is there");
                }
            }
        }
    }
}

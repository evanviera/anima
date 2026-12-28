//! Pushing lines into place: paint is soft under this tool and goes along with
//! the pen. The work is done in `anima_core::push`.

use crate::app::{App, Target};
use crate::repeat::Action;
use anima_core::brush::{Dynamic, Shape};
use anima_core::geom::Affine;
use anima_core::history::Cursor;
use anima_core::image::tiles_in;
use anima_core::push::{seen_from, Push, Shove};
use anima_core::{Brush, IRect, Image, InputSample, Mask, Project};
use std::collections::HashSet;
use std::sync::Arc;

type Point = (f32, f32);

/// How large and how strong it is, in the form of a brush, so that all that
/// changes the size of brushes also works here.
pub fn finger() -> Brush {
    let mut b = Brush::new("Push", "", Shape::round(120.0, 0.0, 0.1));
    b.flow = 0.8;
    b.flow_dynamics = Dynamic::pressure(0.3);
    b
}

/// A drawing that is being pushed.
#[derive(Clone)]
struct Sheet {
    target: Target,
    /// From the current layer to this one.
    way: Affine,
    selected: Option<Arc<Mask>>,
    /// The drawing before anything was pushed, also in strokes before this one:
    /// it is never blurred twice.
    first: Arc<Image>,
    push: Push,
    image: Arc<Image>,
    /// Paint does not get pushed any further.
    room: IRect,
}

pub struct Pushing {
    sheets: Vec<Sheet>,
    /// On the current layer.
    last: Point,
    /// Where the pen has gone since, and how hard. It is only pushed when there
    /// is something to be shown.
    next: Option<(Point, f32)>,
    list: Vec<Shove>,
}

/// What was pushed last, for as long as nothing else is done.
pub struct Pushed {
    project: Arc<Project>,
    cursor: Cursor,
    sheets: Vec<Sheet>,
}

impl Pushing {
    pub fn live(&self) -> Vec<(usize, &Arc<Image>)> {
        self.sheets.iter().map(|s| (s.target.layer, &s.image)).collect()
    }

    /// The pen has moved on.
    pub fn push_to(&mut self, b: &Brush, s: &InputSample) {
        let pressure = if s.pen { 0.25 + 0.75 * s.pressure.clamp(0.0, 1.0) } else { 1.0 };
        let (to, radius) = ((s.x, s.y), b.shape.size / 2.0);
        if to == self.next.map_or(self.last, |n| n.0) {
            return;
        }
        self.next = Some((to, b.flow * pressure));
        // A large finger only needs to go one step for many small ones of the
        // pen. That is a lot less to do, and looks the same.
        if (to.0 - self.last.0).hypot(to.1 - self.last.1) > radius * 0.1 {
            self.go(radius);
        }
    }

    fn go(&mut self, radius: f32) {
        let Some((to, strength)) = self.next.take().filter(|n| n.0 != self.last) else { return };
        let shove = Shove { from: self.last, to, radius, strength };
        for sheet in &mut self.sheets {
            sheet.push.shove(&seen_from(&[shove], &sheet.way)[0]);
        }
        self.list.push(shove);
        self.last = to;
    }

    /// Brings the pictures up to date. Returns tiles that are not needed any
    /// more.
    pub fn render(&mut self, b: &Brush) -> Vec<u64> {
        self.go(b.shape.size / 2.0);
        let mut gone = Vec::new();
        for s in &mut self.sheets {
            let Some(area) = s.push.take_changed().map(|r| r.intersect(&s.room)) else { continue };
            let old = s.push.render(&s.first, Arc::make_mut(&mut s.image), area, s.selected.as_deref());
            // What the drawing began with may be needed again.
            let kept: HashSet<u64> = tiles_in(area).filter_map(|k| Some(s.target.image.tile(k)?.id())).collect();
            gone.extend(old.into_iter().filter(|t| !kept.contains(t)));
        }
        gone
    }
}

/// The same mask, or none both times.
fn same(a: &Option<Arc<Mask>>, b: &Option<Arc<Mask>>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) || (a.rect == b.rect && a.data == b.data),
        (None, None) => true,
        _ => false,
    }
}

impl App {
    /// Takes hold of what is under the pen, on all selected layers.
    pub fn begin_push(&mut self, at: Point) -> Option<Pushing> {
        let list = self.paintable();
        let masks = self.masks(None);
        let before = self.canvas.pushed.take();
        let before = before.filter(|p| Arc::ptr_eq(&p.project, &self.project) && p.cursor == self.cursor);
        let mut sheets = Vec::new();
        let mut why = None;
        for layer in list {
            let target = match self.target_on(layer) {
                Ok(t) if t.image.is_blank() => continue,
                Ok(t) => t,
                Err(e) => {
                    why = Some(e);
                    continue;
                }
            };
            let selected = masks.on(layer);
            let way = self.between(self.cursor.layer, layer).unwrap_or(Affine::IDENTITY);
            let known = before.iter().flat_map(|p| &p.sheets).find(|s| {
                s.target.layer == layer && Arc::ptr_eq(&s.image, &target.image) && same(&s.selected, &selected)
            });
            let (image, room) = (target.image.clone(), self.room_on(layer));
            sheets.push(match known {
                Some(s) => Sheet { target, way, room, ..s.clone() },
                None => Sheet { first: image.clone(), push: Push::default(), target, way, selected, image, room },
            });
        }
        if sheets.is_empty() {
            self.toast(why.unwrap_or("There is nothing here to push".into()));
            return None;
        }
        Some(Pushing { sheets, last: at, next: None, list: Vec::new() })
    }

    pub fn end_push(&mut self, mut p: Pushing) {
        let gone = p.render(&self.pusher);
        self.canvas.retire(gone);
        if p.list.is_empty() {
            return;
        }
        self.edit_shot("Push", |shot, _| p.sheets.iter().for_each(|s| s.target.put(shot, s.image.clone())));
        self.canvas.pushed = Some(Pushed { project: self.project.clone(), cursor: self.cursor, sheets: p.sheets });
        self.last_action = Some(Arc::new(Action::Push(p.list)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_layer_that_lies_elsewhere_is_pushed_at_the_same_place_on_screen() {
        let way = Affine::translate(-30.0, 10.0).then(&Affine::scale(0.5, 0.5));
        let s = Shove { from: (100.0, 50.0), to: (120.0, 50.0), radius: 40.0, strength: 1.0 };
        let there = seen_from(&[s], &way)[0];
        assert_eq!((there.from, there.to, there.radius), ((35.0, 30.0), (45.0, 30.0), 20.0));
        let f = finger();
        assert!(f.flow > 0.5 && f.shape.size > 50.0);
    }
}

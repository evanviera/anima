//! Shift and trace: neighbouring drawings on the light table can be moved on
//! top of the current one to draw in between, as with paper taken off the
//! pegs. The drawings themselves never change.

use crate::app::App;
use crate::transform_tool::{Grab, Placement, Rig};
use anima_core::transform::transform;
use anima_core::{IRect, Image, Instance};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Default)]
pub struct Pegs {
    /// Show drawings where they were moved to.
    pub on: bool,
    /// By the id of the drawing.
    moved: HashMap<u64, Rig>,
    /// The one with handles around it.
    pub chosen: Option<u64>,
    /// Moved pictures, by drawing: what they were made from.
    cache: RefCell<HashMap<u64, (u64, Placement, Arc<Image>)>>,
}

impl Pegs {
    fn rig(&self, i: &Instance) -> Rig {
        let new = Rig::new(i.image.content_bounds());
        // The box is made anew when the drawing has been changed.
        self.moved.get(&i.id).filter(|r| r.bounds == new.bounds).copied().unwrap_or(new)
    }

    pub fn is_moved(&self, id: u64) -> bool {
        self.moved.contains_key(&id)
    }

    pub fn any_moved(&self) -> bool {
        !self.moved.is_empty()
    }

    pub fn reset(&mut self, id: Option<u64>) {
        match id {
            Some(id) => drop(self.moved.remove(&id)),
            None => self.moved.clear(),
        }
    }

    /// The drawing as it lies on the light table.
    pub fn shown(&self, i: &Instance, clip: IRect) -> Arc<Image> {
        if !self.on || !self.moved.contains_key(&i.id) || i.image.is_blank() {
            return i.image.clone();
        }
        let rig = self.rig(i);
        let mut cache = self.cache.borrow_mut();
        if let Some((rev, place, image)) = cache.get(&i.id) {
            if *rev == i.image.rev() && *place == rig.place {
                return image.clone();
            }
        }
        let image = Arc::new(transform(&i.image, &rig.matrix(), clip));
        if cache.len() > 32 {
            cache.clear();
        }
        cache.insert(i.id, (i.image.rev(), rig.place, image.clone()));
        image
    }
}

impl App {
    /// Drawings of the current layer that the light table shows: (index,
    /// steps from here, opacity). Nearest first.
    pub fn neighbours(&self, layer: usize) -> Vec<(usize, i32, f32)> {
        let t = &self.prefs.onion.table;
        let l = &self.shot().layers[layer];
        let frame = self.cursor.frame;
        let n = l.instances.len();
        let (before, after) = match l.locate(frame) {
            Some((i, _)) => (i, i + 1),
            None if frame < l.start => (0, 0),
            None => (n, n),
        };
        let fits = |i: &usize| t.which.includes(l.instances[*i].mark);
        let current = l.resolve(frame).map(|i| l.instances[i].image.rev());
        let left = (0..before).rev().filter(fits).zip(t.before).enumerate().map(|(k, (i, o))| (i, -(k as i32) - 1, o));
        let right = (after..n).filter(fits).zip(t.after).enumerate().map(|(k, (i, o))| (i, k as i32 + 1, o));
        let mut out: Vec<_> = left
            .chain(right)
            .filter(|(i, _, o)| {
                let image = &l.instances[*i].image;
                *o > 0.0 && !image.is_blank() && Some(image.rev()) != current
            })
            .collect();
        out.sort_by_key(|e| e.1.abs());
        out
    }

    /// The drawing with handles, if it is on the light table right now.
    pub fn pegged(&self) -> Option<(&Instance, Rig)> {
        let l = self.layer();
        let id = self.pegs.chosen?;
        let (i, ..) = self.neighbours(self.cursor.layer).into_iter().find(|n| l.instances[n.0].id == id)?;
        Some((&l.instances[i], self.pegs.rig(&l.instances[i])))
    }

    /// Takes hold of the drawing under the pointer, or of the one that has
    /// the handles.
    pub fn grab_peg(
        &mut self,
        screen: egui::Pos2,
        at: (f32, f32),
        view: &anima_core::geom::Affine,
    ) -> Option<(u64, Grab)> {
        let clip = self.project.canvas();
        let near = self.neighbours(self.cursor.layer);
        let current = self.pegged().map(|(i, rig)| (i.id, rig));
        if let Some((id, rig)) = current.filter(|(_, r)| r.touches(screen, view)) {
            return Some((id, rig.grab(screen, at, view)));
        }
        let l = self.layer();
        let (x, y) = (at.0.floor() as i32, at.1.floor() as i32);
        // Lines are thin: anything close by will do.
        let hit = near.iter().map(|n| &l.instances[n.0]).find(|i| {
            let image = self.pegs.shown(i, clip);
            (-4..=4).any(|dy| (-4..=4).any(|dx| image.get(x + dx, y + dy)[3] > 40))
        });
        // The handles of another drawing were not there to be seen, so the
        // first drag always moves it.
        let (id, grab) = match (hit, current) {
            (Some(i), _) => (i.id, self.pegs.rig(i).grab_whole(at)),
            (None, Some((id, rig))) => (id, rig.grab(screen, at, view)),
            (None, None) => {
                let i = &l.instances[near.first()?.0];
                (i.id, self.pegs.rig(i).grab_whole(at))
            }
        };
        self.pegs.chosen = Some(id);
        Some((id, grab))
    }

    pub fn drag_peg(&mut self, id: u64, g: &Grab, at: (f32, f32), shift: bool, alt: bool) {
        let Some(i) = self.layer().instances.iter().find(|i| i.id == id) else { return };
        let mut rig = self.pegs.rig(i);
        let place = rig.dragged(g, at, shift, alt);
        if place != rig.place {
            rig.place = place;
            self.pegs.moved.insert(id, rig);
            self.pegs.on = true;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::pos2;

    #[test]
    fn only_the_view_of_a_drawing_moves() {
        let r = IRect::new(10, 10, 30, 20);
        let i = Instance::new(Arc::new(Image::from_pixels(r, &vec![[0, 0, 0, 255]; r.area()])), 1);
        let clip = IRect::from_size(100, 100);
        let mut pegs = Pegs { on: true, ..Default::default() };
        assert!(Arc::ptr_eq(&pegs.shown(&i, clip), &i.image));
        let mut rig = pegs.rig(&i);
        let g = rig.grab(pos2(20.0, 15.0), (20.0, 15.0), &anima_core::geom::Affine::IDENTITY);
        rig.place = rig.dragged(&g, (60.0, 45.0), false, false);
        pegs.moved.insert(i.id, rig);
        let shown = pegs.shown(&i, clip);
        assert_eq!(shown.content_bounds(), r.translate(40, 30));
        assert!(Arc::ptr_eq(&shown, &pegs.shown(&i, clip)), "kept");
        assert_eq!(i.image.content_bounds(), r);
        pegs.on = false;
        assert!(Arc::ptr_eq(&pegs.shown(&i, clip), &i.image));
    }
}

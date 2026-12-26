//! Shift and trace: neighbouring drawings on the light table can be moved on
//! top of the current one to draw in between, as with paper taken off the
//! pegs. The drawings themselves never change.

use crate::app::App;
use crate::transform_tool::{Grab, Rig};
use anima_core::geom::Affine;
use anima_core::Instance;
use std::collections::HashMap;

#[derive(Default)]
pub struct Pegs {
    /// Show drawings where they were moved to.
    pub on: bool,
    /// By the id of the drawing.
    moved: HashMap<u64, Rig>,
    /// The one with handles around it.
    pub chosen: Option<u64>,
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

    /// Where the drawing lies on the light table, if it was moved.
    pub fn place(&self, i: &Instance) -> Option<Affine> {
        let moved = self.on && self.moved.contains_key(&i.id) && !i.image.is_blank();
        moved.then(|| self.rig(i).matrix()).filter(|m| *m != Affine::IDENTITY)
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
    pub fn grab_peg(&mut self, screen: egui::Pos2, at: (f32, f32), view: &Affine) -> Option<(u64, Grab)> {
        let near = self.neighbours(self.cursor.layer);
        let current = self.pegged().map(|(i, rig)| (i.id, rig));
        if let Some((id, rig)) = current.filter(|(_, r)| r.touches(screen, view)) {
            return Some((id, rig.grab(screen, at, view)));
        }
        let l = self.layer();
        // Lines are thin: anything close by will do.
        let hit = near.iter().map(|n| &l.instances[n.0]).find(|i| {
            let Some(back) = self.pegs.place(i).unwrap_or(Affine::IDENTITY).invert() else { return false };
            let paint = |dx: i32, dy: i32| {
                let (x, y) = back.apply(at.0 + dx as f32, at.1 + dy as f32);
                i.image.get(x.floor() as i32, y.floor() as i32)[3] > 40
            };
            (-4..=4).any(|dy| (-4..=4).any(|dx| paint(dx, dy)))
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
    use anima_core::{IRect, Image};
    use egui::pos2;
    use std::sync::Arc;

    #[test]
    fn only_the_view_of_a_drawing_moves() {
        let r = IRect::new(10, 10, 30, 20);
        let i = Instance::new(Arc::new(Image::from_pixels(r, &vec![[0, 0, 0, 255]; r.area()])), 1);
        let mut pegs = Pegs { on: true, ..Default::default() };
        assert_eq!(pegs.place(&i), None);
        let mut rig = pegs.rig(&i);
        let g = rig.grab(pos2(20.0, 15.0), (20.0, 15.0), &Affine::IDENTITY);
        rig.place = rig.dragged(&g, (60.0, 45.0), false, false);
        pegs.moved.insert(i.id, rig);
        assert_eq!(pegs.place(&i).map(|m| m.map_rect(&r)), Some(r.translate(40, 30)));
        pegs.on = false;
        assert_eq!(pegs.place(&i), None);
    }
}

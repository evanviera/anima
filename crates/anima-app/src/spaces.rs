//! A layer that moves is like a sheet of paper that lies somewhere else on the
//! table. What is painted, selected and transformed counts from its corner, so
//! that it stays with the drawing wherever that goes.

use crate::app::App;
use anima_core::geom::Affine;
use anima_core::transform::{Bend, Change};
use anima_core::{motion, IRect, Layer, Mask};
use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// The selection as it lies on each of the layers.
pub struct Masks {
    main: Option<Arc<Mask>>,
    /// The way from the current layer to those that lie elsewhere.
    ways: HashMap<usize, Affine>,
    clip: IRect,
    made: Mutex<HashMap<usize, Arc<Mask>>>,
}

impl Masks {
    pub fn on(&self, layer: usize) -> Option<Arc<Mask>> {
        let main = self.main.as_ref()?;
        let Some(way) = self.ways.get(&layer) else { return Some(main.clone()) };
        let mut made = self.made.lock().unwrap_or_else(|e| e.into_inner());
        Some(made.entry(layer).or_insert_with(|| Arc::new(main.moved(way, self.clip))).clone())
    }
}

impl App {
    /// The layers the way the canvas shows them.
    pub fn staged(&self) -> Cow<'_, [Arc<Layer>]> {
        let layers = &self.shot().layers;
        if self.canvas.at_home && layers.iter().any(|l| !l.motion.is_still()) {
            Cow::Owned(motion::at_home(layers))
        } else {
            Cow::Borrowed(layers)
        }
    }

    /// Where the drawing of a layer lies now. None if that is where it was
    /// drawn.
    pub fn place_of(&self, layer: usize) -> Option<Affine> {
        let show = !self.canvas.at_home;
        show.then(|| motion::place(&self.shot().layers, layer, self.cursor.frame)).flatten()
    }

    /// The way from one layer to another. None if both lie in the same place.
    pub fn between(&self, from: usize, to: usize) -> Option<Affine> {
        way(self.place_of(from), self.place_of(to))
    }

    /// Something that is done to one layer, for another one: it looks the same
    /// on screen.
    pub fn change_on(&self, m: &Affine, bend: &Option<Bend>, of: usize, on: usize) -> Change {
        let (there, then) = match (self.between(on, of), self.between(of, on)) {
            (Some(there), Some(back)) => (there, m.then(&back)),
            _ => (Affine::IDENTITY, *m),
        };
        Change { there, bend: bend.clone(), then }
    }

    /// The selection for a list of drawings on several layers. `mask` replaces
    /// the one that is there.
    pub fn masks(&self, mask: Option<Arc<Mask>>) -> Masks {
        let main = mask.or_else(|| self.selection.as_ref().map(|s| s.mask.clone()));
        let from = self.cursor.layer;
        let mut ways = HashMap::new();
        if main.is_some() {
            ways.extend((0..self.shot().layers.len()).filter_map(|i| Some((i, self.between(from, i)?))));
        }
        Masks { main, ways, clip: self.project.sheet(), made: Mutex::default() }
    }

    /// Looks up where the current layer lies. When it has just become another
    /// one, the selection stays where it is seen.
    pub fn follow_layer(&mut self) {
        let place = self.place_of(self.cursor.layer);
        let id = (self.shot().id, self.layer().id);
        let before = std::mem::replace(&mut self.canvas.lies, (id, place));
        if before.0 .0 == id.0 && before.0 .1 != id.1 {
            if let (Some(way), Some(s)) = (way(before.1, place), &self.selection) {
                let mask = s.mask.moved(&way, self.project.sheet());
                self.set_selection(Some(mask));
            }
        }
    }
}

fn way(from: Option<Affine>, to: Option<Affine>) -> Option<Affine> {
    let back = to.map_or(Some(Affine::IDENTITY), |m| m.invert())?;
    let way = from.map_or(back, |m| m.then(&back));
    (!motion::same_place(&way, &Affine::IDENTITY)).then_some(way)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_way_between_two_layers() {
        let (a, b) = (Affine::translate(10.0, 0.0), Affine::scale(2.0, 2.0));
        assert_eq!(way(None, None), None);
        assert_eq!(way(Some(a), Some(a)), None);
        assert_eq!(way(Some(a), None).unwrap().apply(1.0, 1.0), (11.0, 1.0));
        assert_eq!(way(Some(a), Some(b)).unwrap().apply(2.0, 4.0), (6.0, 2.0));
        assert_eq!(way(Some(a), Some(Affine::scale(0.0, 1.0))), None, "there is no way to nowhere");
    }
}

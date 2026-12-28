//! Rough lines, such as a blue sketch under the clean black lines: an eraser
//! that only takes them, clearing them, and a look at the lines without them.

use crate::app::{App, Tool};
use crate::commands::{self, Cmd};
use crate::keys::Keymap;
use crate::prefs::Rough;
use crate::repeat::Action;
use crate::theme;
use anima_core::color::to_u8;
use anima_core::image::Tile;
use anima_core::recolor::Recolor;
use anima_core::Image;
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

/// A key let go within this many seconds was tapped.
const TAP: f64 = 0.28;

/// A view that is on while its key is held, or stays on after a tap.
#[derive(Default)]
pub struct Hold {
    kept: bool,
    pressed: Option<f64>,
}

impl Hold {
    pub fn on(&self) -> bool {
        self.kept != self.pressed.is_some()
    }

    fn update(&mut self, held: bool, now: f64) {
        match (held, self.pressed) {
            (true, None) => self.pressed = Some(now),
            (false, Some(since)) => {
                self.pressed = None;
                if now - since < TAP {
                    self.kept = !self.kept;
                }
            }
            _ => {}
        }
    }
}

/// Drawings as they look with some of their colours changed. Nothing of this
/// is stored in the project.
#[derive(Default)]
pub struct Altered {
    /// For a drawing and the settings.
    rough: RefCell<HashMap<(u64, u64), Arc<Recolor>>>,
    /// None is a tile that stays as it is.
    tiles: RefCell<HashMap<(u64, u64), Option<Arc<Tile>>>>,
    images: RefCell<HashMap<(u64, u64), Arc<Image>>>,
}

impl Altered {
    pub fn rough(&self, image: &Image, r: &Rough) -> Arc<Recolor> {
        let c = r.color().map_or(1 << 24, |c| u32::from_be_bytes([0, c[0], c[1], c[2]]));
        let key = (image.rev(), (c as u64) << 32 | r.tolerance.to_bits() as u64);
        let mut known = self.rough.borrow_mut();
        if known.len() > 2000 {
            known.clear();
        }
        known.entry(key).or_insert_with(|| Arc::new(r.lines_of(image))).clone()
    }

    /// `passing` is a picture that will be another one in a moment.
    pub fn image(&self, how: &Recolor, image: &Arc<Image>, passing: bool) -> Arc<Image> {
        if how.does_nothing() {
            return image.clone();
        }
        let mut images = self.images.borrow_mut();
        let key = (how.key(), image.rev());
        if let Some(i) = images.get(&key) {
            return i.clone();
        }
        let mut tiles = self.tiles.borrow_mut();
        if images.len() > 300 || tiles.len() > 30_000 {
            images.clear();
            tiles.clear();
        }
        let new: Vec<_> = image.tiles().filter(|(_, t)| !tiles.contains_key(&(how.key(), t.id()))).collect();
        let new: Vec<_> = new.into_par_iter().map(|(k, t)| (t.id(), how.tile(k, t, None).map(Arc::new))).collect();
        let ids: Vec<u64> = new.iter().map(|t| t.0).collect();
        tiles.extend(new.into_iter().map(|(id, t)| ((how.key(), id), t)));
        let mut out = Image::clone(image);
        for (k, t) in image.tiles() {
            if let Some(Some(t)) = tiles.get(&(how.key(), t.id())) {
                out.set_tile(k, Some(t.clone()));
            }
        }
        let out = Arc::new(out);
        if passing {
            ids.into_iter().for_each(|id| _ = tiles.remove(&(how.key(), id)));
        } else {
            images.insert(key, out.clone());
        }
        out
    }
}

impl Rough {
    pub fn color(&self) -> Option<[u8; 3]> {
        self.one.then_some(self.color)
    }

    /// What takes the rough lines out of this drawing.
    pub fn lines_of(&self, image: &Image) -> Recolor {
        Recolor::rough(image, self.color(), self.tolerance)
    }
}

impl App {
    /// Looks at the key for the lines.
    pub fn update_lines(&mut self, ctx: &egui::Context) {
        let usable = self.dialog.is_none() && !ctx.egui_wants_keyboard_input();
        let keys = Keymap::get(ctx);
        let (held, now) = ctx.input(|i| (usable && keys.held(i, Cmd::Lines), i.time));
        let before = self.lines.on();
        self.lines.update(held, now);
        if self.lines.on() != before {
            ctx.request_repaint();
        }
    }

    /// The eraser leaves everything but rough lines alone.
    pub fn erases_rough(&self, tool: Tool) -> bool {
        tool == Tool::Eraser && self.prefs.rough.erase && self.layer().coloring.is_none()
    }

    /// A drawing of a layer as the canvas should show it. `stored` is the one a
    /// stroke is being painted on.
    pub fn seen(&self, layer: usize, image: &Arc<Image>, stored: Option<&Arc<Image>>) -> Arc<Image> {
        let mut out = image.clone();
        let passing = stored.is_some();
        if self.lines.on() && self.shot().layers[layer].coloring.is_none() && self.drawn().contains(&layer) {
            let how = self.altered.rough(stored.unwrap_or(image), &self.prefs.rough);
            out = self.altered.image(&how, &out, passing);
        }
        if let Some(how) = self.swap.as_ref().and_then(|s| s.shown_on(self, layer)) {
            out = self.altered.image(how, &out, passing);
        }
        self.adjust.shown_on(layer, &out).unwrap_or(out)
    }

    pub fn clear_rough(&mut self) {
        self.commit_float();
        let mut layers = self.paintable();
        layers.retain(|i| self.shot().layers[*i].coloring.is_none());
        let list = layers.iter().flat_map(|i| self.seen_on(*i).into_iter().flatten().map(|d| (*i, d))).collect();
        let (label, work) = self.work(&Action::ClearRough, 0);
        let n = self.change_drawings(label, list, false, work);
        self.last_action = Some(Arc::new(Action::ClearRough));
        match n {
            0 if layers.is_empty() => {}
            0 => self.toast("There are no rough lines here. The options of the eraser say what counts as one."),
            1 => {}
            n => self.toast(format!("Cleared the rough lines of {n} drawings")),
        }
    }

    pub fn rough_eraser(&mut self) {
        let on = !(self.tool == Tool::Eraser && self.prefs.rough.erase);
        self.commit_float();
        (self.tool, self.prefs.rough.erase) = (Tool::Eraser, on);
        self.toast(if on { "The eraser only takes rough lines" } else { "The eraser takes everything" });
    }
}

/// What counts as rough, and what to do with it.
pub fn menu(app: &mut App, ui: &mut egui::Ui) {
    ui.set_width(290.0);
    let fg = app.prefs.fg.map(to_u8);
    let r = &mut app.prefs.rough;
    ui.weak("Rough lines are");
    ui.radio_value(&mut r.one, false, "everything but black");
    ui.horizontal(|ui| {
        ui.radio_value(&mut r.one, true, "this colour");
        if ui.color_edit_button_srgb(&mut r.color).changed() {
            r.one = true;
        }
        if ui.button("Use the brush colour").clicked() {
            (r.one, r.color) = (true, fg);
        }
    });
    ui.horizontal(|ui| {
        ui.weak("Tolerance");
        let mut shown = r.tolerance * 100.0;
        let slider = egui::Slider::new(&mut shown, 2.0..=60.0).suffix("%").max_decimals(0);
        if ui.add(slider).on_hover_text("More also takes colours that are a little different").changed() {
            r.tolerance = shown / 100.0;
        }
    });
    ui.separator();
    ui.checkbox(&mut r.erase, "The eraser only takes rough lines").on_hover_text(Cmd::RoughEraser.tip(ui.ctx()));
    let tip = Cmd::Lines.tip(ui.ctx());
    ui.checkbox(&mut app.lines.kept, "Show the lines without them").on_hover_text(tip);
    ui.separator();
    commands::item(app, ui, Cmd::ClearRough);
    ui.label(egui::RichText::new("Selected drawings are all cleared at once.").color(theme::DIM));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tap_stays_and_holding_does_not() {
        let mut h = Hold::default();
        h.update(true, 1.0);
        assert!(h.on());
        h.update(false, 1.1);
        assert!(h.on(), "tapped");
        h.update(true, 2.0);
        assert!(!h.on(), "holding shows the other view");
        h.update(false, 3.0);
        assert!(h.on());
        h.update(true, 4.0);
        h.update(false, 4.1);
        assert!(!h.on());
    }

    #[test]
    fn altered_pictures_are_kept() {
        let mut i = Image::new();
        let r = anima_core::IRect::new(0, 0, 300, 10);
        i.update_tiles(r, |k, px| px.fill(if k.0 == 1 { [0, 0, 0, 255] } else { [80, 110, 220, 255] }));
        let i = Arc::new(i);
        let (a, r) = (Altered::default(), Rough::default());
        let how = a.rough(&i, &r);
        let lines = a.image(&how, &i, false);
        assert_eq!((lines.get(5, 5)[3], lines.get(130, 5)[3]), (0, 255));
        assert_eq!(lines.tile((1, 0)).unwrap().id(), i.tile((1, 0)).unwrap().id(), "untouched tiles are the same ones");
        assert!(Arc::ptr_eq(&lines, &a.image(&how, &i, false)));
        assert!(Arc::ptr_eq(&how, &a.rough(&i, &r)));
    }
}

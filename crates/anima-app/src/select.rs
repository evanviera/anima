//! Selecting what has one colour or what is painted on a layer, and changing
//! the edge of a selection. Also dragging after a click, which sets how
//! different a colour may be: it goes for filling as well.

use crate::app::{App, Selection, Target, Tool};
use crate::canvas::{Combine, Gesture};
use crate::prefs;
use crate::repeat::{Action, Fill};
use crate::theme;
use anima_core::{Image, Mask, StrokeMode};
use egui::{pos2, vec2, Color32, FontId, Id, Painter, Pos2, Rect, RichText, Ui};
use std::sync::Arc;

/// What can be done to the edge of a selection.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Edge {
    Feather,
    Grow,
    Shrink,
}

impl Edge {
    fn title(self) -> &'static str {
        match self {
            Edge::Feather => "Feather the selection",
            Edge::Grow => "Grow the selection",
            Edge::Shrink => "Shrink the selection",
        }
    }
}

/// The window for it. The canvas shows the new selection at once.
pub struct Edging {
    edge: Edge,
    by: f32,
    /// What was selected before, and how far it was changed so far.
    from: Arc<Mask>,
    done: f32,
    answer: Option<bool>,
}

/// Selections that are not there any more, or not yet.
#[derive(Default)]
pub struct Selecting {
    pub open: Option<Edging>,
    /// For each of the three, how far it was last time.
    used: [Option<f32>; 3],
    last: Option<Arc<Mask>>,
}

/// A click that found an area, while the button is still down.
pub struct Finding {
    /// On the layer.
    at: (i32, i32),
    from: Pos2,
    /// What it was when the button went down.
    tolerance: f32,
    /// It has gone far enough to mean something.
    slides: bool,
    what: Found,
}

pub enum Found {
    /// For the fill: the drawing with the new colour on it.
    Paint { target: Target, erase: bool, image: Arc<Image> },
    /// For the wand: what was selected before.
    Selected { before: Option<Selection>, how: Combine },
}

impl Finding {
    /// The drawing to show instead of the stored one.
    pub fn live(&self) -> Option<(usize, &Arc<Image>)> {
        match &self.what {
            Found::Paint { target, image, .. } => Some((target.layer, image)),
            Found::Selected { .. } => None,
        }
    }
}

/// So far one has to go before the tolerance changes, and to get from nothing
/// to everything.
const START: f32 = 5.0;
const WHOLE: f32 = 400.0;

impl App {
    fn tolerance(&mut self, wand: bool) -> &mut f32 {
        match wand {
            true => &mut self.prefs.wand.tolerance,
            false => &mut self.prefs.fill.tolerance,
        }
    }

    /// The area of one colour around a point of the current layer.
    fn area_like(&self, x: i32, y: i32) -> Option<Mask> {
        let l = self.layer();
        let image = l.resolve(self.cursor.frame).map_or_else(Default::default, |i| l.instances[i].image.clone());
        let w = &self.prefs.wand;
        let options = prefs::Fill {
            tolerance: w.tolerance,
            expand: 0,
            close_gaps: 0,
            contiguous: w.contiguous,
            all_layers: w.all_layers,
            behind: false,
        };
        let mask = Fill::new(self, options, self.stroke_params(Tool::Brush, false, 0));
        let mask = mask.find(self.cursor.frame, &image, x, y)?;
        Some(if w.smooth { mask.smoothed() } else { mask })
    }

    /// A click with the fill or the wand.
    pub fn begin_finding(&mut self, x: f32, y: f32, pos: Pos2, erase: bool, how: Combine) -> Option<Finding> {
        let at = (x.floor() as i32, y.floor() as i32);
        let wand = self.tool == Tool::Wand;
        if !self.room().contains(at.0, at.1) {
            return None;
        }
        let what = if wand {
            if self.layer().folder {
                self.toast("Folders have no drawings of their own");
                return None;
            }
            Found::Selected { before: self.selection.clone(), how }
        } else {
            let target = self.paint_target(erase)?;
            if !erase {
                self.remember_color();
            }
            let image = target.image.clone();
            Found::Paint { target, erase, image }
        };
        let tolerance = *self.tolerance(wand);
        let mut f = Finding { at, from: pos, tolerance, slides: false, what };
        self.find_again(&mut f);
        Some(f)
    }

    /// Returns the tiles that are not needed any more.
    fn find_again(&mut self, f: &mut Finding) {
        let (x, y) = f.at;
        match &mut f.what {
            Found::Paint { target, erase, image } => {
                let (_, work) = self.work(&Action::Fill { x, y, erase: *erase }, 0);
                let new = work(target.spot(), &target.image).map_or_else(|| target.image.clone(), Arc::new);
                let old = std::mem::replace(image, new);
                self.canvas.retire_image(&old, &target.image);
            }
            Found::Selected { before, how } => {
                self.selection = before.clone();
                if let Some(m) = self.area_like(x, y) {
                    self.combine_selection(m, *how);
                }
            }
        }
    }

    /// Dragging to the right finds more, to the left less.
    pub fn slide_finding(&mut self, f: &mut Finding, to: Pos2) {
        let x = to.x - f.from.x;
        f.slides |= x.abs() > START;
        // It makes no difference for the marks of a colour layer.
        let marks = matches!(f.what, Found::Paint { .. }) && self.layer().coloring.is_some();
        if !f.slides || marks {
            return;
        }
        let new = f.tolerance + (x - START.copysign(x)) / WHOLE;
        let new = (new.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        let old = self.tolerance(matches!(f.what, Found::Selected { .. }));
        if *old != new {
            *old = new;
            self.find_again(f);
        }
    }

    pub fn finish_finding(&mut self, f: Finding) {
        if let Found::Paint { target, erase, image } = f.what {
            if !Arc::ptr_eq(&image, &target.image) {
                let image = Arc::try_unwrap(image).unwrap_or_else(|i| (*i).clone());
                self.commit_drawing("Fill", &target, image);
            }
            let (x, y) = f.at;
            self.last_action = Some(Arc::new(Action::Fill { x, y, erase }));
        }
    }

    /// Esc while the button is down.
    pub fn undo_finding(&mut self, f: Finding) {
        let wand = matches!(f.what, Found::Selected { .. });
        *self.tolerance(wand) = f.tolerance;
        match f.what {
            Found::Selected { before, .. } => self.selection = before,
            Found::Paint { target, image, .. } => self.canvas.retire_image(&image, &target.image),
        }
    }

    /// Says how far it goes, next to the pointer.
    pub fn paint_finding(&self, p: &Painter, at: Option<Pos2>) {
        let (Gesture::Find(f), Some(at)) = (&self.canvas.gesture, at) else { return };
        if !f.slides {
            return;
        }
        let of = match f.what {
            Found::Paint { .. } => self.prefs.fill.tolerance,
            Found::Selected { .. } => self.prefs.wand.tolerance,
        };
        let text = format!("Tolerance {:.0}%", of * 100.0);
        let text = p.layout_no_wrap(text, FontId::proportional(12.0), theme::TEXT);
        let r = Rect::from_min_size(at + vec2(16.0, -34.0), text.size() + vec2(14.0, 8.0));
        p.rect_filled(r, 4.0, theme::PANEL);
        p.galley(r.min + vec2(7.0, 4.0), text, theme::TEXT);
    }

    /// Selects what is painted on a layer, as far as it covers.
    pub fn select_paint(&mut self, layer: usize, how: Combine) {
        self.commit_float();
        let leaves = self.shot().leaves(&[layer]);
        let current = self.cursor.layer;
        let mut all: Option<Mask> = None;
        for i in leaves {
            let l = &self.shot().layers[i];
            let Some(d) = l.resolve(self.cursor.frame) else { continue };
            let mut m = Mask::of(&l.instances[d].image);
            if let Some(way) = self.between(i, current) {
                m = m.moved(&way, self.project.sheet());
            }
            all = Some(match all {
                None => m,
                Some(a) => {
                    let mut sum = a.within(a.rect.union(&m.rect));
                    sum.add(&m);
                    sum
                }
            });
        }
        match all.filter(|m| !m.is_empty()) {
            Some(m) => self.combine_selection(m, how),
            None => self.toast("Nothing is painted there"),
        }
    }

    /// Keeps the selection in mind, to have it back when it is gone.
    pub fn note_selection(&mut self) {
        if let Some(s) = &self.selection {
            if self.selecting.last.as_ref().is_none_or(|l| !Arc::ptr_eq(l, &s.mask)) {
                self.selecting.last = Some(s.mask.clone());
            }
        }
    }

    pub fn select_again(&mut self) {
        match self.selecting.last.clone() {
            Some(m) => self.set_selection(Some((*m).clone())),
            None => self.toast("Nothing was selected yet"),
        }
    }

    pub fn open_edging(&mut self, edge: Edge) {
        self.commit_float();
        let Some(s) = &self.selection else { return };
        let from = s.mask.clone();
        let by = self.selecting.used[edge as usize].unwrap_or(if edge == Edge::Feather { 12.0 } else { 4.0 });
        self.selecting.open = Some(Edging { edge, by, from, done: 0.0, answer: None });
    }

    /// Enter and Esc answer the window before they mean something else.
    pub fn edging_keys(&mut self, ctx: &egui::Context) {
        let Some(e) = &mut self.selecting.open else { return };
        if ctx.egui_wants_keyboard_input() || egui::Popup::is_any_open(ctx) {
            return;
        }
        let pressed = |k| ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, k));
        if pressed(egui::Key::Enter) {
            e.answer = Some(true);
        } else if pressed(egui::Key::Escape) {
            e.answer = Some(false);
        }
    }
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    app.note_selection();
    let Some(mut e) = app.selecting.open.take() else { return };
    let (mut open, mut answer) = (true, e.answer.take());
    let r = app.canvas.rect;
    let at = pos2((r.right() - 300.0).max(r.left() + 10.0), r.top() + 24.0);
    let window = egui::Window::new(e.edge.title()).id(Id::unique("edging")).open(&mut open).default_pos(at);
    window.default_width(240.0).collapsible(false).resizable(false).show(ctx, |ui| {
        ui.set_width(240.0);
        ui.spacing_mut().slider_width = 160.0;
        let slider = egui::Slider::new(&mut e.by, 1.0..=250.0).logarithmic(true).suffix(" px").max_decimals(0);
        ui.add(slider);
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = egui::Button::new(RichText::new("   OK   ").color(Color32::BLACK)).fill(theme::ACCENT);
                if ui.add(ok).on_hover_text("Enter").clicked() {
                    answer = Some(true);
                }
                if ui.button("Cancel").on_hover_text("Esc").clicked() {
                    answer = Some(false);
                }
            });
        });
    });
    if !open {
        answer = Some(false);
    }
    if answer == Some(false) {
        return app.set_selection(Some((*e.from).clone()));
    }
    if e.done != e.by {
        let clip = app.selectable();
        e.done = e.by;
        let new = match e.edge {
            Edge::Feather => e.from.feathered(e.by, clip),
            Edge::Grow => e.from.grown(e.by, clip),
            Edge::Shrink => e.from.grown(-e.by, clip),
        };
        app.set_selection(Some(new));
    }
    if answer.is_none() {
        app.selecting.open = Some(e);
        return;
    }
    app.selecting.used[e.edge as usize] = Some(e.by);
    if app.selection.is_none() {
        app.toast("Nothing is left of the selection");
    }
}

/// What the options bar has for the wand.
pub fn wand_options(app: &mut App, ui: &mut Ui) {
    let w = &mut app.prefs.wand;
    crate::panels::bar_slider(ui, "Tolerance", &mut w.tolerance, 0.0..=1.0, false, "%");
    ui.checkbox(&mut w.contiguous, "Connected area only").on_hover_text("Off: everything that has this colour");
    ui.checkbox(&mut w.all_layers, "Look at all layers");
    ui.checkbox(&mut w.smooth, "Smooth edges");
    ui.add_space(6.0);
}

impl Fill {
    pub fn new(app: &App, options: prefs::Fill, params: anima_core::StrokeParams) -> Fill {
        let (shot, layer) = (app.cursor.shot, app.cursor.layer);
        let (project, at_home, ends) = (app.project.clone(), app.canvas.at_home, app.work_area());
        Fill { project, shot, layer, options, params, at_home, ends }
    }
}

/// How a fill paints, whatever the brush does.
pub fn fill_mode(behind: bool, lock: bool) -> StrokeMode {
    match (lock, behind) {
        (true, _) => StrokeMode::Recolor,
        (_, true) => StrokeMode::Behind,
        _ => StrokeMode::Color,
    }
}

//! The window that replaces colours: it lists what a drawing, a layer or a
//! whole shot is painted with, and gives each colour a new one.

use crate::app::App;
use crate::repeat::Action;
use crate::theme;
use crate::timing::plural;
use anima_core::color::to_u8;
use anima_core::recolor::{colors_in, Found, Recolor, To};
use egui::{vec2, Color32, RichText, Sense, Stroke, StrokeKind, Ui};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

/// More would not fit into the window.
const COLORS: usize = 24;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Scope {
    /// The drawings that are selected or under the playhead.
    Here,
    Layers,
    Shot,
}

struct Row {
    from: [u8; 3],
    share: f32,
    to: To,
}

pub struct Swap {
    scope: Scope,
    tolerance: f32,
    preview: bool,
    rows: Vec<Row>,
    /// The drawings that the rows are about, and the ones being looked at.
    about: u64,
    asked: u64,
    how: Arc<Recolor>,
}

impl Swap {
    pub fn new(app: &App) -> Swap {
        Swap {
            scope: if app.timeline.range.is_some() { Scope::Here } else { Scope::Layers },
            tolerance: 0.12,
            preview: true,
            rows: Vec::new(),
            about: 0,
            asked: 0,
            how: Arc::new(Recolor::new(&[], 0.0)),
        }
    }

    /// The drawings to change, as (layer, drawing).
    fn drawings(&self, app: &App) -> Vec<(usize, usize)> {
        let s = app.shot();
        let layers = match self.scope {
            Scope::Shot => (0..s.layers.len()).filter(|i| !s.layers[*i].folder).collect(),
            _ => app.drawn(),
        };
        let all = |i: usize| match self.scope {
            Scope::Here => app.seen_on(i),
            _ => Some(0..=s.layers[i].instances.len() - 1),
        };
        let layers = layers.into_iter().filter(|i| !s.layers[*i].locked);
        layers.flat_map(|i| all(i).into_iter().flatten().map(move |d| (i, d))).collect()
    }

    /// The new colours of a layer, if the canvas is to show them already.
    pub fn shown_on(&self, app: &App, layer: usize) -> Option<&Recolor> {
        if !self.preview || self.how.does_nothing() {
            return None;
        }
        let now = app.shot().layers[layer].resolve(app.cursor.frame)?;
        self.drawings(app).contains(&(layer, now)).then_some(&*self.how)
    }

    fn update(&mut self) {
        let list: Vec<_> = self.rows.iter().map(|r| (r.from, r.to)).collect();
        self.how = Arc::new(Recolor::new(&list, self.tolerance));
    }

    /// New colours were counted.
    fn take(&mut self, found: Vec<Found>) {
        let old = std::mem::take(&mut self.rows);
        self.rows = found.into_iter().map(|f| Row { from: f.color, share: f.share, to: To::Keep }).collect();
        // What was set stays, even if this drawing does not have the colour.
        for o in old.into_iter().filter(|o| o.to != To::Keep) {
            match self.rows.iter_mut().find(|r| r.from == o.from) {
                Some(r) => r.to = o.to,
                None => self.rows.push(Row { share: 0.0, ..o }),
            }
        }
        self.update();
    }
}

/// Looks for the colours again if the drawings are not the same any more.
fn look(app: &mut App, w: &mut Swap) {
    let layers = &app.shot().layers;
    let images: Vec<_> = w.drawings(app).into_iter().map(|(i, d)| layers[i].instances[d].image.clone()).collect();
    let mut h = DefaultHasher::new();
    images.iter().for_each(|i| i.rev().hash(&mut h));
    // 0 stands for nothing yet.
    let about = h.finish() | 1;
    if w.about == about || w.asked != 0 {
        return;
    }
    w.asked = about;
    app.files.background(move || {
        let mut images = images;
        images.sort_by_key(|i| i.rev());
        images.dedup_by_key(|i| i.rev());
        let found = colors_in(images.iter().map(|i| i.as_ref()), COLORS);
        Box::new(move |app: &mut App| {
            if let Some(w) = app.swap.as_mut().filter(|w| w.asked == about) {
                (w.about, w.asked) = (about, 0);
                w.take(found);
            }
        })
    });
}

fn paint(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Returns true if something was changed.
fn row(ui: &mut Ui, r: &mut Row, fg: [u8; 3]) -> bool {
    let before = r.to;
    let (rect, was) = ui.allocate_exact_size(vec2(44.0, 20.0), Sense::hover());
    ui.painter().rect(rect, 3.0, paint(r.from), Stroke::new(1.0, Color32::from_gray(90)), StrokeKind::Inside);
    let [red, green, blue] = r.from;
    let share = match r.share * 100.0 {
        0.0 => "not in these drawings".into(),
        s if s < 1.0 => "less than 1 % of the paint".into(),
        s => format!("{s:.0} % of the paint"),
    };
    was.on_hover_text(format!("#{red:02X}{green:02X}{blue:02X}, {share}"));
    // The fonts have no arrow.
    let (rect, _) = ui.allocate_exact_size(vec2(16.0, 20.0), Sense::hover());
    let color = if r.to == To::Keep { theme::DIM } else { theme::TEXT };
    ui.painter().arrow(rect.left_center(), vec2(15.0, 0.0), Stroke::new(1.5, color));
    ui.scope(|ui| {
        ui.spacing_mut().interact_size = vec2(44.0, 20.0);
        let mut c = if let To::Color(c) = r.to { c } else { r.from };
        let new = ui.color_edit_button_srgb(&mut c).on_hover_text("Choose the new colour");
        if new.changed() {
            r.to = To::Color(c);
        }
        if r.to == To::Gone {
            // Empty, with a line through it.
            let at = new.rect;
            ui.painter().rect(at, 3.0, theme::PANEL, Stroke::new(1.0, theme::DIM), StrokeKind::Inside);
            ui.painter().line_segment([at.left_bottom(), at.right_top()], Stroke::new(1.0, theme::DIM));
        }
    });
    if ui.button("Brush colour").clicked() {
        r.to = To::Color(fg);
    }
    ui.scope(|ui| {
        if ui.selectable_label(r.to == To::Gone, "Remove").on_hover_text("Make it transparent").clicked() {
            r.to = if r.to == To::Gone { To::Keep } else { To::Gone };
        }
    });
    if ui.add_enabled(r.to != To::Keep, egui::Button::new("Keep").frame(false)).clicked() {
        r.to = To::Keep;
    }
    ui.end_row();
    r.to != before
}

pub fn window(app: &mut App, ctx: &egui::Context) {
    let Some(mut w) = app.swap.take() else { return };
    look(app, &mut w);
    let mut open = true;
    let fg = app.prefs.fg.map(to_u8);
    let window = egui::Window::new("Replace colours").id(egui::Id::unique("swap")).open(&mut open);
    let window = window.default_pos(app.canvas.rect.min + vec2(24.0, 24.0)).collapsible(false).resizable(false);
    let mut go = false;
    window.default_width(330.0).show(ctx, |ui| {
        let (range, several) = (app.timeline.range.is_some(), app.several());
        ui.horizontal(|ui| {
            let here = if range || several { "Selected drawings" } else { "This drawing" };
            let layers = if several { "Whole layers" } else { "Whole layer" };
            for (scope, name) in [(Scope::Here, here), (Scope::Layers, layers), (Scope::Shot, "Whole shot")] {
                ui.selectable_value(&mut w.scope, scope, name);
            }
        });
        let list = w.drawings(app);
        ui.weak(match list.len() {
            0 => "There is nothing here that can be changed.".into(),
            n => format!("The colours of {}, most used first", plural(n, "drawing")),
        });
        ui.add_space(4.0);
        let mut changed = false;
        egui::ScrollArea::vertical().max_height(330.0).show(ui, |ui| {
            egui::Grid::new("colours").num_columns(6).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
                w.rows.iter_mut().for_each(|r| changed |= row(ui, r, fg));
            });
        });
        if w.rows.is_empty() && !list.is_empty() {
            ui.weak(if w.asked != 0 { "Looking …" } else { "Nothing is painted yet." });
        }
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.weak("Tolerance");
            let mut shown = w.tolerance * 100.0;
            let slider = egui::Slider::new(&mut shown, 1.0..=60.0).suffix("%").max_decimals(0);
            if ui.add(slider).on_hover_text("How far a pixel may be from a colour and still change").changed() {
                (w.tolerance, changed) = (shown / 100.0, true);
            }
        });
        if changed {
            w.update();
        }
        ui.horizontal(|ui| {
            ui.checkbox(&mut w.preview, "Show it on the canvas");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let button = egui::Button::new(RichText::new("Replace").color(Color32::BLACK)).fill(theme::ACCENT);
                go = ui.add_enabled(!w.how.does_nothing() && !list.is_empty(), button).clicked();
            });
        });
    });
    if go {
        app.stop();
        app.commit_float();
        let action = Action::Recolor(w.how.clone());
        let (label, work) = app.work(&action, 0);
        let n = app.change_drawings(label, w.drawings(app), false, work);
        app.last_action = Some(Arc::new(action));
        app.toast(match n {
            0 => "None of these drawings has the colours".into(),
            n => format!("Colours replaced on {}", plural(n, "drawing")),
        });
        w.rows.iter_mut().for_each(|r| r.to = To::Keep);
        w.update();
    }
    // Something may have been opened in the meantime.
    if open && app.swap.is_none() {
        app.swap = Some(w);
    }
}

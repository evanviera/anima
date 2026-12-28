//! Commands about the timing of whole layers and runs of drawings.

use crate::app::App;
use crate::commands::{self, Cmd};
use crate::dialogs::{buttons, Dialog, Outcome};
use crate::drawings::PasteTo;
use crate::prefs::Structure;
use crate::theme;
use anima_core::timing::{Amount, Cycle};
use anima_core::{Instance, Layer, Timing};
use egui::Ui;
use std::cell::Cell;
use std::ops::RangeInclusive;

/// The last frame that can be reached in the timeline.
const LAST: u32 = 99_999;

/// Choices for repeating drawings.
#[derive(Clone)]
pub struct Repeat {
    cycle: Cycle,
    times: u32,
    /// The frame to go up to, counted from one.
    until: u32,
    /// Go up to that frame rather than count.
    up_to: bool,
}

pub struct Stretch {
    frames: u32,
}

pub fn plural(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

impl App {
    /// Why the timing of a layer cannot be changed.
    pub fn timing_note(&self, idx: usize) -> Option<String> {
        let s = self.shot();
        let l = &s.layers[idx];
        match l.timing {
            Timing::Free => None,
            Timing::Locked => {
                Some(format!("The timing of “{}” is locked. Click the clock by its name to unlock it.", l.name))
            }
            Timing::Follows(id) => {
                let of = s.find(id).map_or("another layer", |i| &s.layers[i].name);
                Some(format!(
                    "“{}” follows the timing of “{of}”. Change it there, or click the chain by its name to let go.",
                    l.name
                ))
            }
        }
    }

    /// Whether the timing of the current layer may be changed; if not, says why.
    pub fn timing_free(&mut self) -> bool {
        if !self.unlocked() {
            return false;
        }
        let note = self.timing_note(self.cursor.layer);
        let free = note.is_none();
        note.into_iter().for_each(|n| self.toast(n));
        free
    }

    /// The selected drawings of the current layer, or all of them.
    pub fn chosen_or_all(&self) -> RangeInclusive<usize> {
        self.chosen_or_all_on(self.cursor.layer).unwrap_or(0..=0)
    }

    /// The selected layers whose timing these commands can change.
    fn timed(&mut self) -> Vec<usize> {
        let mut list = self.timeable();
        list.retain(|i| self.shot().layers[*i].coloring.is_none());
        list
    }

    /// Runs one of the commands of this module.
    pub fn timing_command(&mut self, cmd: Cmd) {
        let layer = self.cursor.layer;
        match cmd {
            Cmd::PasteOver => {
                let ctx = self.files.ctx.clone();
                self.ask_to_paste(PasteTo::Drawing { over: true }, &ctx);
            }
            Cmd::CutToLayer | Cmd::CopyToLayer => self.to_new_layer(cmd == Cmd::CutToLayer),
            Cmd::SelectDrawings => {
                self.select_time(0..u32::MAX);
            }
            Cmd::SetExposure => {
                if !self.timed().is_empty() {
                    match self.chosen() {
                        Some(_) => (self.timeline.type_exposure, self.hide_panels) = (true, false),
                        None => self.toast("There is no drawing here"),
                    }
                }
            }
            Cmd::RepeatDrawings => {
                if !self.timed().is_empty() {
                    let mut r = self.timeline.repeat.clone();
                    r.until = self.shot().range().end;
                    self.dialog = Some(Dialog::Repeat(r));
                }
            }
            Cmd::Stretch => {
                if !self.timed().is_empty() {
                    let frames = self.layer().instances[self.chosen_or_all()].iter().map(|i| i.len).sum();
                    self.dialog = Some(Dialog::Stretch(Stretch { frames }));
                }
            }
            Cmd::JoinSame => {
                let gone = Cell::new(0);
                let list = self.timed();
                let done = self.edit_chosen("Join identical neighbours", &list, App::chosen_or_all_on, |l, r| {
                    gone.set(gone.get() + l.join_same(r));
                });
                self.timeline.range = None;
                match gone.get() {
                    _ if !done => {}
                    0 => {
                        self.history.discard_last();
                        self.toast("No neighbours look the same");
                    }
                    n => self.toast(format!("Joined, {} fewer", plural(n, "drawing"))),
                }
            }
            Cmd::ReverseDrawings => {
                let list = self.timed();
                self.edit_chosen("Reverse", &list, App::chosen_or_all_on, |l, r| l.instances[r].reverse());
            }
            Cmd::DuplicateStructure | Cmd::DuplicateStructureBelow => {
                self.duplicate_structure(cmd == Cmd::DuplicateStructure)
            }
            Cmd::MatchBelow => match self.layer_below(layer) {
                Some(of) => self.match_timing(layer, of, false),
                None => self.toast("There is no layer with drawings below"),
            },
            Cmd::LockTiming => {
                let timing = if self.layer().timing == Timing::Free { Timing::Locked } else { Timing::Free };
                let mut list = self.drawn();
                list.retain(|i| self.shot().layers[*i].coloring.is_none());
                self.set_timing(&list, timing);
            }
            _ => {}
        }
    }

    fn layer_below(&self, idx: usize) -> Option<usize> {
        let l = &self.shot().layers;
        (0..idx).rev().find(|i| !l[*i].folder && l[*i].coloring.is_none())
    }

    pub fn set_timing(&mut self, list: &[usize], timing: Timing) {
        let label = if timing == Timing::Free { "Unlock timing" } else { "Lock timing" };
        self.edit_shot(label, |s, _| list.iter().for_each(|i| s.layer_mut(*i).timing = timing));
    }

    fn duplicate_structure(&mut self, above: bool) {
        let mut list = self.drawn();
        list.retain(|i| self.shot().layers[*i].coloring.is_none() || !self.several());
        let shot = self.shot();
        // All go by the first one, so that none depends on one in between.
        let sources: Vec<(u64, usize)> =
            list.iter().map(|i| (shot.layers[*i].id, shot.timing_source(*i).unwrap_or(*i))).collect();
        let timing = |source: &Layer| match self.prefs.structure {
            Structure::Follow if source.coloring.is_none() => Timing::Follows(source.id),
            Structure::Free => Timing::Free,
            _ => Timing::Locked,
        };
        let plan: Vec<(u64, Timing)> = sources.iter().map(|(id, of)| (*id, timing(&shot.layers[*of]))).collect();
        let Some((name, kind)) = sources.first().map(|s| shot.layers[s.1].name.clone()).zip(plan.first().map(|p| p.1))
        else {
            return;
        };
        let new = self.edit_shot("Duplicate structure", |s, _| {
            let mut new = Vec::new();
            for (id, timing) in plan {
                let made = s.find(id).map(|i| s.duplicate_structure(i, timing, above));
                new.extend(made.map(|i| s.layers[i].id));
            }
            new
        });
        self.select_new(&new);
        if new.len() > 1 {
            return self.toast(format!("Duplicated the structure of {} layers", new.len()));
        }
        let new = &self.layer().name;
        self.toast(match kind {
            Timing::Follows(_) => format!("“{new}” follows the timing of “{name}”"),
            Timing::Locked => format!("“{new}” has the timing of “{name}”, locked"),
            Timing::Free => format!("“{new}” has the timing of “{name}”"),
        });
    }

    /// Gives a layer the timing of another one, and has it `follow` from then
    /// on.
    pub fn match_timing(&mut self, idx: usize, of: usize, follow: bool) {
        self.make_current(idx);
        if !self.unlocked() || (!follow && !self.timing_free()) {
            return;
        }
        let source = self.shot().layers[of].clone();
        let label = if follow { "Follow timing" } else { "Match timing" };
        let more = self.edit_layer(label, idx, |l| {
            // While it changes it follows nothing.
            l.timing = Timing::Free;
            let more = l.take_timing(&source);
            if follow {
                l.instances.truncate(source.instances.len());
                l.timing = Timing::Follows(source.id);
            }
            more
        });
        let l = self.layer();
        let text = match more {
            0 if follow => format!("“{}” follows the timing of “{}”", l.name, source.name),
            0 => format!("“{}” has the timing of “{}” now", l.name, source.name),
            n if follow => format!("“{}” has {} fewer: the last ones were left out", source.name, plural(n, "drawing")),
            n => format!("“{}” has {} fewer: the last ones come after it", source.name, plural(n, "drawing")),
        };
        self.toast(text);
    }

    /// Selected drawings, or what is selected of them, on layers of their own.
    fn to_new_layer(&mut self, cut: bool) {
        self.commit_float();
        let list = if cut { self.paintable() } else { self.drawn() };
        let chosen = list.iter().filter(|i| self.shot().layers[**i].coloring.is_none());
        let masks = self.masks(None);
        let chosen: Vec<_> =
            chosen.filter_map(|i| Some((self.shot().layers[*i].id, self.seen_on(*i)?, masks.on(*i)))).collect();
        if list.is_empty() {
            return;
        }
        let label = if cut { "Cut to a new layer" } else { "Copy to a new layer" };
        let new = self.edit_shot(label, |s, _| {
            let mut new = Vec::new();
            for (id, r, mask) in chosen {
                let made = s.find(id).and_then(|i| s.lift(i, r, mask.as_deref(), cut));
                new.extend(made.map(|i| s.layers[i].id));
            }
            new
        });
        if new.is_empty() {
            self.history.discard_last();
            return self.toast("There is nothing here to put on a new layer");
        }
        self.select_new(&new);
    }

    fn repeat_drawings(&mut self, r: &Repeat) {
        let new = Cell::new(0);
        let list = self.timed();
        self.edit_chosen("Repeat drawings", &list, App::chosen_or_all_on, |l, range| {
            new.set(new.get() + r.apply(l, range));
        });
        self.timeline.range = None;
        if new.get() == 0 {
            self.history.discard_last();
            self.toast("That is already as far as these drawings go");
        } else {
            self.toast(format!("Added {}", plural(new.get(), "drawing")));
        }
        self.timeline.repeat = r.clone();
    }

    /// Stretches the drawings of the current layer to a length, and those of
    /// the other selected layers by as much.
    fn stretch_drawings(&mut self, to: u32) {
        let sum = |l: &[Instance]| l.iter().map(|i| i.len).sum::<u32>();
        let from = sum(&self.layer().instances[self.chosen_or_all()]).max(1);
        let list = self.timed();
        self.edit_chosen("Stretch drawings", &list, App::chosen_or_all_on, |l, r| {
            let own = sum(&l.instances[r.clone()]) as f64;
            l.fit(r, (own * to as f64 / from as f64).round() as u32);
        });
    }
}

impl Default for Repeat {
    fn default() -> Self {
        Repeat { cycle: Cycle::Loop, times: 3, until: 1, up_to: false }
    }
}

impl Repeat {
    fn apply(&self, l: &mut Layer, range: RangeInclusive<usize>) -> usize {
        let amount = if self.up_to { Amount::Until(self.until) } else { Amount::Times(self.times) };
        // Other drawings, another order.
        let seed = l.instances[*range.start()].id;
        l.repeat(range, self.cycle, amount, seed).len()
    }
}

/// Says so if more than one layer is about to change.
fn others_note(ui: &mut Ui, app: &App) {
    let n = app.drawn().len().saturating_sub(1);
    if n > 0 {
        ui.weak(format!(
            "That is “{}”. {} selected as well and changed alike.",
            app.layer().name,
            match n {
                1 => "Another layer is".to_owned(),
                n => format!("{n} other layers are"),
            }
        ));
    }
}

pub fn repeat_dialog(ui: &mut Ui, r: &mut Repeat, app: &App) -> Outcome {
    ui.heading("Repeat drawings");
    let (l, range) = (app.layer(), app.chosen_or_all());
    let frames: u32 = l.instances[range.clone()].iter().map(|i| i.len).sum();
    let which = if app.timeline.range.is_some() { "selected" } else { "in this layer" };
    let n = range.clone().count();
    ui.weak(format!("{} {which}, {}", plural(n, "drawing"), plural(frames as usize, "frame")));
    others_note(ui, app);
    ui.horizontal(|ui| {
        for c in Cycle::ALL {
            ui.selectable_value(&mut r.cycle, c, c.label());
        }
    });
    let about = match r.cycle {
        Cycle::Loop => "1 2 3 1 2 3 …",
        Cycle::PingPong => "1 2 3 2 1 2 3 …",
        Cycle::Random => "Never the same twice in a row: good for lines that boil",
    };
    ui.weak(about);
    ui.horizontal(|ui| {
        ui.radio_value(&mut r.up_to, false, "Another");
        let most = (LAST.saturating_sub(l.end()) / frames.max(1)).clamp(1, 999);
        if ui.add(egui::DragValue::new(&mut r.times).range(1..=most).speed(0.1)).changed() {
            r.up_to = false;
        }
        ui.label("times, moving along what comes after");
    });
    ui.horizontal(|ui| {
        ui.radio_value(&mut r.up_to, true, "Up to frame");
        if ui.add(egui::DragValue::new(&mut r.until).range(1..=LAST).speed(0.3)).changed() {
            r.up_to = true;
        }
        ui.label("over what is there");
    });
    let mut after = l.clone();
    let new = r.apply(&mut after, range);
    ui.weak(format!("Adds {}. The layer ends at frame {}.", plural(new, "drawing"), after.end()));
    match buttons(ui, "Repeat", new > 0) {
        Some(true) => {
            let r = r.clone();
            Outcome::Do(Box::new(move |app| app.repeat_drawings(&r)))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

pub fn stretch_dialog(ui: &mut Ui, s: &mut Stretch, app: &App) -> Outcome {
    ui.heading("Stretch to a length");
    let (l, range) = (app.layer(), app.chosen_or_all());
    let n = range.clone().count() as u32;
    let frames: u32 = l.instances[range.clone()].iter().map(|i| i.len).sum();
    let which = if app.timeline.range.is_some() { "selected" } else { "in this layer" };
    ui.weak(format!("{} {which}, {}", plural(n as usize, "drawing"), plural(frames as usize, "frame")));
    others_note(ui, app);
    let head = l.head(*range.start());
    ui.horizontal(|ui| {
        ui.label("New length");
        ui.add(egui::DragValue::new(&mut s.frames).range(n..=LAST).speed(0.3).suffix(" frames"));
        ui.weak(format!("{:.2} s", s.frames as f32 / app.project.fps));
    });
    ui.horizontal(|ui| {
        let end = app.shot().range().end.saturating_sub(head);
        for (name, to) in [("Half", frames.div_ceil(2)), ("Double", frames * 2), ("To the end of the shot", end)] {
            if ui.add_enabled(to >= n, egui::Button::new(name)).clicked() {
                s.frames = to.min(LAST);
            }
        }
    });
    ui.weak("The exposures keep their proportions, with one frame each at least.");
    match buttons(ui, "Stretch", s.frames != frames) {
        Some(true) => {
            let to = s.frames;
            Outcome::Do(Box::new(move |app| app.stretch_drawings(to)))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

/// Exposure of the drawing under the playhead or the selected ones, to type or
/// to drag.
pub fn exposure_field(app: &mut App, ui: &mut Ui) {
    let l = app.layer();
    let range = app.chosen().filter(|_| !l.folder);
    let mut n = range.clone().map_or(1, |r| l.instances[*r.start()].len);
    let free = !l.folder && !l.locked && l.timing == Timing::Free;
    let range = range.filter(|_| free || app.several());
    let digits = n.to_string().len();
    let field = egui::DragValue::new(&mut n).range(1..=9_999).speed(0.1).prefix("× ").update_while_editing(false);
    let tip = Cmd::SetExposure.explain("Exposure of this drawing, or of the selected ones", ui.ctx());
    let r = ui.add_enabled_ui(range.is_some(), |ui| ui.add_sized([46.0, 22.0], field)).inner.on_hover_text(tip);
    if std::mem::take(&mut app.timeline.type_exposure) {
        r.request_focus();
        theme::select_all(ui.ctx(), r.id, digits);
    }
    let Some(range) = range.filter(|_| r.changed()) else { return };
    let list = app.timed();
    let all: Vec<_> = list.iter().filter_map(|i| Some((*i, app.chosen_on(*i)?))).collect();
    let keep = app.timeline.range.clone();
    let key = 0x0E_0000_0000 + app.layer().instances[*range.start()].id;
    app.edit_keyed("Set exposure", key, |p, c| {
        let s = p.shot_mut(c.shot);
        all.into_iter().for_each(|(i, r)| r.for_each(|d| s.layer_mut(i).set_exposure(d, n)));
        let l = &s.layers[c.layer];
        if keep.is_none() && free {
            // The playhead stays on the drawing.
            c.frame = c.frame.min(l.head(*range.start()) + n - 1);
        }
    });
    if !r.dragged() {
        app.history.seal();
    }
    app.timeline.range = keep;
}

/// Entries about the timing of drawings.
pub fn drawing_items(app: &mut App, ui: &mut Ui) {
    ui.horizontal(|ui| {
        for n in 1..=4u32 {
            if ui.button(format!("On {n}s")).clicked() {
                let list = app.timed();
                app.edit_chosen("Set exposure", &list, App::chosen_or_all_on, |l, r| {
                    r.for_each(|i| l.set_exposure(i, n));
                });
                ui.close();
            }
        }
    });
    for c in [Cmd::SetExposure, Cmd::Longer, Cmd::Shorter] {
        commands::item(app, ui, c);
    }
    ui.separator();
    for c in [Cmd::RepeatDrawings, Cmd::Stretch, Cmd::JoinSame, Cmd::ReverseDrawings, Cmd::SelectDrawings] {
        commands::item(app, ui, c);
    }
}

/// Entries about the timing of a whole layer.
pub fn layer_items(app: &mut App, ui: &mut Ui, idx: usize) {
    commands::item(app, ui, Cmd::DuplicateStructure);
    commands::item(app, ui, Cmd::DuplicateStructureBelow);
    ui.menu_button("A duplicated structure…", |ui| {
        for (value, name) in [
            (Structure::Follow, "Follows later changes of the original"),
            (Structure::Lock, "Keeps its timing, locked"),
            (Structure::Free, "Can be changed freely"),
        ] {
            if ui.radio_value(&mut app.prefs.structure, value, name).clicked() {
                ui.close();
            }
        }
    });
    ui.separator();
    let shot = app.project.shots[app.cursor.shot].clone();
    let others = |i: &usize| *i != idx && !shot.layers[*i].folder && shot.layers[*i].coloring.is_none();
    let others: Vec<usize> = (0..shot.layers.len()).rev().filter(others).collect();
    ui.add_enabled_ui(!others.is_empty(), |ui| {
        ui.menu_button("Match timing of", |ui| {
            for i in &others {
                if ui.button(&shot.layers[*i].name).clicked() {
                    app.match_timing(idx, *i, false);
                    ui.close();
                }
            }
        });
        ui.menu_button("Follow timing of", |ui| {
            for i in &others {
                let l = &shot.layers[*i];
                let on = shot.layers[idx].timing == Timing::Follows(l.id);
                let button = egui::Button::new(&l.name).selected(on);
                if ui.add_enabled(shot.can_follow(idx, *i), button).clicked() {
                    if on {
                        app.set_timing(&[idx], Timing::Free);
                    } else {
                        app.match_timing(idx, *i, true);
                    }
                    ui.close();
                }
            }
        });
    });
    commands::item(app, ui, Cmd::LockTiming);
}

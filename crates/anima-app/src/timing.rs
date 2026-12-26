//! Commands about the timing of whole layers and runs of drawings.

use crate::app::{App, Clip};
use crate::commands::{self, Cmd};
use crate::dialogs::{buttons, Dialog, Outcome};
use crate::prefs::Structure;
use crate::theme;
use anima_core::timing::{Amount, Cycle};
use anima_core::{Instance, Layer, Timing};
use egui::Ui;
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

fn plural(n: usize, what: &str) -> String {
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

    /// The selected drawings, or all of the layer.
    pub fn chosen_or_all(&self) -> RangeInclusive<usize> {
        self.timeline.range.clone().unwrap_or(0..=self.layer().instances.len() - 1)
    }

    /// Runs one of the commands of this module.
    pub fn timing_command(&mut self, cmd: Cmd) {
        let layer = self.cursor.layer;
        match cmd {
            Cmd::PasteOver => self.paste(true),
            Cmd::CutToLayer | Cmd::CopyToLayer => self.to_new_layer(cmd == Cmd::CutToLayer),
            Cmd::SelectDrawings => {
                let last = self.layer().instances.len() - 1;
                self.timeline.range = Some(0..=last);
            }
            Cmd::SetExposure => {
                if self.timing_free() {
                    match self.chosen() {
                        Some(_) => (self.timeline.type_exposure, self.hide_panels) = (true, false),
                        None => self.toast("There is no drawing here"),
                    }
                }
            }
            Cmd::RepeatDrawings => {
                if self.timing_free() {
                    let mut r = self.timeline.repeat.clone();
                    r.until = self.shot().range().end;
                    self.dialog = Some(Dialog::Repeat(r));
                }
            }
            Cmd::Stretch => {
                if self.timing_free() {
                    let frames = self.layer().instances[self.chosen_or_all()].iter().map(|i| i.len).sum();
                    self.dialog = Some(Dialog::Stretch(Stretch { frames }));
                }
            }
            Cmd::JoinSame => {
                if self.timing_free() {
                    let r = self.chosen_or_all();
                    let gone = self.edit_shot("Join identical neighbours", |s, c| s.layer_mut(c.layer).join_same(r));
                    if gone == 0 {
                        self.history.discard_last();
                        self.toast("No neighbours look the same");
                    } else {
                        self.toast(format!("Joined, {} fewer", plural(gone, "drawing")));
                    }
                }
            }
            Cmd::ReverseDrawings => {
                if self.timing_free() {
                    let keep = self.timeline.range.clone();
                    let r = self.chosen_or_all();
                    self.edit_layer("Reverse", layer, |l| l.instances[r].reverse());
                    self.timeline.range = keep;
                }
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
                self.set_timing(layer, timing);
            }
            _ => {}
        }
    }

    fn layer_below(&self, idx: usize) -> Option<usize> {
        let l = &self.shot().layers;
        (0..idx).rev().find(|i| !l[*i].folder && l[*i].coloring.is_none())
    }

    pub fn set_timing(&mut self, idx: usize, timing: Timing) {
        let label = if timing == Timing::Free { "Unlock timing" } else { "Lock timing" };
        self.edit_layer(label, idx, |l| l.timing = timing);
    }

    fn duplicate_structure(&mut self, above: bool) {
        let (shot, idx) = (self.shot(), self.cursor.layer);
        // All go by the first one, so that none depends on one in between.
        let first = shot.timing_source(idx).unwrap_or(idx);
        let source = &shot.layers[first];
        let timing = match self.prefs.structure {
            Structure::Follow if source.coloring.is_none() => Timing::Follows(source.id),
            Structure::Free => Timing::Free,
            _ => Timing::Locked,
        };
        let (name, follows) = (source.name.clone(), matches!(timing, Timing::Follows(_)));
        self.edit_shot("Duplicate structure", |s, c| c.layer = s.duplicate_structure(c.layer, timing, above));
        self.timeline.reveal_layer = true;
        let new = &self.layer().name;
        self.toast(match timing {
            _ if follows => format!("“{new}” follows the timing of “{name}”"),
            Timing::Locked => format!("“{new}” has the timing of “{name}”, locked"),
            _ => format!("“{new}” has the timing of “{name}”"),
        });
    }

    /// Gives a layer the timing of another one, and has it `follow` from then
    /// on.
    pub fn match_timing(&mut self, idx: usize, of: usize, follow: bool) {
        self.go_to_layer(idx);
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

    /// Selected drawings, or what is selected of them, on a layer of their own.
    fn to_new_layer(&mut self, cut: bool) {
        self.commit_float();
        if cut && !self.unlocked() {
            return;
        }
        let Some(range) = self.chosen_or_seen() else { return self.toast("There is no drawing here") };
        let mask = self.selection.as_ref().map(|s| s.mask.clone());
        let label = if cut { "Cut to a new layer" } else { "Copy to a new layer" };
        let new = self.edit_shot(label, |s, c| {
            let new = s.lift(c.layer, range, mask.as_deref(), cut)?;
            c.layer = new;
            Some(new)
        });
        if new.is_none() {
            self.history.discard_last();
            return self.toast("There is nothing here to put on a new layer");
        }
        self.timeline.reveal_layer = true;
    }

    pub fn paste(&mut self, over: bool) {
        let list = match self.clip.clone() {
            Some(Clip::Pixels(image)) => {
                return match self.target() {
                    Ok(t) => self.start_float(t, image, true),
                    Err(e) => self.toast(e),
                }
            }
            Some(Clip::Drawings(list)) if self.unlocked() => list,
            _ => return,
        };
        if let Some(note) = self.timing_note(self.cursor.layer) {
            // The pictures go into the drawings there are.
            let Some((i, _)) = self.layer().locate(self.cursor.frame) else { return self.toast(note) };
            let n = self.edit_shot("Paste drawings", |s, c| s.layer_mut(c.layer).fill_in(i, &list));
            if n < list.len() {
                self.toast(format!(
                    "There was room for {} only: the timing of this layer is locked",
                    plural(n, "drawing")
                ));
            }
            return;
        }
        self.edit_shot("Paste drawings", |s, c| {
            let l = s.layer_mut(c.layer);
            let copies: Vec<Instance> = list.iter().map(Instance::copy).collect();
            match l.locate(c.frame) {
                Some((i, _)) if !over => {
                    l.instances.splice(i + 1..i + 1, copies);
                    c.frame = l.head(i + 1);
                }
                None if c.frame < l.start && !over => {
                    // Up to the first drawing, in place of a new one.
                    l.new_drawing(c.frame);
                    l.instances.splice(0..1, copies);
                }
                // At the end there is nothing to move along.
                _ => _ = l.overwrite(c.frame, copies),
            }
        });
        self.timeline.reveal_frame = true;
    }

    fn repeat_drawings(&mut self, r: &Repeat) {
        let range = self.chosen_or_all();
        let r = r.clone();
        let new = self.edit_shot("Repeat drawings", |s, c| r.apply(s.layer_mut(c.layer), range));
        if new == 0 {
            self.history.discard_last();
            self.toast("That is already as far as these drawings go");
        } else {
            self.toast(format!("Added {}", plural(new, "drawing")));
        }
        self.timeline.repeat = r;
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

pub fn repeat_dialog(ui: &mut Ui, r: &mut Repeat, app: &App) -> Outcome {
    ui.heading("Repeat drawings");
    let (l, range) = (app.layer(), app.chosen_or_all());
    let frames: u32 = l.instances[range.clone()].iter().map(|i| i.len).sum();
    let which = if app.timeline.range.is_some() { "selected" } else { "in this layer" };
    let n = range.clone().count();
    ui.weak(format!("{} {which}, {}", plural(n, "drawing"), plural(frames as usize, "frame")));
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
            Outcome::Do(Box::new(move |app| {
                let keep = app.timeline.range.clone();
                app.edit_shot("Stretch drawings", |s, c| s.layer_mut(c.layer).fit(range, to));
                app.timeline.range = keep;
            }))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

/// Exposure of the drawing under the playhead or the selected ones, to type or
/// to drag.
pub fn exposure_field(app: &mut App, ui: &mut Ui) {
    let range = app.chosen();
    let mut n = range.clone().map_or(1, |r| app.layer().instances[*r.start()].len);
    let l = app.layer();
    let range = range.filter(|_| !l.folder && !l.locked && l.timing == Timing::Free);
    let digits = n.to_string().len();
    let field = egui::DragValue::new(&mut n).range(1..=9_999).speed(0.1).prefix("× ").update_while_editing(false);
    let tip = format!("Exposure of this drawing, or of the selected ones  ({})", Cmd::SetExposure.shortcut(ui.ctx()));
    let r = ui.add_enabled_ui(range.is_some(), |ui| ui.add_sized([46.0, 22.0], field)).inner.on_hover_text(tip);
    if std::mem::take(&mut app.timeline.type_exposure) {
        r.request_focus();
        theme::select_all(ui.ctx(), r.id, digits);
    }
    let Some(range) = range.filter(|_| r.changed()) else { return };
    let keep = app.timeline.range.clone();
    let key = 0x0E_0000_0000 + app.layer().instances[*range.start()].id;
    app.edit_keyed("Set exposure", key, |p, c| {
        let l = p.shot_mut(c.shot).layer_mut(c.layer);
        range.clone().for_each(|i| l.set_exposure(i, n));
        if keep.is_none() {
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
                if app.timing_free() {
                    let (keep, r) = (app.timeline.range.clone(), app.chosen_or_all());
                    app.edit_shot("Set exposure", |s, c| r.for_each(|i| s.layer_mut(c.layer).set_exposure(i, n)));
                    app.timeline.range = keep;
                }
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
                        app.set_timing(idx, Timing::Free);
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

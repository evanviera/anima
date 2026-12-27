//! Looks to begin with, looks saved for all projects, and the look of the
//! whole film.

use super::library::{self, Saved, Shelf};
use super::{graph, look_list_here, users};
use crate::app::App;
use crate::theme;
use anima_core::comp::starters::{Starter, STARTERS};
use anima_core::comp::{Backdrop, Look};
use egui::{vec2, Ui};
use std::sync::Arc;

/// What a list of looks was asked for.
enum Chosen {
    Starter(&'static Starter),
    Saved(Saved),
    Gone(Saved),
}

impl App {
    /// The look that is worked on: that of this shot, or that of the film.
    pub fn look(&self) -> Option<&Arc<Look>> {
        match self.nodes.film {
            true => self.project.look_of_film(),
            false => self.project.look_of(self.shot()),
        }
    }

    /// Lets the selected shots, or the whole film, have another look.
    pub(super) fn use_look(&mut self, id: Option<u64>) {
        if !self.nodes.film {
            return self.give_look(&self.picked_shots(), id);
        }
        if self.project.film_look != id {
            self.edit(if id.is_some() { "Use look" } else { "No look" }, |p, _| p.film_look = id);
            self.preview.kept |= id.is_some();
        }
    }

    /// Goes from the look of the shot to that of the film, or back.
    fn look_at_film(&mut self, film: bool) {
        if self.nodes.film != film {
            (self.nodes.film, self.nodes.fit) = (film, None);
            self.nodes.path.clear();
            self.nodes.selected.clear();
        }
    }

    /// An empty look, with a branch for each group of the shot.
    fn first_look(&self, stem: &str) -> Look {
        let name = self.project.free_look_name(stem);
        match self.nodes.film {
            // The groups are not the same in every shot.
            true => Look::new(name),
            false => Look::for_shot(name, self.shot()),
        }
    }

    pub(super) fn new_look(&mut self) {
        let look = self.first_look(if self.nodes.film { "Film" } else { "Look" });
        self.use_new_look("New look", look);
    }

    /// Puts the nodes of a starter on top of the look, or makes one of them.
    fn add_starter(&mut self, s: &Starter) {
        let label = format!("Add {}", s.name);
        let old = self.look().cloned();
        let mut look = old.as_deref().cloned().unwrap_or_else(|| self.first_look(s.name));
        let ids = look.put_on_top(s);
        let around = graph::bounds(&look, &self.project.node_groups, &ids, self.cursor.frame as i32);
        if let Some(r) = around {
            let rect = [r.left() - 20.0, r.top() - 44.0, r.width() + 40.0, r.height() + 64.0];
            look.backdrops.push(Backdrop { rect, ..Backdrop::new(s.name) });
        }
        self.nodes.path.clear();
        match old {
            Some(_) => drop(self.edit_look(&label, 0, |l| *l = look)),
            None => self.use_new_look(&label, look),
        }
        (self.nodes.fit, self.nodes.selected) = (None, Vec::new());
    }

    pub(super) fn save_look(&mut self, l: &Look) {
        match library::save(Shelf::Looks, &l.name, |to| to.adopt_look(&self.project, l.id)) {
            Ok(()) => self.toast(format!("“{}” is under “Presets” in all projects now", l.name)),
            Err(e) => self.error(format!("Could not save “{}”: {e}", l.name)),
        }
    }

    fn add_saved_look(&mut self, s: &Saved) {
        match library::read(Shelf::Looks, &s.path) {
            Ok((from, id)) => {
                let (film, shots) = (self.nodes.film, self.picked_shots());
                self.edit(&format!("Use look {}", s.name), |p, _| {
                    let id = p.adopt_look(&from, id);
                    match film {
                        true => p.film_look = id,
                        false => shots.iter().for_each(|i| p.shot_mut(*i).look = id),
                    }
                });
                self.preview.kept |= self.nodes.open;
            }
            Err(e) => self.error(format!("Could not read this look: {e}")),
        }
    }

    fn take(&mut self, c: Chosen) {
        match c {
            Chosen::Starter(s) => self.add_starter(s),
            Chosen::Saved(s) => self.add_saved_look(&s),
            Chosen::Gone(s) => library::remove(self, &s.path),
        }
    }
}

/// Starters and saved looks in columns.
fn choices(ui: &mut Ui, on_top: bool) -> Option<Chosen> {
    let mut chosen = None;
    let button = |ui: &mut Ui, name: &str| {
        let b = egui::Button::new(name).truncate().right_text("");
        ui.add_sized([112.0, 22.0], b)
    };
    ui.spacing_mut().item_spacing = vec2(5.0, 5.0);
    theme::title(ui, if on_top { "Put on top of this look" } else { "Begin with" });
    egui::Grid::new("starters").num_columns(3).spacing(vec2(5.0, 5.0)).show(ui, |ui| {
        for (i, s) in STARTERS.iter().enumerate() {
            if button(ui, s.name).on_hover_text(s.tip).clicked() {
                chosen = Some(Chosen::Starter(s));
            }
            if i % 3 == 2 {
                ui.end_row();
            }
        }
    });
    let saved = library::list(Shelf::Looks);
    if saved.is_empty() {
        return chosen;
    }
    ui.add_space(4.0);
    theme::title(ui, if on_top { "Use a saved look instead" } else { "Saved looks" });
    egui::Grid::new("saved looks").num_columns(3).spacing(vec2(5.0, 5.0)).show(ui, |ui| {
        for (i, s) in saved.into_iter().enumerate() {
            let r = button(ui, &s.name);
            if r.clicked() {
                chosen = Some(Chosen::Saved(s.clone()));
            }
            r.on_hover_text(&s.name).context_menu(|ui| {
                if ui.button("Remove from the saved ones").clicked() {
                    chosen = Some(Chosen::Gone(s.clone()));
                    ui.close();
                }
            });
            if i % 3 == 2 {
                ui.end_row();
            }
        }
    });
    chosen
}

/// The button for them, at the top.
pub(super) fn button(app: &mut App, ui: &mut Ui) {
    let r = ui.menu_button("Presets", |ui| {
        if let Some(c) = choices(ui, true) {
            app.take(c);
            ui.close();
        }
    });
    r.response.on_hover_text("Ready-made looks, and those you saved");
}

/// This shot, or the whole film.
pub(super) fn switch(app: &mut App, ui: &mut Ui) {
    let film = app.nodes.film;
    let n = app.project.shots.len();
    let tips = [
        "The look of this shot".to_owned(),
        format!("A look that goes on top of every shot ({n}), whatever its own look is: for grain, colours or bars"),
    ];
    for (to, name, tip) in [(false, "Shot", &tips[0]), (true, "Film", &tips[1])] {
        // Whether there is one can be seen from the other side.
        let has = if to { app.project.film_look.is_some() } else { app.shot().look.is_some() };
        let text = if has && film != to { format!("{name} •") } else { name.to_owned() };
        if ui.selectable_label(film == to, text).on_hover_text(tip).clicked() {
            app.look_at_film(to);
        }
    }
}

/// What there is to see without a look.
pub(super) fn nothing(app: &mut App, ui: &mut Ui) {
    let film = app.nodes.film;
    let (new, other) = match (film, app.picked_shots().len()) {
        (true, _) => ("New look for the film".into(), "Use the look of a shot".into()),
        (_, 1) => ("New look for this shot".into(), "Use a look of another shot".into()),
        (_, n) => (format!("New look for {n} shots"), format!("Use a look for {n} shots")),
    };
    ui.vertical_centered(|ui| {
        ui.label(match film {
            true => "The film has no look of its own. It would go on top of every shot.",
            false => "This shot has no look: its layers are shown as they are.",
        });
        if ui.button(new).clicked() {
            app.new_look();
        }
        if !app.project.looks.is_empty() {
            ui.menu_button(other, |ui| look_list_here(app, ui));
        }
        if !film {
            ui.weak(
                "Put layers into groups such as BG and Character first, and the look begins with a branch for each.",
            );
        }
    });
    ui.add_space(10.0);
    if let Some(c) = choices(ui, false) {
        app.take(c);
    }
}

/// Who uses a look, in words.
pub(super) fn used_by(app: &App, id: u64) -> String {
    let n = users(app, id);
    let shots = format!("{n} {}", if n == 1 { "shot" } else { "shots" });
    match (app.project.film_look == Some(id), n) {
        (true, 0) => "the film".into(),
        (true, _) => format!("the film, {shots}"),
        _ => shots,
    }
}

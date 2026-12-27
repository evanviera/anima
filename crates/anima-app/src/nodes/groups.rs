//! Node groups in the editor: making them, going into them, and the bar at the
//! top while one is open.

use super::library::{self, Shelf};
use crate::app::App;
use crate::theme::{self, Icon};
use anima_core::comp::{group, Kind};
use egui::{vec2, Key, RichText, Ui};

impl App {
    /// As much of the way into node groups as is still there. Undoing, or
    /// another shot, can take the ground away.
    pub(super) fn open_groups(&self) -> Vec<u64> {
        let mut path = self.nodes.path.clone();
        let Some(mut at) = self.look() else { return Vec::new() };
        for (i, id) in self.nodes.path.iter().enumerate() {
            match at.node(*id).and_then(|n| group::of(n, &self.project.node_groups)) {
                Some(g) => at = g,
                None => {
                    path.truncate(i);
                    break;
                }
            }
        }
        path
    }

    pub(super) fn make_node_group(&mut self) {
        let Some(id) = self.graph().map(|l| l.id) else { return };
        let picked = self.nodes.selected.clone();
        let name = "Node group";
        // Tried on a copy first, for what does not work is no step to undo.
        if let Err(why) = self.project.as_ref().clone().make_node_group(id, &picked, name) {
            return self.toast(why);
        }
        let made = self.edit("Make a node group", |p, _| {
            let made = p.make_node_group(id, &picked, name);
            p.mend_group(id);
            made
        });
        if let Ok(node) = made {
            self.nodes.selected = vec![node];
            self.rename_node(node);
        }
    }

    pub(super) fn undo_node_groups(&mut self) {
        let Some(l) = self.graph() else { return };
        let id = l.id;
        let picked = l.nodes.iter().filter(|n| n.kind == Kind::Group && self.nodes.selected.contains(&n.id));
        let picked: Vec<u64> = picked.map(|n| n.id).collect();
        if picked.is_empty() {
            return self.toast("Select a node group first");
        }
        let nodes = self.edit("Take a node group apart", |p, _| {
            let nodes: Vec<u64> = picked.iter().filter_map(|n| p.undo_node_group(id, *n)).flatten().collect();
            p.mend_group(id);
            nodes
        });
        self.nodes.selected = nodes;
    }

    /// Into the selected node group, or else back out of the one that is open.
    pub(super) fn open_node_group(&mut self) {
        let Some(l) = self.graph() else { return };
        let picked = l.nodes.iter().filter(|n| self.nodes.selected.contains(&n.id));
        let picked = picked.filter(|n| group::of(n, &self.project.node_groups).is_some());
        let picked: Vec<u64> = picked.map(|n| n.id).collect();
        match picked.as_slice() {
            [one] => {
                self.nodes.path.push(*one);
                self.nodes.selected.clear();
            }
            _ if !self.nodes.path.is_empty() => self.leave_node_group(self.nodes.path.len() - 1),
            _ => self.toast("Select a node group to open it"),
        }
    }

    /// Goes back until `deep` groups are open.
    fn leave_node_group(&mut self, deep: usize) {
        let out = self.nodes.path.get(deep).copied();
        self.nodes.path.truncate(deep);
        // Selected, so that the same key leads back in.
        self.nodes.selected = out.into_iter().collect();
        self.nodes.keep = true;
    }

    pub(super) fn own_node_group(&mut self, node: u64) {
        let Some(id) = self.graph().map(|l| l.id) else { return };
        self.edit("Make a node group of its own", |p, _| p.own_node_group(id, node));
    }

    pub(super) fn save_node_group(&mut self, id: u64) {
        let Some(g) = self.project.node_group(id).cloned() else { return };
        let done = library::save(Shelf::Groups, &g.name, |to| to.adopt_node_group(&self.project, id));
        match done {
            Ok(()) => self.toast(format!("“{}” is in the Add menu of all projects now", g.name)),
            Err(e) => self.error(format!("Could not save “{}”: {e}", g.name)),
        }
    }
}

/// The bar while a node group is open.
pub(super) fn header(app: &mut App, ui: &mut Ui) {
    let Some(look) = app.look().cloned() else { return };
    let tip = "Back out of the node group (Tab)";
    if ui.button(format!("‹  {}", look.name)).on_hover_text(tip).clicked() {
        return app.leave_node_group(0);
    }
    let mut names = Vec::new();
    let mut at = &look;
    for id in &app.nodes.path {
        let Some(g) = at.node(*id).and_then(|n| group::of(n, &app.project.node_groups)) else { break };
        names.push(g.name.clone());
        at = g;
    }
    let (g, last) = (at.clone(), names.len());
    for (i, name) in names.into_iter().enumerate() {
        ui.weak("/");
        if i + 1 < last {
            if ui.button(name).on_hover_text(tip).clicked() {
                return app.leave_node_group(i + 1);
            }
            continue;
        }
        let Some((text, fresh)) = &mut app.nodes.rename_look else {
            ui.label(RichText::new(name).strong());
            continue;
        };
        let r = ui.add_sized([150.0, 22.0], egui::TextEdit::singleline(text));
        if std::mem::take(fresh) {
            r.request_focus();
        } else if r.lost_focus() {
            let (text, _) = app.nodes.rename_look.take().expect("it is there");
            if !text.trim().is_empty() && !ui.input(|i| i.key_pressed(Key::Escape)) {
                app.edit_look("Rename node group", 0, |l| l.name = text.trim().to_owned());
            }
        }
    }
    let uses = app.project.group_uses(g.id);
    if uses > 1 {
        let tip =
            format!("This group is used {uses} times, and changes show in all of them. Click for a copy of its own");
        if ui.button(format!("{uses} uses")).on_hover_text(tip).clicked() {
            let node = app.nodes.path.pop().expect("a group is open");
            app.own_node_group(node);
            app.nodes.path.push(node);
        }
    }
    let menu = egui::containers::menu::MenuConfig::new();
    let menu = menu.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    egui::containers::menu::MenuButton::new("Group").config(menu).ui(ui, |ui| {
        ui.set_min_width(230.0);
        if ui.button("Rename").clicked() {
            app.nodes.rename_look = Some((g.name.clone(), true));
            ui.close();
        }
        if ui.button("Save for all projects").on_hover_text("It is in the Add menu everywhere then").clicked() {
            app.save_node_group(g.id);
            ui.close();
        }
        if ui.button("Show all nodes").clicked() {
            app.fit_nodes(&[]);
            ui.close();
        }
        if ui.button("Delete the group").on_hover_text("Pictures go on as if it had not been there").clicked() {
            app.leave_node_group(app.nodes.path.len() - 1);
            app.edit("Delete node group", |p, _| p.remove_node_group(g.id));
            ui.close();
        }
        ui.separator();
        dials(app, ui, g.id);
    });
    super::add_button(app, ui);
    super::header_end(app, ui);
}

/// The values that are on show, to rename and sort them.
fn dials(app: &mut App, ui: &mut Ui, id: u64) {
    let Some(g) = app.project.node_group(id).cloned() else { return };
    ui.label("Values on show");
    if g.dials.is_empty() {
        ui.weak("None yet. Click the dot at the left of a value to let each use of the group set its own.");
        return;
    }
    let last = g.dials.len() - 1;
    for (i, d) in g.dials.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
            let mut name = d.name.clone();
            let edit = egui::TextEdit::singleline(&mut name).align(egui::Align2::LEFT_CENTER);
            let r = ui.add_sized([150.0, 20.0], edit);
            if r.changed() && !name.trim().is_empty() {
                app.edit_look("Rename a value", 0xD2_0000_0000 + i as u64, |l| l.dials[i].name = name);
            }
            if ui.add_enabled(i > 0, egui::Button::new("↑").small()).on_hover_text("Further up").clicked() {
                app.edit_look("Sort values", 0, |l| l.dials.swap(i, i - 1));
            }
            if ui.add_enabled(i < last, egui::Button::new("↓").small()).on_hover_text("Further down").clicked() {
                app.edit_look("Sort values", 0, |l| l.dials.swap(i, i + 1));
            }
            if theme::icon_button(ui, Icon::Trash, 20.0, false, "Take it off the group").clicked() {
                app.edit_look("Take a value off the group", 0, |l| drop(l.dials.remove(i)));
            }
        });
    }
}

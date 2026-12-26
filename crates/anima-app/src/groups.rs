//! Groups of layers, such as BG and Character: which layer is in which, and
//! how each of them moves with the camera.

use crate::app::App;
use crate::commands::{self, Cmd};
use crate::theme::{self, Icon};
use anima_core::{Group, Project};
use egui::{vec2, Color32, Sense, Ui};

/// Name and colour of a group, and whether the layer is in it by itself and
/// not by way of its folder.
pub fn of(p: &Project, shot: usize, layer: usize) -> Option<(String, Color32, bool)> {
    let s = &p.shots[shot];
    let g = p.group(s.group_of(layer)?)?;
    Some((g.name.clone(), color(g.tag), s.layers[layer].group.is_some()))
}

pub fn color(tag: u8) -> Color32 {
    theme::TAGS[tag as usize % theme::TAGS.len()]
}

/// The groups to put a layer into.
pub fn menu(app: &mut App, ui: &mut Ui, layer: usize) {
    let l = &app.shot().layers[layer];
    let (own, folder) = (l.group, l.folder);
    let inherited = own.is_none().then(|| of(&app.project, app.cursor.shot, layer)).flatten();
    let choose = |app: &mut App, ui: &mut Ui, text: String, group: Option<u64>, dot: Option<Color32>| {
        let r = ui.selectable_label(own == group, format!("      {text}"));
        if let Some(c) = dot {
            ui.painter().circle_filled(r.rect.left_center() + vec2(13.0, 0.0), 5.0, c);
        }
        if r.clicked() && own != group {
            app.edit_layer("Group", layer, |l| l.group = group);
            ui.close();
        }
    };
    let none = match &inherited {
        Some((name, ..)) => format!("As the folder: {name}"),
        None => "None".into(),
    };
    choose(app, ui, none, None, None);
    for g in app.project.groups.clone() {
        choose(app, ui, g.name.clone(), Some(g.id), Some(color(g.tag)));
    }
    if folder {
        ui.weak("Everything in the folder belongs to it");
    }
    ui.separator();
    commands::item(app, ui, Cmd::Groups);
}

/// The window that lists them.
pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.groups_open {
        return;
    }
    let mut open = true;
    let window = egui::Window::new("Groups").id(egui::Id::unique("groups")).open(&mut open);
    let window = window.default_pos(app.canvas.rect.min + vec2(24.0, 24.0));
    window.collapsible(false).resizable(false).default_width(430.0).show(ctx, |ui| {
        ui.weak("Looks treat the layers of each group in their own way. Right-click a layer to put it into one.");
        ui.add_space(4.0);
        let groups = app.project.groups.clone();
        let shot = app.shot().clone();
        egui::Grid::new("groups").num_columns(5).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
            for t in ["", "Name", "Follows the camera", "In this shot", ""] {
                ui.weak(t);
            }
            ui.end_row();
            for (i, g) in groups.iter().enumerate() {
                row(app, ui, i, g, &shot);
                ui.end_row();
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            if ui.button("Add a group").clicked() {
                let n = app.project.groups.len() as u8;
                app.edit("Add group", |p, _| p.groups.push(Group::new("New group", 1 + (n * 3) % 8)));
            }
            ui.weak("Below 100 % a group slides slower than the camera, as if it were far away.");
        });
    });
    app.groups_open = open;
}

fn row(app: &mut App, ui: &mut Ui, i: usize, g: &Group, shot: &anima_core::Shot) {
    let (rect, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
    let r = ui.interact(rect, ui.scope_id().with(("tag", g.id)), Sense::click());
    ui.painter().circle_filled(rect.center(), if r.hovered() { 8.0 } else { 7.0 }, color(g.tag));
    if r.on_hover_text("Another colour").clicked() {
        app.edit("Group colour", |p, _| p.groups[i].tag = 1 + g.tag % 8);
    }
    let mut name = g.name.clone();
    let field = egui::TextEdit::singleline(&mut name).id_salt(("name", g.id));
    if ui.add_sized([130.0, 20.0], field).changed() {
        // Typing a name is one step.
        app.edit_keyed("Rename group", 0x6E_0000_0000 + i as u64, |p, _| p.groups[i].name = name);
    }
    let mut depth = g.depth * 100.0;
    let field = egui::DragValue::new(&mut depth).range(0.0..=Group::MAX_DEPTH * 100.0).speed(0.5).suffix(" %");
    let tip = "100 % moves with the camera as usual, 0 % stands still in the frame like the moon, \
               and more than 100 % rushes past like something close by. Zooming follows it too";
    if ui.add_sized([70.0, 20.0], field.max_decimals(0)).on_hover_text(tip).changed() {
        app.edit_keyed("Group depth", 0x6D_0000_0000 + i as u64, |p, _| p.groups[i].depth = depth / 100.0);
    }
    let n = (0..shot.layers.len()).filter(|l| !shot.layers[*l].folder && shot.group_of(*l) == Some(g.id)).count();
    ui.weak(match n {
        1 => "1 layer".into(),
        n => format!("{n} layers"),
    });
    let tip = "Removes the group. Its layers stay where they are";
    if theme::icon_button(ui, Icon::Trash, 20.0, false, tip).clicked() {
        app.edit("Remove group", |p, _| p.remove_group(g.id));
    }
}

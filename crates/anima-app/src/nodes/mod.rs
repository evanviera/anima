//! The node editor: looks are put together here, in the manner of Blender.
//! It takes the place of the brushes beside the canvas, so that the picture
//! and the timeline stay in reach.

pub mod dropper;
mod graph;
mod values;

use crate::app::App;
use crate::canvas::View;
use crate::commands::{Cmd, Place};
use crate::files::{Pick, PickKind, PICTURES};
use crate::keys::{self, in_words, Keymap};
use crate::theme::{self, Icon};
use anima_core::comp::{Backdrop, Family, File, Kind, Link, Look, Node, Spec, Value, SPECS};
use egui::{pos2, vec2, Key, Pos2, Rect, Sense, Stroke, Ui, Vec2};
use graph::{End, Gesture};
use std::path::PathBuf;
use std::sync::Arc;

/// What the keyboard does to nodes while the pointer is over them.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Act {
    Add,
    Move,
    Duplicate,
    Delete,
    Mute,
    Fold,
    Rename,
    Frame,
    All,
    Nothing,
}

/// The list of nodes to add.
pub struct Menu {
    /// Where the new node goes.
    at: Pos2,
    /// The link that led here.
    link: Option<End>,
    search: String,
    /// The entry that Enter takes.
    entry: usize,
    fresh: bool,
}

impl Menu {
    fn new(at: Pos2, link: Option<End>) -> Menu {
        Menu { at, link, search: String::new(), entry: 0, fresh: true }
    }
}

pub struct Nodes {
    pub open: bool,
    /// Nodes and frames.
    pub selected: Vec<u64>,
    /// The point of the graph in the middle of the panel.
    pan: Vec2,
    zoom: f32,
    /// On screen.
    area: Rect,
    /// The pointer is over the surface, so the keys are meant for it.
    pub hovered: bool,
    gesture: Option<Gesture>,
    drag_id: u64,
    /// The press that is going on has selected something.
    fresh: bool,
    menu: Option<Menu>,
    /// What is being renamed, its new name, and whether that has just begun.
    rename: Option<(u64, String, bool)>,
    rename_look: Option<(String, bool)>,
    /// The look that has been brought into view.
    fit: Option<u64>,
    clipboard: Option<(Vec<Node>, Vec<Link>, Vec<Backdrop>)>,
    /// Whether the finished picture was on before the editor was opened, and
    /// how the canvas was shown.
    kept: bool,
    view: Option<View>,
}

impl Default for Nodes {
    fn default() -> Self {
        Nodes {
            open: false,
            selected: Vec::new(),
            pan: Vec2::ZERO,
            zoom: 1.0,
            area: Rect::NOTHING,
            hovered: false,
            gesture: None,
            drag_id: 0,
            fresh: false,
            menu: None,
            rename: None,
            rename_look: None,
            fit: None,
            clipboard: None,
            kept: false,
            view: None,
        }
    }
}

impl Nodes {
    /// Steps of the same drag are undone together.
    fn key(&self) -> u64 {
        0xD1_0000_0000 + self.drag_id
    }
}

impl App {
    fn look(&self) -> Option<&Arc<Look>> {
        self.project.look_of(self.shot())
    }

    /// Changes the look of this shot. Steps with the same non-zero key are
    /// undone together. None without a look.
    pub fn edit_look<R>(&mut self, label: &str, key: u64, f: impl FnOnce(&mut Look) -> R) -> Option<R> {
        let id = self.look()?.id;
        self.edit_keyed(label, key, |p, _| p.look_mut(id).map(f))
    }

    pub fn toggle_node_editor(&mut self) {
        let open = !self.nodes.open;
        dropper::stop(&self.files.ctx);
        self.nodes = Nodes {
            open,
            clipboard: self.nodes.clipboard.take(),
            kept: self.nodes.kept,
            view: self.nodes.view,
            zoom: self.nodes.zoom,
            ..Nodes::default()
        };
        // Whoever changes a look wants to see it.
        if open {
            self.nodes.kept = std::mem::replace(&mut self.preview.kept, true);
            // There is less room for it now.
            self.nodes.view = Some(self.canvas.view);
            self.canvas.fit = true;
        } else {
            self.canvas.next_view = self.nodes.view.take();
            self.preview.kept = self.nodes.kept;
            self.preview.node = None;
        }
    }

    pub fn view_node(&mut self, id: Option<u64>) {
        self.preview.node = id.filter(|id| self.look().is_some_and(|l| l.node(*id).is_some()));
        self.preview.kept = true;
    }

    /// Brings nodes into view, or all of them.
    fn fit_nodes(&mut self, only: &[u64]) {
        let frame = self.cursor.frame as i32;
        let Some(b) = self.look().and_then(|l| graph::bounds(l, only, frame)) else { return };
        let room = self.nodes.area.size() - vec2(50.0, 50.0);
        self.nodes.pan = b.center().to_vec2();
        self.nodes.zoom = (room.x / b.width()).min(room.y / b.height()).clamp(0.15, 1.0);
    }

    pub fn new_look(&mut self) {
        let name = self.project.free_look_name("Look");
        let look = Look::for_shot(name, self.shot());
        self.use_new_look("New look", look);
    }

    /// All selected shots get it.
    fn use_new_look(&mut self, label: &str, look: Look) {
        let (id, list) = (look.id, self.picked_shots());
        self.edit(label, |p, _| {
            p.looks.push(Arc::new(look));
            list.iter().for_each(|i| p.shot_mut(*i).look = Some(id));
        });
        self.preview.kept |= self.nodes.open;
    }

    /// A copy of the look that only the selected shots use.
    fn own_look(&mut self) {
        let Some(look) = self.look().cloned() else { return };
        let name = self.project.free_look_name(&format!("{} {}", look.name, self.shot().name));
        self.use_new_look("Own copy of the look", look.duplicate(name));
    }

    /// Adds a node and joins it with the link that led to it.
    fn add_node(&mut self, spec: &Spec, menu: &Menu) {
        let kind = spec.kind;
        if kind == Kind::Output && self.look().is_some_and(|l| l.output().is_some()) {
            return self.toast("There is an output already");
        }
        // It hangs on the pointer until the next click.
        let pointer = self.files.ctx.input(|i| i.pointer.latest_pos()).filter(|p| self.nodes.area.contains(*p));
        let at = pointer.map_or(menu.at, |p| self.in_graph(p));
        let node = Node::new(kind, [at.x.round() - 40.0, at.y.round() - 12.0]);
        let (id, link) = (node.id, menu.link);
        self.nodes.drag_id += 1;
        self.edit_look(&format!("Add {}", spec.name), self.nodes.key(), |l| {
            l.add(node);
            match link {
                Some(End::From(f)) => drop(l.connect(f, id, 0)),
                Some(End::To(t, i)) => {
                    l.node_mut(id).expect("just added").pos[0] -= graph::WIDTH;
                    l.connect(id, t, i);
                }
                None => {}
            }
        });
        self.nodes.selected = vec![id];
        if pointer.is_some() {
            self.grab_nodes(at, true, true);
        }
    }

    fn add_frame(&mut self, at: Pos2) {
        let frame = self.cursor.frame as i32;
        let nodes: Vec<u64> = self.look().map_or(Vec::new(), |l| l.nodes.iter().map(|n| n.id).collect::<Vec<_>>());
        let nodes: Vec<u64> = nodes.into_iter().filter(|n| self.nodes.selected.contains(n)).collect();
        let mut b = Backdrop::new("Frame");
        let around = (!nodes.is_empty()).then(|| self.look().and_then(|l| graph::bounds(l, &nodes, frame))).flatten();
        b.rect = match around {
            Some(r) => [r.left() - 20.0, r.top() - 44.0, r.width() + 40.0, r.height() + 64.0],
            None => [at.x, at.y, 320.0, 220.0],
        };
        let id = b.id;
        self.edit_look("Add frame", 0, |l| l.backdrops.push(b));
        self.nodes.rename = Some((id, "Frame".into(), true));
    }

    fn copy_nodes(&mut self) -> bool {
        let picked = &self.nodes.selected;
        let Some(l) = self.look().filter(|_| !picked.is_empty()) else { return false };
        let nodes: Vec<Node> = l.nodes.iter().filter(|n| picked.contains(&n.id)).cloned().collect();
        let frames: Vec<Backdrop> = l.backdrops.iter().filter(|b| picked.contains(&b.id)).cloned().collect();
        self.nodes.clipboard = Some((nodes, l.links.clone(), frames));
        true
    }

    fn paste_nodes(&mut self, label: &str, by: [f32; 2]) {
        let Some((nodes, links, frames)) = self.nodes.clipboard.clone() else { return };
        self.nodes.drag_id += 1;
        if let Some(ids) = self.edit_look(label, self.nodes.key(), |l| l.insert(nodes, &links, frames, by)) {
            self.nodes.selected = ids;
        }
    }

    fn duplicate_nodes(&mut self) {
        let before = self.nodes.clipboard.take();
        if self.copy_nodes() {
            self.paste_nodes("Duplicate nodes", [24.0, 24.0]);
            let at = self.files.ctx.input(|i| i.pointer.latest_pos());
            if let Some(p) = at {
                let start = self.in_graph(p);
                self.grab_nodes(start, true, true);
            }
        }
        self.nodes.clipboard = before;
    }

    fn delete_nodes(&mut self, mend: bool) {
        let picked = std::mem::take(&mut self.nodes.selected);
        if !picked.is_empty() {
            self.edit_look("Delete nodes", 0, |l| l.remove(&picked, mend));
        }
    }

    fn change_nodes(&mut self, label: &str, f: impl Fn(&mut Node)) {
        let picked = self.nodes.selected.clone();
        if !picked.is_empty() {
            self.edit_look(label, 0, |l| l.nodes.iter_mut().filter(|n| picked.contains(&n.id)).for_each(f));
        }
    }

    /// If one of the selected nodes does not have it yet, all get it.
    fn switch_nodes(&mut self, label: &str, flag: impl Fn(&mut Node) -> &mut bool) {
        let picked = self.nodes.selected.clone();
        let Some(look) = self.look().cloned() else { return };
        let on = look.nodes.iter().filter(|n| picked.contains(&n.id)).any(|n| !*flag(&mut n.clone()));
        self.change_nodes(label, |n| *flag(n) = on);
    }

    /// Keys that work on the nodes while the pointer is over them. The others
    /// go on to the rest of the program.
    pub fn node_keys(&mut self, ctx: &egui::Context) {
        if !self.nodes.open || !self.nodes.hovered || self.look().is_none() || ctx.egui_wants_keyboard_input() {
            return;
        }
        let pointer = ctx.input(|i| i.pointer.latest_pos()).unwrap_or(self.nodes.area.center());
        let at = self.in_graph(pointer);
        let events = ctx.input(|i| i.events.clone());
        let mut rest = Vec::with_capacity(events.len());
        for e in events {
            let used = match &e {
                egui::Event::Copy => self.copy_nodes(),
                egui::Event::Cut => {
                    let any = self.copy_nodes();
                    self.delete_nodes(true);
                    any
                }
                egui::Event::Paste(_) if self.nodes.clipboard.is_some() => {
                    // The middle of what was copied goes to the pointer.
                    let (nodes, _, _) = self.nodes.clipboard.as_ref().expect("just looked");
                    let n = nodes.len().max(1) as f32;
                    let sum = nodes.iter().fold(Vec2::ZERO, |s, n| s + vec2(n.pos[0], n.pos[1]));
                    let by = at - (sum / n).to_pos2() - vec2(graph::WIDTH / 2.0, 40.0);
                    self.paste_nodes("Paste nodes", [by.x.round(), by.y.round()]);
                    true
                }
                egui::Event::Key { key, pressed: true, repeat, modifiers: m, .. } => {
                    self.node_key(ctx, *key, *m, *repeat)
                }
                _ => false,
            };
            if !used {
                rest.push(e);
            }
        }
        ctx.input_mut(|i| i.events = rest);
    }

    fn node_key(&mut self, ctx: &egui::Context, key: Key, m: egui::Modifiers, repeat: bool) -> bool {
        if key == Key::Escape && self.nodes.gesture.is_some() {
            self.stop_moving_nodes(ctx);
            return true;
        }
        if repeat {
            return false;
        }
        match Keymap::get(ctx).find_in(Place::Nodes, key, m) {
            Some(Cmd::Node(act)) => self.node_act(ctx, act),
            _ => return false,
        }
        true
    }

    /// Puts nodes back that are on their way.
    fn stop_moving_nodes(&mut self, ctx: &egui::Context) {
        if let Some(Gesture::Move { moved: true, .. }) = self.nodes.gesture.take() {
            self.run(Cmd::Undo, ctx);
        }
    }

    pub fn node_act(&mut self, ctx: &egui::Context, act: Act) {
        let pointer = ctx.input(|i| i.pointer.latest_pos()).unwrap_or(self.nodes.area.center());
        let at = self.in_graph(pointer);
        match act {
            Act::Add => self.nodes.menu = Some(Menu::new(at, None)),
            Act::All => {
                let Some(l) = self.look() else { return };
                let all: Vec<u64> = l.nodes.iter().map(|n| n.id).chain(l.backdrops.iter().map(|b| b.id)).collect();
                self.nodes.selected = if self.nodes.selected.len() == all.len() { Vec::new() } else { all };
            }
            Act::Nothing => self.nodes.selected.clear(),
            Act::Delete => self.delete_nodes(false),
            Act::Mute => self.switch_nodes("Mute nodes", |n| &mut n.muted),
            Act::Fold => self.switch_nodes("Fold nodes", |n| &mut n.folded),
            Act::Move => self.grab_nodes(at, true, false),
            Act::Duplicate => self.duplicate_nodes(),
            Act::Rename => {
                let Some(id) = self.nodes.selected.first().copied() else { return };
                let name = self.look().and_then(|l| {
                    let frame = l.backdrops.iter().find(|b| b.id == id).map(|b| b.name.clone());
                    l.node(id).map(|n| n.title().to_owned()).or(frame)
                });
                self.nodes.rename = name.map(|n| (id, n, true));
            }
            Act::Frame => self.add_frame(at),
        }
    }

    pub fn frame_nodes(&mut self, only_selected: bool) {
        let picked = if only_selected { self.nodes.selected.clone() } else { Vec::new() };
        self.fit_nodes(&picked);
    }

    fn pick_node_pictures(&mut self, id: u64) {
        let Some(look) = self.look().map(|l| l.id) else { return };
        self.pick(Pick {
            title: "Choose a picture, or several for a sequence".into(),
            kind: PickKind::OpenMany,
            filters: vec![("Pictures", PICTURES.to_vec())],
            then: Box::new(move |app, paths| app.load_node_pictures(look, id, paths)),
        });
    }

    fn load_node_pictures(&mut self, look: u64, id: u64, mut paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        paths.sort();
        self.files.task("Reading pictures".into(), None, move || {
            let read = |path: &PathBuf| File::read(path).map(Arc::new).map_err(|e| format!("{}: {e}", path.display()));
            let files: Result<Vec<_>, String> = paths.iter().map(read).collect();
            Box::new(move |app| match files {
                Ok(files) => app.edit("Choose pictures", |p, _| {
                    if let Some(n) = p.look_mut(look).and_then(|l| l.node_mut(id)) {
                        n.set("files", Value::Pictures(files));
                    }
                }),
                Err(e) => app.error(format!("Could not use this: {e}")),
            })
        });
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(0.0);
    let width = ui.available_width();
    let panel = egui::Panel::right("nodes").resizable(true).default_size(width * 0.5).frame(frame);
    panel.size_range(320.0..=(width - 220.0).max(330.0)).show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        header(app, ui);
        // Leaves the edge to those who want to make the panel wider.
        let mut area = ui.available_rect_before_wrap();
        area.min.x += 5.0;
        ui.allocate_rect(area, Sense::hover());
        let on_top = |p: Pos2| ui.ctx().layer_id_at(p).is_none_or(|l| l.order == ui.layer_id().order);
        let pointer = ui.input(|i| i.pointer.latest_pos());
        app.nodes.hovered = pointer.is_some_and(|p| area.contains(p) && on_top(p)) && app.dialog.is_none();
        if app.look().is_some() {
            graph::show(app, ui, area);
        } else {
            nothing(app, ui, area);
        }
        add_menu(app, ui);
    });
}

/// How many shots use a look.
fn users(app: &App, id: u64) -> usize {
    app.project.shots.iter().filter(|s| s.look == Some(id)).count()
}

/// All looks, to choose one for these shots.
pub fn look_list(app: &mut App, ui: &mut Ui, shots: &[usize]) {
    let looks = |i: &usize| app.project.shots[*i].look;
    // None if they differ.
    let now = shots.first().map(looks).filter(|l| shots.iter().all(|i| looks(i) == *l));
    if shots.len() > 1 {
        ui.weak(format!("For the {} selected shots", shots.len()));
    }
    for l in app.project.looks.clone() {
        let n = users(app, l.id);
        let text = format!("{}   ({n} {})", l.name, if n == 1 { "shot" } else { "shots" });
        if ui.selectable_label(now == Some(Some(l.id)), text).clicked() {
            app.give_look(shots, Some(l.id));
            ui.close();
        }
    }
    if !app.project.looks.is_empty() {
        ui.separator();
    }
    if ui.selectable_label(now == Some(None), "No look: the layers as they are").clicked() {
        app.give_look(shots, None);
        ui.close();
    }
}

fn header(app: &mut App, ui: &mut Ui) {
    let bar = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 4));
    bar.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 0.0);
            let (look, picked) = (app.look().cloned(), app.picked_shots());
            let name = look.as_ref().map_or("No look".to_owned(), |l| l.name.clone());
            if let Some((text, fresh)) = &mut app.nodes.rename_look {
                let r = ui.add_sized([170.0, 22.0], egui::TextEdit::singleline(text));
                if std::mem::take(fresh) {
                    r.request_focus();
                } else if r.lost_focus() {
                    let (text, _) = app.nodes.rename_look.take().expect("it is there");
                    if !text.trim().is_empty() && !ui.input(|i| i.key_pressed(Key::Escape)) {
                        app.edit_look("Rename look", 0, |l| l.name = text.trim().to_owned());
                    }
                }
            } else {
                egui::ComboBox::from_id_salt("look")
                    .width(150.0)
                    .height(500.0)
                    .selected_text(name)
                    .truncate()
                    .show_ui(ui, |ui| look_list(app, ui, &picked))
                    .response
                    .on_hover_text(in_words(
                        "The look of this shot. Several shots can share one: Ctrl+click or Shift+click them in the \
                         strip of shots, and what you choose here is for all of them",
                    ));
            }
            let several = picked.len() > 1;
            let tip = if several { "New look for the selected shots" } else { "New look for this shot" };
            if theme::icon_button(ui, Icon::Plus, 22.0, false, tip).clicked() {
                app.new_look();
            }
            if several {
                let now = app.shot().look;
                let others = picked.iter().filter(|i| app.project.shots[**i].look != now).count();
                let text = format!("Use in all {} selected shots", picked.len());
                if let (Some(l), 1..) = (&look, others) {
                    let b = egui::Button::new(text).fill(theme::ACCENT_DIM);
                    if ui.add(b).on_hover_text(format!("Gives them “{}”", l.name)).clicked() {
                        app.give_look(&picked, now);
                    }
                } else {
                    ui.label(egui::RichText::new(format!("{} shots selected", picked.len())).color(theme::ACCENT));
                }
            }
            if let Some(l) = &look {
                let n = users(app, l.id);
                if n > 1 && !several {
                    let tip = format!(
                        "{n} shots use this look, and changes show in all of them. Click for a copy of its own"
                    );
                    if ui.button(format!("{n} shots")).on_hover_text(tip).clicked() {
                        app.own_look();
                    }
                }
                ui.menu_button("Look", |ui| look_menu(app, ui, l));
                if ui.button("Add").on_hover_text("Adds a node (Shift+A over the nodes)").clicked() {
                    let at = app.in_graph(app.nodes.area.left_top() + vec2(60.0, 40.0));
                    app.nodes.menu = Some(Menu::new(at, None));
                }
            }
            if ui.button("Groups").on_hover_text(Cmd::Groups.tip(ui.ctx())).clicked() {
                app.groups_open = !app.groups_open;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").on_hover_text(Cmd::NodeEditor.tip(ui.ctx())).clicked() {
                    app.toggle_node_editor();
                }
                if app.preview.node.is_some() && ui.button("Back to the output").clicked() {
                    app.view_node(None);
                }
            });
        });
    });
    let r = ui.min_rect();
    ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, theme::LINE));
}

fn look_menu(app: &mut App, ui: &mut Ui, l: &Arc<Look>) {
    if ui.button("Rename").clicked() {
        app.nodes.rename_look = Some((l.name.clone(), true));
        ui.close();
    }
    let picked = app.picked_shots();
    let several = picked.len() > 1;
    let text = if several { "Copy for the selected shots" } else { "Copy for this shot" };
    if ui.button(text).on_hover_text("Changes to the copy do not show in other shots").clicked() {
        app.own_look();
        ui.close();
    }
    if ui.button("Use in all shots").clicked() {
        app.give_look(&(0..app.project.shots.len()).collect::<Vec<_>>(), Some(l.id));
        ui.close();
    }
    ui.separator();
    if ui.button("Show all nodes").clicked() {
        app.fit_nodes(&[]);
        ui.close();
    }
    ui.separator();
    if ui.button(if several { "Take it off the selected shots" } else { "Take it off this shot" }).clicked() {
        app.give_look(&picked, None);
        ui.close();
    }
    let n = users(app, l.id);
    let text = if n > 1 { format!("Delete look (used by {n} shots)") } else { "Delete look".to_owned() };
    if ui.button(text).clicked() {
        app.edit("Delete look", |p, _| p.remove_look(l.id));
        ui.close();
    }
}

fn nothing(app: &mut App, ui: &mut Ui, area: Rect) {
    ui.painter().rect_filled(area, 0.0, egui::Color32::from_rgb(24, 25, 28));
    let middle = Rect::from_center_size(area.center(), vec2(area.width().min(320.0), 170.0));
    ui.scope_builder(egui::UiBuilder::new().max_rect(middle), |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 9.0);
        ui.vertical_centered(|ui| {
            ui.label("This shot has no look: its layers are shown as they are.");
            let picked = app.picked_shots();
            let (new, other) = match picked.len() {
                1 => ("New look for this shot".into(), "Use a look of another shot".into()),
                n => (format!("New look for {n} shots"), format!("Use a look for {n} shots")),
            };
            if ui.button(new).clicked() {
                app.new_look();
            }
            if !app.project.looks.is_empty() {
                ui.menu_button(other, |ui| look_list(app, ui, &picked));
            }
            ui.weak(
                "Put layers into groups such as BG and Character first, and the look begins with a branch for each.",
            );
        });
    });
}

/// A key that is not among the commands, with the names the system uses.
fn key_name(key: &str, ctx: &egui::Context) -> String {
    keys::from_text(key).map_or_else(|| key.to_owned(), |k| keys::shown(&k, ctx))
}

fn node_menu(app: &mut App, ui: &mut Ui, id: u64) {
    let Some(n) = app.look().and_then(|l| l.node(id)).cloned() else { return };
    let entry = |ui: &mut Ui, text: &str, key: &str| {
        let r = ui.add(egui::Button::new(text).shortcut_text(key_name(key, ui.ctx())));
        if r.clicked() {
            ui.close();
        }
        r.clicked()
    };
    if n.kind != Kind::Output {
        let viewed = app.preview.node == Some(id);
        if entry(ui, if viewed { "Back to the finished picture" } else { "Look at its result" }, "Eye") {
            app.view_node((!viewed).then_some(id));
        }
        if entry(ui, if n.muted { "Unmute" } else { "Mute" }, "M") {
            app.switch_nodes("Mute nodes", |n| &mut n.muted);
        }
    }
    if entry(ui, if n.folded { "Unfold" } else { "Fold" }, "H") {
        app.switch_nodes("Fold nodes", |n| &mut n.folded);
    }
    if entry(ui, "Rename", "F2") {
        app.nodes.rename = Some((id, n.title().to_owned(), true));
    }
    ui.separator();
    if entry(ui, "Duplicate", "Shift+D") {
        app.duplicate_nodes();
    }
    if entry(ui, "Frame around the selected", "Ctrl+J") {
        app.add_frame(pos2(n.pos[0], n.pos[1]));
    }
    ui.separator();
    if entry(ui, "Delete, keep the link", "Ctrl+X") {
        app.delete_nodes(true);
    }
    if entry(ui, "Delete", "X") {
        app.delete_nodes(false);
    }
}

/// Entries of the menu that fit what was typed, best ones first.
fn found(search: &str, link: Option<End>) -> Vec<&'static Spec> {
    let fits = |s: &&Spec| match link {
        Some(End::From(_)) => !s.inputs.is_empty(),
        Some(End::To(..)) => s.kind != Kind::Output,
        None => true,
    };
    let words = search.trim().to_lowercase();
    let rank = |s: &Spec| {
        let name = s.name.to_lowercase();
        match () {
            _ if words.is_empty() => Some(0),
            _ if name.starts_with(&words) => Some(0),
            _ if name.contains(&words) => Some(1),
            _ if s.tip.to_lowercase().contains(&words) => Some(2),
            _ => None,
        }
    };
    let mut out: Vec<(u8, &Spec)> = SPECS.iter().filter(fits).filter_map(|s| Some((rank(s)?, s))).collect();
    out.sort_by_key(|e| e.0);
    out.into_iter().map(|e| e.1).collect()
}

fn add_menu(app: &mut App, ui: &mut Ui) {
    let Some(mut menu) = app.nodes.menu.take() else { return };
    let zoom = app.nodes.zoom;
    let screen = app.nodes.area.center() + (menu.at.to_vec2() - app.nodes.pan) * zoom;
    let mut chosen: Option<&'static Spec> = None;
    let mut frame = false;
    let area = egui::Area::new(egui::Id::unique("add-node")).order(egui::Order::Foreground);
    let inside = area.fixed_pos(screen).constrain(true).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            let r = ui.add(egui::TextEdit::singleline(&mut menu.search).hint_text("Search nodes").desired_width(400.0));
            if menu.fresh {
                r.request_focus();
            }
            if r.changed() {
                menu.entry = 0;
            }
            let list = found(&menu.search, menu.link);
            let (up, down, enter) =
                ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter)));
            menu.entry = (menu.entry + down as usize).saturating_sub(up as usize).min(list.len().max(1) - 1);
            if enter {
                chosen = list.get(menu.entry).copied();
            }
            ui.add_space(4.0);
            let mut button = |ui: &mut Ui, s: &'static Spec, on: bool| {
                let b = egui::Button::new(s.name).selected(on).frame_when_inactive(false);
                if ui.add_sized([128.0, 20.0], b.right_text("")).on_hover_text(s.tip).clicked() {
                    chosen = Some(s);
                }
            };
            if !menu.search.trim().is_empty() {
                list.iter().enumerate().for_each(|(i, s)| button(ui, s, i == menu.entry));
                if list.is_empty() {
                    ui.weak("There is no such node");
                }
                return;
            }
            ui.horizontal_top(|ui| {
                let columns: [&[Family]; 3] = [
                    &[Family::InOut, Family::Combine, Family::Layout],
                    &[Family::Colour],
                    &[Family::Light, Family::Lens, Family::Finish],
                ];
                for families in columns {
                    ui.vertical(|ui| {
                        for f in families {
                            theme::title(ui, f.label());
                            list.iter().filter(|s| s.family == *f).for_each(|s| button(ui, s, false));
                            if *f == Family::Layout && menu.link.is_none() {
                                let b = egui::Button::new("Frame").frame_when_inactive(false).right_text("");
                                let tip = "A coloured area around the selected nodes, with a name";
                                let tip = format!("{tip}  ({})", key_name("Ctrl+J", ui.ctx()));
                                frame |= ui.add_sized([128.0, 20.0], b).on_hover_text(tip).clicked();
                            }
                            ui.add_space(5.0);
                        }
                    });
                }
            });
        });
    });
    if let Some(s) = chosen {
        return app.add_node(s, &menu);
    }
    if frame {
        return app.add_frame(menu.at);
    }
    let away = !menu.fresh && inside.response.clicked_elsewhere();
    menu.fresh = false;
    if !away && !ui.input(|i| i.key_pressed(Key::Escape)) {
        app.nodes.menu = Some(menu);
    }
}

/// Opens and closes the editor.
pub fn button(app: &mut App, ui: &mut Ui) {
    let mut on = app.nodes.open;
    if ui.toggle_value(&mut on, "Compositor").on_hover_text(Cmd::NodeEditor.tip(ui.ctx())).clicked() {
        app.run(Cmd::NodeEditor, ui.ctx());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_menu_finds_nodes_by_name_and_by_what_they_do() {
        let names = |s: &str| found(s, None).iter().map(|s| s.name).collect::<Vec<_>>();
        assert_eq!(names("").len(), SPECS.len());
        assert_eq!(names("blur")[..2], ["Blur", "Lens blur"]);
        assert_eq!(names("fog"), ["Noise"]);
        assert!(names("zzz").is_empty());
        // From an output only what takes something in, and the other way round.
        assert!(found("", Some(End::From(1))).iter().all(|s| !s.inputs.is_empty()));
        assert!(found("", Some(End::To(1, 0))).iter().all(|s| s.kind != Kind::Output));
    }
}

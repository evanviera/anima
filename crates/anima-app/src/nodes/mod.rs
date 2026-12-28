//! The node editor: looks are put together here, in the manner of Blender.
//! It takes the place of the brushes beside the canvas, so that the picture
//! and the timeline stay in reach.

pub mod dropper;
mod graph;
mod groups;
pub mod handles;
mod hints;
mod library;
mod looks;
mod values;

pub use values::{curves, gradient};

use crate::app::App;
use crate::canvas::View;
use crate::commands::{Cmd, Place};
use crate::files::{Pick, PickKind, PICTURES};
use crate::keys::{self, in_words, Keymap};
use crate::theme::{self, Icon};
use anima_core::comp::{group, Backdrop, Family, File, Kind, Link, Look, Node, Value, What, SPECS};
use anima_core::Project;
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
    /// Puts nodes into a node group, or takes one apart.
    Group,
    Ungroup,
    /// Opens a node group, or goes back out of it.
    Open,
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
    /// Node groups that were saved for all projects.
    saved: Vec<library::Saved>,
}

impl Menu {
    fn new(at: Pos2, link: Option<End>) -> Menu {
        let saved = library::list(library::Shelf::Groups);
        Menu { at, link, search: String::new(), entry: 0, fresh: true, saved }
    }
}

/// Something the menu can add.
#[derive(Clone, PartialEq, Debug)]
enum New {
    Kind(Kind),
    /// Another use of a node group of this project.
    Group(u64),
    /// A node group from the library.
    Saved(PathBuf),
}

#[derive(Clone, Debug)]
struct Entry {
    new: New,
    name: String,
    tip: String,
    family: Family,
    takes: bool,
}

/// Nodes that were copied, with the node groups they need.
#[derive(Clone)]
struct Copied {
    nodes: Vec<Node>,
    links: Vec<Link>,
    frames: Vec<Backdrop>,
    /// Has nothing but groups in it.
    from: Arc<Project>,
}

pub struct Nodes {
    pub open: bool,
    /// The look of the whole film is worked on, not that of the shot.
    pub film: bool,
    /// The nodes for groups that were opened, one inside of the other. Empty
    /// while the look itself is shown.
    pub path: Vec<u64>,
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
    /// What is selected stays so when another one is.
    keep: bool,
    clipboard: Option<Copied>,
    /// Whether the finished picture was on before the editor was opened, and
    /// how the canvas was shown.
    kept: bool,
    view: Option<View>,
    hints: hints::Hints,
}

impl Default for Nodes {
    fn default() -> Self {
        Nodes {
            open: false,
            film: false,
            path: Vec::new(),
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
            keep: false,
            clipboard: None,
            kept: false,
            view: None,
            hints: Default::default(),
        }
    }
}

impl Nodes {
    /// Steps of the same drag are undone together.
    fn key(&self) -> u64 {
        0xD1_0000_0000 + self.drag_id
    }

    /// The id by which the finished picture knows a node that is shown here.
    pub fn whole_id(&self, id: u64) -> u64 {
        let film = self.film.then_some(group::FILM);
        let mut all = film.into_iter().chain(self.path.iter().copied()).chain([id]);
        let first = all.next().expect("there is at least the node");
        all.fold(first, group::inside)
    }
}

impl App {
    /// What is worked on: a look, or the inside of the node group that is open.
    pub fn graph(&self) -> Option<&Arc<Look>> {
        let look = self.look()?;
        self.nodes.path.iter().try_fold(look, |l, id| group::of(l.node(*id)?, &self.project.node_groups))
    }

    /// Changes it. Steps with the same non-zero key are undone together. None
    /// without a look.
    pub fn edit_look<R>(&mut self, label: &str, key: u64, f: impl FnOnce(&mut Look) -> R) -> Option<R> {
        let (id, inside) = (self.graph()?.id, !self.nodes.path.is_empty());
        self.edit_keyed(label, key, |p, _| {
            let r = p.graph_mut(id).map(f);
            if inside {
                p.mend_group(id);
            }
            r
        })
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
        let id = id.filter(|id| self.graph().is_some_and(|l| l.node(*id).is_some()));
        self.preview.node = id.map(|id| self.nodes.whole_id(id));
        self.preview.kept = true;
    }

    /// The name of the node whose result is shown instead of the output.
    pub fn viewed_node(&self) -> Option<String> {
        let id = self.preview.node?;
        let groups = &self.project.node_groups;
        let here = self.graph()?.nodes.iter().find(|n| self.nodes.whole_id(n.id) == id);
        if let Some(n) = here {
            return Some(group::title(n, groups).to_owned());
        }
        let look = group::whole(&self.project, self.shot())?;
        // Of a group only a bend is left there.
        let n = look.node(id)?;
        Some(if n.kind == Kind::Reroute { "Node group" } else { n.title() }.to_owned())
    }

    /// Brings nodes into view, or all of them.
    fn fit_nodes(&mut self, only: &[u64]) {
        let frame = self.cursor.frame as i32;
        let groups = &self.project.node_groups;
        let Some(b) = self.graph().and_then(|l| graph::bounds(l, groups, only, frame)) else { return };
        let room = self.nodes.area.size() - vec2(50.0, 50.0);
        self.nodes.pan = b.center().to_vec2();
        self.nodes.zoom = (room.x / b.width()).min(room.y / b.height()).clamp(0.15, 1.0);
    }

    /// The film gets it, or all selected shots.
    fn use_new_look(&mut self, label: &str, look: Look) {
        let (id, film, list) = (look.id, self.nodes.film, self.picked_shots());
        self.edit(label, |p, _| {
            p.looks.push(Arc::new(look));
            match film {
                true => p.film_look = Some(id),
                false => list.iter().for_each(|i| p.shot_mut(*i).look = Some(id)),
            }
        });
        self.preview.kept |= self.nodes.open;
    }

    /// A copy of the look that only the film uses, or the selected shots.
    fn own_look(&mut self) {
        let Some(look) = self.look().cloned() else { return };
        let whose = if self.nodes.film { "Film" } else { &self.shot().name };
        let name = self.project.free_look_name(&format!("{} {whose}", look.name));
        self.use_new_look("Own copy of the look", look.duplicate(name));
    }

    /// Adds a node and joins it with the link that led to it.
    fn add_node(&mut self, entry: &Entry, menu: &Menu) {
        if entry.new == New::Kind(Kind::Output) && self.graph().is_some_and(|l| l.output().is_some()) {
            return self.toast("There is an output already");
        }
        self.nodes.drag_id += 1;
        let (key, label) = (self.nodes.key(), format!("Add {}", entry.name));
        let mut node = match &entry.new {
            New::Kind(k) => Node::new(*k, [0.0; 2]),
            New::Group(id) => Node::group(*id, [0.0; 2]),
            New::Saved(path) => match library::read(library::Shelf::Groups, path) {
                Ok((from, id)) => match self.edit_keyed(&label, key, |p, _| p.adopt_node_group(&from, id)) {
                    Some(id) => Node::group(id, [0.0; 2]),
                    None => return,
                },
                Err(e) => return self.error(format!("Could not read this node group: {e}")),
            },
        };
        // It hangs on the pointer until the next click.
        let pointer = self.files.ctx.input(|i| i.pointer.latest_pos()).filter(|p| self.nodes.area.contains(*p));
        let at = pointer.map_or(menu.at, |p| self.in_graph(p));
        node.pos = [at.x.round() - 40.0, at.y.round() - 12.0];
        let (id, link) = (node.id, menu.link);
        let first = graph::first_socket(&node, &self.project.node_groups);
        if let (Kind::Entry, Some(l)) = (node.kind, self.graph()) {
            node.set_number("slot", group::free_slot(l).unwrap_or(0) as f32);
            // It is called what it goes into.
            let to = link.and_then(|k| match k {
                End::To(t, i) => {
                    let sockets = group::sockets(l.node(t)?, &self.project.node_groups);
                    sockets.iter().find(|s| s.0 == i).map(|s| s.1.to_owned())
                }
                End::From(_) => None,
            });
            let stem = to.filter(|n| !n.is_empty()).unwrap_or_else(|| "Picture".into());
            let taken = |n: &String| l.nodes.iter().any(|e| e.kind == Kind::Entry && e.title() == n);
            let names = (2..).map(|i| format!("{stem} {i}"));
            node.name = [stem.clone()].into_iter().chain(names).find(|n| !taken(n)).unwrap_or_default();
        }
        self.edit_look(&label, key, |l| {
            l.add(node);
            match link {
                Some(End::From(f)) => drop(first.map(|i| l.join(f, id, i))),
                Some(End::To(t, i)) => {
                    l.node_mut(id).expect("just added").pos[0] -= graph::WIDTH;
                    l.join(id, t, i);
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
        let nodes: Vec<u64> = self.graph().map_or(Vec::new(), |l| l.nodes.iter().map(|n| n.id).collect::<Vec<_>>());
        let nodes: Vec<u64> = nodes.into_iter().filter(|n| self.nodes.selected.contains(n)).collect();
        let mut b = Backdrop::new("Frame");
        let groups = &self.project.node_groups;
        let around = self.graph().filter(|_| !nodes.is_empty()).and_then(|l| graph::bounds(l, groups, &nodes, frame));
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
        let Some(l) = self.graph().filter(|_| !picked.is_empty()) else { return false };
        let nodes: Vec<Node> = l.nodes.iter().filter(|n| picked.contains(&n.id)).cloned().collect();
        let frames: Vec<Backdrop> = l.backdrops.iter().filter(|b| picked.contains(&b.id)).cloned().collect();
        let mut from = Project::new("copied", 1, 1, 24.0);
        (from.groups, from.node_groups) = (self.project.groups.clone(), self.project.node_groups.clone());
        self.nodes.clipboard = Some(Copied { nodes, links: l.links.clone(), frames, from: Arc::new(from) });
        true
    }

    fn paste_nodes(&mut self, label: &str, by: [f32; 2]) {
        let Some(Copied { mut nodes, links, frames, from }) = self.nodes.clipboard.clone() else { return };
        let Some(open) = self.graph().map(|l| l.id) else { return };
        self.nodes.drag_id += 1;
        let key = self.nodes.key();
        // Inputs only mean something in a group.
        let inside = !self.nodes.path.is_empty();
        nodes.retain(|n| inside || n.kind != Kind::Entry);
        for n in &mut nodes {
            let Some(g) = &mut n.group else { continue };
            // From another project, or removed since.
            if self.project.node_group(g.id).is_none() {
                g.id = self.edit_keyed(label, key, |p, _| p.adopt_node_group(&from, g.id)).unwrap_or(0);
            }
        }
        let before = nodes.len();
        nodes.retain(|n| n.group.as_ref().is_none_or(|g| !self.project.group_has(g.id, open)));
        if nodes.len() < before {
            self.toast("A node group cannot have itself inside");
        }
        if let Some(ids) = self.edit_look(label, key, |l| l.insert(nodes, &links, frames, by)) {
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
        let Some(look) = self.graph().cloned() else { return };
        let on = look.nodes.iter().filter(|n| picked.contains(&n.id)).any(|n| !*flag(&mut n.clone()));
        self.change_nodes(label, |n| *flag(n) = on);
    }

    /// Keys that work on the nodes while the pointer is over them. The others
    /// go on to the rest of the program.
    /// Tab does not come with the other keys. Whether the nodes have a use for
    /// it: without a group to go to, it does what it does elsewhere.
    pub fn node_tab(&mut self, ctx: &egui::Context, m: egui::Modifiers) -> bool {
        let here = self.nodes.open && self.nodes.hovered && !self.painting;
        let cmd = Keymap::get(ctx).find_in(Place::Nodes, Key::Tab, m).filter(|_| here);
        let (Some(Cmd::Node(act)), Some(l)) = (cmd, self.graph()) else { return false };
        let group = |n: &Node| n.kind == Kind::Group && self.nodes.selected.contains(&n.id);
        if act == Act::Open && self.nodes.path.is_empty() && !l.nodes.iter().any(group) {
            return false;
        }
        self.node_act(ctx, act);
        true
    }

    pub fn node_keys(&mut self, ctx: &egui::Context) {
        let here = self.nodes.open && self.nodes.hovered && !self.painting;
        if !here || self.graph().is_none() || ctx.egui_wants_keyboard_input() {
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
                    let nodes = &self.nodes.clipboard.as_ref().expect("just looked").nodes;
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
                let Some(l) = self.graph() else { return };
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
                self.rename_node(id);
            }
            Act::Frame => self.add_frame(at),
            Act::Group => self.make_node_group(),
            Act::Ungroup => self.undo_node_groups(),
            Act::Open => self.open_node_group(),
        }
    }

    /// Begins to rename a node or a frame.
    pub fn rename_node(&mut self, id: u64) {
        let name = self.graph().and_then(|l| {
            let frame = l.backdrops.iter().find(|b| b.id == id).map(|b| b.name.clone());
            l.node(id).map(|n| group::title(n, &self.project.node_groups).to_owned()).or(frame)
        });
        self.nodes.rename = name.map(|n| (id, n, true));
    }

    pub fn frame_nodes(&mut self, only_selected: bool) {
        let picked = if only_selected { self.nodes.selected.clone() } else { Vec::new() };
        self.fit_nodes(&picked);
    }

    /// Lets the person choose files for a value.
    fn pick_node_files(&mut self, id: u64, key: String, what: &What) {
        let Some(look) = self.graph().map(|l| l.id) else { return };
        if matches!(what, What::Table) {
            return self.pick(Pick {
                title: "Choose a colour table".into(),
                kind: PickKind::Open,
                filters: vec![("Colour tables", vec!["cube", "png", "tif", "tiff"])],
                then: Box::new(move |app, paths| {
                    let Some(path) = paths.first() else { return };
                    match File::read_table(path) {
                        Ok(f) => app.set_node_files(look, id, &key, "Choose a colour table", vec![Arc::new(f)]),
                        Err(e) => app.error(format!("Could not use {}: {e}", path.display())),
                    }
                }),
            });
        }
        self.pick(Pick {
            title: "Choose a picture, or several for a sequence".into(),
            kind: PickKind::OpenMany,
            filters: vec![("Pictures", PICTURES.to_vec())],
            then: Box::new(move |app, paths| app.load_node_pictures(look, id, key, paths)),
        });
    }

    fn set_node_files(&mut self, look: u64, id: u64, key: &str, label: &str, files: Vec<Arc<File>>) {
        self.edit(label, |p, _| {
            if let Some(n) = p.graph_mut(look).and_then(|l| l.node_mut(id)) {
                n.set(key, Value::Pictures(files));
            }
        });
    }

    fn load_node_pictures(&mut self, look: u64, id: u64, key: String, mut paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        paths.sort();
        self.files.task("Reading pictures".into(), None, move || {
            let read = |path: &PathBuf| File::read(path).map(Arc::new).map_err(|e| format!("{}: {e}", path.display()));
            let files: Result<Vec<_>, String> = paths.iter().map(read).collect();
            Box::new(move |app| match files {
                Ok(files) => app.set_node_files(look, id, &key, "Choose pictures", files),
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
            app.update_hints(ui.ctx());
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

/// All looks to choose from. `now` is the one in use, if it is the same
/// everywhere.
fn choose_look(app: &App, ui: &mut Ui, now: Option<Option<u64>>, none: &str) -> Option<Option<u64>> {
    let mut chosen = None;
    for l in &app.project.looks {
        let text = format!("{}   ({})", l.name, looks::used_by(app, l.id));
        if ui.selectable_label(now == Some(Some(l.id)), text).clicked() {
            chosen = Some(Some(l.id));
            ui.close();
        }
    }
    if !app.project.looks.is_empty() {
        ui.separator();
    }
    if ui.selectable_label(now == Some(None), none).clicked() {
        chosen = Some(None);
        ui.close();
    }
    chosen
}

/// All looks, to choose one for these shots.
pub fn look_list(app: &mut App, ui: &mut Ui, shots: &[usize]) {
    let looks = |i: &usize| app.project.shots[*i].look;
    // None if they differ.
    let now = shots.first().map(looks).filter(|l| shots.iter().all(|i| looks(i) == *l));
    if shots.len() > 1 {
        ui.weak(format!("For the {} selected shots", shots.len()));
    }
    if let Some(look) = choose_look(app, ui, now, "No look: the layers as they are") {
        app.give_look(shots, look);
    }
}

/// The same for what is worked on: the film, or the selected shots.
fn look_list_here(app: &mut App, ui: &mut Ui) {
    if !app.nodes.film {
        return look_list(app, ui, &app.picked_shots());
    }
    if let Some(look) = choose_look(app, ui, Some(app.project.film_look), "No look on top of the shots") {
        app.use_look(look);
    }
}

fn header(app: &mut App, ui: &mut Ui) {
    let bar = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 4));
    bar.show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(5.0, 0.0);
            if !app.nodes.path.is_empty() {
                return groups::header(app, ui);
            }
            looks::switch(app, ui);
            let (look, film, picked) = (app.look().cloned(), app.nodes.film, app.picked_shots());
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
                    .width(130.0)
                    .height(500.0)
                    .selected_text(name)
                    .truncate()
                    .show_ui(ui, |ui| look_list_here(app, ui))
                    .response
                    .on_hover_text(match film {
                        true => "The look that goes on top of every shot".into(),
                        false => in_words(
                            "The look of this shot. Several shots can share one: Ctrl+click or Shift+click them in \
                             the strip of shots, and what you choose here is for all of them",
                        ),
                    });
            }
            let several = !film && picked.len() > 1;
            let tip = match (film, several) {
                (true, _) => "New look for the film",
                (_, true) => "New look for the selected shots",
                _ => "New look for this shot",
            };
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
                if n > 1 && !several && !film {
                    let tip = format!(
                        "{n} shots use this look, and changes show in all of them. Click for a copy of its own"
                    );
                    if ui.button(format!("{n} shots")).on_hover_text(tip).clicked() {
                        app.own_look();
                    }
                }
                ui.menu_button("Look", |ui| look_menu(app, ui, l));
                looks::button(app, ui);
                add_button(app, ui);
            }
            if ui.button("Groups").on_hover_text(Cmd::Groups.tip(ui.ctx())).clicked() {
                app.groups_open = !app.groups_open;
            }
            header_end(app, ui);
        });
    });
    let r = ui.min_rect();
    ui.painter().hline(r.x_range(), r.bottom(), Stroke::new(1.0, theme::LINE));
}

fn add_button(app: &mut App, ui: &mut Ui) {
    if ui.button("Add").on_hover_text("Adds a node (Shift+A over the nodes)").clicked() {
        let at = app.in_graph(app.nodes.area.left_top() + vec2(60.0, 40.0));
        app.nodes.menu = Some(Menu::new(at, None));
    }
}

fn header_end(app: &mut App, ui: &mut Ui) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button("Close").on_hover_text(Cmd::NodeEditor.tip(ui.ctx())).clicked() {
            app.toggle_node_editor();
        }
        if app.preview.node.is_some() && ui.button("Back to the output").clicked() {
            app.view_node(None);
        }
    });
}

fn look_menu(app: &mut App, ui: &mut Ui, l: &Arc<Look>) {
    if ui.button("Rename").clicked() {
        app.nodes.rename_look = Some((l.name.clone(), true));
        ui.close();
    }
    let (film, picked) = (app.nodes.film, app.picked_shots());
    let several = !film && picked.len() > 1;
    let copy = match (film, several) {
        (true, _) => "Copy for the film",
        (_, true) => "Copy for the selected shots",
        _ => "Copy for this shot",
    };
    if ui.button(copy).on_hover_text("Changes to the copy do not show in other shots").clicked() {
        app.own_look();
        ui.close();
    }
    if ui.button("Save for all projects").on_hover_text("It is under “Presets” everywhere then").clicked() {
        app.save_look(l);
        ui.close();
    }
    if !film && ui.button("Use in all shots").clicked() {
        app.give_look(&(0..app.project.shots.len()).collect::<Vec<_>>(), Some(l.id));
        ui.close();
    }
    ui.separator();
    if ui.button("Show all nodes").clicked() {
        app.fit_nodes(&[]);
        ui.close();
    }
    ui.separator();
    let off = match (film, several) {
        (true, _) => "Take it off the film",
        (_, true) => "Take it off the selected shots",
        _ => "Take it off this shot",
    };
    if ui.button(off).clicked() {
        app.use_look(None);
        ui.close();
    }
    let text = format!("Delete look (used by {})", looks::used_by(app, l.id));
    if ui.button(text).clicked() {
        app.edit("Delete look", |p, _| p.remove_look(l.id));
        ui.close();
    }
}

fn nothing(app: &mut App, ui: &mut Ui, area: Rect) {
    ui.painter().rect_filled(area, 0.0, egui::Color32::from_rgb(24, 25, 28));
    let middle = Rect::from_center_size(area.center(), vec2(area.width().min(350.0), area.height().min(400.0)));
    ui.scope_builder(egui::UiBuilder::new().max_rect(middle), |ui| {
        ui.spacing_mut().item_spacing = vec2(6.0, 9.0);
        egui::ScrollArea::vertical().show(ui, |ui| looks::nothing(app, ui));
    });
}

/// A key that is not among the commands, with the names the system uses.
fn key_name(key: &str, ctx: &egui::Context) -> String {
    keys::from_text(key).map_or_else(|| key.to_owned(), |k| keys::shown(&k, ctx))
}

fn node_menu(app: &mut App, ui: &mut Ui, id: u64) {
    let Some(n) = app.graph().and_then(|l| l.node(id)).cloned() else { return };
    let entry = |ui: &mut Ui, text: &str, key: &str| {
        let key = if key.is_empty() { String::new() } else { key_name(key, ui.ctx()) };
        let r = ui.add(egui::Button::new(text).shortcut_text(key));
        if r.clicked() {
            ui.close();
        }
        r.clicked()
    };
    if n.kind != Kind::Output {
        let viewed = app.preview.node == Some(app.nodes.whole_id(id));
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
        app.rename_node(id);
    }
    ui.separator();
    if let Some(g) = &n.group {
        let uses = app.project.group_uses(g.id);
        if entry(ui, "Open the node group", "Tab") {
            app.nodes.selected = vec![id];
            app.open_node_group();
        }
        if uses > 1 && entry(ui, &format!("Make this one a group of its own ({uses} share it)"), "") {
            app.own_node_group(id);
        }
        if entry(ui, "Save the group for all projects", "") {
            app.save_node_group(g.id);
        }
        if entry(ui, "Take the group apart", "Ctrl+Alt+G") {
            app.undo_node_groups();
        }
    } else if entry(ui, "Make a node group", "Ctrl+G") {
        app.make_node_group();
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

/// Everything there is to add where the editor is now.
fn entries(app: &App, saved: &[library::Saved]) -> Vec<Entry> {
    let open = app.graph();
    let inside = !app.nodes.path.is_empty();
    let mut out: Vec<Entry> =
        SPECS.iter().filter(|s| s.kind != Kind::Group && (inside || s.kind != Kind::Entry)).map(built_in).collect();
    let groups = &app.project.node_groups;
    let fits = |g: &&Arc<Look>| open.is_none_or(|o| !app.project.group_has(g.id, o.id));
    for g in groups.iter().filter(fits) {
        out.push(Entry {
            new: New::Group(g.id),
            name: g.name.clone(),
            tip: "A node group of this project".into(),
            family: Family::Group,
            takes: g.nodes.iter().any(|n| n.kind == Kind::Entry),
        });
    }
    // Those that are here already are not listed twice.
    for s in saved.iter().filter(|s| groups.iter().all(|g| g.name != s.name)) {
        out.push(Entry {
            new: New::Saved(s.path.clone()),
            name: s.name.clone(),
            tip: "A node group saved for all projects".into(),
            family: Family::Group,
            takes: true,
        });
    }
    out
}

fn built_in(s: &anima_core::comp::Spec) -> Entry {
    // The way in is next to the way out.
    let family = if s.kind == Kind::Entry { Family::InOut } else { s.family };
    Entry { new: New::Kind(s.kind), name: s.name.into(), tip: s.tip.into(), family, takes: !s.inputs.is_empty() }
}

/// Entries of the menu that fit what was typed, best ones first.
fn found<'a>(entries: &'a [Entry], search: &str, link: Option<End>) -> Vec<&'a Entry> {
    let fits = |s: &&Entry| match link {
        Some(End::From(_)) => s.takes,
        Some(End::To(..)) => s.new != New::Kind(Kind::Output),
        None => true,
    };
    let words = search.trim().to_lowercase();
    let rank = |s: &Entry| {
        let name = s.name.to_lowercase();
        match () {
            _ if words.is_empty() => Some(0),
            _ if name.starts_with(&words) => Some(0),
            _ if name.contains(&words) => Some(1),
            _ if s.tip.to_lowercase().contains(&words) => Some(2),
            _ => None,
        }
    };
    let mut out: Vec<(u8, &Entry)> = entries.iter().filter(fits).filter_map(|s| Some((rank(s)?, s))).collect();
    out.sort_by_key(|e| e.0);
    out.into_iter().map(|e| e.1).collect()
}

fn add_menu(app: &mut App, ui: &mut Ui) {
    let Some(mut menu) = app.nodes.menu.take() else { return };
    let zoom = app.nodes.zoom;
    let screen = app.nodes.area.center() + (menu.at.to_vec2() - app.nodes.pan) * zoom;
    let entries = entries(app, &menu.saved);
    let mut chosen: Option<Entry> = None;
    let mut gone: Option<PathBuf> = None;
    let mut frame = false;
    let area = egui::Area::new(egui::Id::unique("add-node")).order(egui::Order::Foreground);
    let inside = area.fixed_pos(screen).constrain(true).show(ui.ctx(), |ui| {
        egui::Frame::popup(ui.style()).show(ui, |ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 2.0);
            let r = ui.add(egui::TextEdit::singleline(&mut menu.search).hint_text("Search nodes").desired_width(530.0));
            if menu.fresh {
                r.request_focus();
            }
            if r.changed() {
                menu.entry = 0;
            }
            let list = found(&entries, &menu.search, menu.link);
            let (up, down, enter) =
                ui.input(|i| (i.key_pressed(Key::ArrowUp), i.key_pressed(Key::ArrowDown), i.key_pressed(Key::Enter)));
            menu.entry = (menu.entry + down as usize).saturating_sub(up as usize).min(list.len().max(1) - 1);
            if enter {
                chosen = list.get(menu.entry).map(|e| Entry::clone(e));
            }
            ui.add_space(4.0);
            let mut button = |ui: &mut Ui, s: &Entry, on: bool| {
                let b = egui::Button::new(&s.name).selected(on).frame_when_inactive(false).truncate();
                let r = ui.add_sized([128.0, 20.0], b.right_text("")).on_hover_text(&s.tip);
                if r.clicked() {
                    chosen = Some(s.clone());
                }
                if let New::Saved(path) = &s.new {
                    r.context_menu(|ui| {
                        if ui.button("Remove from the saved ones").clicked() {
                            gone = Some(path.clone());
                            ui.close();
                        }
                    });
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
                let columns: [&[Family]; 4] = [
                    &[Family::InOut, Family::Combine, Family::Layout],
                    &[Family::Colour, Family::Finish],
                    &[Family::Light, Family::Blur],
                    &[Family::Camera, Family::Style, Family::Time],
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
                let own: Vec<_> = list.iter().filter(|s| s.family == Family::Group).collect();
                if !own.is_empty() {
                    ui.vertical(|ui| {
                        theme::title(ui, Family::Group.label());
                        let all = egui::ScrollArea::vertical().max_height(420.0);
                        all.show(ui, |ui| own.iter().for_each(|s| button(ui, s, false)));
                    });
                }
            });
        });
    });
    if let Some(s) = chosen {
        return app.add_node(&s, &menu);
    }
    if let Some(path) = gone {
        library::remove(app, &path);
        menu.saved.retain(|s| s.path != path);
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
        let mut all: Vec<Entry> = SPECS.iter().map(built_in).collect();
        let names = |s: &str| found(&all, s, None).iter().map(|s| s.name.clone()).collect::<Vec<_>>();
        assert_eq!(names("").len(), SPECS.len());
        assert_eq!(names("blur")[..2], ["Blur", "Lens blur"]);
        assert_eq!(names("fog"), ["Noise"]);
        assert!(names("zzz").is_empty());
        // From an output only what takes something in, and the other way round.
        assert!(found(&all, "", Some(End::From(1))).iter().all(|s| s.takes));
        assert!(found(&all, "", Some(End::To(1, 0))).iter().all(|s| s.new != New::Kind(Kind::Output)));
        // Node groups are found by the names they were given.
        all.push(Entry { new: New::Group(7), name: "Moonlight".into(), ..all[0].clone() });
        assert_eq!(found(&all, "moon", None)[0].new, New::Group(7));
    }
}

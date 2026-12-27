//! Saved palettes, below the colour picker. They belong to the user and not to
//! a project, so that a character has the same colours in every episode.

use crate::app::App;
use crate::files::{extension, stem, Pick, PickKind, PICTURES};
use crate::panels::hex;
use crate::{prefs, theme};
use anima_core::export;
use anima_core::palette::{Palette, Swatch, MOST, READS, WRITES};
use egui::{pos2, vec2, Color32, Rect, Sense, Stroke, StrokeKind, Ui};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// What is in the file.
#[derive(Serialize, Deserialize)]
#[serde(default)]
struct Stored {
    current: usize,
    open: bool,
    list: Vec<Palette>,
}

impl Default for Stored {
    fn default() -> Self {
        Stored { current: 0, open: true, list: builtin() }
    }
}

/// What one starts with.
fn builtin() -> Vec<Palette> {
    let board = [
        0x000000, 0x1c1c1e, 0x3a3a3c, 0x5a5a5c, 0x7c7c7e, 0xa0a0a2, 0xc4c4c6, 0xe4e4e6, 0xffffff, 0x2f3a46, 0x56677a,
        0x8d9dae, 0xc2ced9, 0x463c34, 0x7b6c5e, 0xb0a08e, 0xddd2c4, 0xc4382c, 0x2f62b8, 0xe9b53a,
    ];
    let skin = [
        0x3b231a, 0x5a3626, 0x7a4a33, 0x976044, 0xb47a58, 0xcc9672, 0xdeb091, 0xecc8ad, 0xf6dfcb, 0x8c3f38, 0xc06a5c,
        0xe39c8a,
    ];
    let hours = [
        0x1b2440, 0x2f3f6b, 0x4f6a9c, 0x8ba6c9, 0xf3cfa4, 0xf0a06a, 0xd8694f, 0x8e3f55, 0x4d2a4a, 0xfff1cf, 0xa9c98b,
        0x5d8a62, 0x31563f,
    ];
    vec![Palette::new("Board greys", &board), Palette::new("Skin", &skin), Palette::new("Dawn to night", &hours)]
}

pub struct Palettes {
    stored: Stored,
    /// The name of the palette, or of one of its colours, being typed.
    rename: Option<(Option<usize>, String)>,
    /// The field for the name has just appeared.
    fresh: bool,
    /// The colour being dragged.
    held: Option<usize>,
}

fn path() -> PathBuf {
    prefs::dir().join("palettes.json")
}

/// Moves something in a list, and tells where the current one is then.
fn moved<T>(list: &mut Vec<T>, from: usize, to: usize) {
    if from < list.len() && to < list.len() {
        let one = list.remove(from);
        list.insert(to, one);
    }
}

/// A name that no other one has.
fn free_name(list: &[Palette], name: &str) -> String {
    let taken = |n: &str| list.iter().any(|p| p.name == n);
    let name = if name.trim().is_empty() { "Palette" } else { name.trim() };
    let numbered = (2..).map(|i| format!("{name} {i}"));
    std::iter::once(name.to_string()).chain(numbered).find(|n| !taken(n)).unwrap_or_default()
}

impl Palettes {
    pub fn load() -> Palettes {
        let path = path();
        let stored = match std::fs::read(&path) {
            Ok(data) => serde_json::from_slice(&data).unwrap_or_else(|e| {
                log::error!("The palettes could not be read: {e}");
                // It may be possible to save them by hand.
                let _ = std::fs::rename(&path, path.with_extension("broken.json"));
                Stored::default()
            }),
            Err(_) => Stored::default(),
        };
        Palettes { stored, rename: None, fresh: false, held: None }
    }

    fn now(&self) -> Option<&Palette> {
        self.stored.list.get(self.stored.current)
    }

    fn begin_rename(&mut self) {
        self.rename = self.now().map(|p| (None, p.name.clone()));
        self.fresh = true;
    }

    fn add(&mut self, mut p: Palette) {
        p.name = free_name(&self.stored.list, &p.name);
        self.stored.list.push(p);
        self.stored.current = self.stored.list.len() - 1;
        self.stored.open = true;
    }
}

impl App {
    fn save_palettes(&mut self) {
        let data = serde_json::to_vec_pretty(&self.palettes.stored).unwrap_or_default();
        if let Err(e) = prefs::write_safely(&path(), &data) {
            self.error(format!("Could not save the palettes: {e}"));
        }
    }

    pub fn add_palette(&mut self, p: Palette) {
        self.toast(format!("“{}” is now one of your palettes", p.name));
        self.palettes.add(p);
        self.save_palettes();
    }

    pub fn pick_palettes(&mut self) {
        let all = READS.iter().chain(&PICTURES).copied().collect();
        self.pick(Pick {
            title: "Import palettes, or take one from a picture".into(),
            kind: PickKind::OpenMany,
            filters: vec![("Palettes and pictures", all)],
            then: Box::new(|app, paths| paths.into_iter().for_each(|p| app.import_palette(p))),
        });
    }

    pub fn import_palette(&mut self, path: PathBuf) {
        self.files.task(format!("Reading the colours of {}", stem(&path)), None, move || {
            let r = read(&path);
            Box::new(move |app| match r {
                Ok(p) => app.add_palette(p),
                Err(e) => app.error(format!("Could not import {}: {e}", path.display())),
            })
        });
    }

    fn export_palette(&mut self, extension: &'static str) {
        let Some(p) = self.palettes.now().cloned() else { return };
        let name = p.name.replace(['/', '\\', ':'], "-");
        self.pick(Pick {
            title: "Export the palette".into(),
            kind: PickKind::Save(format!("{name}.{extension}")),
            filters: vec![("Palettes", vec![extension])],
            then: Box::new(move |app, mut paths| {
                let path = paths.remove(0);
                match prefs::write_safely(&path, &p.write(extension)) {
                    Ok(()) => app.toast(format!("Saved “{}” to {}", p.name, path.display())),
                    Err(e) => app.error(format!("Could not save {}: {e}", path.display())),
                }
            }),
        });
    }

    /// A new one with the colours of the drawing that is seen now.
    fn palette_of_drawing(&mut self) {
        let (layer, frame) = (self.layer(), self.cursor.frame);
        let image = layer.resolve(frame).map(|i| layer.instances[i].image.clone()).filter(|i| !i.is_blank());
        let Some(image) = image else {
            return self.toast("There is nothing on this drawing to take colours from");
        };
        let px = image.read_rect(image.content_bounds());
        let p = Palette::of_picture(&layer.name, &px, 16);
        if p.colors.is_empty() {
            return self.toast("There is nothing on this drawing to take colours from");
        }
        self.add_palette(p);
        self.palettes.begin_rename();
    }
}

/// A palette from a file, which can also be a picture.
fn read(path: &Path) -> Result<Palette, String> {
    let (ending, name) = (extension(path), stem(path));
    if PICTURES.contains(&ending.as_str()) {
        let px = export::read_pixels(path)?;
        return Ok(Palette::of_picture(&name, &px, 24));
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    Palette::read(&data, &ending, &name).map_err(|e| e.to_string())
}

/// What was chosen in one of the menus.
enum Do {
    Nothing,
    Choose(usize),
    New,
    Copy,
    FromDrawing,
    Import,
    Export(&'static str),
    Rename,
    Delete,
    Add,
    Take(usize),
    Replace(usize),
    NameColor(usize),
    Remove(usize),
    Drop(usize, usize),
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let mut what = Do::Nothing;
    ui.horizontal(|ui| header(app, ui, &mut what));
    if app.palettes.stored.open {
        colors(app, ui, &mut what);
    }
    act(app, what);
}

fn header(app: &mut App, ui: &mut Ui, what: &mut Do) {
    let open = app.palettes.stored.open;
    let (r, resp) = ui.allocate_exact_size(vec2(12.0, 20.0), Sense::click());
    let icon = resp.clone().with_new_rect(Rect::from_center_size(r.center(), vec2(9.0, 9.0)));
    egui::collapsing_header::paint_default_icon(ui, if open { 1.0 } else { 0.0 }, &icon);
    if resp.on_hover_text(if open { "Hide the palette" } else { "Show the palette" }).clicked() {
        app.palettes.stored.open = !open;
        app.save_palettes();
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let tip = "Put the current colour into the palette";
        if theme::icon_button(ui, theme::Icon::Plus, 20.0, false, tip).clicked() {
            *what = Do::Add;
        }
        if let Some((None, text)) = &mut app.palettes.rename {
            let r = ui.add(egui::TextEdit::singleline(text).desired_width(ui.available_width()));
            if std::mem::take(&mut app.palettes.fresh) {
                r.request_focus();
                theme::select_all(ui.ctx(), r.id, text.chars().count());
            } else if r.lost_focus() {
                finish_name(app, ui);
            }
            return;
        }
        let name = app.palettes.now().map_or("No palette".to_string(), |p| p.name.clone());
        let w = ui.available_width();
        egui::ComboBox::from_id_salt("palette")
            .width(w)
            .truncate()
            .selected_text(name)
            .height(420.0)
            .show_ui(ui, |ui| menu(app, ui, what))
            .response
            .on_hover_text("Your palettes. They are there in all projects");
    });
}

fn menu(app: &App, ui: &mut Ui, what: &mut Do) {
    let p = &app.palettes;
    for (i, one) in p.stored.list.iter().enumerate() {
        ui.horizontal(|ui| {
            if ui.selectable_label(i == p.stored.current, &one.name).clicked() {
                *what = Do::Choose(i);
                ui.close();
            }
            ui.add_space(8.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(72.0, 10.0), Sense::hover());
                let n = one.colors.len().min(12);
                for (k, c) in one.colors.iter().take(n).enumerate() {
                    let x = r.right() - (n - k) as f32 * 6.0;
                    let r = Rect::from_min_size(pos2(x, r.top()), vec2(6.0, r.height()));
                    ui.painter().rect_filled(r, 0.0, color(c.rgb));
                }
            });
        });
    }
    ui.separator();
    let mut item = |ui: &mut Ui, on: bool, text: &str, tip: &str, does: Do| {
        let r = ui.add_enabled(on, egui::Button::new(text));
        let r = if tip.is_empty() { r } else { r.on_hover_text(tip) };
        if r.clicked() {
            *what = does;
            ui.close();
        }
    };
    let some = p.now().is_some();
    item(ui, true, "New palette", "", Do::New);
    item(ui, true, "New from this drawing", "Takes the colours of the current drawing", Do::FromDrawing);
    let tip =
        "Reads palettes of Procreate, Photoshop, Illustrator, GIMP and others. A picture gives its main colours. \
               You can also drop files on the window.";
    item(ui, true, "Import…", tip, Do::Import);
    ui.separator();
    item(ui, some, "Rename", "", Do::Rename);
    item(ui, some, "Duplicate", "", Do::Copy);
    ui.add_enabled_ui(some, |ui| {
        ui.menu_button("Export", |ui| {
            for (ext, text) in WRITES.into_iter().zip(["Procreate", "Photoshop and Illustrator", "GIMP and Krita"]) {
                item(ui, true, &format!("{text} (.{ext})"), "", Do::Export(ext));
            }
        });
        // One click more: it cannot be undone.
        ui.menu_button("Delete", |ui| {
            let name = p.now().map_or("", |p| &p.name);
            item(ui, true, &format!("Delete “{name}”"), "This cannot be undone", Do::Delete);
        });
    });
}

fn color([r, g, b]: [u8; 3]) -> Color32 {
    Color32::from_rgb(r, g, b)
}

const CELL: f32 = 20.0;
const GAP: f32 = 2.0;

/// Which place is under the pointer, of so many in so many columns.
fn place_at(p: egui::Vec2, columns: usize, n: usize) -> usize {
    let cell = |v: f32| (v / (CELL + GAP)).floor().max(0.0) as usize;
    (cell(p.y) * columns + cell(p.x).min(columns - 1)).min(n.saturating_sub(1))
}

fn colors(app: &mut App, ui: &mut Ui, what: &mut Do) {
    let Some(p) = app.palettes.now().cloned() else { return };
    if p.colors.is_empty() {
        ui.weak("Empty. + puts the current colour here.");
        return;
    }
    let columns = (((ui.available_width() + GAP) / (CELL + GAP)).floor() as usize).max(1);
    let rows = p.colors.len().div_ceil(columns);
    let now = app.prefs.fg.map(anima_core::color::to_u8);
    let four = 4.5 * (CELL + GAP);
    egui::ScrollArea::vertical().id_salt("palette-colors").max_height(four).auto_shrink([false, true]).show(ui, |ui| {
        let size = vec2(ui.available_width(), rows as f32 * (CELL + GAP) - GAP);
        let (all, _) = ui.allocate_exact_size(size, Sense::hover());
        let at = |i: usize| {
            let (x, y) = ((i % columns) as f32, (i / columns) as f32);
            Rect::from_min_size(all.min + vec2(x, y) * (CELL + GAP), vec2(CELL, CELL))
        };
        let pointer = ui.input(|i| i.pointer.latest_pos());
        let mut order: Vec<usize> = (0..p.colors.len()).collect();
        // While one is dragged, the others make room.
        if let (Some(from), Some(pos)) = (app.palettes.held, pointer) {
            let to = place_at(pos - all.min, columns, p.colors.len());
            moved(&mut order, from, to);
            if ui.input(|i| i.pointer.any_released()) {
                app.palettes.held = None;
                *what = Do::Drop(from, to);
            }
        }
        for (place, i) in order.into_iter().enumerate() {
            let (c, r) = (&p.colors[i], at(place));
            let resp = ui.interact(r, ui.scope_id().with(("swatch", i)), Sense::click_and_drag());
            if ui.is_rect_visible(r) {
                let held = app.palettes.held == Some(i);
                let edge = if resp.hovered() || held || c.rgb == now { Color32::WHITE } else { theme::RAISED };
                let width = if c.rgb == now || held { 2.0 } else { 1.0 };
                ui.painter().rect(r, 3.0, color(c.rgb), Stroke::new(width, edge), StrokeKind::Inside);
            }
            if resp.drag_started_by(egui::PointerButton::Primary) {
                app.palettes.held = Some(i);
            }
            if resp.clicked() {
                *what = Do::Take(i);
            }
            resp.context_menu(|ui| swatch_menu(app, ui, i, c, what));
            let name = if c.name.is_empty() { hex(c.rgb) } else { format!("{}   {}", c.name, hex(c.rgb)) };
            resp.on_hover_text(name);
        }
    });
}

fn swatch_menu(app: &mut App, ui: &mut Ui, i: usize, c: &Swatch, what: &mut Do) {
    if ui.button("Replace with the current colour").clicked() {
        *what = Do::Replace(i);
        ui.close();
    }
    ui.horizontal(|ui| {
        ui.label("Name");
        let text = match &mut app.palettes.rename {
            Some((Some(n), text)) if *n == i => text,
            other => &mut other.insert((Some(i), c.name.clone())).1,
        };
        let r = ui.add(egui::TextEdit::singleline(text).desired_width(130.0));
        if r.changed() {
            *what = Do::NameColor(i);
        }
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            ui.close();
        }
    });
    ui.separator();
    if ui.button("Remove from the palette").clicked() {
        *what = Do::Remove(i);
        ui.close();
    }
}

fn finish_name(app: &mut App, ui: &Ui) {
    let Some((None, text)) = app.palettes.rename.take() else { return };
    let (text, given_up) = (text.trim().to_string(), ui.input(|i| i.key_pressed(egui::Key::Escape)));
    let s = &mut app.palettes.stored;
    if text.is_empty() || given_up {
        return;
    }
    if let Some(p) = s.list.get_mut(s.current) {
        p.name = text;
        app.save_palettes();
    }
}

fn act(app: &mut App, what: Do) {
    let now = app.prefs.fg.map(anima_core::color::to_u8);
    let s = &mut app.palettes.stored;
    let current = s.current;
    match what {
        Do::Nothing => return,
        Do::Choose(i) => (s.current, s.open) = (i, true),
        Do::New => {
            app.palettes.add(Palette::new("New palette", &[]));
            app.palettes.begin_rename();
        }
        Do::Copy => {
            if let Some(p) = app.palettes.now().cloned() {
                app.palettes.add(p);
            }
        }
        Do::FromDrawing => return app.palette_of_drawing(),
        Do::Import => return app.pick_palettes(),
        Do::Export(ext) => return app.export_palette(ext),
        Do::Rename => {
            app.palettes.begin_rename();
            return;
        }
        Do::Delete => {
            if current < s.list.len() {
                s.list.remove(current);
            }
            s.current = current.min(s.list.len().saturating_sub(1));
        }
        Do::Add => {
            if s.list.is_empty() {
                app.palettes.add(Palette::new("My colours", &[]));
            }
            let s = &mut app.palettes.stored;
            s.open = true;
            let Some(p) = s.list.get_mut(s.current) else { return };
            if p.colors.iter().any(|c| c.rgb == now) {
                return app.toast("This colour is in the palette already");
            }
            if p.colors.len() >= MOST {
                return app.toast("This palette is full");
            }
            p.colors.push(Swatch::new(now));
        }
        Do::Take(i) => {
            if let Some(c) = app.palettes.now().and_then(|p| p.colors.get(i)) {
                app.set_color(c.rgb.map(|c| c as f32 / 255.0));
            }
            return;
        }
        Do::NameColor(i) => {
            let Some((_, text)) = app.palettes.rename.clone() else { return };
            let c = app.palettes.stored.list.get_mut(current).and_then(|p| p.colors.get_mut(i));
            let Some(c) = c else { return };
            c.name = text.trim().into();
        }
        Do::Replace(i) | Do::Remove(i) | Do::Drop(i, _) => {
            let Some(p) = s.list.get_mut(current).filter(|p| i < p.colors.len()) else { return };
            match what {
                Do::Remove(_) => drop(p.colors.remove(i)),
                Do::Drop(_, to) => moved(&mut p.colors, i, to),
                _ => p.colors[i].rgb = now,
            }
            app.palettes.rename = None;
        }
    }
    app.save_palettes();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_palette_gets_a_name_of_its_own() {
        let mut p = Palettes { stored: Stored::default(), rename: None, fresh: false, held: None };
        let n = p.stored.list.len();
        for _ in 0..2 {
            p.add(Palette::new("Skin", &[0xff0000]));
        }
        let names: Vec<&str> = p.stored.list[n..].iter().map(|p| &*p.name).collect();
        assert_eq!((names, p.stored.current), (vec!["Skin 2", "Skin 3"], n + 1));
        assert_eq!(free_name(&[], "  "), "Palette");
    }

    #[test]
    fn a_dragged_colour_lands_under_the_pointer() {
        let step = CELL + GAP;
        assert_eq!(place_at(vec2(2.5 * step, 1.5 * step), 5, 12), 7);
        assert_eq!(place_at(vec2(90.0 * step, 0.0), 5, 12), 4);
        assert_eq!(place_at(vec2(-5.0, 90.0 * step), 5, 12), 11);
        let mut list = vec!['a', 'b', 'c', 'd'];
        moved(&mut list, 0, 2);
        assert_eq!(list, ['b', 'c', 'a', 'd']);
        moved(&mut list, 3, 0);
        assert_eq!(list, ['d', 'b', 'c', 'a']);
    }

    #[test]
    fn palettes_survive_being_saved() {
        let s = Stored::default();
        let back: Stored = serde_json::from_slice(&serde_json::to_vec(&s).unwrap()).unwrap();
        assert_eq!((back.list, back.current), (s.list, 0));
        let old: Stored = serde_json::from_str("{}").unwrap();
        assert!(!old.list.is_empty());
    }
}

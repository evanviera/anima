//! The window for looking up and changing keys.

use crate::app::App;
use crate::commands::{Cmd, HELD, TABLE};
use crate::keys::{self, KeyPrefs, Keymap, Layout};
use crate::theme;
use egui::{vec2, Key, KeyboardShortcut, Modifiers, RichText, Ui};

#[derive(Default)]
pub struct Editor {
    search: String,
    /// The next key that is pressed is for this command.
    waiting: Option<Cmd>,
    mouse: bool,
    /// The search field had the keyboard once.
    focused: bool,
    note: String,
}

/// The key pressed in this frame, whatever it may be.
fn caught(ui: &Ui) -> Option<KeyboardShortcut> {
    let ctrl = |key| Some(KeyboardShortcut::new(Modifiers::COMMAND, key));
    ui.input_mut(|i| {
        let found = i.events.iter().find_map(|e| match e {
            egui::Event::Copy => ctrl(Key::C),
            egui::Event::Cut => ctrl(Key::X),
            egui::Event::Paste(_) => ctrl(Key::V),
            egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => Some(keys::tidy(*key, *modifiers)),
            _ => None,
        });
        if found.is_some() {
            // Nothing else may react to it, or Escape would close the window.
            i.events.retain(|e| !matches!(e, egui::Event::Key { .. } | egui::Event::Text(_)));
        }
        found
    })
}

/// True to close the window. What it does to the preferences happens at once.
pub fn show(ui: &mut Ui, e: &mut Editor, app: &mut App) -> bool {
    ui.set_width(700.0);
    if let Some(cmd) = e.waiting {
        if let Some(k) = caught(ui) {
            e.waiting = None;
            if k.logical_key != Key::Escape || cmd == Cmd::Cancel {
                add(app, e, cmd, k);
            }
        }
    }
    ui.horizontal(|ui| {
        ui.heading("Keyboard, mouse and pen");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.selectable_value(&mut e.mouse, true, "Mouse and pen");
            ui.selectable_value(&mut e.mouse, false, "Keys");
        });
    });
    if e.mouse {
        egui::ScrollArea::vertical().max_height(500.0).show(ui, |ui| mouse(app, ui));
    } else {
        head(app, ui, e);
        egui::ScrollArea::vertical().max_height(440.0).auto_shrink([false, false]).show(ui, |ui| list(app, ui, e));
    }
    ui.add_space(4.0);
    let mut close = false;
    ui.horizontal(|ui| {
        close = ui.button("Close").clicked();
        ui.label(RichText::new(&e.note).color(theme::ACCENT));
    });
    close
}

fn add(app: &mut App, e: &mut Editor, cmd: Cmd, k: KeyboardShortcut) {
    let mut prefs = app.prefs.keys.clone();
    let mut list = Keymap::new(&prefs).of(cmd).to_vec();
    if !list.contains(&k) {
        list.push(k);
    }
    let shown = keys::shown(&k, &app.files.ctx);
    e.note = match prefs.assign(cmd, list) {
        Some(other) => format!("{shown} was “{}” until now", other.label()),
        None => String::new(),
    };
    app.set_keys(prefs);
}

fn head(app: &mut App, ui: &mut Ui, e: &mut Editor) {
    ui.horizontal(|ui| {
        ui.label("Start from");
        for (layout, name) in Layout::ALL {
            if ui.selectable_label(app.prefs.keys.layout == layout, name).clicked() {
                app.set_keys(KeyPrefs { layout, ..app.prefs.keys.clone() });
            }
        }
        let n = app.prefs.keys.changed.len();
        if n > 0 && ui.button("Undo my changes").on_hover_text(format!("{n} commands have keys of your own")).clicked()
        {
            app.set_keys(KeyPrefs { layout: app.prefs.keys.layout, ..Default::default() });
            e.note = "Back to the keys of this layout".into();
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let tip = "Reads the keyboard file that TVPaint writes (.cfg). You can also drop it on the window.";
            if ui.button("Import TVPaint keys…").on_hover_text(tip).clicked() {
                app.pick_keys();
            }
        });
    });
    let hint = "Search for a command or a key";
    let field = egui::TextEdit::singleline(&mut e.search).hint_text(hint).desired_width(f32::INFINITY);
    let r = ui.add(field);
    if !std::mem::replace(&mut e.focused, true) {
        r.request_focus();
    }
}

fn list(app: &mut App, ui: &mut Ui, e: &mut Editor) {
    let map = Keymap::get(ui.ctx());
    let search = e.search.trim().to_lowercase();
    let mut drop = None;
    for (section, list) in TABLE {
        let rows: Vec<_> = list
            .iter()
            .filter(|(cmd, label, _)| {
                let names = || map.of(*cmd).iter().any(|k| keys::shown(k, ui.ctx()).to_lowercase() == search);
                *cmd != Cmd::Confirm && (search.is_empty() || label.to_lowercase().contains(&search) || names())
            })
            .collect();
        if rows.is_empty() {
            continue;
        }
        ui.add_space(6.0);
        theme::title(ui, if *section == HELD { "While the key is held" } else { section });
        for (cmd, label, _) in rows {
            ui.horizontal(|ui| {
                ui.set_height(22.0);
                ui.allocate_ui_with_layout(vec2(330.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.set_min_width(330.0);
                    ui.add(egui::Label::new(*label).truncate());
                });
                for k in map.of(*cmd) {
                    let text =
                        RichText::new(format!("{}  ×", keys::shown(k, ui.ctx()))).size(11.5).color(theme::ACCENT);
                    if ui.button(text).on_hover_text("Click to take this key away").clicked() {
                        drop = Some((*cmd, *k));
                    }
                }
                if e.waiting == Some(*cmd) {
                    let text = RichText::new("Press a key…").color(egui::Color32::BLACK);
                    if ui.add(egui::Button::new(text).fill(theme::ACCENT)).clicked() {
                        e.waiting = None;
                    }
                    ui.weak("Esc to cancel");
                } else if ui.button("+").on_hover_text("Add a key").clicked() {
                    (e.waiting, e.note) = (Some(*cmd), String::new());
                }
            });
        }
    }
    if let Some((cmd, k)) = drop {
        let mut prefs = app.prefs.keys.clone();
        prefs.assign(cmd, map.of(cmd).iter().filter(|o| **o != k).copied().collect());
        app.set_keys(prefs);
        e.note = format!("Took {} from “{}”", keys::shown(&k, ui.ctx()), cmd.label());
    }
}

fn mouse(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    ui.checkbox(&mut app.prefs.pen_pressure, "Use pen pressure");
    ui.checkbox(
        &mut app.prefs.wheel_resizes,
        "The mouse wheel changes the size of the brush (then Ctrl + wheel zooms)",
    );
    let grid = |ui: &mut Ui, name: &str, rows: &[(String, &str)]| {
        ui.add_space(8.0);
        theme::title(ui, name);
        egui::Grid::new(name).num_columns(2).spacing([16.0, 4.0]).min_col_width(170.0).show(ui, |ui| {
            for (key, what) in rows {
                ui.label(RichText::new(key).size(11.5).color(theme::ACCENT));
                ui.label(*what);
                ui.end_row();
            }
        });
    };
    let hold = |cmd: Cmd| format!("Hold {}, drag", cmd.shortcut(&ctx));
    let wheel = if app.prefs.wheel_resizes { "Ctrl + wheel" } else { "Wheel" };
    grid(
        ui,
        "On the canvas",
        &[
            ("Right button".into(), "Erase with the current brush, line or shape"),
            ("Shift + click".into(), "Straight line from the end of the last stroke"),
            ("Alt + click".into(), "Pick a colour"),
            (wheel.into(), "Zoom"),
            ("Shift + wheel".into(), "Size of the brush"),
            (hold(Cmd::Pan), "Pan (or use the middle button)"),
            (hold(Cmd::Zoom), "Zoom"),
            (hold(Cmd::Rotate), "Rotate the paper"),
            (hold(Cmd::Size), "Size of the brush"),
            (format!("Hold {}, move the pen", Cmd::Flip.shortcut(&ctx)), "Flip through the drawings"),
            ("Shift, Alt with shapes".into(), "Square or circle, and from the middle"),
        ],
    );
    grid(
        ui,
        "In the timeline",
        &[
            ("Drag an edge".into(), "Change how long a drawing is held"),
            ("Alt + edge".into(), "Move only the cut"),
            ("Drag a drawing".into(), "Reorder it, or move it to another layer"),
            ("Alt + drag".into(), "Copy it there"),
            ("Ctrl + drag".into(), "Move the whole layer in time"),
            ("Shift + click".into(), "Select several drawings"),
            ("Ctrl + wheel".into(), "Zoom the timeline"),
        ],
    );
}

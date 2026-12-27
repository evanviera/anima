//! The window for looking up and changing keys.

use crate::app::App;
use crate::commands::{Cmd, Place, Section, HELD, TABLE};
use crate::keys::{self, Chain, KeyPrefs, Keymap, Layout};
use crate::theme::{self, Icon};
use egui::{vec2, Key, KeyboardShortcut, Modifiers, RichText, Ui};

#[derive(Default)]
pub struct Editor {
    search: String,
    keys: Catcher,
    mouse: bool,
    /// The search field had the keyboard once.
    focused: bool,
    /// Where one looks for a command to add to a set.
    find: String,
}

/// Takes the next key that is pressed for a command.
#[derive(Default)]
pub struct Catcher {
    waiting: Option<Cmd>,
    note: String,
}

impl Catcher {
    /// To be called before anything else looks at the keyboard.
    pub fn catch(&mut self, app: &mut App, ui: &Ui) {
        let Some(cmd) = self.waiting else { return };
        if let Some(k) = caught(ui) {
            self.waiting = None;
            if k.logical_key != Key::Escape || cmd == Cmd::Cancel {
                self.add(app, cmd, k);
            }
        }
    }

    fn add(&mut self, app: &mut App, cmd: Cmd, k: KeyboardShortcut) {
        let mut prefs = app.prefs.keys.clone();
        let mut list = Keymap::new(&prefs).of(cmd).to_vec();
        if !list.contains(&k) {
            list.push(k);
        }
        let shown = keys::shown(&k, &app.files.ctx);
        self.note = match prefs.assign(cmd, list) {
            Some(other) => format!("{shown} was “{}” until now", app.label(other)),
            None => String::new(),
        };
        app.set_keys(prefs);
    }

    /// The keys of a command, to take away, and a button to add one.
    pub fn show(&mut self, app: &mut App, ui: &mut Ui, cmd: Cmd) {
        let map = Keymap::get(ui.ctx());
        for k in map.of(cmd) {
            let text = RichText::new(format!("{}  ×", keys::shown(k, ui.ctx()))).size(11.5).color(theme::ACCENT);
            if ui.button(text).on_hover_text("Click to take this key away").clicked() {
                let mut prefs = app.prefs.keys.clone();
                prefs.assign(cmd, map.of(cmd).iter().filter(|o| *o != k).copied().collect());
                app.set_keys(prefs);
                self.note = format!("Took {} from “{}”", keys::shown(k, ui.ctx()), app.label(cmd));
            }
        }
        if self.waiting == Some(cmd) {
            let text = RichText::new("Press a key…").color(egui::Color32::BLACK);
            if ui.add(egui::Button::new(text).fill(theme::ACCENT)).clicked() {
                self.waiting = None;
            }
            ui.weak("Esc to cancel");
        } else if ui.button("+").on_hover_text("Add a key").clicked() {
            (self.waiting, self.note) = (Some(cmd), String::new());
        }
    }

    /// What the last change did to other keys.
    pub fn note(&self, ui: &mut Ui) {
        ui.label(RichText::new(&self.note).color(theme::ACCENT));
    }
}

/// The key pressed in this frame, whatever it may be.
fn caught(ui: &Ui) -> Option<KeyboardShortcut> {
    let ctrl = |key| Some(KeyboardShortcut::new(Modifiers::COMMAND, key));
    ui.input_mut(|i| {
        let found = i.events.iter().find_map(|e| match e {
            egui::Event::Copy => ctrl(Key::C),
            egui::Event::Cut => ctrl(Key::X),
            egui::Event::Paste(_) => ctrl(Key::V),
            egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } if !keys::is_modifier(*key) => {
                Some(keys::tidy(*key, *modifiers))
            }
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
    e.keys.catch(app, ui);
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
        e.keys.note(ui);
    });
    close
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
            let mut keys = app.prefs.keys.clone();
            keys.reset();
            app.set_keys(keys);
            e.keys.note = "Back to the keys of this layout".into();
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

/// Name of a command on the left and what `f` adds on the right.
fn row(ui: &mut Ui, label: &str, f: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_height(22.0);
        ui.allocate_ui_with_layout(vec2(330.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
            ui.set_min_width(330.0);
            ui.add(egui::Label::new(label).truncate());
        });
        f(ui);
    });
}

fn list(app: &mut App, ui: &mut Ui, e: &mut Editor) {
    let map = Keymap::get(ui.ctx());
    let search = e.search.trim().to_lowercase();
    let found = |ui: &Ui, cmd: Cmd, label: &str| {
        let names = || map.of(cmd).iter().any(|k| keys::shown(k, ui.ctx()).to_lowercase() == search);
        search.is_empty() || label.to_lowercase().contains(&search) || names()
    };
    // While editing, the keys for that come first.
    let of_film = |s: &&Section| s.1.iter().any(|(cmd, ..)| cmd.place() == Place::Edit);
    let (film, others): (Vec<&Section>, Vec<&Section>) = TABLE.iter().partition(of_film);
    let show = |app: &mut App, ui: &mut Ui, e: &mut Editor, (section, list): &Section| {
        let rows: Vec<_> =
            list.iter().filter(|(cmd, label, _)| *cmd != Cmd::Confirm && found(ui, *cmd, label)).collect();
        if !rows.is_empty() {
            ui.add_space(6.0);
            theme::title(ui, if *section == HELD { "While the key is held" } else { section });
            for (cmd, label, _) in rows {
                row(ui, label, |ui| e.keys.show(app, ui, *cmd));
            }
        }
    };
    if app.film.on {
        film.iter().for_each(|s| show(app, ui, e, s));
    }
    let sets: Vec<Chain> = app.prefs.keys.chains.clone();
    let sets: Vec<Chain> = sets
        .into_iter()
        .filter(|c| {
            let steps = c.cmds().any(|s| app.label(s).to_lowercase().contains(&search));
            steps || found(ui, Cmd::Chain(c.id), &c.name)
        })
        .collect();
    if !sets.is_empty() || search.is_empty() {
        ui.add_space(6.0);
        theme::title(ui, SETS);
        sets.into_iter().for_each(|c| chain(app, ui, e, c));
        if search.is_empty() && ui.button("New set of commands").clicked() {
            let mut keys = app.prefs.keys.clone();
            keys.add_chain(Vec::new());
            app.set_keys(keys);
        }
    }
    for section in others {
        show(app, ui, e, section);
        if section.0 != "Layer" {
            continue;
        }
        let presets: Vec<_> = app.prefs.layers.list.iter().map(|p| Cmd::Preset(p.id)).collect();
        for cmd in presets {
            let label = app.label(cmd);
            if found(ui, cmd, &label) {
                row(ui, &label, |ui| e.keys.show(app, ui, cmd));
            }
        }
    }
    if !app.film.on {
        film.iter().for_each(|s| show(app, ui, e, s));
    }
}

const SETS: &str = "Several commands on one key";

/// One set of commands: its name and keys, and below them the steps.
fn chain(app: &mut App, ui: &mut Ui, e: &mut Editor, mut c: Chain) {
    let before = c.clone();
    let mut gone = false;
    ui.push_id(("chain", c.id), |ui| {
        ui.horizontal(|ui| {
            ui.set_height(22.0);
            let auto = app.chain_name(&Chain { name: String::new(), ..c.clone() });
            let hint = if auto.is_empty() { "Name, if you like".into() } else { auto };
            ui.add(egui::TextEdit::singleline(&mut c.name).desired_width(318.0).hint_text(hint));
            e.keys.show(app, ui, Cmd::Chain(c.id));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.add_space(10.0);
                gone = theme::icon_button(ui, Icon::Trash, 20.0, false, "Delete this set").clicked();
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_space(12.0);
            let n = c.steps.len();
            let mut change = None;
            for (i, id) in c.steps.iter().enumerate() {
                let name = Cmd::from_id(id).map_or(String::new(), |c| app.label(c));
                ui.menu_button(format!("{}  {name}", i + 1), |ui| {
                    for (text, to, ok) in [("Earlier", i.wrapping_sub(1), i > 0), ("Later", i + 1, i + 1 < n)] {
                        if ui.add_enabled(ok, egui::Button::new(text)).clicked() {
                            change = Some((i, Some(to)));
                            ui.close();
                        }
                    }
                    if ui.button("Remove").clicked() {
                        change = Some((i, None));
                        ui.close();
                    }
                });
            }
            match change {
                Some((i, Some(to))) => c.steps.swap(i, to),
                Some((i, None)) => drop(c.steps.remove(i)),
                None => {}
            }
            // With an id of its own it stays open while the row grows.
            let r = ui.button("Add a command");
            let menu = egui::Popup::menu(&r).id(ui.scope_id().with("add"));
            let menu = menu.close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            menu.show(|ui| c.steps.extend(choose(app, ui, &mut e.find).map(Cmd::id)));
            if r.clicked() {
                e.find.clear();
            }
        });
        ui.add_space(6.0);
    });
    if gone || c != before {
        let mut keys = app.prefs.keys.clone();
        if gone {
            keys.remove_chain(c.id);
        } else if let Some(old) = keys.chains.iter_mut().find(|o| o.id == c.id) {
            *old = c;
        }
        app.set_keys(keys);
    }
}

/// A list of all commands with a field to search it.
fn choose(app: &App, ui: &mut Ui, find: &mut String) -> Option<Cmd> {
    ui.set_width(300.0);
    let field = egui::TextEdit::singleline(find).hint_text("Search").margin(vec2(6.0, 4.0));
    let field = ui.add(field.desired_width(f32::INFINITY));
    let search = find.trim().to_lowercase();
    // Enter takes the first one, and one can type on.
    let enter = field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) && !search.is_empty();
    if !field.has_focus() {
        field.request_focus();
    }
    let own = app.prefs.layers.list.iter().map(|p| Cmd::Preset(p.id));
    let all = TABLE.iter().flat_map(|(_, list)| list.iter().map(|e| e.0)).chain(own).filter(|c| c.can_chain());
    let mut fits: Vec<(usize, Cmd, String)> = all
        .filter_map(|c| {
            let label = app.label(c);
            Some((label.to_lowercase().find(&search)?, c, label))
        })
        .collect();
    // Those that begin with it come first.
    fits.sort_by_key(|f| f.0 > 0);
    let mut chosen = fits.first().filter(|_| enter).map(|f| f.1);
    egui::ScrollArea::vertical().max_height(260.0).min_scrolled_height(260.0).auto_shrink([false, true]).show(
        ui,
        |ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            for (_, cmd, label) in fits {
                if ui.button(label).clicked() {
                    chosen = Some(cmd);
                }
            }
        },
    );
    if chosen.is_some() {
        find.clear();
    }
    chosen
}

fn mouse(app: &mut App, ui: &mut Ui) {
    let ctx = ui.ctx().clone();
    ui.checkbox(&mut app.prefs.pen_pressure, "Use pen pressure");
    ui.checkbox(
        &mut app.prefs.keys.hand.wheel_resizes,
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
    let wheel = if app.prefs.keys.hand.wheel_resizes { "Ctrl + wheel" } else { "Wheel" };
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

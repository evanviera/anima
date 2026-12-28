//! The window for looking up and changing keys, and for keeping sets of them.

use crate::app::App;
use crate::commands::{Cmd, HELD, TABLE};
use crate::keys::{self, Chain, Go, KeyPrefs, Keymap, Layout, HELD_KEYS};
use crate::theme::{self, Icon};
use egui::{pos2, vec2, Align, Key, KeyboardShortcut, Modifiers, RichText, ScrollArea, Ui};
use std::sync::Arc;

#[derive(Default)]
pub struct Editor {
    search: String,
    /// Look for the commands of this key instead.
    key: Option<KeyboardShortcut>,
    /// The next key that is pressed is the one to look for.
    asking: bool,
    keys: Catcher,
    mouse: bool,
    part: Part,
    /// The search field had the keyboard once.
    focused: bool,
    /// Where one looks for a command to add to a set.
    find: String,
    /// The new name of the set in use, while it is typed.
    rename: Option<String>,
    /// The layout as it comes, to compare with.
    plain: Option<(Layout, Arc<Keymap>)>,
}

/// What the list shows.
#[derive(Default, Clone, Copy, PartialEq)]
enum Part {
    #[default]
    All,
    Changed,
    Chains,
    Section(&'static str),
}

/// The keys in use and the other sets, to go back to.
type Saved = (KeyPrefs, Vec<KeyPrefs>);

/// Takes the next key that is pressed for a command.
#[derive(Default)]
pub struct Catcher {
    waiting: Option<Cmd>,
    note: String,
    before: Option<Saved>,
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

    /// Changes the keys in a way that can be undone.
    fn change(&mut self, app: &mut App, f: impl FnOnce(&mut App) -> String) {
        self.before = Some((app.prefs.keys.clone(), app.prefs.key_sets.clone()));
        let plain = app.prefs.keys.name.is_empty();
        self.note = f(app);
        if plain && !app.prefs.keys.name.is_empty() && !self.note.contains(&app.prefs.keys.name) {
            self.note += &format!(". Your changes are kept as “{}”", app.prefs.keys.name);
        }
    }

    fn add(&mut self, app: &mut App, cmd: Cmd, k: KeyboardShortcut) {
        self.change(app, |app| {
            let mut prefs = app.prefs.keys.clone();
            let mut list = Keymap::new(&prefs).of(cmd).to_vec();
            if !list.contains(&k) {
                list.push(k);
            }
            let shown = keys::shown(&k, &app.files.ctx);
            let taken = prefs.assign(cmd, list);
            app.set_keys(prefs);
            match taken {
                Some(other) => format!("{shown} was “{}” until now", app.label(other)),
                None => format!("{shown} is “{}” now", app.label(cmd)),
            }
        });
    }

    /// The keys of a command, to take away, and a button to add one.
    pub fn show(&mut self, app: &mut App, ui: &mut Ui, cmd: Cmd) {
        let map = Keymap::get(ui.ctx());
        for k in map.of(cmd) {
            let text = RichText::new(format!("{}  ×", keys::shown(k, ui.ctx()))).size(11.5).color(theme::ACCENT);
            if ui.button(text).on_hover_text("Click to take this key away").clicked() {
                self.change(app, |app| {
                    let mut prefs = app.prefs.keys.clone();
                    prefs.assign(cmd, map.of(cmd).iter().filter(|o| *o != k).copied().collect());
                    app.set_keys(prefs);
                    format!("Took {} from “{}”", keys::shown(k, ui.ctx()), app.label(cmd))
                });
            }
        }
        if self.waiting == Some(cmd) {
            let text = RichText::new("Press a key…").color(egui::Color32::BLACK);
            if ui.add(egui::Button::new(text).fill(theme::ACCENT)).clicked() {
                self.waiting = None;
            }
            ui.weak("Esc to cancel");
        } else if ui.button("+").on_hover_text("Add a key").clicked() {
            (self.waiting, self.note, self.before) = (Some(cmd), String::new(), None);
        }
    }

    /// What the last change did, and a way back.
    pub fn note(&mut self, app: &mut App, ui: &mut Ui) {
        if self.note.is_empty() {
            return;
        }
        ui.label(RichText::new(&self.note).color(theme::ACCENT));
        if self.before.is_some() && ui.button("Undo").clicked() {
            if let Some((keys, sets)) = self.before.take() {
                app.prefs.key_sets = sets;
                app.set_keys(keys);
            }
            self.note.clear();
        }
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
    ui.set_width(860.0);
    e.keys.catch(app, ui);
    if e.asking {
        if let Some(k) = caught(ui) {
            (e.asking, e.search) = (false, String::new());
            e.key = Some(k).filter(|k| k.logical_key != Key::Escape);
        }
    }
    ui.horizontal(|ui| {
        ui.heading("Keyboard, mouse and pen");
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            ui.selectable_value(&mut e.mouse, true, "Mouse and pen");
            ui.selectable_value(&mut e.mouse, false, "Keys");
        });
    });
    ui.add_space(4.0);
    presets(app, ui, e);
    ui.separator();
    if e.mouse {
        ScrollArea::vertical().max_height(470.0).auto_shrink([false, false]).show(ui, |ui| mouse(app, ui, e));
    } else {
        search(ui, e);
        ui.allocate_ui_with_layout(vec2(860.0, 430.0), egui::Layout::left_to_right(Align::Min), |ui| {
            ui.vertical(|ui| {
                ui.set_width(150.0);
                let left = egui::Layout::top_down_justified(Align::Min);
                ui.with_layout(left, |ui| parts(app, ui, e));
            });
            ui.vertical(|ui| {
                let list = ScrollArea::vertical().id_salt("list").max_height(430.0).auto_shrink([false, false]);
                list.show(ui, |ui| commands(app, ui, e));
            });
        });
    }
    ui.add_space(4.0);
    let mut close = false;
    ui.horizontal(|ui| {
        close = ui.button("Close").clicked();
        e.keys.note(app, ui);
    });
    close
}

/// Which set of keys is in use, and what one can do with it.
fn presets(app: &mut App, ui: &mut Ui, e: &mut Editor) {
    let own = !app.prefs.keys.name.is_empty();
    ui.horizontal(|ui| {
        ui.label("Preset");
        if let Some(name) = &mut e.rename {
            let r = ui.add(egui::TextEdit::singleline(name).desired_width(220.0));
            if r.lost_focus() {
                let name = e.rename.take().unwrap_or_default();
                if !ui.input(|i| i.key_pressed(Key::Escape)) && !name.trim().is_empty() {
                    // Its own old name may stay.
                    let old = std::mem::take(&mut app.prefs.keys.name);
                    app.prefs.keys.name = app.prefs.free_key_name(&name);
                    e.keys.note = format!("“{old}” is called “{}” now", app.prefs.keys.name);
                    e.keys.before = None;
                }
            } else {
                r.request_focus();
            }
        } else {
            let mut to = None;
            egui::ComboBox::from_id_salt("key-presets")
                .width(220.0)
                .height(420.0)
                .selected_text(app.prefs.keys.title())
                .show_ui(ui, |ui| {
                    for l in Layout::ALL {
                        if ui.selectable_label(!own && app.prefs.keys.layout == l, l.label()).clicked() {
                            to = Some(KeyPrefs::of(l));
                        }
                    }
                    let mut sets: Vec<&KeyPrefs> = app.prefs.key_sets.iter().collect();
                    sets.extend(own.then_some(&app.prefs.keys));
                    sets.sort_by_key(|s| s.name.to_lowercase());
                    if !sets.is_empty() {
                        ui.separator();
                        ui.weak("Your own");
                    }
                    for s in sets {
                        if ui.selectable_label(s.name == app.prefs.keys.name, &s.name).clicked() {
                            to = Some(s.clone());
                        }
                    }
                });
            if let Some(to) = to {
                app.switch_keys(to);
                (e.keys.note, e.keys.before) = (format!("Now in use: {}", app.prefs.keys.title()), None);
            }
        }
        if own && ui.button("Rename").clicked() {
            e.rename = Some(app.prefs.keys.name.clone());
        }
        if ui.button("Duplicate").on_hover_text("Makes a copy to change, and keeps this one as it is").clicked() {
            e.keys.change(app, |app| {
                let name = app.prefs.free_key_name(&format!("{} copy", app.prefs.keys.title()));
                app.switch_keys(KeyPrefs { name, ..app.prefs.keys.clone() });
                format!("Now in use: {}", app.prefs.keys.title())
            });
        }
        if own && ui.button("Delete").clicked() {
            e.keys.change(app, |app| {
                let name = std::mem::take(&mut app.prefs.keys.name);
                app.switch_keys(KeyPrefs::of(app.prefs.keys.layout));
                format!("Deleted “{name}”")
            });
        }
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let tip = "Saves these keys as a file for another computer or for other people";
            if ui.button("Export…").on_hover_text(tip).clicked() {
                app.export_keys();
            }
            let tip = "Reads keys that Anima, TVPaint (.cfg), Storyboard Pro (.xml) or Blender (.py) has \
                       exported, as a preset of its own. You can also drop the file on the window.";
            if ui.button("Import…").on_hover_text(tip).clicked() {
                app.pick_keys();
            }
        });
    });
    ui.horizontal(|ui| {
        ui.set_height(20.0);
        if !own {
            ui.weak("Comes with Anima. When you change a key, the changes go into a preset of your own.");
            return;
        }
        let n = app.prefs.keys.changed.len();
        let changes = match n {
            0 => "No command has another key yet.".to_owned(),
            1 => "One command has other keys than there.".to_owned(),
            n => format!("{n} commands have other keys than there."),
        };
        ui.weak(format!("Your own, made from {}. {changes}", app.prefs.keys.layout.label()));
        if (n > 0 || app.prefs.keys.hand != Default::default()) && ui.small_button("Undo all changes").clicked() {
            e.keys.change(app, |app| {
                let mut keys = app.prefs.keys.clone();
                keys.reset();
                app.set_keys(keys);
                format!("Back to the keys of {}", app.prefs.keys.layout.label())
            });
        }
    });
}

fn search(ui: &mut Ui, e: &mut Editor) {
    ui.horizontal(|ui| {
        let hint = "Search for a command or a key";
        let field = egui::TextEdit::singleline(&mut e.search).hint_text(hint).desired_width(560.0);
        let r = ui.add(field);
        if !std::mem::replace(&mut e.focused, true) {
            r.request_focus();
        }
        if r.changed() {
            e.key = None;
        }
        let (text, on) = match e.key {
            _ if e.asking => ("Press a key…".into(), true),
            Some(k) => (format!("{}  ×", keys::shown(&k, ui.ctx())), true),
            None => ("Find by pressing a key".into(), false),
        };
        let tip = "Shows everything that a key does";
        if ui.add(egui::Button::new(text).selected(on)).on_hover_text(tip).clicked() {
            e.asking = !on;
            e.key = None;
        }
    });
    ui.add_space(4.0);
}

fn parts(app: &App, ui: &mut Ui, e: &mut Editor) {
    ui.spacing_mut().item_spacing.y = 1.0;
    let looking = e.key.is_some() || !e.search.trim().is_empty();
    let mut entry = |ui: &mut Ui, part: Part, name: &str| {
        let r = ui.add(egui::Button::selectable(!looking && e.part == part, name).truncate());
        if r.clicked() {
            (e.part, e.key) = (part, None);
            e.search.clear();
        }
    };
    ScrollArea::vertical().id_salt("parts").max_height(430.0).show(ui, |ui| {
        entry(ui, Part::All, "Everything");
        entry(ui, Part::Changed, "Changed by you");
        entry(ui, Part::Chains, "Several on one key");
        ui.add_space(6.0);
        for (section, list) in TABLE {
            let place = list[0].0.place();
            let name = if *section == HELD { "While held" } else { section };
            // First those of the mode one is in.
            if place != crate::commands::Place::Edit || app.film.on {
                entry(ui, Part::Section(section), name);
            }
        }
        for (section, _) in TABLE.iter().filter(|t| t.1[0].0.place() == crate::commands::Place::Edit && !app.film.on) {
            entry(ui, Part::Section(section), section);
        }
    });
}

/// Name of a command on the left and what `f` adds on the right.
fn row(ui: &mut Ui, label: &str, changed: bool, f: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.set_height(22.0);
        ui.allocate_ui_with_layout(vec2(340.0, 20.0), egui::Layout::left_to_right(Align::Center), |ui| {
            ui.set_min_width(340.0);
            let at = pos2(ui.min_rect().left() + 4.0, ui.min_rect().center().y);
            ui.add_space(12.0);
            if changed {
                ui.painter().circle_filled(at, 2.5, theme::ACCENT);
            }
            ui.add(egui::Label::new(label).truncate());
        });
        f(ui);
    });
}

fn commands(app: &mut App, ui: &mut Ui, e: &mut Editor) {
    let map = Keymap::get(ui.ctx());
    let layout = app.prefs.keys.layout;
    if e.plain.as_ref().is_none_or(|p| p.0 != layout) {
        e.plain = Some((layout, Arc::new(Keymap::new(&KeyPrefs::of(layout)))));
    }
    let plain = e.plain.as_ref().unwrap().1.clone();
    let differs = |cmd: Cmd| map.of(cmd) != plain.of(cmd);
    let search = e.search.trim().to_lowercase();
    let (key, looking) = (e.key, e.key.is_some() || !search.is_empty());
    let ctx = ui.ctx().clone();
    let found = |cmd: Cmd, label: &str| match key {
        Some(k) => map.of(cmd).contains(&k),
        None => {
            let names = || map.of(cmd).iter().any(|k| keys::shown(k, &ctx).to_lowercase() == search);
            search.is_empty() || label.to_lowercase().contains(&search) || names()
        }
    };
    let part = if looking { Part::All } else { e.part };
    let mut any = false;
    let mut show = |app: &mut App, ui: &mut Ui, e: &mut Editor, title: &str, list: Vec<(Cmd, String)>| {
        if list.is_empty() {
            return;
        }
        any = true;
        ui.add_space(6.0);
        theme::title(ui, title);
        ui.spacing_mut().item_spacing.y = 2.0;
        for (cmd, label) in list {
            row(ui, &label, differs(cmd), |ui| {
                e.keys.show(app, ui, cmd);
                let fixed = !matches!(cmd, Cmd::Preset(_) | Cmd::Chain(_));
                if fixed && differs(cmd) {
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        ui.add_space(10.0);
                        let old: Vec<_> = plain.of(cmd).iter().map(|k| keys::shown(k, ui.ctx())).collect();
                        let old = if old.is_empty() { "no key".into() } else { old.join(", ") };
                        let tip = format!("{} has {old} here", layout.label());
                        if ui.small_button("Back").on_hover_text(tip).clicked() {
                            e.keys.change(app, |app| {
                                let mut keys = app.prefs.keys.clone();
                                let taken = keys.restore(cmd);
                                app.set_keys(keys);
                                let other = taken.map(|c| format!(", taken from “{}”", app.label(c)));
                                format!("“{}” is back to {old}{}", app.label(cmd), other.unwrap_or_default())
                            });
                        }
                    });
                }
            });
        }
    };
    if matches!(part, Part::All | Part::Chains) {
        let named = |app: &App, c: &Chain| {
            let steps = c.cmds().any(|s| app.label(s).to_lowercase().contains(&search));
            (steps && key.is_none()) || found(Cmd::Chain(c.id), &c.name)
        };
        let sets: Vec<Chain> = app.prefs.keys.chains.iter().filter(|c| named(app, c)).cloned().collect();
        if part == Part::Chains || (looking && !sets.is_empty()) {
            ui.add_space(6.0);
            theme::title(ui, SETS);
            sets.into_iter().for_each(|c| chain(app, ui, e, c));
        }
        if part == Part::Chains {
            if ui.button("New set of commands").clicked() {
                let mut keys = app.prefs.keys.clone();
                keys.add_chain(Vec::new());
                app.set_keys(keys);
            }
            return;
        }
    }
    let presets: Vec<Cmd> = app.prefs.layers.list.iter().map(|p| Cmd::Preset(p.id)).collect();
    // While editing, the keys for that come first.
    let mut table: Vec<_> = TABLE.iter().collect();
    table.sort_by_key(|t| app.film.on && t.1[0].0.place() != crate::commands::Place::Edit);
    for (section, list) in table {
        if !matches!(part, Part::All | Part::Changed) && part != Part::Section(section) {
            continue;
        }
        let own = presets.iter().filter(|_| *section == "Layer").map(|c| (*c, app.label(*c)));
        let all = list.iter().map(|(c, label, _)| (*c, (*label).to_owned())).chain(own);
        let fits = |(c, label): &(Cmd, String)| {
            *c != Cmd::Confirm && found(*c, label) && (part != Part::Changed || differs(*c))
        };
        let title = if *section == HELD { "While the key is held" } else { section };
        let rows = all.filter(fits).collect();
        show(app, ui, e, title, rows);
    }
    if !any {
        ui.add_space(12.0);
        ui.weak(match part {
            Part::Changed => "All keys are as they come with this preset.",
            _ if key.is_some() => "This key is free.",
            _ => "Nothing found.",
        });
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

fn mouse(app: &mut App, ui: &mut Ui, e: &mut Editor) {
    let ctx = ui.ctx().clone();
    ui.checkbox(&mut app.prefs.pen_pressure, "Use pen pressure");
    let mut hand = app.prefs.keys.hand;
    let wheel = "The mouse wheel changes the size of the brush (then Ctrl + wheel zooms)";
    ui.checkbox(&mut hand.wheel_resizes, keys::in_words(wheel));
    ui.add_space(8.0);
    theme::title(ui, "Drag with a key held, to get around with the pen");
    let grid = egui::Grid::new("held").num_columns(3).spacing([16.0, 5.0]).min_col_width(190.0);
    grid.show(ui, |ui| {
        ui.label("");
        ui.weak("Timelines, graph, compositor");
        ui.weak("Canvas");
        ui.end_row();
        for (i, m) in HELD_KEYS.into_iter().enumerate() {
            ui.label(RichText::new(format!("{} + drag", keys::held_name(m, &ctx))).size(11.5).color(theme::ACCENT));
            let choice = |ui: &mut Ui, side: &str, now: &mut Go, all: &[(Go, &'static str)]| {
                let name = all.iter().find(|g| g.0 == *now).map_or("", |g| g.1);
                egui::ComboBox::from_id_salt((side, i)).width(180.0).selected_text(name).show_ui(ui, |ui| {
                    for (go, name) in all {
                        ui.selectable_value(now, *go, *name);
                    }
                });
            };
            let lines = [(Go::Own, "Nothing special"), (Go::Pan, "Move around"), (Go::Zoom, "Zoom")];
            choice(ui, "lines", &mut hand.lines[i], &lines);
            let pick = if i == 0 { "Pick a colour" } else { "Nothing special" };
            let more = [(Go::Rotate, "Rotate the paper"), (Go::Size, "Size of the brush")];
            let canvas = [&[(Go::Own, pick), lines[1], lines[2]][..], &more].concat();
            choice(ui, "canvas", &mut hand.canvas[i], &canvas);
            ui.end_row();
        }
    });
    if hand != app.prefs.keys.hand {
        e.keys.change(app, |app| {
            app.set_keys(KeyPrefs { hand, ..app.prefs.keys.clone() });
            "Changed how you get around".into()
        });
    }
    ui.weak(keys::in_words("What Alt does to a drag, such as copying, still works: press it once the drag has begun."));
    let grid = |ui: &mut Ui, name: &str, rows: &[(String, &str)]| {
        ui.add_space(8.0);
        theme::title(ui, name);
        egui::Grid::new(name).num_columns(2).spacing([16.0, 4.0]).min_col_width(190.0).show(ui, |ui| {
            for (key, what) in rows.iter().filter(|r| !r.0.is_empty()) {
                ui.label(RichText::new(keys::in_words(key)).size(11.5).color(theme::ACCENT));
                ui.label(*what);
                ui.end_row();
            }
        });
    };
    // Those that have no key are left out.
    let hold = |cmd: Cmd, what: &str| match cmd.shortcut(&ctx) {
        k if k.is_empty() => String::new(),
        k => format!("Hold {k}, {what}"),
    };
    let wheel = if hand.wheel_resizes { "Ctrl + wheel" } else { "Wheel" };
    let map = Keymap::get(&ctx);
    let any = |c: Cmd| map.of(c).iter().map(|k| keys::shown(k, &ctx)).collect::<Vec<_>>().join(" or ");
    let (all, some) = (any(Cmd::FrameAll), any(Cmd::FrameSelected));
    grid(
        ui,
        "Everywhere",
        &[
            (all, "Show all of what is under the pointer"),
            (some, "Show only what is selected there"),
            ("Middle button".into(), "Move around"),
            ("Ends of a scroll bar".into(), "Zoom a timeline"),
        ],
    );
    grid(
        ui,
        "On the canvas",
        &[
            ("Right button".into(), "Erase with the current brush, line or shape"),
            ("Shift + click".into(), "Straight line from the end of the last stroke"),
            ("Alt + click".into(), "Pick a colour"),
            (wheel.into(), "Zoom"),
            ("Shift + wheel".into(), "Size of the brush"),
            (hold(Cmd::Pan, "drag"), "Pan"),
            (hold(Cmd::Zoom, "drag"), "Zoom"),
            (hold(Cmd::Rotate, "drag"), "Rotate the paper"),
            (hold(Cmd::Size, "drag"), "Size of the brush"),
            (hold(Cmd::Flip, "move the pen"), "Flip through the drawings"),
            (Cmd::NextAround.shortcut(&ctx), "Next colour around the canvas, with Shift the one before"),
            ("Shift, Alt with shapes".into(), "Square or circle, and from the middle"),
        ],
    );
    grid(
        ui,
        "In the timeline",
        &[
            ("Drag the lower handle or an edge".into(), "Hold a drawing longer or shorter, later ones move along"),
            ("Drag the upper handle".into(), "Begin a drawing earlier, over the ones before it"),
            ("Drag an edge, then Alt".into(), "Move only the cut"),
            ("Drag a drawing".into(), "Reorder it, or move it to another layer"),
            ("Drag a drawing, then Alt".into(), "Copy it there"),
            ("Ctrl + drag".into(), "Move the whole layer in time"),
            ("Shift + click".into(), "Select several drawings"),
            ("Ctrl + wheel".into(), "Zoom the timeline"),
        ],
    );
}

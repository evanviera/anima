//! Set-ups for new layers: the menu to choose one from, and the window to
//! make them.

use crate::app::App;
use crate::commands::{self, Cmd};
use crate::dialogs::Dialog;
use crate::groups;
use crate::shortcuts::Catcher;
use crate::theme::{self, Icon};
use anima_core::preset::{count_name, Kind, LayerPreset, Span};
use anima_core::{Behavior, BlendMode, Group};
use egui::{pos2, vec2, Rect, RichText, Sense, Stroke, Ui};
use serde::{Deserialize, Serialize};

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Presets {
    pub list: Vec<LayerPreset>,
    /// The one that every new layer is made with.
    pub usual: Option<u32>,
}

impl Default for Presets {
    fn default() -> Self {
        Presets { list: LayerPreset::usual(), usual: None }
    }
}

impl Presets {
    pub fn get(&self, id: u32) -> Option<&LayerPreset> {
        self.list.iter().find(|p| p.id == id)
    }

    /// Adds one and returns where it is.
    fn add(&mut self, p: LayerPreset) -> usize {
        let id = self.list.iter().map(|p| p.id).max().unwrap_or(0) + 1;
        self.list.push(LayerPreset { id, ..p });
        self.list.len() - 1
    }
}

/// What it is called in lists, where a number means nothing yet.
pub fn title(p: &LayerPreset) -> String {
    match count_name(&p.name, |_| false) {
        n if n.is_empty() => "Layer".into(),
        n => n,
    }
}

impl App {
    pub fn new_from_preset(&mut self, id: u32) {
        let Some(p) = self.prefs.layers.get(id).cloned() else { return };
        let list = self.picked();
        if p.kind == Kind::Colors && list.iter().all(|i| self.shot().layers[*i].coloring.is_some()) {
            return self.toast("Choose the layer with the lines first");
        }
        let lines: Vec<u64> =
            list.iter().map(|i| &self.shot().layers[*i]).filter(|l| l.coloring.is_none()).map(|l| l.id).collect();
        self.edit("New layer", |doc, c| {
            let group = p.group.as_ref().map(|name| match doc.groups.iter().find(|g| g.name == *name) {
                Some(g) => g.id,
                None => {
                    let g = Group::new(name.clone(), p.tag);
                    let id = g.id;
                    doc.groups.push(g);
                    id
                }
            });
            let shot = doc.shot_mut(c.shot);
            // Next to all of the lines, if there are several.
            let next_to = match p.kind {
                Kind::Colors => {
                    let roots = shot.roots(&list);
                    *if p.below { roots.first() } else { roots.last() }.expect("the current one")
                }
                _ => c.layer,
            };
            c.layer = shot.insert_preset(next_to, &p, group, c.frame);
            if let Some(c) = &mut shot.layer_mut(c.layer).coloring {
                c.lines = lines;
            }
        });
        self.timeline.reveal_layer = true;
    }

    /// Keeps the settings of the current layer for later ones.
    pub fn save_preset(&mut self) {
        let layer = self.cursor.layer;
        let group = groups::of(&self.project, self.cursor.shot, layer).filter(|g| g.2).map(|g| g.0);
        let new = LayerPreset::of(self.shot(), layer, group);
        let at = self.prefs.layers.add(new);
        self.dialog = Some(Dialog::Presets(Editor::new(at)));
    }

    fn remove_preset(&mut self, at: usize) {
        let gone = self.prefs.layers.list.remove(at);
        if self.prefs.layers.usual == Some(gone.id) {
            self.prefs.layers.usual = None;
        }
        // Its number may be given to another one.
        let id = Cmd::Preset(gone.id).id();
        let mut keys = self.prefs.keys.clone();
        keys.changed.remove(&id);
        keys.chains.iter_mut().for_each(|c| c.steps.retain(|s| *s != id));
        self.set_keys(keys);
    }
}

/// The presets, to make a layer with one of them.
pub fn menu(app: &mut App, ui: &mut Ui) {
    let keys = crate::keys::Keymap::get(ui.ctx());
    for p in app.prefs.layers.list.clone() {
        let cmd = Cmd::Preset(p.id);
        let key = keys.of(cmd).first().map_or(String::new(), |k| crate::keys::shown(k, ui.ctx()));
        let r = ui.add(egui::Button::new(format!("       {}", title(&p))).shortcut_text(key));
        ui.painter().circle_filled(r.rect.left_center() + vec2(13.0, 0.0), 5.0, groups::color(p.tag));
        if r.clicked() {
            ui.close();
            app.run(cmd, ui.ctx());
        }
    }
    if !app.prefs.layers.list.is_empty() {
        ui.separator();
    }
    commands::item(app, ui, Cmd::SavePreset);
    commands::item(app, ui, Cmd::LayerPresets);
}

pub struct Editor {
    at: usize,
    keys: Catcher,
    /// Put the keyboard into the name.
    focus: bool,
}

impl Editor {
    pub fn new(at: usize) -> Editor {
        Editor { at, keys: Catcher::default(), focus: true }
    }
}

/// True to close the window.
pub fn show(ui: &mut Ui, e: &mut Editor, app: &mut App) -> bool {
    e.keys.catch(app, ui);
    ui.set_width(680.0);
    ui.heading("Layer presets");
    ui.weak("New layers that arrive with their name, colour label and settings.");
    ui.add_space(4.0);
    ui.allocate_ui_with_layout(vec2(680.0, 380.0), egui::Layout::left_to_right(egui::Align::Min), |ui| {
        ui.allocate_ui(vec2(190.0, 380.0), |ui| ui.vertical(|ui| list(ui, e, app)));
        ui.separator();
        ui.vertical(|ui| {
            ui.set_min_size(vec2(465.0, 380.0));
            match app.prefs.layers.list.get(e.at).cloned() {
                Some(p) => fields(ui, e, app, p),
                None => {
                    ui.weak("Add a preset, or right-click a layer and save it as one.");
                }
            }
        });
    });
    let mut close = false;
    ui.horizontal(|ui| {
        close = ui.button("Close").clicked();
        e.keys.note(app, ui);
    });
    close
}

fn list(ui: &mut Ui, e: &mut Editor, app: &mut App) {
    ui.set_width(190.0);
    let presets = &app.prefs.layers;
    let mut chosen = None;
    egui::ScrollArea::vertical().max_height(340.0).min_scrolled_height(340.0).auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (i, p) in presets.list.iter().enumerate() {
            let usual = RichText::new(if presets.usual == Some(p.id) { "always" } else { "" }).size(10.5);
            let button = egui::Button::selectable(e.at == i, format!("      {}", title(p))).truncate();
            let r = ui.add_sized([ui.available_width(), 22.0], button.right_text(usual.color(theme::DIM)));
            ui.painter().circle_filled(r.rect.left_center() + vec2(13.0, 0.0), 5.0, groups::color(p.tag));
            if r.clicked() {
                chosen = Some(i);
            }
        }
    });
    if let Some(i) = chosen {
        (e.at, e.focus) = (i, false);
    }
    let len = presets.list.len();
    ui.horizontal(|ui| {
        if theme::icon_button(ui, Icon::Plus, 21.0, false, "New preset").clicked() {
            (e.at, e.focus) = (app.prefs.layers.add(LayerPreset { name: "New #".into(), ..Default::default() }), true);
        }
        if ui.add_enabled(e.at < len, egui::Button::new("Copy")).on_hover_text("Another one like this").clicked() {
            let p = app.prefs.layers.list[e.at].clone();
            (e.at, e.focus) = (app.prefs.layers.add(p), true);
        }
        if ui.add_enabled(e.at > 0 && e.at < len, egui::Button::new("Up")).clicked() {
            app.prefs.layers.list.swap(e.at, e.at - 1);
            e.at -= 1;
        }
        if ui.add_enabled(e.at + 1 < len, egui::Button::new("Down")).clicked() {
            app.prefs.layers.list.swap(e.at, e.at + 1);
            e.at += 1;
        }
        if e.at < len && theme::icon_button(ui, Icon::Trash, 21.0, false, "Delete this preset").clicked() {
            app.remove_preset(e.at);
            e.at = e.at.min(app.prefs.layers.list.len().saturating_sub(1));
        }
    });
}

fn fields(ui: &mut Ui, e: &mut Editor, app: &mut App, mut p: LayerPreset) {
    let row = |ui: &mut Ui, name: &str, f: &mut dyn FnMut(&mut Ui)| {
        ui.horizontal(|ui| {
            ui.allocate_ui_with_layout(vec2(100.0, 22.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.set_min_width(100.0);
                ui.label(RichText::new(name).color(theme::DIM));
            });
            f(ui);
        });
    };
    row(ui, "Name", &mut |ui| {
        let r = ui.add(egui::TextEdit::singleline(&mut p.name).desired_width(180.0).hint_text("Layer #"));
        if std::mem::take(&mut e.focus) {
            r.request_focus();
            theme::select_all(ui.ctx(), r.id, p.name.chars().count());
        }
        let first = count_name(&p.name, |_| false);
        let next = count_name(&p.name, |n| n == first);
        let shown = if first.is_empty() { "Layer 1, Layer 2".into() } else { format!("{first}, {next}") };
        ui.add(egui::Label::new(RichText::new(shown).color(theme::DIM)).truncate()).on_hover_text(
            "# counts up, and ## does so with two digits. Without it, a number comes only if the name is taken.",
        );
    });
    row(ui, "What it is for", &mut |ui| {
        let before = p.kind;
        egui::ComboBox::from_id_salt("kind").width(180.0).selected_text(p.kind.label()).show_ui(ui, |ui| {
            for k in Kind::ALL {
                ui.selectable_value(&mut p.kind, k, k.label());
            }
        });
        if p.kind != before {
            p.below = p.kind == Kind::Colors;
            p.blend = match p.blend {
                BlendMode::Normal if p.kind == Kind::Folder => BlendMode::PassThrough,
                BlendMode::PassThrough => BlendMode::Normal,
                b => b,
            };
        }
    });
    row(ui, "Where", &mut |ui| {
        ui.radio_value(&mut p.below, false, "Above the current layer");
        ui.radio_value(&mut p.below, true, "Below it");
    });
    if p.kind == Kind::Drawings {
        row(ui, "First drawing", &mut |ui| {
            egui::ComboBox::from_id_salt("span").width(180.0).selected_text(p.span.label()).show_ui(ui, |ui| {
                for s in Span::ALL {
                    ui.selectable_value(&mut p.span, s, s.label());
                }
            });
        });
        for (name, b) in [("Before it", &mut p.pre), ("After the last", &mut p.post)] {
            row(ui, name, &mut |ui| {
                egui::ComboBox::from_id_salt(name).width(180.0).selected_text(b.label()).show_ui(ui, |ui| {
                    for v in Behavior::ALL {
                        ui.selectable_value(b, v, v.label());
                    }
                });
            });
        }
    }
    row(ui, "Blend mode", &mut |ui| {
        egui::ComboBox::from_id_salt("blend").width(180.0).height(400.0).selected_text(p.blend.label()).show_ui(
            ui,
            |ui| {
                for b in BlendMode::ALL.into_iter().filter(|b| *b != BlendMode::PassThrough || p.kind == Kind::Folder) {
                    ui.selectable_value(&mut p.blend, b, b.label());
                }
            },
        );
        let mut shown = (p.opacity * 100.0).round();
        let field = egui::DragValue::new(&mut shown).range(0.0..=100.0).suffix("%").max_decimals(0).speed(0.6);
        if ui.add(field).on_hover_text("Opacity").changed() {
            p.opacity = shown / 100.0;
        }
    });
    row(ui, "Group", &mut |ui| {
        let shown = p.group.clone().unwrap_or("None".into());
        egui::ComboBox::from_id_salt("group").width(180.0).selected_text(shown).show_ui(ui, |ui| {
            ui.selectable_value(&mut p.group, None, "None");
            let mut names: Vec<String> = app.project.groups.iter().map(|g| g.name.clone()).collect();
            names.extend(p.group.clone().filter(|g| !names.contains(g)));
            for n in names {
                ui.selectable_value(&mut p.group, Some(n.clone()), n);
            }
        });
    });
    row(ui, "Colour label", &mut |ui| {
        ui.spacing_mut().item_spacing.x = 3.0;
        for (i, (name, color)) in theme::TAG_NAMES.iter().zip(theme::TAGS).enumerate() {
            let (rect, r) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::click());
            let r = r.on_hover_text(*name);
            ui.painter().circle_filled(rect.center(), 6.0, color);
            if p.tag as usize == i {
                ui.painter().circle_stroke(rect.center(), 9.0, Stroke::new(1.5, theme::TEXT));
            }
            if r.clicked() {
                p.tag = i as u8;
            }
        }
    });
    row(ui, "", &mut |ui| {
        ui.checkbox(&mut p.clip, "Clip to the layer below");
        ui.checkbox(&mut p.light_table, "On the light table");
    });
    row(ui, "Key", &mut |ui| e.keys.show(app, ui, Cmd::Preset(p.id)));
    let (y, x) = (ui.cursor().top() + 3.0, ui.max_rect().x_range());
    ui.painter().line_segment([pos2(x.min, y), pos2(x.max, y)], Stroke::new(1.0, theme::LINE));
    ui.add_space(6.0);
    let mut usual = app.prefs.layers.usual == Some(p.id);
    let r = ui.checkbox(&mut usual, "Every new layer is made like this");
    if r.on_hover_text(format!("{} uses this preset", Cmd::NewLayer.tip(ui.ctx()))).changed() {
        app.prefs.layers.usual = usual.then_some(p.id);
    }
    if let Some(old) = app.prefs.layers.list.get_mut(e.at).filter(|o| o.id == p.id) {
        *old = p;
    }
}

/// Small triangle that hints at the presets behind a button.
pub fn hint(ui: &Ui, r: Rect) {
    let at = r.right_bottom() - vec2(2.0, 2.0);
    let points = vec![at, at - vec2(4.0, 0.0), at - vec2(0.0, 4.0)];
    ui.painter().add(egui::Shape::convex_polygon(points, theme::DIM, Stroke::NONE));
}

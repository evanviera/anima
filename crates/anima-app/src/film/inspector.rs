//! The settings of the selected clips, or of the film if there are none.

use super::scenes::choose_looks;
use super::{from_timecode, timecode, Do, Speed, Tool};
use crate::app::App;
use crate::commands::Cmd;
use crate::dialogs::{self, Outcome};
use crate::graph::ease_choices;
use crate::keyrows::diamond;
use crate::theme::{self, Icon};
use anima_core::camera::{untouched, Pose};
use anima_core::comp::Looks;
use anima_core::film::{fonts, Align, Cut, Linked, Source, Strip, Title};
use anima_core::keyed::Keyed;
use anima_core::sound::Sound;
use anima_core::BlendMode;
use egui::{vec2, Sense, Stroke, Ui, Vec2};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashSet;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

#[derive(Default)]
pub struct State {
    /// The text of the title is to be typed now.
    pub type_title: bool,
    /// A time that is being typed: which one, and the text.
    time: Option<(egui::Id, String)>,
    find_font: String,
    /// The film before clips were moved with a number, and the step that is.
    moving: Option<(u64, Arc<Cut>)>,
    /// What was shown last, and the field in it that somebody typed in.
    about: About,
    typing: Option<egui::Id>,
}

/// What the settings are about.
#[derive(Clone, Default, PartialEq, Hash)]
struct About {
    selected: Vec<u64>,
    joint: Option<u64>,
    /// The mixer, with a channel and an effect of it.
    mixer: Option<(Option<u64>, Option<u64>)>,
}

impl About {
    fn now(app: &App) -> About {
        let f = &app.film;
        let mixer = f.mixer.open.then_some((f.mixer.picked, f.mixer.effect));
        About { selected: f.selected.clone(), joint: f.joint, mixer }
    }

    /// A number for all of it.
    fn key(&self) -> u64 {
        let mut h = DefaultHasher::new();
        self.hash(&mut h);
        h.finish()
    }

    fn put_back(self, app: &mut App) {
        let f = &mut app.film;
        (f.selected, f.joint, f.mixer.open) = (self.selected, self.joint, self.mixer.is_some());
        if let Some(m) = self.mixer {
            (f.mixer.picked, f.mixer.effect) = m;
        }
    }

    /// Nothing of it is gone.
    fn is_there(&self, cut: &Cut) -> bool {
        let channel = |m: (Option<u64>, Option<u64>)| m.0.is_none_or(|id| cut.channel(id).is_some());
        self.selected.iter().chain(&self.joint).all(|id| cut.find(*id).is_some()) && self.mixer.is_none_or(channel)
    }
}

/// Settings for what is selected. What was typed there is for what it was typed
/// for, even if a click on something else is what ends it: then that is shown once
/// more.
fn with_typed(app: &mut App, ui: &mut Ui, show: impl FnOnce(&mut App, &mut Ui)) {
    let now = About::now(app);
    let last = std::mem::replace(&mut app.film.inspector.about, now.clone());
    let typing = app.film.inspector.typing.take();
    let typing = typing.filter(|_| last != now && last.is_there(&app.cut()));
    let Some(id) = typing else {
        ui.push_id(now.key(), |ui| show(app, ui));
        let area = ui.clip_rect();
        let ours = |id: &egui::Id| ui.ctx().read_response(*id).is_some_and(|r| area.contains(r.rect.center()));
        app.film.inspector.typing = ui.memory(|m| m.focused()).filter(ours);
        return;
    };
    ui.memory_mut(|m| m.surrender_focus(id));
    last.clone().put_back(app);
    let before = app.cut();
    ui.push_id(last.key(), |ui| show(app, ui));
    now.put_back(app);
    app.film_changed();
    // What the pointer has begun with goes on from there.
    let after = app.cut();
    if let Some(live) = &mut app.film.view.live {
        live.begin_with(&before, &after);
    }
    ui.ctx().request_repaint();
}

/// A number in percent, as it is shown without any decimals. One that is only
/// looked at stays as exact as it was.
pub(super) fn percent(ui: &mut Ui, v: &mut f32, range: std::ops::RangeInclusive<f32>) -> egui::Response {
    decimals(ui, v, |v| egui::DragValue::new(v).range(range).suffix(" %"), 0)
}

/// The same for any number that is shown with so many decimals.
fn decimals(
    ui: &mut Ui,
    v: &mut f32,
    field: impl FnOnce(&mut f32) -> egui::DragValue<'_>,
    decimals: usize,
) -> egui::Response {
    let was = *v;
    let mut r = ui.add(field(v).max_decimals(decimals).clamp_existing_to_range(false));
    let text = |v: f32| format!("{v:.decimals$}");
    if r.changed() && !r.dragged() && text(was) == text(*v) {
        *v = was;
        r.flags.remove(egui::response::Flags::CHANGED);
    }
    r
}

const LABEL: f32 = 74.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(10);
    egui::Panel::right("film-inspector")
        .resizable(true)
        .default_size(258.0)
        .size_range(220.0..=420.0)
        .frame(frame)
        .show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                with_typed(app, ui, |app, ui| {
                    if app.film.mixer.open {
                        return super::mixer::settings(app, ui);
                    }
                    let cut = app.cut();
                    let picked: HashSet<u64> = app.film.selected.iter().copied().collect();
                    let first = app.film.selected.first().and_then(|id| cut.strip(*id)).cloned();
                    // The one that was clicked first, then the others.
                    let others = cut.strips().map(|(_, s)| s).filter(|s| picked.contains(&s.id));
                    let others = others.filter(|s| first.as_ref().is_none_or(|f| f.id != s.id)).cloned();
                    let list: Vec<Arc<Strip>> = match picked.is_empty() {
                        true => Vec::new(),
                        false => first.iter().cloned().chain(others).collect(),
                    };
                    match app.film.joint.and_then(|id| cut.strip(id)) {
                        _ if !list.is_empty() => clips(app, ui, &list),
                        Some(s) => joint(app, ui, &s.clone()),
                        None => film(app, ui),
                    }
                });
            });
        });
}

fn row<R>(ui: &mut Ui, label: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(vec2(LABEL, 22.0), Sense::hover());
        let font = egui::FontId::proportional(12.0);
        ui.painter().text(r.left_center(), egui::Align2::LEFT_CENTER, label, font, theme::DIM);
        add(ui)
    })
    .inner
}

/// A time that can be typed, or dragged like other numbers.
fn time_field(app: &mut App, ui: &mut Ui, key: &str, value: u32, tip: &str) -> Option<u32> {
    let fps = app.project.fps;
    let id = ui.scope_id().with(key);
    let (r, b) = ui.allocate_exact_size(vec2(72.0, 22.0), Sense::click_and_drag());
    let mut out = None;
    if let Some((_, mut text)) = app.film.inspector.time.take_if(|t| t.0 == id) {
        let edit = ui.put(r, egui::TextEdit::singleline(&mut text).id(id.with("edit")));
        if edit.lost_focus() {
            let escaped = ui.input(|i| i.key_pressed(egui::Key::Escape));
            out = from_timecode(&text, fps).filter(|v| !escaped && *v != value);
        } else if edit.has_focus() {
            app.film.inspector.time = Some((id, text));
        }
        return out;
    }
    let fill = if b.hovered() { theme::HOVER } else { theme::RAISED };
    ui.painter().rect_filled(r, 4.0, fill);
    let font = egui::FontId::proportional(12.5);
    ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, timecode(value, fps), font, theme::TEXT);
    if b.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if b.drag_started() {
        ui.data_mut(|d| d.insert_temp(b.id, value as f32));
        app.film.view.drags += 1;
    }
    if b.dragged() {
        let v = ui.data(|d| d.get_temp::<f32>(b.id)).unwrap_or(value as f32) + b.drag_delta().x * 0.3;
        ui.data_mut(|d| d.insert_temp(b.id, v));
        out = Some(v.max(0.0).round() as u32).filter(|v| *v != value);
    }
    if b.clicked() {
        let text = timecode(value, fps);
        theme::select_all(ui.ctx(), id.with("edit"), text.len());
        ui.ctx().memory_mut(|m| m.request_focus(id.with("edit")));
        app.film.inspector.time = Some((id, text));
    }
    b.on_hover_text(format!("{tip}. {value} frames"));
    out
}

/// The diamond for keys of a value. True if it was clicked.
fn key_button(ui: &mut Ui, on: bool, keyed: bool) -> bool {
    let (r, b) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
    let color = if on || b.hovered() { theme::ACCENT } else { theme::DIM };
    let fill = if on { theme::ACCENT } else { egui::Color32::TRANSPARENT };
    let line = Stroke::new(if keyed { 1.6 } else { 1.0 }, color);
    diamond(ui.painter(), r.center(), 4.5, fill, line);
    b.on_hover_text("Key at the playhead: with two of them the value changes in between").clicked()
}

impl App {
    /// Changes all selected clips.
    fn edit_selected(&mut self, label: &str, key: u64, f: impl Fn(&mut Strip)) {
        let ids = self.film.selected.clone();
        self.edit_strips(label, key, &ids, f);
    }

    /// Moves the selected clips so that one of them begins at a frame. While that is
    /// dragged, every step begins with the film as it was, so that they do not wipe
    /// out what they only pass by.
    fn move_to(&mut self, s: &Strip, frame: u32) {
        let (key, ids) = (self.field_key(1), self.film.selected.clone());
        let was = self.film.inspector.moving.take().filter(|m| m.0 == key && self.history.is_open(key));
        let was = was.map_or_else(|| self.cut(), |m| m.1);
        let start = was.strip(s.id).map_or(s.start, |s| s.start);
        self.try_cut("Move", key, |_, c| {
            *c = (*was).clone();
            c.shift(&ids, frame as i64 - start as i64, (0, 0), false);
        });
        self.film.inspector.moving = Some((key, was));
    }

    /// One key per field and selection, so that dragging a number is one step.
    fn field_key(&self, field: u64) -> u64 {
        let first = self.film.selected.first().copied().unwrap_or(0);
        0x63_0000_0000 ^ first.rotate_left(17) ^ (field << 56) ^ self.film.view.drags
    }
}

/// A number with keys, in percent. `of` finds it in a clip. The first of `max` is
/// what the slider goes to, and the other one what can be typed.
fn keyed_percent(
    app: &mut App,
    ui: &mut Ui,
    label: &str,
    field: u64,
    max: [f32; 2],
    s: &Strip,
    of: impl Fn(&mut Strip) -> &mut Keyed<f32>,
) {
    let mut copy = s.clone();
    let k = of(&mut copy).clone();
    let head = app.film.frame as i64;
    let at = |s: &Strip| (head - s.start as i64).clamp(0, s.len as i64 - 1) as i32;
    let n = at(s);
    row(ui, label, |ui| {
        let mut v = k.at(n) * 100.0;
        let slider = egui::Slider::new(&mut v, 0.0..=max[0] * 100.0).show_value(false).trailing_fill(true);
        let slider = slider.clamping(egui::SliderClamping::Never);
        ui.spacing_mut().slider_width = (ui.available_width() - 82.0).max(40.0);
        let a = ui.add(slider);
        let b = percent(ui, &mut v, 0.0..=max[1] * 100.0);
        if a.drag_started() || b.drag_started() {
            app.film.view.drags += 1;
        }
        if a.changed() || b.changed() {
            app.edit_selected(label, app.field_key(field), |s| {
                let n = at(s);
                of(s).set(n, v / 100.0);
            });
        }
        let on = k.key_at(n).is_some();
        if key_button(ui, on, k.is_keyed()) {
            app.edit_selected("Key", 0, |s| {
                let n = at(s);
                let k = of(s);
                let v = k.at(n);
                match on {
                    true => _ = k.remove_key(n),
                    false => k.add_key(n, v),
                }
            });
        }
    });
    if let Some(key) = k.key_at(n) {
        row(ui, "", |ui| {
            let ease = key.ease;
            ui.menu_button(ease.label(), |ui| {
                if let Some(e) = ease_choices(ui, ease.into(), false) {
                    app.edit_selected("Easing", 0, |s| {
                        let n = at(s);
                        of(s).set_ease(n, e);
                    });
                    ui.close();
                }
            });
            let keys = k.keys();
            ui.weak(format!("key {} of {}", keys.iter().position(|o| o.frame == n).unwrap_or(0) + 1, keys.len()));
        });
    }
}

fn clips(app: &mut App, ui: &mut Ui, list: &[Arc<Strip>]) {
    let cut = app.cut();
    let picture = |s: &Arc<Strip>| cut.find(s.id).is_some_and(|f| f.0.video);
    let s = list.iter().find(|s| picture(s)).unwrap_or(&list[0]).clone();
    let video = picture(&s);
    let one = list.len() == 1;
    let locked = !cut.is_free(s.id);

    ui.horizontal(|ui| {
        let icon = match &s.source {
            Source::Shot(_) => Icon::Brush,
            Source::Sound(_) => Icon::Sound,
            Source::Title(_) => Icon::Text,
            _ => Icon::Final,
        };
        let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
        icon.paint(ui.painter(), r, theme::ACCENT);
        let title = s.title(&app.project).to_owned();
        let text = if one { title } else { format!("{} clips", list.len()) };
        ui.add(egui::Label::new(egui::RichText::new(text).size(14.0).strong()).truncate());
    });
    if locked {
        ui.weak("This track is locked");
        return;
    }
    ui.horizontal(|ui| {
        let mut on = s.on;
        if ui.checkbox(&mut on, "On").on_hover_text(Cmd::Film(Do::Enable).tip(ui.ctx())).changed() {
            app.edit_selected("Clip on / off", 0, |s| s.on = on);
        }
        if video && matches!(s.source, Source::Shot(_)) && ui.button("Draw on it").clicked() {
            app.draw_on(s.id, None);
        }
        if ui.button("Source").on_hover_text(Cmd::Film(Do::Match).tip(ui.ctx())).clicked() {
            app.open_source(s.source.clone(), s.source_frame(0).max(0) as u32);
        }
    });
    if let (true, Some(l)) = (one, s.source.scene()) {
        let e = l.extent();
        let text = match &s.source {
            Source::Part(p) => format!("A shot of the scene “{}”", p.scene.name),
            _ => format!("A scene of its own: {} x {}, {} pictures a second", e.size.0, e.size.1, e.fps),
        };
        ui.weak(text).on_hover_text(l.path.display().to_string());
        if let Some(why) = l.trouble() {
            ui.colored_label(theme::DANGER, format!("Not up to date: {why}"));
        }
        if matches!(&s.source, Source::Part(p) if p.is_gone()) {
            ui.colored_label(theme::DANGER, "It is not in the scene any more");
        }
        super::letters::about(app, ui, l);
        ui.horizontal(|ui| {
            let (text, d) = match &s.source {
                Source::Part(_) => ("One clip again", Do::Together),
                _ => ("Break up into shots", Do::BreakUp),
            };
            for (text, d) in [(text, d), ("Send…", Do::Tell)] {
                if video && ui.button(text).on_hover_text(Cmd::Film(d).tip(ui.ctx())).clicked() {
                    app.run(Cmd::Film(d), ui.ctx());
                }
            }
        });
    }

    let own = |s: &Arc<Strip>| if let Source::Shot(id) = s.source { Some(id) } else { None };
    if let Some(shots) = list.iter().map(own).collect::<Option<Vec<u64>>>() {
        belongs(app, ui, &shots);
    }

    if let (true, Source::Title(t)) = (one, &s.source) {
        title(app, ui, &s, t);
    }

    if one {
        section(ui, "Time");
        row(ui, "Starts at", |ui| {
            if let Some(v) = time_field(app, ui, "start", s.start, "Where it is in the film") {
                app.move_to(&s, v);
            }
        });
        row(ui, "Length", |ui| {
            if let Some(v) = time_field(app, ui, "length", s.len, "How long it is, to the next clip at most") {
                let by = v.max(1) as i64 - s.len as i64;
                app.try_cut("Trim", app.field_key(2), |p, c| {
                    c.trim(p, s.id, anima_core::film::Edge::End, by, Default::default());
                });
            }
            let what = if matches!(s.source, Source::Linked(_)) { "scene" } else { "shot" };
            if s.whole {
                let tip = format!("It gets longer and shorter with the {what}, until you trim it");
                ui.weak(format!("whole {what}")).on_hover_text(tip);
            } else if s.can_be_whole()
                && ui.small_button(format!("Whole {what}")).on_hover_text(Cmd::Film(Do::Whole).label()).clicked()
            {
                app.run(Cmd::Film(Do::Whole), ui.ctx());
            }
        });
    }
    row(ui, "Speed", |ui| {
        let text = if s.speed == 0.0 { "Still".into() } else { format!("{:.0} %", s.speed * 100.0) };
        if ui.button(text).on_hover_text(Cmd::Film(Do::Speed).tip(ui.ctx())).clicked() {
            app.run(Cmd::Film(Do::Speed), ui.ctx());
        }
        if video && ui.button("Freeze").on_hover_text(Cmd::Film(Do::Freeze).tip(ui.ctx())).clicked() {
            app.run(Cmd::Film(Do::Freeze), ui.ctx());
        }
        if ui.button("Reverse").clicked() {
            app.run(Cmd::Film(Do::Reverse), ui.ctx());
        }
    });
    for (i, name) in ["Fade in", "Fade out"].into_iter().enumerate() {
        row(ui, name, |ui| {
            let tip = "Drag the small square at the upper corner of the clip, or type it here";
            if let Some(v) = time_field(app, ui, name, s.fade[i], tip) {
                app.edit_selected(name, app.field_key(3 + i as u64), |s| s.fade[i] = v.min(s.len));
            }
            if s.fade[i] > 0 && ui.small_button("Off").clicked() {
                app.edit_selected(name, 0, |s| s.fade[i] = 0);
            }
        });
    }

    if video {
        section(ui, "Picture");
        row(ui, "Punch in", |ui| {
            let head = app.film.frame as i64;
            let at = |s: &Strip| (head - s.start as i64).clamp(0, s.len as i64 - 1) as i32;
            let mut zoom = s.view.at(at(&s)).zoom * 100.0;
            let r = percent(ui, &mut zoom, 5.0..=2000.0);
            if r.drag_started() {
                app.film.view.drags += 1;
            }
            if r.changed() {
                app.edit_selected("Punch in", app.field_key(5), |s| {
                    let n = at(s);
                    let pose = s.view.at(n);
                    s.view.set(n, Pose { zoom: zoom / 100.0, ..pose });
                });
            }
            let on = app.film.tool == Tool::Punch;
            if ui
                .selectable_label(on, "Draw frame")
                .on_hover_text(Cmd::Film(Do::Use(Tool::Punch)).tip(ui.ctx()))
                .clicked()
            {
                app.film.tool = if on { Tool::Select } else { Tool::Punch };
                if !s.contains(app.film.frame) {
                    app.go_to(s.start);
                }
            }
            if !untouched(&s.view) && ui.small_button("Reset").clicked() {
                app.edit_selected("Take the punch-in away", 0, |s| s.view = Default::default());
            }
        });
        keyed_percent(app, ui, "Opacity", 6, [1.0; 2], &s, |s| &mut s.opacity);
        row(ui, "Blend", |ui| {
            egui::ComboBox::from_id_salt("clip-blend").selected_text(s.blend.label()).height(420.0).show_ui(ui, |ui| {
                for m in BlendMode::ALL {
                    if ui.selectable_label(m == s.blend, m.label()).clicked() {
                        app.edit_selected("Blend mode", 0, |s| s.blend = m);
                    }
                }
            });
        });
        if s.can_be_whole() {
            row(ui, "Paper", |ui| {
                let mut paper = s.paper;
                let tip = "Off: where nothing is painted, the tracks below can be seen";
                if ui.checkbox(&mut paper, "With its paper").on_hover_text(tip).changed() {
                    app.edit_selected("Paper", 0, |s| s.paper = paper);
                }
            });
        }
        if s.can_be_whole() && app.can(Cmd::Film(Do::Looks)) {
            row(ui, "Looks", |ui| {
                if let Some(looks) = choose_looks(ui, "clip-looks", s.looks, cut.looks) {
                    app.edit_selected("Looks", 0, |s| s.looks = looks);
                }
            });
        }
    }

    let heard = list.iter().find(|s| app.has_sound(s)).cloned();
    if let Some(s) = heard {
        section(ui, "Sound");
        if cut.find(s.id).is_some_and(|f| f.0.video) {
            row(ui, "", |ui| {
                let mut on = !s.silent;
                if ui.checkbox(&mut on, "Heard").changed() {
                    app.edit_selected("Sound on / off", 0, |s| s.silent = !on);
                }
                if !s.silent && ui.small_button("Own clip").on_hover_text(Cmd::Film(Do::Detach).label()).clicked() {
                    app.run(Cmd::Film(Do::Detach), ui.ctx());
                }
            });
        }
        keyed_percent(app, ui, "Volume", 7, [2.0, Sound::MAX_VOLUME], &s, |s| &mut s.volume);
    }
}

/// For which scene our own shots were drawn.
fn belongs(app: &mut App, ui: &mut Ui, shots: &[u64]) {
    let p = app.project.clone();
    let mut scenes = p.scenes();
    if scenes.is_empty() {
        return;
    }
    scenes.sort_by_cached_key(|l| anima_core::export::natural_key(&l.name));
    let homes: Vec<Option<&Arc<Linked>>> =
        shots.iter().filter_map(|id| p.shot_by_id(*id)).map(|s| p.home_of(s)).collect();
    let id = |l: &Option<&Arc<Linked>>| l.map(|l| l.id);
    let same = homes.windows(2).all(|w| id(&w[0]) == id(&w[1]));
    let now = homes.first().copied().flatten();
    let name = |l: Option<&Arc<Linked>>| l.map_or("This film", |l| &l.name).to_owned();
    let mut new = None;
    row(ui, "Belongs to", |ui| {
        let text = if same { name(now) } else { "Several".into() };
        let combo = egui::ComboBox::from_id_salt("belongs").selected_text(text).width(150.0);
        combo.show_ui(ui, |ui| {
            for l in [None].into_iter().chain(scenes.into_iter().map(Some)) {
                let tip = match l {
                    Some(l) => format!("It is sent to “{}” with the cut, and becomes one of its shots", l.name),
                    None => "It stays here, and no scene gets it".into(),
                };
                let on = same && id(&l) == id(&now);
                if ui.selectable_label(on, name(l)).on_hover_text(tip).clicked() && !on {
                    new = Some(l);
                }
            }
        });
    });
    if let Some(home) = new {
        app.set_home(shots, home.map(|l| &**l));
    }
    let Some(l) = now.filter(|_| same && new.is_none()) else { return };
    super::letters::about(app, ui, l);
    if ui.button("Send…").on_hover_text(Cmd::Film(Do::Tell).tip(ui.ctx())).clicked() {
        app.run(Cmd::Film(Do::Tell), ui.ctx());
    }
}

pub(super) fn section(ui: &mut Ui, name: &str) {
    ui.add_space(6.0);
    ui.separator();
    theme::title(ui, name);
}

fn joint(app: &mut App, ui: &mut Ui, s: &Strip) {
    ui.label(egui::RichText::new("Dissolve").size(14.0).strong());
    row(ui, "Length", |ui| {
        if let Some(v) = time_field(app, ui, "dissolve", s.dissolve, "From one clip to the other") {
            let key = app.field_key(8);
            app.edit_strip("Dissolve", key, s.id, |s| s.dissolve = v.max(1));
        }
        if ui.button("Remove").clicked() {
            app.edit_strip("Remove dissolve", 0, s.id, |s| s.dissolve = 0);
            app.film.joint = None;
        }
    });
    ui.weak("Around the cut, half on each side. What the clips do not show any more is used for it, or else their first and last pictures stay.");
}

fn title(app: &mut App, ui: &mut Ui, s: &Strip, t: &Arc<Title>) {
    section(ui, "Title");
    let mut new = (**t).clone();
    let edit = egui::TextEdit::multiline(&mut new.text).desired_rows(2).desired_width(f32::INFINITY);
    let r = ui.add(edit.id_salt("title-text"));
    if std::mem::take(&mut app.film.inspector.type_title) {
        r.request_focus();
        theme::select_all(ui.ctx(), r.id, new.text.chars().count());
    }

    row(ui, "Font", |ui| {
        let known = fonts::known();
        let name = if new.font.is_empty() { "Built in" } else { &new.font };
        let combo =
            egui::ComboBox::from_id_salt("title-font").selected_text(name.to_owned()).width(130.0).height(360.0);
        combo.show_ui(ui, |ui| {
            let Some(all) = known else {
                ui.weak("Looking for fonts …");
                ui.ctx().request_repaint_after(std::time::Duration::from_millis(200));
                return;
            };
            let find = &mut app.film.inspector.find_font;
            ui.add(egui::TextEdit::singleline(find).hint_text("Search"));
            let find = find.to_lowercase();
            let mut names: Vec<&str> = all.iter().map(|f| f.family.as_str()).collect();
            names.dedup();
            for n in names.into_iter().filter(|n| n.to_lowercase().contains(&find)) {
                if ui.selectable_label(n == new.font, n).clicked() {
                    let styles: Vec<&str> = styles(n);
                    if !styles.contains(&new.style.as_str()) {
                        let usual = ["Bold", "Regular", "Book", "Medium"].into_iter().find(|s| styles.contains(s));
                        new.style = usual.or(styles.first().copied()).unwrap_or("").into();
                    }
                    new.font = n.into();
                    ui.close();
                }
            }
        });
    });
    row(ui, "Style", |ui| {
        egui::ComboBox::from_id_salt("title-style").selected_text(new.style.clone()).width(130.0).show_ui(ui, |ui| {
            for n in styles(&new.font.clone()) {
                if ui.selectable_label(n == new.style, n).clicked() {
                    new.style = n.into();
                }
            }
        });
    });
    let mut dragging = r.has_focus();
    let mut number = |ui: &mut Ui, label: &str, v: &mut f32, range: std::ops::RangeInclusive<f32>| {
        row(ui, label, |ui| {
            let mut shown = *v * 100.0;
            let range = range.start() * 100.0..=range.end() * 100.0;
            let r = decimals(ui, &mut shown, |v| egui::DragValue::new(v).range(range).suffix(" %").speed(0.2), 1);
            dragging |= r.dragged();
            if r.changed() {
                *v = shown / 100.0;
            }
        })
    };
    number(ui, "Size", &mut new.size, Title::SIZE);
    number(ui, "Lines", &mut new.line, 0.5..=4.0);
    number(ui, "Letters", &mut new.track, -0.2..=2.0);
    row(ui, "Colour", |ui| {
        ui.color_edit_button_srgb(&mut new.colour);
        ui.checkbox(&mut new.shadow, "Shadow");
    });
    row(ui, "Align", |ui| {
        for (a, n) in [(Align::Left, "Left"), (Align::Centre, "Centre"), (Align::Right, "Right")] {
            ui.selectable_value(&mut new.align, a, n);
        }
    });
    row(ui, "Place", |ui| {
        for (v, tip) in [(&mut new.x, "Across"), (&mut new.y, "Down")] {
            let mut shown = *v * 100.0;
            let r =
                decimals(ui, &mut shown, |v| egui::DragValue::new(v).range(-50.0..=150.0).suffix(" %").speed(0.2), 1);
            if r.on_hover_text(tip).changed() {
                *v = shown / 100.0;
            }
        }
        if (new.x, new.y) != (0.5, 0.5) && ui.small_button("Centre").clicked() {
            (new.x, new.y) = (0.5, 0.5);
        }
    });
    row(ui, "Card", |ui| {
        let mut on = new.card.is_some();
        if ui.checkbox(&mut on, "").on_hover_text("Fills the frame behind the text").changed() {
            new.card = on.then_some([0, 0, 0]);
        }
        if let Some(c) = &mut new.card {
            ui.color_edit_button_srgb(c);
        }
    });
    if new != **t {
        // Typing is one step, and so is dragging a number.
        let key = app.field_key(9);
        app.edit_strip("Edit title", key, s.id, |s| s.source = Source::Title(Arc::new(new)));
    }
}

fn styles(family: &str) -> Vec<&'static str> {
    let all = fonts::known().unwrap_or_default();
    all.iter().filter(|f| f.family == family).map(|f| f.style.as_str()).collect()
}

fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

/// Nothing is selected: something about the film itself.
fn film(app: &mut App, ui: &mut Ui) {
    let cut = app.cut();
    ui.label(egui::RichText::new(cut.name.clone()).size(14.0).strong());
    let p = &app.project;
    let len = cut.len();
    ui.weak(format!("{} long, {}", timecode(len, p.fps), count(len as usize, "frame")));
    ui.weak(format!("{} x {}, {} pictures a second", p.width, p.height, p.fps));
    let shots = cut.strips().filter(|(_, s)| matches!(s.source, Source::Shot(_))).count();
    ui.weak(format!("{} from {}", count(shots, "clip"), count(p.shots.len(), "shot")));
    let scenes = p.scenes().len();
    if scenes > 0 {
        let clips = cut.strips().filter(|(_, s)| s.source.scene().is_some()).count();
        ui.weak(format!("{} from {}", count(clips, "clip"), count(scenes, "scene")));
    }
    ui.add_space(4.0);
    let missing = app.missing_shots().len();
    if missing > 0 {
        let text = if missing == 1 { "One shot is not in it".into() } else { format!("{missing} shots are not in it") };
        ui.horizontal(|ui| {
            ui.label(text);
            if ui.button("Add at the end").clicked() {
                app.run(Cmd::Film(Do::AddMissing), ui.ctx());
            }
        });
    }
    if app.can(Cmd::Film(Do::Looks)) {
        row(ui, "Looks", |ui| {
            if let Some(looks) = choose_looks(ui, "film-looks", cut.looks, Looks::All) {
                app.set_film_looks(looks);
            }
        });
        ui.add_space(4.0);
    }
    let talks = app.talks_seen();
    let say = |t: &&super::letters::Talk| t.is_news() || !t.new.is_empty() || t.status().is_some();
    let list: Vec<_> = talks.list.iter().filter(say).collect();
    let news = talks.list.iter().any(|t| t.is_news());
    if news || !list.is_empty() {
        section(ui, "Scenes");
        for t in list {
            ui.label(egui::RichText::new(&t.scene.name).strong());
            super::letters::about(app, ui, &t.scene);
            ui.add_space(6.0);
        }
        if news && ui.add_sized([ui.available_width(), 26.0], egui::Button::new("Send to the scenes…")).clicked() {
            app.run(Cmd::Film(Do::Tell), ui.ctx());
        }
    }
    if !talks.flags.is_empty() || !talks.away.is_empty() {
        section(ui, "Notes");
        super::notes::list(app, ui);
    }
    section(ui, "Finish");
    if ui.add_sized([ui.available_width(), 26.0], egui::Button::new("Export the film…")).clicked() {
        app.run(Cmd::Export, ui.ctx());
    }
    ui.add_enabled_ui(app.can(Cmd::Film(Do::Send)), |ui| {
        if ui.add_sized([ui.available_width(), 26.0], egui::Button::new("Send to Premiere / Resolve…")).clicked() {
            app.run(Cmd::Film(Do::Send), ui.ctx());
        }
    });
    section(ui, "Good to know");
    let key = |c: Cmd| c.key_or_name(ui.ctx());
    let draw = key(Cmd::EditMode);
    for t in [
        format!("Double-click a clip to draw on its shot. {draw} brings you back here."),
        "The film is made of the shots themselves. What you draw is in it at once.".to_owned(),
        format!(
            "Space plays, {} {} {} go backwards, stop and forwards.",
            key(Cmd::Film(Do::Back)),
            key(Cmd::Film(Do::Halt)),
            key(Cmd::Film(Do::Forward))
        ),
        crate::keys::in_words(
            "Ctrl makes room for what you drop. Alt, pressed on the way, takes a copy or only one of two linked clips.",
        ),
    ] {
        ui.add(egui::Label::new(egui::RichText::new(t).color(theme::DIM)).wrap());
    }
}

pub fn speed_dialog(ui: &mut Ui, s: &mut Speed, app: &App) -> Outcome {
    ui.heading("Speed and length");
    let fps = app.project.fps;
    let len = |percent: f64| (s.span / (percent / 100.0).max(1e-4)).round().max(1.0) as u32;
    ui.horizontal(|ui| {
        ui.label("Speed");
        let was = s.percent;
        let r =
            ui.add(egui::DragValue::new(&mut s.percent).range(1.0..=10_000.0).suffix(" %").speed(0.5).max_decimals(1));
        // One that is only looked at stays as exact as it was.
        if r.changed() && !r.dragged() && format!("{was:.1}") == format!("{:.1}", s.percent) {
            s.percent = was;
        }
        for p in [25.0, 50.0, 100.0, 200.0] {
            if ui.small_button(format!("{p:.0}")).clicked() {
                s.percent = p;
            }
        }
    });
    if s.ids.len() == 1 || app.cut().linked(&s.ids[..1]).len() == s.ids.len() {
        ui.horizontal(|ui| {
            ui.label("Length");
            let mut frames = len(s.percent);
            let field = egui::DragValue::new(&mut frames).range(1..=999_999).suffix(" frames");
            if ui.add(field).changed() {
                s.percent = s.span / frames as f64 * 100.0;
            }
            ui.weak(timecode(len(s.percent), fps));
        });
    }
    ui.checkbox(&mut s.backwards, "Backwards");
    ui.checkbox(&mut s.ripple, "Move everything after it along");
    match dialogs::buttons(ui, "OK", true) {
        Some(true) => {
            let speed = s.percent / 100.0 * if s.backwards { -1.0 } else { 1.0 };
            let (ids, ripple) = (s.ids.clone(), s.ripple);
            Outcome::Do(Box::new(move |app| {
                app.try_cut("Speed", 0, |_, c| super::drag::only(c, &ids, |c| c.set_speed(&ids, speed, ripple)));
            }))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

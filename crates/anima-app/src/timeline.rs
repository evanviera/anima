//! Shots, layers and drawings over time.

use crate::app::App;
use crate::canvas::Combine;
use crate::commands::{self, Cmd};
use crate::glide::{self, closer, Step, View};
use crate::keys::in_words;
use crate::layers::Picked;
use crate::light_table;
use crate::shots::{self, PickedShots};
use crate::sounds::{self, Place};
use crate::theme::{self, Icon};
use crate::{groups, keyrows, layers, nodes, presets, timing};
use anima_core::motion::{Channel, Motion};
use anima_core::{Behavior, BlendMode, Instance, Layer, Mark, Shot, Timing};
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::ops::RangeInclusive;
use std::sync::Arc;

pub const ROW: f32 = 34.0;
pub const HEADER: f32 = 246.0;
const RULER: f32 = 26.0;
const SHOT: Vec2 = vec2(112.0, 58.0);

/// What is being dragged. Positions are absolute, so that repeating an edit
/// with every pointer move gives the same result.
#[derive(Clone)]
pub enum Drag {
    Scrub,
    /// Right edge of a drawing: its exposure. The first of these (layer,
    /// drawing) was grabbed, the others end at the same frame.
    Exposure(Vec<(usize, usize)>),
    /// Left edge of a drawing: the cut to the one before it.
    Cut(Vec<(usize, usize)>),
    /// The same, but over the drawings before it. These come back when the
    /// pointer does, so every move begins with the shot as it was.
    Over(Vec<(usize, usize)>, Arc<Shot>),
    /// Whole layers in time: (layer, original start).
    Slide {
        grab: i64,
        starts: Vec<(usize, u32)>,
        /// Their keys go along, and those of folders that are moved as a whole.
        motions: Vec<(usize, Motion)>,
    },
    /// Drawings, and the frame they were taken at. The first of the layers was
    /// grabbed.
    Drawings {
        from: Vec<(usize, RangeInclusive<usize>)>,
        grab: i64,
    },
    /// The selected layers.
    Layers,
    Shot {
        from: usize,
    },
    MarkIn,
    MarkOut,
    /// A key of the camera or the look, and what they were like before.
    Key {
        row: keyrows::Row,
        from: i32,
        before: keyrows::Before,
    },
    /// A sound: its id, the frame it was taken at and where it began.
    Sound {
        id: u64,
        grab: i64,
        start: i64,
    },
}

enum Rename {
    Layer(u64),
    Shot(u64),
}

pub struct Timeline {
    /// Pixels.
    pub scroll: Vec2,
    pub cell: f32,
    /// Frames it is on the way to show, from side to side.
    pub goal: Option<(f32, f32)>,
    /// Selected drawings of the current layer, if more than the current one.
    pub range: Option<RangeInclusive<usize>>,
    /// Layers that are selected as well.
    pub picked: Picked,
    pub shots: PickedShots,
    /// The exposure is about to be typed.
    pub type_exposure: bool,
    /// What was chosen the last time drawings were repeated.
    pub repeat: timing::Repeat,
    pub reveal_frame: bool,
    pub reveal_layer: bool,
    pub reveal_shot: bool,
    pub drag: Option<Drag>,
    pub drag_id: u64,
    /// The keys that were held when the drag was last shown. Letting go of them
    /// together with the button makes no difference.
    pub drag_mods: egui::Modifiers,
    /// The current press has been dealt with.
    pressed: bool,
    rename: Option<(Rename, String, bool)>,
}

impl Default for Timeline {
    fn default() -> Self {
        Timeline {
            scroll: Vec2::ZERO,
            cell: 20.0,
            goal: None,
            range: None,
            picked: Picked::default(),
            shots: PickedShots::default(),
            type_exposure: false,
            repeat: timing::Repeat::default(),
            reveal_frame: false,
            reveal_layer: false,
            reveal_shot: false,
            drag: None,
            drag_id: 0,
            drag_mods: egui::Modifiers::NONE,
            pressed: false,
            rename: None,
        }
    }
}

impl App {
    /// Layers with a row of their own, from top to bottom.
    pub fn timeline_rows(&self) -> Vec<usize> {
        let s = self.shot();
        let around = |i: usize| std::iter::successors(s.parent(i), |i| s.parent(*i));
        (0..s.layers.len()).rev().filter(|i| around(*i).all(|f| self.is_folder_open(&s.layers[f]))).collect()
    }

    pub fn rename_layer(&mut self, idx: usize) {
        let l = &self.shot().layers[idx];
        self.timeline.rename = Some((Rename::Layer(l.id), l.name.clone(), true));
    }

    pub fn drag_key(&self) -> u64 {
        0xD0_0000_0000 + self.timeline.drag_id
    }
}

/// Text field in place of a name. Returns the new name once it is final.
fn rename_field(app: &mut App, ui: &mut Ui, rect: Rect) -> Option<String> {
    let (_, text, fresh) = app.timeline.rename.as_mut()?;
    let field = egui::TextEdit::singleline(text).font(FontId::proportional(12.0)).margin(vec2(4.0, 2.0));
    let r = ui.put(rect, field);
    if std::mem::take(fresh) {
        r.request_focus();
        theme::select_all(ui.ctx(), r.id, app.timeline.rename.as_ref().map_or(0, |r| r.1.chars().count()));
        return None;
    }
    if !r.lost_focus() {
        return None;
    }
    let (_, text, _) = app.timeline.rename.take()?;
    let cancelled = ui.input(|i| i.key_pressed(egui::Key::Escape));
    (!cancelled && !text.trim().is_empty()).then(|| text.trim().to_owned())
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(0.0);
    egui::Panel::bottom("timeline").resizable(true).default_size(270.0).size_range(130.0..=700.0).frame(frame).show(
        ui,
        |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            app.glide.around(View::Timeline, ui.max_rect());
            transport(app, ui);
            if app.prefs.show_shots {
                shots(app, ui);
            }
            tracks(app, ui);
        },
    );
}

// ---- Transport bar ----------------------------------------------------------

fn transport(app: &mut App, ui: &mut Ui) {
    let bar = egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 4));
    bar.show(ui, |ui| {
        ui.horizontal(|ui| {
            // What there is no room for in a narrow window.
            let used = app.used_in_film();
            let edited = app.project.cut().is_some();
            let room = ui.available_width() - if used.is_empty() { 0.0 } else { 90.0 } - if edited { 72.0 } else { 0.0 };
            let (wide, tiny) = (room > 1270.0, room < 1070.0);
            ui.spacing_mut().item_spacing = vec2(3.0, 0.0);
            commands::icon(app, ui, Cmd::FirstFrame, Icon::First, 24.0);
            commands::icon(app, ui, Cmd::PrevDrawing, Icon::Prev, 24.0);
            let play = if app.player.is_some() { Icon::Pause } else { Icon::Play };
            commands::icon(app, ui, Cmd::Play, play, 24.0);
            commands::icon(app, ui, Cmd::NextDrawing, Icon::Next, 24.0);
            commands::icon(app, ui, Cmd::LastFrame, Icon::Last, 24.0);
            let on = app.prefs.loop_playback;
            if theme::icon_button(ui, Icon::Loop, 24.0, on, "Loop playback").clicked() {
                app.prefs.loop_playback = !on;
            }
            ui.add_space(6.0);
            let mut frame = app.cursor.frame + 1;
            let field = egui::DragValue::new(&mut frame).range(1..=99_999).speed(0.1);
            if ui.add_sized([44.0, 22.0], field).on_hover_text("Current frame").changed() {
                app.go_to_frame(frame - 1);
            }
            let len = app.shot().len();
            let secs = len as f32 / app.project.fps;
            let more = if tiny { String::new() } else { format!("   {secs:.1} s   {} fps", app.project.fps) };
            ui.label(egui::RichText::new(format!("/ {len}{more}")).color(theme::DIM));
            if !used.is_empty() {
                ui.add_space(6.0);
                let f = app.cursor.frame;
                let (text, color) = match used.iter().find(|u| u.seen.contains(&f)) {
                    Some(u) => (format!("Film {}–{}", u.range.start + 1, u.range.end), theme::USED),
                    None => ("Not in the film".to_owned(), theme::DANGER),
                };
                let all: Vec<_> = used.iter().map(|u| format!("{}–{}", u.range.start + 1, u.range.end)).collect();
                let tip = format!(
                    "The film uses the frames {} of this shot. The rest is still here. Trim the clip in Edit to change it.",
                    all.join(" and ")
                );
                ui.label(egui::RichText::new(text).color(color)).on_hover_text(tip);
            }
            separator(ui);

            commands::icon(app, ui, Cmd::NewDrawing, Icon::Plus, 24.0);
            commands::icon(app, ui, Cmd::DuplicateDrawing, Icon::Copy, 24.0);
            commands::icon(app, ui, Cmd::SplitDrawing, Icon::Cut, 24.0);
            commands::icon(app, ui, Cmd::DeleteDrawing, Icon::Trash, 24.0);
            ui.add_space(4.0);
            timing::exposure_field(app, ui);
            exposure_menu(app, ui, !wide);
            separator(ui);

            commands::icon(app, ui, Cmd::OnionSkin, Icon::Light, 24.0);
            let config =
                egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            let menu = |text: &str| egui::containers::menu::MenuButton::new(text.to_owned()).config(config.clone());
            menu("Light table").ui(ui, |ui| light_table::settings(app, ui));
            menu("Flip").ui(ui, |ui| light_table::flip_settings(app, ui));
            if wide {
                separator(ui);
                automatic(app, ui);
            }

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if !tiny {
                    let zoom =
                        egui::Slider::new(&mut app.timeline.cell, CELL.0..=CELL.1).logarithmic(true).show_value(false);
                    ui.spacing_mut().slider_width = 80.0;
                    ui.add(zoom).on_hover_text("Timeline zoom");
                    ui.add_space(6.0);
                }
                ui.toggle_value(&mut app.prefs.show_shots, "Shots").on_hover_text("Show the shots of this project");
                ui.toggle_value(&mut app.prefs.play_project, "Play all")
                    .on_hover_text("Play the whole project instead of this shot");
                if edited {
                    let tip = "Plays only what the edit uses of a shot, from its in to its out. Turn it off to play all \
                               there is of every shot";
                    if ui.toggle_value(&mut app.prefs.play_edit, "As edited").on_hover_text(tip).changed()
                        && app.player.is_some()
                    {
                        app.stop();
                        app.toggle_play();
                    }
                }
                nodes::button(app, ui);
                let mut on = app.graph.open;
                if ui.toggle_value(&mut on, "Graph").on_hover_text(Cmd::MotionGraph.tip(ui.ctx())).clicked() {
                    app.run(Cmd::MotionGraph, ui.ctx());
                }
            });
        });
    });
}

fn separator(ui: &mut Ui) {
    let (r, _) = ui.allocate_exact_size(vec2(15.0, 20.0), Sense::hover());
    ui.painter().vline(r.center().x, r.y_range(), Stroke::new(1.0, theme::RAISED));
}

/// What painting does with the drawings of a layer.
fn automatic(app: &mut App, ui: &mut Ui) {
    ui.checkbox(&mut app.prefs.auto_create, "Auto new").on_hover_text("Painting where there is no drawing adds one");
    ui.add_space(6.0);
    ui.checkbox(&mut app.prefs.auto_break, "Auto split")
        .on_hover_text("Painting in the middle of a hold splits it, so the frames before stay as they are");
}

fn exposure_menu(app: &mut App, ui: &mut Ui, with_automatic: bool) {
    let r = ui.menu_button("Timing", |ui| {
        timing::drawing_items(app, ui);
        ui.separator();
        ui.horizontal(|ui| {
            ui.label("New drawings held for");
            ui.add(egui::DragValue::new(&mut app.prefs.exposure).range(1..=99));
        });
        ui.checkbox(&mut app.prefs.overwrite, "Paste and drop over what is there")
            .on_hover_text("Off, later drawings make room. Hold Shift while dragging drawings for the other way.");
        if with_automatic {
            automatic(app, ui);
        }
    });
    r.response.on_hover_text("Exposure of the selected drawings, or of the whole layer");
}

// ---- Shots --------------------------------------------------------------------

fn shots(app: &mut App, ui: &mut Ui) {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), SHOT.y + 22.0), Sense::hover());
    ui.painter().rect_filled(area, 0.0, theme::SUNKEN);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink2(vec2(8.0, 4.0))));
    let reveal = std::mem::take(&mut app.timeline.reveal_shot);
    egui::ScrollArea::horizontal().id_salt("shots").auto_shrink([false, false]).show(&mut ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            let mut gap = None;
            let pointer = ui.input(|i| i.pointer.latest_pos());
            let shots = app.project.shots.clone();
            let picked = app.picked_shots();
            let mut last = Rect::NOTHING;
            for (i, shot) in shots.iter().enumerate() {
                let (rect, r) = ui.allocate_exact_size(SHOT + vec2(0.0, 12.0), Sense::click_and_drag());
                last = rect;
                if reveal && i == app.cursor.shot {
                    ui.scroll_to_rect(rect, None);
                }
                if ui.is_rect_visible(rect) {
                    shot_card(app, ui, rect, i, &r, picked.len() > 1 && picked.contains(&i));
                }
                let editing = matches!(&app.timeline.rename, Some((Rename::Shot(id), ..)) if *id == shot.id);
                if editing {
                    let field = Rect::from_min_max(pos2(rect.left(), rect.bottom() - 18.0), rect.max);
                    if let Some(name) = rename_field(app, ui, field) {
                        app.edit("Rename shot", |p, _| p.shot_mut(i).name = name);
                    }
                }
                let keys = ui.input(|i| i.modifiers);
                if r.clicked() && keys.command {
                    app.toggle_shot(i);
                } else if r.clicked() && keys.shift {
                    app.pick_shots_up_to(i);
                } else if r.clicked() || (r.secondary_clicked() && !picked.contains(&i)) {
                    app.stop();
                    app.only_shot(i);
                }
                if r.double_clicked() {
                    app.timeline.rename = Some((Rename::Shot(shot.id), shot.name.clone(), true));
                }
                if r.drag_started() {
                    app.timeline.drag = Some(Drag::Shot { from: i });
                }
                r.context_menu(|ui| shot_menu(app, ui));
                if let (Some(Drag::Shot { .. }), Some(p)) = (&app.timeline.drag, pointer) {
                    if p.x > rect.center().x {
                        gap = Some((i + 1, rect.right() + 3.0));
                    } else if gap.is_none() {
                        gap = Some((0, rect.left() - 2.0));
                    }
                }
            }
            if let (Some(Drag::Shot { from }), Some((to, x))) = (app.timeline.drag.clone(), gap) {
                ui.painter().vline(x, last.y_range(), Stroke::new(2.0, theme::ACCENT));
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                if ui.input(|i| i.pointer.any_released()) {
                    app.timeline.drag = None;
                    app.move_shots(from, to);
                }
            }
            let (rect, r) = ui.allocate_exact_size(vec2(34.0, SHOT.y), Sense::click());
            let color = if r.hovered() { theme::HOVER } else { theme::RAISED };
            ui.painter().rect_stroke(rect, 4.0, Stroke::new(1.0, color), StrokeKind::Inside);
            Icon::Plus.paint(ui.painter(), Rect::from_center_size(rect.center(), Vec2::splat(16.0)), theme::DIM);
            if r.on_hover_text("New shot").clicked() {
                app.cursor.shot = app.project.shots.len() - 1;
                app.run(Cmd::NewShot, ui.ctx());
            }
        });
    });
}

fn shot_card(app: &mut App, ui: &Ui, rect: Rect, i: usize, r: &Response, picked: bool) {
    let current = i == app.cursor.shot;
    let shot = app.project.shots[i].clone();
    let p = ui.painter();
    let card = Rect::from_min_size(rect.min, vec2(rect.width(), SHOT.y - 6.0));
    p.rect_filled(card, 3.0, theme::PANEL);
    let project = app.project.clone();
    let busy = app.canvas.busy() || app.player.is_some();
    if let Some(t) = app.thumbs.shot(&project, &shot, busy) {
        let aspect = project.width as f32 / project.height as f32;
        let size = if aspect > card.aspect_ratio() {
            vec2(card.width(), card.width() / aspect)
        } else {
            vec2(card.height() * aspect, card.height())
        };
        p.image(t, Rect::from_center_size(card.center(), size), theme::uv(), Color32::WHITE);
    }
    if current {
        p.rect_stroke(card, 3.0, Stroke::new(2.0, theme::ACCENT), StrokeKind::Outside);
    } else if picked {
        p.rect_stroke(card, 3.0, Stroke::new(2.0, theme::ACCENT.gamma_multiply(0.55)), StrokeKind::Outside);
    } else if r.hovered() {
        p.rect_stroke(card, 3.0, Stroke::new(1.0, theme::DIM), StrokeKind::Outside);
    }
    if picked {
        let tick = Rect::from_min_size(card.min + vec2(3.0, 3.0), Vec2::splat(12.0));
        p.rect_filled(tick, 6.0, theme::ACCENT);
        let at = |x: f32, y: f32| tick.min + vec2(x, y);
        let way = vec![at(3.2, 6.2), at(5.2, 8.4), at(8.9, 3.9)];
        p.add(egui::Shape::line(way, Stroke::new(1.6, Color32::WHITE)));
    }
    if !crate::film::notes::frames(&app.project, i).is_empty() {
        crate::film::notes::flag(p, card.right_top() + vec2(-12.0, 3.0), 13.0);
    }
    let y = rect.bottom() - 9.0;
    let len =
        p.text(pos2(rect.right(), y), Align2::RIGHT_CENTER, shot.range().len(), FontId::proportional(10.0), theme::DIM);
    let color = if current || picked { theme::TEXT } else { theme::DIM };
    let name = Rect::from_min_max(pos2(rect.left(), y - 8.0), pos2(len.left() - 4.0, y + 8.0));
    p.with_clip_rect(name.intersect(p.clip_rect())).text(
        name.left_center(),
        Align2::LEFT_CENTER,
        &shot.name,
        FontId::proportional(11.0),
        color,
    );
}

fn shot_menu(app: &mut App, ui: &mut Ui) {
    let picked = app.picked_shots();
    if picked.len() > 1 {
        ui.weak(format!("{} shots selected", picked.len()));
    } else if ui.button("Rename").clicked() {
        let s = app.shot();
        app.timeline.rename = Some((Rename::Shot(s.id), s.name.clone(), true));
        ui.close();
    }
    shots::look_menu(app, ui, &picked);
    if picked.len() < app.project.shots.len() {
        let tip = in_words("Ctrl+click adds one shot to the selection, Shift+click all shots up to it");
        if ui.button("Select all shots").on_hover_text(tip).clicked() {
            app.pick_all_shots();
            ui.close();
        }
    }
    ui.separator();
    if picked.len() > 1 {
        for (what, c) in [("Duplicate", Cmd::DuplicateShot), ("Delete", Cmd::DeleteShot)] {
            if ui.button(format!("{what} {} shots", picked.len())).clicked() {
                app.run(c, ui.ctx());
                ui.close();
            }
        }
        return;
    }
    for c in [Cmd::NewShot, Cmd::DuplicateShot, Cmd::SplitShot, Cmd::DeleteShot] {
        commands::item(app, ui, c);
    }
}

// ---- Tracks -------------------------------------------------------------------

/// Geometry of the track area for one frame.
pub struct Grid {
    pub rect: Rect,
    scroll: Vec2,
    cell: f32,
    pub rows: Vec<usize>,
    /// These have rows below the layers.
    pub sounds: Vec<Place>,
    /// Sound tracks of the film with something to hear in this shot. Their rows
    /// are the last ones.
    pub film: Vec<usize>,
}

impl Grid {
    /// Without any rows, for what else goes by the same frames.
    pub fn bare(rect: Rect, t: &Timeline) -> Grid {
        let (rows, sounds, film) = Default::default();
        Grid { rect, scroll: t.scroll, cell: t.cell, rows, sounds, film }
    }

    pub fn x(&self, frame: f32) -> f32 {
        self.rect.left() + frame * self.cell - self.scroll.x
    }
    pub fn cell(&self) -> f32 {
        self.cell
    }
    pub fn y(&self, row: usize) -> f32 {
        self.rect.top() + row as f32 * ROW - self.scroll.y
    }
    pub fn frame(&self, x: f32) -> i64 {
        ((x - self.rect.left() + self.scroll.x) / self.cell).floor() as i64
    }
    /// Nearest line between two frames.
    fn boundary(&self, x: f32) -> i64 {
        ((x - self.rect.left() + self.scroll.x) / self.cell).round() as i64
    }
    fn row(&self, y: f32) -> Option<usize> {
        let r = ((y - self.rect.top() + self.scroll.y) / ROW).floor();
        (r >= 0.0).then_some(r as usize).filter(|r| *r < self.rows.len())
    }
}

fn tracks(app: &mut App, ui: &mut Ui) {
    let area = ui.available_rect_before_wrap();
    if area.height() < RULER + 10.0 {
        return;
    }
    ui.allocate_rect(area, Sense::hover());
    let split = area.left() + HEADER;
    let corner = Rect::from_min_max(area.min, pos2(split, area.top() + RULER));
    let ruler = Rect::from_min_max(pos2(split, area.top()), pos2(area.right(), area.top() + RULER));
    let keyed = app.key_rows();
    let top = ruler.bottom() + keyed.len() as f32 * keyrows::HEIGHT;
    let heads = Rect::from_min_max(pos2(area.left(), top), pos2(split, area.bottom()));
    let body = Rect::from_min_max(pos2(split, top), area.max);

    let rows = app.timeline_rows();
    let sounds = app.sound_rows();
    let film = app.film_sound_rows();
    let before = (app.timeline.scroll.x, app.timeline.cell);
    navigate(app, ui, area, body, rows.len() + sounds.len() + film.len());
    if app.graph.open && before != (app.timeline.scroll.x, app.timeline.cell) {
        // It is painted before the timeline and has to catch up.
        ui.ctx().request_repaint();
    }
    let grid = Grid { rect: body, scroll: app.timeline.scroll, cell: app.timeline.cell, rows, sounds, film };

    ui.painter().rect_filled(body, 0.0, theme::SUNKEN);
    paint_tracks(app, ui, &grid);
    track_input(app, ui, &grid);
    tails(app, ui, &grid);
    sounds::input(app, ui, &grid);
    let keys = Rect::from_min_max(ruler.left_bottom(), body.right_top());
    keyrows::show(app, ui, &grid, &keyed, keys);
    paint_ruler(app, ui, &grid, ruler);
    headers(app, ui, &grid, heads);
    keyrows::headers(app, ui, &keyed, Rect::from_min_max(corner.left_bottom(), heads.right_top()));
    layer_bar(app, ui, corner);
    scrollbar(app, ui, &grid);

    let p = ui.painter();
    p.vline(split, area.y_range(), Stroke::new(1.0, theme::LINE));
    p.hline(area.x_range(), ruler.bottom(), Stroke::new(1.0, theme::LINE));
    if ui.input(|i| !i.pointer.any_down()) {
        app.timeline.drag = None;
    }
}

fn navigate(app: &mut App, ui: &Ui, area: Rect, body: Rect, rows: usize) {
    let hovered = ui.rect_contains_pointer(area) && !egui::Popup::is_any_open(ui.ctx());
    let t = &mut app.timeline;
    t.go_to_goal(ui, body);
    match app.glide.step(View::Timeline, area) {
        Some(Step::Pan(by)) => {
            t.goal = None;
            t.scroll -= by;
        }
        Some(Step::Zoom(from, by)) => zoom_cells(t, body, from.x, closer(by.x + by.y)),
        None => {}
    }
    if hovered {
        let pointer = ui.input(|i| i.pointer.hover_pos()).unwrap_or(body.center());
        for e in ui.input(|i| i.events.clone()) {
            let egui::Event::MouseWheel { unit, delta, modifiers, .. } = e else {
                if let egui::Event::Zoom(z) = e {
                    zoom_cells(t, body, pointer.x, z);
                }
                continue;
            };
            t.goal = None;
            let k = if unit == egui::MouseWheelUnit::Point { 1.0 } else { 40.0 };
            if modifiers.command {
                zoom_cells(t, body, pointer.x, (delta.y * k * 0.004).exp());
            } else if modifiers.shift || modifiers.alt {
                t.scroll.x -= (delta.x + delta.y) * k;
            } else {
                t.scroll -= delta * k;
            }
        }
    }
    if std::mem::take(&mut t.reveal_frame) {
        let x = app.cursor.frame as f32 * t.cell;
        let w = body.width();
        if x < t.scroll.x {
            t.scroll.x = x - if app.player.is_some() { 0.0 } else { t.cell * 2.0 };
        } else if x + t.cell > t.scroll.x + w {
            // During playback turn the page instead of creeping along.
            t.scroll.x = if app.player.is_some() { x } else { x + t.cell * 3.0 - w };
        }
    }
    if std::mem::take(&mut app.timeline.reveal_layer) {
        if let Some(row) = app.timeline_rows().iter().position(|r| *r == app.cursor.layer) {
            let y = row as f32 * ROW;
            let s = &mut app.timeline.scroll.y;
            *s = s.min(y).max(y + ROW - body.height());
        }
    }
    let t = &mut app.timeline;
    t.scroll.y = t.scroll.y.min(rows as f32 * ROW + 10.0 - body.height()).max(0.0);
    t.scroll.x = t.scroll.x.max(0.0);
}

/// How wide a frame can be.
pub const CELL: (f32, f32) = (0.2, 120.0);

pub fn zoom_cells(t: &mut Timeline, body: Rect, at: f32, factor: f32) {
    let f = (at - body.left() + t.scroll.x) / t.cell;
    t.goal = None;
    t.cell = (t.cell * factor).clamp(CELL.0, CELL.1);
    t.scroll.x = f * t.cell - (at - body.left());
}

fn scrollbar(app: &mut App, ui: &mut Ui, g: &Grid) {
    let (width, t) = (g.rect.width(), &mut app.timeline);
    let seen = t.scroll.x / t.cell..(t.scroll.x + width) / t.cell;
    let total = app.project.shots[app.cursor.shot].len() as f32 + 24.0;
    if let Some(s) = glide::bar(ui, Id::unique("timeline-scroll"), g.rect, seen, total) {
        t.goal = None;
        t.cell = (width / (s.to - s.from)).clamp(CELL.0, CELL.1);
        t.scroll.x = if s.left { s.to * t.cell - width } else { s.from * t.cell }.max(0.0);
    }
}

fn paint_ruler(app: &mut App, ui: &mut Ui, g: &Grid, rect: Rect) {
    let r = ui.interact(rect, Id::unique("ruler"), Sense::click_and_drag());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, theme::PANEL);
    let shot = app.shot();
    let range = shot.range();
    let marks = shot.marks;
    let played = Rect::from_x_y_ranges(g.x(range.start as f32)..=g.x(range.end as f32), rect.y_range());
    p.rect_filled(played, 0.0, Color32::from_rgb(38, 40, 44));
    let used = app.used_in_film();
    for u in &used {
        let band =
            |r: &std::ops::Range<u32>| Rect::from_x_y_ranges(g.x(r.start as f32)..=g.x(r.end as f32), rect.y_range());
        p.rect_filled(band(&u.seen), 0.0, theme::USED.gamma_multiply(0.12));
        p.rect_filled(band(&u.range), 0.0, theme::USED.gamma_multiply(0.2));
    }

    let step = [1, 2, 5, 10, 20, 50, 100, 200, 500, 1000].into_iter().find(|s| *s as f32 * g.cell >= 34.0);
    let step = step.unwrap_or(2000);
    let fps = app.project.fps.round().max(1.0) as i64;
    let last = g.frame(rect.right());
    for f in g.frame(rect.left()).max(0)..=last {
        let x = g.x(f as f32);
        let second = f % fps == 0;
        if g.cell >= 6.0 || second {
            let h = if second { 9.0 } else { 4.0 };
            let c = if second { theme::DIM } else { theme::RAISED };
            p.vline(x, rect.bottom() - h..=rect.bottom(), Stroke::new(1.0, c));
        }
        if f == 0 || (f + 1) % step == 0 {
            let at = pos2(x + g.cell.min(40.0) / 2.0, rect.top() + 9.0);
            p.text(at, Align2::CENTER_CENTER, f + 1, FontId::proportional(10.0), theme::DIM);
        }
    }

    // Marks: little flags that can be dragged.
    let mut flag = None;
    if let Some((a, b)) = marks {
        for (x, dir, which) in [(g.x(a as f32), 1.0, Drag::MarkIn), (g.x(b as f32 + 1.0), -1.0, Drag::MarkOut)] {
            p.vline(x, rect.y_range(), Stroke::new(1.5, theme::ACCENT));
            let tri = vec![pos2(x, rect.top()), pos2(x + dir * 8.0, rect.top()), pos2(x, rect.top() + 8.0)];
            p.add(egui::Shape::convex_polygon(tri, theme::ACCENT, Stroke::NONE));
            if ui.input(|i| i.pointer.press_origin()).is_some_and(|o| (o.x - x - dir * 4.0).abs() < 7.0) {
                flag = Some(which);
            }
        }
    }

    // What the film uses, between two brackets.
    for (i, u) in used.iter().enumerate().rev() {
        let c = if i == 0 { theme::USED } else { theme::USED.gamma_multiply(0.6) };
        let (a, b) = (g.x(u.range.start as f32), g.x(u.range.end as f32));
        p.rect_filled(Rect::from_x_y_ranges(a..=b, rect.bottom() - 3.0..=rect.bottom()), 0.0, c);
        for (x, dir) in [(a, 1.0), (b, -1.0)] {
            p.rect_filled(Rect::from_two_pos(pos2(x, rect.top()), pos2(x + dir * 2.5, rect.bottom())), 0.0, c);
            p.rect_filled(Rect::from_two_pos(pos2(x, rect.top()), pos2(x + dir * 7.0, rect.top() + 2.5)), 0.0, c);
        }
    }

    for f in crate::film::notes::frames(&app.project, app.cursor.shot) {
        crate::film::notes::flag(&p, pos2(g.x(f as f32) + 1.0, rect.top()), rect.height());
    }

    let frame = app.cursor.frame;
    let head = Rect::from_x_y_ranges(g.x(frame as f32)..=g.x(frame as f32) + g.cell.max(2.0), rect.y_range());
    p.rect_filled(head, 2.0, theme::ACCENT);
    if g.cell >= 14.0 {
        let c = pos2(head.center().x, rect.top() + 9.0);
        p.text(c, Align2::CENTER_CENTER, frame + 1, FontId::proportional(10.0), Color32::BLACK);
    }

    if r.drag_started() {
        app.timeline.drag_id += 1;
        app.timeline.drag = Some(flag.unwrap_or(Drag::Scrub));
        app.stop();
    }
    if let Some(pos) = r.interact_pointer_pos() {
        let f = g.frame(pos.x).clamp(0, 99_999) as u32;
        let key = app.drag_key();
        match app.timeline.drag.clone() {
            Some(Drag::MarkIn) => app.edit_keyed("Mark in", key, |p, c| {
                let s = p.shot_mut(c.shot);
                s.marks = s.marks.map(|(_, b)| (f.min(b), b));
            }),
            Some(Drag::MarkOut) => app.edit_keyed("Mark out", key, |p, c| {
                let s = p.shot_mut(c.shot);
                s.marks = s.marks.map(|(a, _)| (a, f.max(a)));
            }),
            _ => {
                app.stop();
                scrub_to(app, f);
            }
        }
    }
    r.context_menu(|ui| {
        for c in [Cmd::MarkIn, Cmd::MarkOut, Cmd::ClearMarks, Cmd::SplitShot] {
            commands::item(app, ui, c);
        }
        if let Some(u) = used.iter().find(|u| u.range.contains(&frame)).or(used.first()) {
            let tip = "Playing the shot then plays only what the film uses";
            if ui.button("In and out as in the film").on_hover_text(tip).clicked() {
                let marks = Some((u.range.start, u.range.end - 1));
                app.edit_shot("In and out as in the film", |s, _| s.marks = marks);
            }
        }
    });
}

/// Darkens the frames that the film does not use, and marks where it begins
/// and ends.
pub fn paint_used(app: &App, p: &egui::Painter, rect: Rect, x: impl Fn(f32) -> f32) {
    let used = app.used_in_film();
    let mut seen: Vec<_> = used.iter().map(|u| u.seen.clone()).collect();
    seen.sort_by_key(|r| r.start);
    let dark = |from: f32, to: f32| {
        let (from, to) = (from.max(rect.left()), to.min(rect.right()));
        if from < to {
            p.rect_filled(Rect::from_x_y_ranges(from..=to, rect.y_range()), 0.0, Color32::from_black_alpha(125));
        }
    };
    let mut at = f32::NEG_INFINITY;
    for r in &seen {
        dark(at, x(r.start as f32));
        at = at.max(x(r.end as f32));
    }
    if !seen.is_empty() {
        dark(at, f32::INFINITY);
    }
    for (i, u) in used.iter().enumerate() {
        let c = theme::USED.gamma_multiply(if i == 0 { 0.9 } else { 0.45 });
        for f in [u.range.start, u.range.end] {
            p.vline(x(f as f32), rect.y_range(), Stroke::new(1.5, c));
        }
    }
}

pub fn scrub_to(app: &mut App, frame: u32) {
    if frame != app.cursor.frame {
        app.go_to_frame(frame);
        app.scrub_sound();
    }
}

fn paint_tracks(app: &mut App, ui: &Ui, g: &Grid) {
    let p = ui.painter_at(g.rect);
    let project = app.project.clone();
    let shot = project.shots[app.cursor.shot].clone();
    let canvas = project.canvas();
    let paper = project.background.map_or(Color32::from_gray(190), |c| Color32::from_rgb(c[0], c[1], c[2]));
    let range = shot.range();
    let (picked, drawn) = (app.picked(), app.drawn());

    // Seconds, faintly.
    let fps = project.fps.round().max(1.0) as i64;
    for f in (g.frame(g.rect.left()).max(0)..=g.frame(g.rect.right())).filter(|f| f % fps == 0) {
        p.vline(g.x(f as f32), g.rect.y_range(), Stroke::new(1.0, theme::PANEL));
    }

    for (row, &idx) in g.rows.iter().enumerate() {
        let top = g.y(row);
        if top > g.rect.bottom() || top + ROW < g.rect.top() {
            continue;
        }
        let l = &shot.layers[idx];
        let line = Rect::from_x_y_ranges(g.rect.x_range(), top..=top + ROW);
        let current = idx == app.cursor.layer;
        let along = drawn.contains(&idx) || picked.contains(&idx);
        if current || along {
            p.rect_filled(line, 0.0, Color32::from_rgb(33, 35, 39));
        }
        let chosen = if current || along { app.chosen_on(idx) } else { None };
        p.hline(g.rect.x_range(), top + ROW, Stroke::new(1.0, theme::PANEL));
        let dim = if shot.shown(idx) { 1.0 } else { 0.35 };
        let base = theme::TAGS[l.tag as usize % theme::TAGS.len()];
        let inner = line.y_range().shrink(3.0);

        let keys = l.motion.key_frames(&Channel::ALL);
        let mark_keys = |line: Rect| {
            for f in keys {
                let c = pos2(g.x(f as f32 + 0.5), line.bottom() - 6.0);
                let r = (g.cell * 0.4).clamp(2.0, 3.5);
                keyrows::diamond(&p, c, r, Color32::WHITE.gamma_multiply(dim), Stroke::new(1.0, theme::LINE));
            }
        };
        if l.folder {
            // A folder covers the time its contents cover.
            let span = shot.span(idx);
            let inside = shot.layers[span.start..idx].iter().filter(|l| !l.folder);
            let (a, b) = inside.fold((u32::MAX, 0), |r, l| (r.0.min(l.start), r.1.max(l.end())));
            if a < b {
                let r = Rect::from_x_y_ranges(g.x(a as f32)..=g.x(b as f32) - 1.0, inner.shrink(9.0));
                p.rect_filled(r, 2.0, base.gamma_multiply(0.45 * dim));
            }
            mark_keys(line);
            continue;
        }

        behaviours(&p, g, l, range.end.max(l.end()), inner, base.gamma_multiply(0.28 * dim));
        let mut head = l.start;
        for (i, inst) in l.instances.iter().enumerate() {
            let r = Rect::from_x_y_ranges(g.x(head as f32)..=g.x((head + inst.len) as f32) - 1.0, inner);
            head += inst.len;
            if r.right() < g.rect.left() || r.left() > g.rect.right() {
                continue;
            }
            let selected = app.timeline.range.is_some() && chosen.as_ref().is_some_and(|s| s.contains(&i));
            let here = (current || along) && l.locate(app.cursor.frame).is_some_and(|(at, _)| at == i);
            let fill = base.gamma_multiply(if current || along { 0.95 } else { 0.62 } * dim);
            if inst.image.is_blank() {
                p.rect_stroke(r, 3.0, Stroke::new(1.0, fill), StrokeKind::Inside);
            } else {
                p.rect_filled(r, 3.0, fill);
                if r.width() >= 9.0 {
                    let aspect = canvas.width() as f32 / canvas.height() as f32;
                    let card = r.shrink(2.0);
                    let full = card.height() * aspect;
                    let w = full.min(card.width());
                    let card = Rect::from_min_size(card.min, vec2(w, card.height()));
                    p.rect_filled(card, 1.0, paper.gamma_multiply(dim));
                    if let Some((t, focus)) = app.thumbs.drawing(&inst.image, canvas) {
                        // Too narrow for the whole picture: show where the paint is.
                        let part = w / full;
                        let from = (focus - part / 2.0).clamp(0.0, 1.0 - part);
                        let uv = Rect::from_min_max(pos2(from, 0.0), pos2(from + part, 1.0));
                        p.image(t, card, uv, Color32::WHITE.gamma_multiply(dim));
                    }
                }
            }
            if inst.mark != Mark::None {
                paint_mark(&p, r, inst.mark);
            }
            if selected {
                p.rect_filled(r, 3.0, theme::ACCENT.gamma_multiply(0.25));
            }
            if here || selected {
                let edge = if current || selected { theme::ACCENT } else { theme::ACCENT.gamma_multiply(0.6) };
                p.rect_stroke(r, 3.0, Stroke::new(1.5, edge), StrokeKind::Inside);
            }
        }
        mark_keys(line);
    }

    paint_handles(app, ui, &p, g);
    sounds::paint(app, ui, g);
    sounds::paint_film(app, ui, g);

    // Outside of what plays.
    let shade = Color32::from_black_alpha(70);
    let y = g.rect.y_range();
    p.rect_filled(Rect::from_x_y_ranges(g.rect.left()..=g.x(range.start as f32), y), 0.0, shade);
    p.rect_filled(Rect::from_x_y_ranges(g.x(range.end as f32)..=g.rect.right(), y), 0.0, shade);
    p.vline(g.x(range.end as f32), y, Stroke::new(1.0, theme::HOVER));
    paint_used(app, &p, g.rect, |f| g.x(f));
    let x = g.x(app.cursor.frame as f32);
    p.rect_filled(Rect::from_x_y_ranges(x..=x + g.cell.max(1.5), y), 0.0, theme::ACCENT.gamma_multiply(0.13));
    p.vline(x, y, Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.7)));
}

/// The two handles of a drawing: at the top where it begins, and at the bottom
/// where it ends.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Handle {
    /// Goes over the drawings before it.
    Begin,
    /// Moves along the drawings after it.
    End,
}

impl Handle {
    const ALL: [Handle; 2] = [Handle::Begin, Handle::End];

    /// Where it is on a drawing that takes up `r`. Very short ones have none.
    fn rect(self, r: Rect) -> Option<Rect> {
        let size = vec2((r.width() * 0.4).min(11.0), 9.0);
        (size.x >= 4.0).then(|| match self {
            Handle::Begin => Rect::from_min_size(r.min, size),
            Handle::End => Rect::from_min_max(r.max - size, r.max),
        })
    }

    fn tip(self) -> &'static str {
        match self {
            Handle::Begin => "Drag: begins earlier, over the drawings before it, or later",
            Handle::End => "Drag: is held longer or shorter, and the drawings after it move along",
        }
    }
}

fn free_timing(l: &Layer) -> bool {
    !l.folder && !l.locked && l.timing == Timing::Free
}

/// Places of the drawings in a row.
fn cards<'a>(g: &'a Grid, l: &'a Layer, row: usize) -> impl Iterator<Item = Rect> + 'a {
    let y = egui::Rangef::new(g.y(row), g.y(row) + ROW).shrink(3.0);
    l.instances.iter().scan(l.start, move |head, i| {
        let from = *head;
        *head += i.len;
        Some(Rect::from_x_y_ranges(g.x(from as f32)..=g.x(*head as f32) - 1.0, y))
    })
}

/// Handle at a position, and the layer and the drawing it belongs to.
fn handle_at(app: &App, g: &Grid, pos: egui::Pos2) -> Option<(usize, usize, Handle)> {
    let row = g.row(pos.y)?;
    let layer = g.rows[row];
    let l = &app.shot().layers[layer];
    if !free_timing(l) {
        return None;
    }
    let near = |r: Rect| r.x_range().expand(12.0).contains(pos.x);
    cards(g, l, row).enumerate().filter(|(_, r)| near(*r)).find_map(|(i, r)| {
        let hit = |h: &Handle| {
            // A little past the edge counts too.
            let past = if *h == Handle::Begin { vec2(-3.0, -3.0) } else { vec2(3.0, 3.0) };
            h.rect(r).is_some_and(|at| at.union(at.translate(past)).contains(pos))
        };
        Handle::ALL.into_iter().find(hit).map(|h| (layer, i, h))
    })
}

/// On the layers that are selected and the one under the pointer.
fn paint_handles(app: &App, ui: &Ui, p: &egui::Painter, g: &Grid) {
    let pos = ui.input(|i| i.pointer.hover_pos()).filter(|p| g.rect.contains(*p) && app.timeline.drag.is_none());
    let under = pos.and_then(|p| g.row(p.y));
    let hot = pos.and_then(|p| handle_at(app, g, p));
    let drawn = app.drawn();
    for (row, &idx) in g.rows.iter().enumerate() {
        let l = &app.shot().layers[idx];
        let seen = g.y(row) < g.rect.bottom() && g.y(row) + ROW > g.rect.top();
        if !seen || !free_timing(l) || !(under == Some(row) || idx == app.cursor.layer || drawn.contains(&idx)) {
            continue;
        }
        for (i, r) in cards(g, l, row).enumerate().filter(|(_, r)| r.intersects(g.rect)) {
            for h in Handle::ALL {
                let Some(at) = h.rect(r) else { continue };
                let fill = if hot == Some((idx, i, h)) { theme::ACCENT } else { Color32::from_rgb(104, 108, 117) };
                p.rect(at, 2.0, fill, Stroke::new(1.0, theme::LINE), StrokeKind::Inside);
            }
        }
    }
}

/// Badge in the corner of a drawing: a circle for keys, a triangle for
/// breakdowns, a dash for in-betweens and a dot for those that need work.
fn paint_mark(p: &egui::Painter, r: Rect, mark: Mark) {
    let k = (r.width() / 2.0 - 0.5).clamp(1.5, 5.0);
    let c = pos2(r.right() - k - 1.0, r.top() + k + 1.0);
    let edge = Stroke::new(1.0, Color32::from_black_alpha(200));
    match mark {
        Mark::None => {}
        Mark::Key => {
            p.circle(c, k, Color32::WHITE, edge);
            p.circle_stroke(c, k * 0.62, Stroke::new(1.3, theme::DANGER));
        }
        Mark::Breakdown => {
            let points = [(0.0, -1.0), (1.0, 0.8), (-1.0, 0.8)].map(|(x, y)| c + vec2(x, y) * k);
            p.add(egui::Shape::convex_polygon(points.to_vec(), Color32::from_rgb(110, 180, 250), edge));
        }
        Mark::Inbetween => {
            p.rect(Rect::from_center_size(c, vec2(k * 2.0, 3.5)), 1.0, Color32::WHITE, edge, StrokeKind::Outside);
        }
        Mark::Fix => {
            p.circle(c, k, theme::DANGER, edge);
        }
    }
}

/// Shows what the layer does before its first and after its last drawing.
fn behaviours(p: &egui::Painter, g: &Grid, l: &Layer, end: u32, y: egui::Rangef, color: Color32) {
    if l.pre == Behavior::None && l.post == Behavior::None {
        return;
    }
    let from = g.frame(g.rect.left()).max(0) as u32;
    let to = (g.frame(g.rect.right()).max(0) as u32 + 1).min(end);
    let mut run: Option<(u32, usize)> = None;
    for f in from..=to {
        let at = if f < to && l.locate(f).is_none() { l.resolve(f) } else { None };
        if run.is_some_and(|(_, i)| Some(i) != at) {
            let (start, _) = run.take().unwrap();
            let r = Rect::from_x_y_ranges(g.x(start as f32)..=g.x(f as f32) - 1.0, y.shrink(6.0));
            p.rect_filled(r, 2.0, color);
        }
        if let (None, Some(i)) = (run, at) {
            run = Some((f, i));
        }
    }
    let after = tail_rect(g, l, y.center()).right() + 4.0;
    for (b, x, align) in
        [(l.pre, g.x(l.start as f32) - 6.0, Align2::RIGHT_CENTER), (l.post, after, Align2::LEFT_CENTER)]
    {
        if b != Behavior::None {
            p.text(pos2(x, y.center()), align, b.label(), FontId::proportional(10.0), theme::DIM);
        }
    }
}

/// The button after the last drawing. The end of that can still be dragged.
fn tail_rect(g: &Grid, l: &Layer, y: f32) -> Rect {
    Rect::from_center_size(pos2(g.x(l.end() as f32) + 15.0, y), Vec2::splat(18.0))
}

/// What comes after the last drawing, in small: nothing, the same one on and
/// on, all again, or back and forth.
fn paint_tail(p: &egui::Painter, r: Rect, b: Behavior, color: Color32) {
    let (c, line) = (r.center(), Stroke::new(1.5, color));
    let arrow = |tip: egui::Pos2, way: f32| {
        let back = |y: f32| tip + vec2(-3.0 * way, y);
        p.add(egui::Shape::line(vec![back(-3.0), tip, back(3.0)], line));
    };
    let (left, right) = (c - vec2(5.0, 0.0), c + vec2(5.0, 0.0));
    match b {
        Behavior::None => {
            p.vline(c.x - 3.0, c.y - 4.5..=c.y + 4.5, line);
            for x in [0.5, 4.5] {
                p.circle_filled(c + vec2(x, 0.0), 0.9, color);
            }
        }
        Behavior::Hold => {
            p.vline(left.x, c.y - 4.5..=c.y + 4.5, line);
            p.line_segment([left, right], line);
            arrow(right, 1.0);
        }
        Behavior::Repeat => Icon::Loop.paint(p, r.shrink(2.0), color),
        Behavior::PingPong => {
            p.line_segment([left, right], line);
            arrow(left, -1.0);
            arrow(right, 1.0);
        }
    }
}

/// A button after the last drawing of every layer, with what comes there.
fn tails(app: &mut App, ui: &mut Ui, g: &Grid) {
    let clip = ui.clip_rect();
    ui.set_clip_rect(g.rect.intersect(clip));
    for (row, &idx) in g.rows.iter().enumerate() {
        let l = &app.shot().layers[idx];
        let r = tail_rect(g, l, g.y(row) + ROW / 2.0);
        if !free_timing(l) || !g.rect.intersects(r) || app.timeline.drag.is_some() {
            continue;
        }
        let (now, name) = (l.post, l.name.clone());
        // It takes drags as well, or they would go to the track under it.
        let b = ui.interact(r, Id::unique(("tail", l.id)), Sense::click_and_drag());
        let open = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&b));
        let p = ui.painter();
        let color = match now {
            _ if b.hovered() || open => Color32::WHITE,
            Behavior::None => theme::DIM,
            _ => theme::ACCENT,
        };
        let fill = if b.hovered() || open { theme::HOVER } else { theme::RAISED.gamma_multiply(0.9) };
        p.rect(r, 3.0, fill, Stroke::new(1.0, theme::LINE), StrokeKind::Inside);
        paint_tail(p, r, now, color);
        egui::Popup::menu(&b).show(|ui| {
            ui.weak(format!("After the last drawing of {name}"));
            behaviour_choices(app, ui, idx, false);
            write_out(app, ui, idx);
        });
        b.on_hover_text(format!("After the last drawing: {}. Click to choose", now.label()));
    }
    ui.set_clip_rect(clip);
}

fn track_input(app: &mut App, ui: &mut Ui, g: &Grid) {
    let r = ui.interact(g.rect, Id::unique("tracks"), Sense::click_and_drag());
    let (origin, mods) = ui.input(|i| (i.pointer.press_origin(), i.modifiers));
    let pressed = ui.input(|i| i.pointer.any_pressed()) && r.is_pointer_button_down_on();
    if pressed {
        app.stop();
        let Some(pos) = origin else { return };
        press_track(app, g, pos, mods);
        app.timeline.drag_id += 1;
        app.timeline.pressed = true;
    }
    if r.drag_started_by(egui::PointerButton::Primary) {
        app.timeline.drag = origin.and_then(|o| start_drag(app, g, o, mods));
        app.timeline.drag_mods = mods;
    }
    if r.dragged_by(egui::PointerButton::Primary) {
        if let Some(pos) = r.interact_pointer_pos() {
            // Follow the pointer past the edge.
            let over = (pos.x - g.rect.right()).max(0.0) + (pos.x - g.rect.left()).min(0.0);
            if over != 0.0 {
                app.timeline.scroll.x = (app.timeline.scroll.x + over.clamp(-30.0, 30.0) * 0.4).max(0.0);
                ui.ctx().request_repaint();
            }
            app.timeline.drag_mods = mods;
            drag_track(app, ui, g, pos, mods, false);
        }
    }
    if r.drag_stopped_by(egui::PointerButton::Primary) {
        if let Some(pos) = r.interact_pointer_pos().or(ui.input(|i| i.pointer.latest_pos())) {
            drag_track(app, ui, g, pos, app.timeline.drag_mods, true);
        }
        app.timeline.drag = None;
    }
    if r.clicked() {
        // A click can begin and end within a single frame.
        if let (false, Some(pos)) = (app.timeline.pressed, r.interact_pointer_pos()) {
            press_track(app, g, pos, mods);
        }
        if !mods.shift && !mods.command {
            app.timeline.range = None;
        }
    }
    if !r.is_pointer_button_down_on() {
        app.timeline.pressed = false;
    }
    if r.double_clicked() {
        if let Some((_, None)) = r.interact_pointer_pos().and_then(|p| hit(app, g, p)) {
            app.run(Cmd::NewDrawing, ui.ctx());
        }
    }
    if let Some(p) = r.hover_pos().filter(|_| app.timeline.drag.is_none()) {
        if edge_at(app, g, p, mods).is_some() {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
        }
    }
    let handle = r.hover_pos().filter(|_| app.timeline.drag.is_none()).and_then(|p| handle_at(app, g, p));
    if let Some((_, _, h)) = handle {
        r.clone().on_hover_text_at_pointer(h.tip());
    }
    r.context_menu(|ui| drawing_menu(app, ui));
}

/// Layer and drawing at a position.
fn hit(app: &App, g: &Grid, pos: egui::Pos2) -> Option<(usize, Option<usize>)> {
    let layer = g.rows[g.row(pos.y)?];
    let l = &app.shot().layers[layer];
    let frame = g.frame(pos.x).max(0) as u32;
    Some((layer, if l.folder { None } else { l.locate(frame).map(|(i, _)| i) }))
}

/// The drawing edge that can be dragged at a position.
fn edge_at(app: &App, g: &Grid, pos: egui::Pos2, mods: egui::Modifiers) -> Option<Drag> {
    let layer = g.rows[g.row(pos.y)?];
    let l = &app.shot().layers[layer];
    if !free_timing(l) {
        return None;
    }
    let handle = handle_at(app, g, pos).map(|(_, i, h)| (i, h));
    let b = match handle {
        Some((i, Handle::Begin)) => l.head(i),
        Some((i, Handle::End)) => l.head(i + 1),
        None => {
            let reach = 5.0f32.min(g.cell * 0.3);
            let b = g.boundary(pos.x);
            if (g.x(b as f32) - pos.x).abs() > reach || b < 0 {
                return None;
            }
            b as u32
        }
    };
    // Edges of other selected layers at the same frame come along.
    let others: Vec<usize> = if app.is_picked(layer) { app.drawn() } else { Vec::new() };
    let free = |i: &usize| *i != layer && free_timing(&app.shot().layers[*i]);
    let with = |idx: usize, at: &dyn Fn(&Layer) -> Option<usize>| -> Vec<(usize, usize)> {
        let more = others.iter().filter(|i| free(i)).filter_map(|i| Some((*i, at(&app.shot().layers[*i])?)));
        std::iter::once((layer, idx)).chain(more).collect()
    };
    let starts = |l: &Layer| (0..l.instances.len()).find(|i| l.head(*i) == b);
    let ends = |l: &Layer| (0..l.instances.len()).find(|i| l.head(*i) + l.instances[*i].len == b);
    if let Some((i, Handle::Begin)) = handle {
        return Some(Drag::Over(with(i, &starts), app.project.shots[app.cursor.shot].clone()));
    }
    if handle.is_none() && b == l.start && pos.x >= g.x(b as f32) {
        return Some(Drag::Cut(with(0, &starts)));
    }
    let idx = ends(l)?;
    // With Alt only the cut moves and everything else stays in place.
    if mods.alt && idx + 1 < l.instances.len() {
        return Some(Drag::Cut(with(idx + 1, &starts)));
    }
    Some(Drag::Exposure(with(idx, &ends)))
}

fn press_track(app: &mut App, g: &Grid, pos: egui::Pos2, mods: egui::Modifiers) {
    let frame = g.frame(pos.x).max(0) as u32;
    let Some((layer, inst)) = hit(app, g, pos) else {
        return app.go_to_frame(frame);
    };
    if mods.shift {
        let now = app.cursor.frame;
        if layer != app.cursor.layer {
            // Everything between the two corners.
            app.pick_up_to(layer);
            return app.select_time(now.min(frame)..now.max(frame) + 1);
        }
        if let (Some(to), Some((from, _))) = (inst, app.layer().locate(now)) {
            return app.select_drawings(from.min(to)..=from.max(to));
        }
    }
    let selected = app.timeline.range.is_some() && app.is_picked(layer);
    let kept = selected && inst.is_some_and(|i| app.chosen_on(layer).is_some_and(|r| r.contains(&i)));
    let edge = edge_at(app, g, pos, mods);
    app.make_current(layer);
    let kept = app.timeline.range.clone().filter(|_| kept);
    let frame = match edge {
        Some(Drag::Exposure(list)) => {
            let (l, idx) = (app.layer(), list[0].1);
            l.head(idx) + l.instances[idx].len - 1
        }
        // Also from a little before it.
        Some(Drag::Over(list, _)) => app.layer().head(list[0].1),
        _ => frame,
    };
    app.go_to_frame(frame);
    app.timeline.range = kept;
}

fn start_drag(app: &mut App, g: &Grid, pos: egui::Pos2, mods: egui::Modifiers) -> Option<Drag> {
    if let Some(e) = edge_at(app, g, pos, mods) {
        if matches!(e, Drag::Over(..)) {
            // What floats belongs to the shot that is gone back to.
            app.commit_float();
            return edge_at(app, g, pos, mods);
        }
        return Some(e);
    }
    let Some((layer, inst)) = hit(app, g, pos) else { return Some(Drag::Scrub) };
    let s = app.shot();
    let l = &s.layers[layer];
    let list = app.along_with(layer);
    let several = list.len() > 1;
    let slide = l.folder || mods.command || (inst.is_some() && l.instances.len() == 1 && !several);
    if slide {
        let moves = |l: &Layer| !l.folder && !l.locked && l.timing == Timing::Free;
        let starts: Vec<_> =
            s.leaves(&list).into_iter().filter(|i| moves(&s.layers[*i])).map(|i| (i, s.layers[i].start)).collect();
        let whole = |i: &usize| s.layers[*i].folder || starts.iter().any(|s| s.0 == *i);
        let inside = s.roots(&list).into_iter().flat_map(|r| s.span(r)).filter(whole);
        let keyed = inside.filter(|i| s.layers[*i].motion.is_keyed());
        let motions = keyed.map(|i| (i, s.layers[i].motion.clone())).collect();
        return (!starts.is_empty()).then(|| Drag::Slide { grab: g.frame(pos.x), starts, motions });
    }
    let Some(i) = inst else { return Some(Drag::Scrub) };
    // Copies can be taken from a layer with a locked timing.
    let usable = |i: usize| {
        let l = &s.layers[i];
        !l.folder && !l.locked && (l.timing == Timing::Free || mods.alt)
    };
    if !usable(layer) {
        return Some(Drag::Scrub);
    }
    let own = app.chosen_on(layer).filter(|r| r.contains(&i)).unwrap_or(i..=i);
    let mut from = vec![(layer, own)];
    if several {
        let others = app.drawn().into_iter().filter(|i| *i != layer && usable(*i));
        from.extend(others.filter_map(|i| Some((i, app.chosen_on(i)?))));
    }
    Some(Drag::Drawings { from, grab: g.frame(pos.x) })
}

fn drag_track(app: &mut App, ui: &Ui, g: &Grid, pos: egui::Pos2, mods: egui::Modifiers, done: bool) {
    let key = app.drag_key();
    let line = g.boundary(pos.x).clamp(0, 99_999) as u32;
    match app.timeline.drag.clone() {
        Some(Drag::Exposure(list)) => {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            let keep = app.timeline.range.clone().filter(|r| r.contains(&list[0].1));
            app.edit_keyed("Change exposure", key, |p, c| {
                let s = p.shot_mut(c.shot);
                for (layer, idx) in list.into_iter().rev() {
                    let l = s.layer_mut(layer);
                    let len = line.saturating_sub(l.head(idx)).max(1);
                    l.set_exposure(idx, len);
                    c.frame = l.head(idx) + len - 1;
                }
            });
            app.timeline.range = keep;
        }
        Some(Drag::Cut(list)) => {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            app.edit_keyed("Move cut", key, |p, c| {
                let s = p.shot_mut(c.shot);
                for (layer, idx) in list.into_iter().rev() {
                    let l = s.layer_mut(layer);
                    l.move_cut(idx, line);
                    c.frame = l.head(idx);
                }
            });
        }
        Some(Drag::Over(list, before)) => {
            ui.ctx().set_cursor_icon(CursorIcon::ResizeHorizontal);
            // Before the edit, so that layers that follow see what it does to
            // the shot as it was.
            let shot = app.cursor.shot;
            Arc::make_mut(&mut app.project).shots[shot] = before;
            app.edit_keyed("Change exposure", key, |p, c| {
                let s = p.shot_mut(c.shot);
                for (layer, idx) in list.into_iter().rev() {
                    let l = s.layer_mut(layer);
                    let at = l.begin_at(idx, line);
                    c.frame = l.head(at);
                }
            });
            // There may be fewer drawings now.
            app.timeline.range = None;
        }
        Some(Drag::Slide { grab, starts, motions }) => {
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            let least = starts.iter().map(|s| s.1).min().unwrap_or(0) as i64;
            let by = (g.frame(pos.x) - grab).max(-least);
            app.edit_keyed("Move layer in time", key, |p, c| {
                let s = p.shot_mut(c.shot);
                for (i, start) in &starts {
                    s.layer_mut(*i).start = (*start as i64 + by) as u32;
                }
                for (i, mut m) in motions {
                    m.shift(by as i32);
                    s.layer_mut(i).motion = m;
                }
                c.frame = (grab + by).max(0) as u32;
            });
        }
        Some(Drag::Drawings { from, grab }) => {
            let Some((mut to, _)) = hit(app, g, pos) else { return };
            let layer = from[0].0;
            if from.len() > 1 {
                // Several layers only move in time.
                to = layer;
            }
            let l = &app.shot().layers[to];
            let fixed = app.shot().layers[layer].timing != Timing::Free && !mods.alt;
            if l.folder || l.locked || l.timing != Timing::Free || fixed {
                ui.ctx().set_cursor_icon(CursorIcon::NotAllowed);
                return;
            }
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            let row = |i: usize| g.rows.iter().position(|r| *r == i);
            let by = g.frame(pos.x) - grab;
            // (from, drawings, to, frame or gap)
            let mut plan: Vec<(usize, RangeInclusive<usize>, usize, u32)> = Vec::new();
            if app.prefs.overwrite != mods.shift {
                let layers = &app.shot().layers;
                let least = from.iter().map(|(i, r)| layers[*i].head(*r.start())).min().unwrap_or(0) as i64;
                let by = by.max(-least);
                for (i, r) in from {
                    let l = &layers[i];
                    let at = (l.head(*r.start()) as i64 + by) as u32;
                    if let (false, Some(row)) = (done, row(if i == layer { to } else { i })) {
                        let len: u32 = l.instances[r.clone()].iter().map(|i| i.len).sum();
                        let x = g.x(at as f32)..=g.x((at + len) as f32) - 1.0;
                        let r = Rect::from_x_y_ranges(x, g.y(row) + 2.0..=g.y(row) + ROW - 2.0);
                        let edge = Stroke::new(2.0, theme::ACCENT);
                        let fill = theme::ACCENT.gamma_multiply(0.3);
                        ui.painter_at(g.rect).rect(r, 3.0, fill, edge, StrokeKind::Inside);
                    }
                    plan.push((i, r, if i == layer { to } else { i }, at));
                }
                if done && (by != 0 || to != layer) {
                    drop_over(app, plan, mods.alt);
                }
                return;
            }
            let mut grabbed = line;
            for (i, r) in from {
                let to = if i == layer { to } else { i };
                // The gap between two drawings nearest to the pointer, and for
                // the others nearest to that one.
                let l = &app.shot().layers[to];
                let gaps = (0..=l.instances.len()).map(|i| (i, l.head(i)));
                let Some((gap, head)) = gaps.min_by_key(|(_, h)| h.abs_diff(grabbed)) else { continue };
                if i == layer {
                    grabbed = head;
                }
                if let (false, Some(row)) = (done, row(to)) {
                    let y = egui::Rangef::new(g.y(row) + 1.0, g.y(row) + ROW - 1.0);
                    ui.painter_at(g.rect).vline(g.x(head as f32), y, Stroke::new(3.0, theme::ACCENT));
                }
                let stays = to == i && gap >= *r.start() && gap <= r.end() + 1;
                if !stays || mods.alt {
                    plan.push((i, r, to, gap as u32));
                }
            }
            if done && !plan.is_empty() {
                drop_between(app, plan, mods.alt);
            }
        }
        Some(Drag::Scrub) => scrub_to(app, g.frame(pos.x).clamp(0, 99_999) as u32),
        _ => {}
    }
}

/// Drops drawings into gaps between others, which make room. Each entry says
/// from which layer, which ones, to which layer and into which gap.
fn drop_between(app: &mut App, plan: Vec<(usize, RangeInclusive<usize>, usize, u32)>, copy: bool) {
    app.edit_shot(if copy { "Copy drawings" } else { "Move drawings" }, |s, c| {
        for (from, range, to, gap) in plan.into_iter().rev() {
            let l = s.layer_mut(from);
            let mut at = gap as usize;
            let moved: Vec<Instance> = if copy {
                l.instances[range].iter().map(Instance::copy).collect()
            } else {
                if to == from && at > *range.end() {
                    at -= range.clone().count();
                }
                let moved = l.instances.drain(range).collect();
                if l.instances.is_empty() {
                    l.instances.push(Instance::blank(1));
                }
                moved
            };
            let l = s.layer_mut(to);
            let at = at.min(l.instances.len());
            l.instances.splice(at..at, moved);
            // The one that was grabbed comes last.
            *c = anima_core::history::Cursor { layer: to, frame: l.head(at), ..*c };
        }
    });
}

/// Drops drawings on what is there, without moving anything else. Each entry
/// says from which layer, which ones, to which layer and at which frame.
fn drop_over(app: &mut App, plan: Vec<(usize, RangeInclusive<usize>, usize, u32)>, copy: bool) {
    app.edit_shot(if copy { "Copy drawings" } else { "Move drawings" }, |s, c| {
        for (from, range, to, frame) in plan.into_iter().rev() {
            *c = anima_core::history::Cursor { layer: to, frame, ..*c };
            let l = s.layer_mut(from);
            if !copy && from == to && range.clone().count() == l.instances.len() {
                l.start = frame;
                continue;
            }
            let list = match copy {
                true => l.instances[range].iter().map(Instance::copy).collect(),
                false => l.take_out(range),
            };
            s.layer_mut(to).overwrite(frame, list);
        }
    });
}

fn drawing_menu(app: &mut App, ui: &mut Ui) {
    if app.layer().folder {
        return layer_menu(app, ui, app.cursor.layer);
    }
    for c in [Cmd::NewDrawing, Cmd::InsertDrawing, Cmd::DuplicateDrawing, Cmd::SplitDrawing] {
        commands::item(app, ui, c);
    }
    ui.separator();
    ui.menu_button("Mark as", |ui| {
        for m in [Mark::Key, Mark::Breakdown, Mark::Inbetween, Mark::Fix] {
            commands::item(app, ui, Cmd::MarkAs(m));
        }
        ui.weak("The same again takes the mark away");
    });
    for c in [Cmd::Cut, Cmd::Copy, Cmd::Paste, Cmd::PasteOver, Cmd::Clear, Cmd::CutToLayer, Cmd::CopyToLayer] {
        commands::item(app, ui, c);
    }
    ui.separator();
    commands::item(app, ui, Cmd::DeleteDrawing);
    commands::item(app, ui, Cmd::RemoveDrawing);
    ui.separator();
    ui.menu_button("Timing", |ui| timing::drawing_items(app, ui));
    behaviour_menus(app, ui, app.cursor.layer);
    ui.separator();
    commands::item(app, ui, Cmd::SplitLayer);
    commands::item(app, ui, Cmd::SplitShot);
}

fn behaviour_menus(app: &mut App, ui: &mut Ui, idx: usize) {
    let l = &app.shot().layers[idx];
    if l.timing != Timing::Free {
        return;
    }
    for (label, before) in [("Before the first drawing", true), ("After the last drawing", false)] {
        ui.menu_button(label, |ui| behaviour_choices(app, ui, idx, before));
    }
    write_out(app, ui, idx);
}

/// What there can be before the first drawing or after the last one.
fn behaviour_choices(app: &mut App, ui: &mut Ui, idx: usize, before: bool) {
    let l = &app.shot().layers[idx];
    let (now, label) = if before { (l.pre, "Before the first drawing") } else { (l.post, "After the last drawing") };
    for b in Behavior::ALL {
        let about = match b {
            Behavior::None => "Nothing is there",
            Behavior::Hold => "The drawing stays on",
            Behavior::Repeat => "All drawings again and again, in a loop",
            Behavior::PingPong => "All drawings back and forth",
        };
        if ui.selectable_label(now == b, b.label()).on_hover_text(about).clicked() {
            let list = app.along_with(idx);
            app.edit_shot(label, |s, _| {
                for i in s.leaves(&list) {
                    let l = s.layer_mut(i);
                    if l.timing == Timing::Free {
                        *(if before { &mut l.pre } else { &mut l.post }) = b;
                    }
                }
            });
            ui.close();
        }
    }
}

fn write_out(app: &mut App, ui: &mut Ui, idx: usize) {
    if app.shot().layers[idx].pre != Behavior::None || app.shot().layers[idx].post != Behavior::None {
        let tip = "Turns the repeated drawings into real ones, up to the end of the shot";
        if ui.button("Write out repeats").on_hover_text(tip).clicked() {
            let list = app.along_with(idx);
            app.edit_shot("Write out repeats", |s, _| {
                let end = s.range().end.max(s.len());
                for i in s.leaves(&list) {
                    let old = &s.layers[i];
                    if let Some(l) = old.bake(0, end).filter(|_| old.timing == Timing::Free) {
                        s.layers[i] = Arc::new(Layer { id: old.id, ..l });
                    }
                }
            });
            ui.close();
        }
    }
}

// ---- Layer headers ------------------------------------------------------------

fn layer_bar(app: &mut App, ui: &mut Ui, rect: Rect) {
    ui.painter().rect_filled(rect, 0.0, theme::PANEL);
    let builder = egui::UiBuilder::new()
        .max_rect(rect.shrink2(vec2(6.0, 2.0)))
        .layout(egui::Layout::left_to_right(egui::Align::Center));
    let mut ui = ui.new_child(builder);
    let ui = &mut ui;
    ui.spacing_mut().item_spacing = vec2(3.0, 0.0);
    let idx = app.cursor.layer;
    let l = app.layer();
    let (blend, mut opacity, id) = (l.blend, (l.opacity * 100.0).round(), l.id);
    egui::ComboBox::from_id_salt("blend").width(92.0).height(600.0).selected_text(blend.label()).show_ui(ui, |ui| {
        blend_list(app, ui, idx);
    });
    let field = egui::DragValue::new(&mut opacity).range(0.0..=100.0).suffix("%").max_decimals(0).speed(0.6);
    if ui.add_sized([46.0, 20.0], field).on_hover_text("Layer opacity").changed() {
        let list = app.picked();
        app.edit_keyed("Layer opacity", 0x0A_0000_0000 + id, |p, c| {
            let s = p.shot_mut(c.shot);
            list.into_iter().for_each(|i| s.layer_mut(i).opacity = opacity / 100.0);
        });
    }
    ui.add_space(3.0);
    if app.painting {
        commands::icon(app, ui, Cmd::NewLayer, Icon::Plus, 21.0);
    } else {
        let new = commands::icon(app, ui, Cmd::NewLayer, Icon::Plus, 21.0).on_hover_text("Right-click for presets");
        presets::hint(ui, new.rect);
        new.context_menu(|ui| presets::menu(app, ui));
    }
    commands::icon(app, ui, Cmd::NewFolder, Icon::Folder, 21.0);
    commands::icon(app, ui, Cmd::DeleteLayer, Icon::Trash, 21.0);
}

fn blend_list(app: &mut App, ui: &mut Ui, idx: usize) {
    let l = &app.shot().layers[idx];
    let (now, folder) = (l.blend, l.folder);
    let mut choose = |ui: &mut Ui, b: BlendMode| {
        if ui.selectable_label(now == b, b.label()).clicked() {
            // Only folders can let things through.
            app.edit_picked("Blend mode", |l| {
                l.blend = if l.folder || b != BlendMode::PassThrough { b } else { l.blend }
            });
            ui.close();
        }
    };
    if folder {
        choose(ui, BlendMode::PassThrough);
        ui.separator();
    }
    for (i, group) in BlendMode::GROUPS.iter().enumerate() {
        if i > 0 {
            ui.separator();
        }
        group.iter().for_each(|b| choose(ui, *b));
    }
}

fn headers(app: &mut App, ui: &mut Ui, g: &Grid, area: Rect) {
    ui.painter_at(area).rect_filled(area, 0.0, theme::PANEL);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area));
    ui.set_clip_rect(area.intersect(ui.clip_rect()));
    if layer_rows(app, &mut ui, area, &g.rows, area.top() - g.scroll.y) {
        sounds::headers(app, &mut ui, g, area);
        sounds::film_headers(app, &mut ui, g, area);
    }
}

/// The layers as a panel of their own, for painting.
pub fn layer_list(app: &mut App, ui: &mut Ui) {
    let area = ui.available_rect_before_wrap();
    let bar = area.with_max_y(area.top() + RULER);
    layer_bar(app, ui, bar);
    ui.painter().hline(area.x_range(), bar.bottom(), Stroke::new(1.0, theme::LINE));
    let list = area.with_min_y(bar.bottom() + 1.0);
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(list));
    let mut scroll = egui::ScrollArea::vertical().id_salt("layers").auto_shrink([false, false]);
    if std::mem::take(&mut app.timeline.reveal_layer) {
        let row = app.timeline_rows().iter().position(|r| *r == app.cursor.layer);
        let from = app.dock.scroll;
        if let Some(y) = row.map(|r| r as f32 * ROW).filter(|y| *y < from || y + ROW > from + list.height()) {
            let to = if y < from { y } else { y + ROW - list.height() };
            scroll = scroll.vertical_scroll_offset(to.max(0.0));
        }
    }
    let shown = scroll.show(&mut ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::ZERO;
        let rows = app.timeline_rows();
        // Below them there is a little room to drop things.
        let size = vec2(ui.available_width(), rows.len() as f32 * ROW + 10.0);
        let (all, below) = ui.allocate_exact_size(size, Sense::click());
        if matches!(app.timeline.drag, Some(Drag::Layers)) {
            let y = ui.input(|i| i.pointer.latest_pos()).map_or(list.center().y, |p| p.y);
            let by = (list.top() + 12.0 - y).max(0.0) - (y - list.bottom() + 12.0).max(0.0);
            if by != 0.0 {
                ui.scroll_with_delta(vec2(0.0, by.clamp(-8.0, 8.0)));
                ui.ctx().request_repaint();
            }
        }
        below.context_menu(|ui| {
            commands::item(app, ui, Cmd::NewLayer);
            commands::item(app, ui, Cmd::NewFolder);
        });
        layer_rows(app, ui, all.intersect(ui.clip_rect()), &rows, all.top());
    });
    app.dock.scroll = shown.state.clamped_offset().y;
}

/// The rows with the names of the layers, the first of them at `top`. False if
/// the stack was changed, as what is known about it is out of date then.
fn layer_rows(app: &mut App, ui: &mut Ui, area: Rect, rows: &[usize], top: f32) -> bool {
    let shot = app.project.shots[app.cursor.shot].clone();
    let picked = app.picked();
    let mods = ui.input(|i| i.modifiers);

    for (row, &idx) in rows.iter().enumerate() {
        let rect = Rect::from_min_size(pos2(area.left(), top + row as f32 * ROW), vec2(area.width(), ROW));
        if !rect.intersects(area) {
            continue;
        }
        let l = &shot.layers[idx];
        let r = ui.interact(rect.intersect(area), Id::unique(("layer", l.id)), Sense::click_and_drag());
        header(app, ui, rect, idx, l, &r, picked.contains(&idx));
        if r.clicked() {
            match () {
                _ if mods.command => app.toggle_layer(idx),
                _ if mods.shift => app.pick_up_to(idx),
                _ => app.only_layer(idx),
            }
        }
        if r.secondary_clicked() {
            app.make_current(idx);
        }
        if r.double_clicked() && !mods.command && !mods.shift {
            app.rename_layer(idx);
        }
        if r.drag_started_by(egui::PointerButton::Primary) {
            app.make_current(idx);
            app.timeline.drag = Some(Drag::Layers);
        }
        r.context_menu(|ui| layer_menu(app, ui, idx));
        if app.shot().layers.len() != shot.layers.len() {
            return false;
        }
    }
    reorder(app, ui, area, rows, top, &shot);
    true
}

/// Dragging layers to another place.
fn reorder(app: &mut App, ui: &mut Ui, area: Rect, rows: &[usize], top: f32, shot: &Shot) {
    let Some(Drag::Layers) = app.timeline.drag else { return };
    let Some(pos) = ui.input(|i| i.pointer.latest_pos()) else { return };
    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    let slot = ((pos.y - top) / ROW).round().clamp(0.0, rows.len() as f32) as usize;
    // The gap below row `slot - 1`, counted from the bottom of the stack.
    let gap = match rows.get(slot) {
        Some(below) => below + 1,
        None => 0,
    };
    let list = shot.roots(&app.picked());
    if list.iter().map(|i| shot.span(*i)).any(|s| s.contains(&gap) && gap != s.start) {
        return; // into itself
    }
    let (min, max) = shot.gap_depths(gap);
    let want = ((pos.x - area.left() - 30.0) / 12.0).round().max(0.0) as u8;
    let depth = want.clamp(min, max);
    let y = top + slot as f32 * ROW;
    let x = area.left() + 24.0 + depth as f32 * 12.0;
    ui.painter().line_segment([pos2(x, y), pos2(area.right(), y)], Stroke::new(2.0, theme::ACCENT));
    ui.painter().circle_stroke(pos2(x, y), 3.0, Stroke::new(2.0, theme::ACCENT));
    if ui.input(|i| i.pointer.any_released()) {
        app.timeline.drag = None;
        let mut moved = shot.clone();
        moved.move_layers(&list, gap, depth);
        let order = |s: &Shot| s.layers.iter().map(|l| (l.id, l.depth)).collect::<Vec<_>>();
        if order(&moved) != order(shot) {
            let id = shot.layers[app.cursor.layer].id;
            app.edit_shot("Move layer", |s, c| {
                s.move_layers(&list, gap, depth);
                c.layer = s.find(id).unwrap_or(c.layer);
            });
        }
    }
}

fn header(app: &mut App, ui: &mut Ui, rect: Rect, idx: usize, l: &Layer, r: &Response, picked: bool) {
    let current = idx == app.cursor.layer;
    let p = ui.painter().clone();
    if current {
        p.rect_filled(rect, 0.0, theme::RAISED);
    } else if picked {
        p.rect_filled(rect, 0.0, theme::RAISED.gamma_multiply(0.75));
    } else if r.hovered() {
        p.rect_filled(rect, 0.0, Color32::from_rgb(36, 37, 41));
    }
    p.hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, theme::LINE));
    let tag = Rect::from_min_size(rect.min, vec2(4.0, ROW - 1.0));
    p.rect_filled(tag, 0.0, theme::TAGS[l.tag as usize % theme::TAGS.len()]);
    if picked && app.several() {
        // The current one stands out from the others that are selected.
        let color = if current { theme::ACCENT } else { theme::ACCENT.gamma_multiply(0.45) };
        p.rect_stroke(rect.shrink2(vec2(0.5, 0.5)), 0.0, Stroke::new(1.0, color), StrokeKind::Inside);
    }

    let square = |x: f32, size: f32| Rect::from_center_size(pos2(x, rect.center().y), Vec2::splat(size));
    let button = |ui: &mut Ui, at: Rect, name: &str, icon: Icon, on: bool, color: Option<Color32>, tip: &str| {
        let r = ui.interact(at, Id::unique((name, l.id)), Sense::click());
        if r.hovered() {
            ui.painter().rect_filled(at, 3.0, theme::HOVER);
        }
        let color = color.unwrap_or(if on { theme::ACCENT } else { theme::DIM.gamma_multiply(0.45) });
        icon.paint(ui.painter(), at.shrink(2.0), color);
        r.on_hover_text(tip).clicked()
    };

    let eye = if l.visible { (Icon::Eye, theme::TEXT) } else { (Icon::EyeOff, theme::DIM.gamma_multiply(0.6)) };
    if button(ui, square(rect.left() + 17.0, 20.0), "eye", eye.0, false, Some(eye.1), "Show / hide (Shift: only this)")
    {
        let solo = ui.input(|i| i.modifiers.shift);
        let (list, on) = (app.along_with(idx), !l.visible);
        app.edit_shot("Show / hide layer", |s, _| {
            if solo {
                return layers::show_only(s, &list);
            }
            list.iter().for_each(|i| s.layer_mut(*i).visible = on);
        });
    }

    let mut x = rect.left() + 32.0 + l.depth as f32 * 12.0;
    if l.clip {
        Icon::Clip.paint(&p, square(x + 6.0, 14.0), theme::ACCENT);
        x += 16.0;
    }
    if l.coloring.is_some() {
        Icon::Fill.paint(&p, square(x + 7.0, 15.0), theme::ACCENT);
        x += 18.0;
    }
    if l.timing != Timing::Free && !app.painting {
        let icon = if l.timing == Timing::Locked { Icon::Clock } else { Icon::Link };
        let tip = app.timing_note(idx).unwrap_or_default();
        if button(ui, square(x + 8.0, 18.0), "timing", icon, true, None, &tip) {
            app.set_timing(&[idx], Timing::Free);
        }
        x += 20.0;
    }
    if l.folder {
        let icon = if app.is_folder_open(l) { Icon::FolderOpen } else { Icon::Folder };
        if button(ui, square(x + 9.0, 20.0), "fold", icon, false, Some(theme::TEXT), "Open / close folder") {
            app.fold(idx);
        }
        x += 23.0;
    } else if app.painting {
        x = layer_picture(app, ui, rect, x, idx, l);
    }

    let mut right = rect.right() - 13.0;
    let lock = if l.locked { Icon::Lock } else { Icon::Unlock };
    if button(ui, square(right, 19.0), "lock", lock, l.locked, None, "Lock layer") {
        let (list, on) = (app.along_with(idx), !l.locked);
        app.edit_shot("Lock layer", |s, _| list.iter().for_each(|i| s.layer_mut(*i).locked = on));
    }
    right -= 20.0;
    if !l.folder {
        if !app.painting {
            let tip = "Keep this layer on the light table while drawing on others";
            if button(ui, square(right, 19.0), "light", Icon::Light, l.light_table, None, tip) {
                let on = !l.light_table;
                app.along_with(idx).into_iter().for_each(|i| app.tweak_layer(i, |l| l.light_table = on));
            }
            right -= 20.0;
        }
        if button(ui, square(right, 19.0), "alpha", Icon::Alpha, l.alpha_lock, None, "Lock transparency") {
            let (list, on) = (app.along_with(idx), !l.alpha_lock);
            app.edit_shot("Lock transparency", |s, _| list.iter().for_each(|i| s.layer_mut(*i).alpha_lock = on));
        }
        right -= 14.0;
    }

    let name = Rect::from_min_max(pos2(x, rect.top() + 6.0), pos2(right, rect.bottom() - 6.0));
    if matches!(&app.timeline.rename, Some((Rename::Layer(id), ..)) if *id == l.id) {
        if let Some(name) = rename_field(app, ui, name) {
            app.edit_layer("Rename layer", idx, |l| l.name = name);
        }
        return;
    }
    let shown = app.shot().shown(idx);
    let color = if !shown { theme::DIM.gamma_multiply(0.7) } else { theme::TEXT };
    let clip = p.with_clip_rect(name.expand2(vec2(0.0, 6.0)).intersect(p.clip_rect()));
    // Blend mode and opacity only when they are not the usual ones.
    let mut note = Vec::new();
    if l.opacity < 0.995 {
        note.push(format!("{:.0}%", l.opacity * 100.0));
    }
    if l.blend != BlendMode::Normal && l.blend != BlendMode::PassThrough {
        note.push(l.blend.label().to_owned());
    }
    // Its group, unless that is the one of the folder.
    let group = groups::of(&app.project, app.cursor.shot, idx).filter(|g| g.2 && !app.painting);
    let font = FontId::proportional(12.0);
    if note.is_empty() && group.is_none() {
        clip.text(name.left_center(), Align2::LEFT_CENTER, &l.name, font, color);
    } else {
        clip.text(name.left_center() - vec2(0.0, 6.0), Align2::LEFT_CENTER, &l.name, font, color);
        let small = FontId::proportional(9.5);
        let mut at = name.left_center() + vec2(0.0, 8.0);
        if let Some((name, color, _)) = group {
            let text = clip.layout_no_wrap(name, small.clone(), Color32::WHITE);
            let chip = Rect::from_min_size(at - vec2(0.0, 5.5), text.size() + vec2(8.0, 1.0));
            clip.rect_filled(chip, 3.0, color.gamma_multiply(0.75));
            clip.galley(chip.min + vec2(4.0, 0.5), text, Color32::WHITE);
            at.x = chip.right() + 5.0;
        }
        clip.text(at, Align2::LEFT_CENTER, note.join("  "), small, theme::DIM);
    }
}

/// A small picture of what the layer has at this frame, and of how many
/// drawings that is one. Returns where the rest of the row begins.
fn layer_picture(app: &mut App, ui: &mut Ui, rect: Rect, x: f32, idx: usize, l: &Layer) -> f32 {
    let canvas = app.project.canvas();
    let h = ROW - 9.0;
    let w = (h * canvas.width() as f32 / canvas.height().max(1) as f32).clamp(16.0, 46.0);
    let card = Rect::from_min_size(pos2(x, rect.center().y - h / 2.0 - 0.5), vec2(w, h));
    let paper = app.project.background.map_or(theme::SUNKEN, |[r, g, b]| Color32::from_rgb(r, g, b));
    let dim = if app.cursor.layer < app.shot().layers.len() && l.visible { 1.0 } else { 0.4 };
    let p = ui.painter().clone();
    p.rect_filled(card, 1.0, paper.gamma_multiply(dim));
    if let Some(i) = l.resolve(app.cursor.frame) {
        if let Some((t, _)) = app.thumbs.drawing(&l.instances[i].image, canvas) {
            p.image(t, card, theme::uv(), Color32::WHITE.gamma_multiply(dim));
        }
    }
    p.rect_stroke(card, 1.0, Stroke::new(1.0, theme::LINE), StrokeKind::Outside);
    let mods = ui.input(|i| i.modifiers);
    if mods.command {
        // As in Photoshop: what is painted becomes the selection.
        let r = ui.interact(card, Id::unique(("paint of", l.id)), Sense::click());
        let how = match (mods.shift, mods.alt) {
            (true, _) => Combine::Add,
            (_, true) => Combine::Subtract,
            _ => Combine::Replace,
        };
        if r.on_hover_cursor(CursorIcon::PointingHand).on_hover_text("Select what is painted").clicked() {
            app.select_paint(idx, how);
        }
    }
    let n = l.instances.len();
    if n > 1 {
        let text = p.layout_no_wrap(n.to_string(), FontId::proportional(9.5), Color32::WHITE);
        let size = text.size() + vec2(6.0, 0.0);
        let chip = Rect::from_min_size(card.max - size + vec2(3.0, 2.0), size);
        p.rect_filled(chip, 3.0, theme::ACCENT_DIM);
        p.galley(chip.min + vec2(3.0, 0.0), text, Color32::WHITE);
        let tip = format!("{n} drawings over time. You paint on the one you see; the others are in Animate.");
        ui.interact(chip, Id::unique(("count", l.id)), Sense::hover()).on_hover_text(tip);
    }
    card.right() + 8.0
}

/// The same for painting, where there is no time.
fn paint_layer_menu(app: &mut App, ui: &mut Ui, idx: usize) {
    let folder = app.shot().layers[idx].folder;
    for c in [Cmd::RenameLayer, Cmd::DuplicateLayer, Cmd::DeleteLayer] {
        commands::item(app, ui, c);
    }
    ui.separator();
    for c in [Cmd::NewLayer, Cmd::NewFolder, Cmd::GroupLayer] {
        commands::item(app, ui, c);
    }
    if folder && ui.button("Remove folder, keep layers").clicked() {
        app.edit_shot("Ungroup", |s, _| s.ungroup(idx));
        ui.close();
        return;
    }
    ui.separator();
    for c in [Cmd::MergeDown, Cmd::ClipLayer, Cmd::SoloLayer] {
        commands::item(app, ui, c);
    }
    ui.separator();
    look_menus(app, ui, idx);
}

fn layer_menu(app: &mut App, ui: &mut Ui, idx: usize) {
    app.make_current(idx);
    if app.painting {
        return paint_layer_menu(app, ui, idx);
    }
    let folder = app.shot().layers[idx].folder;
    if ui.button("Rename").clicked() {
        app.rename_layer(idx);
        ui.close();
    }
    commands::item(app, ui, Cmd::DuplicateLayer);
    commands::item(app, ui, Cmd::DeleteLayer);
    ui.separator();
    commands::item(app, ui, Cmd::NewLayer);
    ui.menu_button("New layer from a preset", |ui| presets::menu(app, ui));
    commands::item(app, ui, Cmd::GroupLayer);
    if folder && ui.button("Remove folder, keep layers").clicked() {
        app.edit_shot("Ungroup", |s, _| s.ungroup(idx));
        ui.close();
        return;
    }
    commands::item(app, ui, Cmd::MergeDown);
    commands::item(app, ui, Cmd::ClipLayer);
    commands::item(app, ui, Cmd::SoloLayer);
    ui.separator();
    if app.shot().layers[idx].coloring.is_some() {
        colouring_menu(app, ui, idx);
    } else {
        commands::item(app, ui, Cmd::NewColorLayer);
    }
    ui.separator();
    if !folder {
        if app.shot().layers[idx].coloring.is_none() {
            ui.menu_button("Timing", |ui| timing::layer_items(app, ui, idx));
        }
        behaviour_menus(app, ui, idx);
        commands::item(app, ui, Cmd::SplitLayer);
        ui.separator();
    }
    ui.menu_button("Group", |ui| groups::menu(app, ui, idx));
    look_menus(app, ui, idx);
}

fn look_menus(app: &mut App, ui: &mut Ui, idx: usize) {
    ui.menu_button("Blend mode", |ui| blend_list(app, ui, idx));
    ui.menu_button("Colour label", |ui| {
        for (i, (name, color)) in theme::TAG_NAMES.iter().zip(theme::TAGS).enumerate() {
            let on = app.shot().layers[idx].tag as usize == i;
            let r = ui.selectable_label(on, format!("      {name}"));
            let dot = r.rect.left_center() + vec2(13.0, 0.0);
            ui.painter().circle_filled(dot, 5.0, color);
            if r.clicked() {
                app.edit_picked("Colour label", |l| l.tag = i as u8);
                ui.close();
            }
        }
    });
}

/// For layers that colour in lines.
fn colouring_menu(app: &mut App, ui: &mut Ui, idx: usize) {
    commands::item(app, ui, Cmd::CarryColors);
    ui.menu_button("Lines from", |ui| {
        let shot = app.project.shots[app.cursor.shot].clone();
        let now = shot.layers[idx].coloring.as_ref().map_or(Vec::new(), |c| c.lines.clone());
        for l in shot.layers.iter().rev().filter(|l| l.coloring.is_none()) {
            let mut on = now.contains(&l.id);
            if ui.checkbox(&mut on, &l.name).changed() {
                app.edit_layer("Choose lines", idx, |c| {
                    if let Some(c) = &mut c.coloring {
                        c.lines.retain(|i| *i != l.id);
                        c.lines.extend(on.then_some(l.id));
                    }
                });
            }
        }
    });
    let tip = "Keeps the colours as they are now, as drawings to paint on";
    if ui.button("Turn into a normal layer").on_hover_text(tip).clicked() {
        let area = app.project.stage(app.shot());
        app.edit_shot("Turn into a normal layer", |s, _| s.bake_coloring(idx, area));
        ui.close();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_lie_in_opposite_corners() {
        let r = Rect::from_min_size(pos2(10.0, 5.0), vec2(40.0, 28.0));
        let [a, b] = Handle::ALL.map(|h| h.rect(r).unwrap());
        assert_eq!((a.min, b.max), (r.min, r.max));
        assert!(!a.intersects(b));
        let narrow = Rect::from_min_size(r.min, vec2(8.0, 28.0));
        assert!(Handle::ALL.iter().all(|h| h.rect(narrow).is_none()));
    }
}

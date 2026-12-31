//! The tracks of the film.

use super::drag::{self, Live};
use super::{from_timecode, timecode, Do, Tool};
use crate::app::App;
use crate::commands::{self, Cmd};
use crate::glide::{self, closer, Step};
use crate::theme::{self, Icon};
use anima_core::camera::untouched;
use anima_core::film::{Cut, Edge, Place, Source, Strip, Track, Trim};
use anima_core::sound::Audio;
use anima_core::Shot;
use egui::{pos2, vec2, Align2, Color32, FontId, Id, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind};
use egui::{Ui, Vec2};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub const HEAD: f32 = 168.0;
const RULER: f32 = 26.0;
/// Between the pictures and the sounds.
const SPLIT: f32 = 5.0;
const NAME: f32 = 15.0;
/// Clips that are not even this wide are only a bit of colour.
const TINY: f32 = 7.0;
const CELL: std::ops::RangeInclusive<f32> = 0.002..=60.0;
const HEIGHT: std::ops::RangeInclusive<f32> = 26.0..=160.0;

const SHOT: Color32 = Color32::from_rgb(70, 84, 122);
const MOVIE: Color32 = Color32::from_rgb(58, 104, 112);
/// Scenes, which are projects of their own.
const SCENE: Color32 = Color32::from_rgb(98, 102, 58);
const PICTURE: Color32 = Color32::from_rgb(104, 88, 62);
const TITLE: Color32 = Color32::from_rgb(112, 74, 104);
pub const SOUND: Color32 = Color32::from_rgb(52, 96, 84);
pub const WAVE: Color32 = Color32::from_rgb(150, 214, 190);

#[derive(Clone, Copy, PartialEq)]
enum Rename {
    Track(Place),
    Version,
}

pub struct View {
    pub scroll: Vec2,
    /// Points per frame.
    pub cell: f32,
    /// Show all of the film next time.
    pub fit: bool,
    /// Show only these frames next time.
    pub fit_to: Option<(f32, f32)>,
    /// Bring the playhead into view.
    pub reveal: bool,
    pub live: Option<Live>,
    /// The film as it was when somebody took hold of the ruler.
    pub ruler: Option<Arc<Cut>>,
    /// What the menu that is open is about.
    pub under: Option<drag::Hit>,
    pub drags: u64,
    /// The marker that is being named.
    pub naming: Option<(u32, String, bool)>,
    rename: Option<(Rename, String, bool)>,
    /// Where the tracks were last.
    pub body: Rect,
}

impl Default for View {
    fn default() -> Self {
        View {
            scroll: Vec2::ZERO,
            cell: 4.0,
            fit: true,
            fit_to: None,
            reveal: false,
            live: None,
            ruler: None,
            under: None,
            drags: 0,
            naming: None,
            rename: None,
            body: Rect::NOTHING,
        }
    }
}

impl View {
    /// Changes that come from the same drag are one step to undo.
    pub fn drag_key(&self) -> u64 {
        0x60_0000_0000 + self.drags
    }

    /// Zooms around a frame if it is in view, or else around the middle.
    pub fn zoom_by(&mut self, k: f32, frame: u32) {
        let x = self.body.left() + frame as f32 * self.cell - self.scroll.x;
        let at = if self.body.x_range().contains(x) { x } else { self.body.center().x };
        self.zoom_at(at, k);
    }

    pub fn zoom_at(&mut self, x: f32, k: f32) {
        let f = (x - self.body.left() + self.scroll.x) / self.cell;
        self.cell = (self.cell * k).clamp(*CELL.start(), *CELL.end());
        self.scroll.x = (f * self.cell - (x - self.body.left())).max(0.0);
        self.fit = false;
    }

    /// Shows this part of the film.
    pub fn zoom_to(&mut self, a: f32, b: f32) {
        self.cell = (self.body.width() / (b - a).max(1.0)).clamp(*CELL.start(), *CELL.end());
        self.scroll.x = (a * self.cell).max(0.0);
    }

    /// The frames on both sides of what is being trimmed.
    pub fn sides(&self, cut: &Cut) -> Option<(Option<u32>, Option<u32>)> {
        let live = self.live.as_ref().filter(|l| l.moved)?;
        live.sides(cut)
    }
}

/// Where a track is.
#[derive(Clone, Copy)]
pub struct Row {
    pub at: Place,
    pub top: f32,
    pub height: f32,
}

/// Where everything is, for one frame of the screen.
pub struct Grid {
    pub rect: Rect,
    pub cell: f32,
    pub scroll: f32,
    pub rows: Vec<Row>,
}

impl Grid {
    pub fn x(&self, frame: f64) -> f32 {
        self.rect.left() + (frame * self.cell as f64 - self.scroll as f64) as f32
    }
    pub fn frame(&self, x: f32) -> f64 {
        (x - self.rect.left() + self.scroll) as f64 / self.cell as f64
    }
    pub fn row_at(&self, y: f32) -> Option<Row> {
        self.rows.iter().find(|r| (r.top..r.top + r.height).contains(&y)).copied()
    }
    pub fn strip(&self, at: Place, s: &Strip) -> Option<Rect> {
        let r = self.rows.iter().find(|r| r.at == at)?;
        Some(Rect::from_x_y_ranges(
            self.x(s.start as f64)..=self.x(s.end() as f64),
            r.top + 1.0..=r.top + r.height - 1.0,
        ))
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(0.0);
    egui::Panel::bottom("film-timeline")
        .resizable(true)
        .default_size(330.0)
        .size_range(150.0..=800.0)
        .frame(frame)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            app.glide.around(glide::View::Film, ui.max_rect());
            toolbar(app, ui);
            tracks(app, ui);
        });
}

fn separator(ui: &mut Ui) {
    ui.add_space(5.0);
    let (r, _) = ui.allocate_exact_size(vec2(1.0, 18.0), Sense::hover());
    ui.painter().rect_filled(r, 0.0, theme::RAISED);
    ui.add_space(5.0);
}

fn toolbar(app: &mut App, ui: &mut Ui) {
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
            for (tool, icon) in Tool::ALL {
                commands::icon(app, ui, Cmd::Film(Do::Use(tool)), icon, 24.0);
            }
            separator(ui);
            commands::icon(app, ui, Cmd::Film(Do::Snap), Icon::Magnet, 24.0);
            commands::icon(app, ui, Cmd::Film(Do::Linked), Icon::Link, 24.0);
            separator(ui);
            for (d, icon) in [(Do::Split, Icon::Cut), (Do::Dissolve, Icon::Dissolve), (Do::Marker, Icon::Marker)] {
                commands::icon(app, ui, Cmd::Film(d), icon, 24.0);
            }
            separator(ui);
            for (d, icon) in [(Do::NewShot, Icon::Plus), (Do::Title, Icon::Text), (Do::Record, Icon::Mic)] {
                let r = commands::icon(app, ui, Cmd::Film(d), icon, 24.0);
                if d == Do::Record {
                    r.context_menu(|ui| {
                        ui.checkbox(&mut app.prefs.film.hear, "Hear the film while recording");
                        ui.weak("With headphones, or the microphone hears it too");
                    });
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing = vec2(2.0, 0.0);
                commands::icon(app, ui, Cmd::Film(Do::Mixer), Icon::Mixer, 24.0);
                separator(ui);
                commands::icon(app, ui, Cmd::Film(Do::ZoomFit), Icon::Fit, 24.0);
                commands::icon(app, ui, Cmd::Film(Do::ZoomIn), Icon::Plus, 24.0);
                commands::icon(app, ui, Cmd::Film(Do::ZoomOut), Icon::Minus, 24.0);
                ui.add_space(8.0);
                versions(app, ui);
            });
        });
    });
}

/// The versions of the film.
pub(super) fn versions(app: &mut App, ui: &mut Ui) {
    if let Some((Rename::Version, ..)) = app.film.view.rename {
        let (r, _) = ui.allocate_exact_size(vec2(130.0, 22.0), Sense::hover());
        if let Some(name) = rename_field(app, ui, r) {
            app.edit_cut("Rename edit", 0, |_, c| c.name = name);
        }
        return;
    }
    let cut = app.cut();
    ui.menu_button(cut.name.clone(), |ui| {
        ui.set_min_width(220.0);
        let mut names: Vec<String> = app.project.cuts.iter().map(|c| c.name.clone()).collect();
        if names.is_empty() {
            names.push(cut.name.clone());
        }
        for (i, name) in names.iter().enumerate() {
            let current = i == app.project.cut || names.len() == 1;
            if ui.selectable_label(current, name).clicked() {
                if current {
                    return ui.close();
                }
                app.stop_film();
                app.edit("Switch to another edit", |p, _| p.cut = i);
                app.film.view.fit = true;
                app.prepare_film();
                ui.close();
            }
        }
        ui.separator();
        commands::item(app, ui, Cmd::Film(Do::Version));
        if ui.button("Rename…").clicked() {
            app.film.view.rename = Some((Rename::Version, cut.name.clone(), true));
            ui.close();
        }
        if ui.add_enabled(names.len() > 1, egui::Button::new("Delete this edit")).clicked() {
            app.stop_film();
            app.edit("Delete edit", |p, _| {
                p.cuts.remove(p.cut);
                p.cut = p.cut.min(p.cuts.len() - 1);
            });
            ui.close();
        }
    })
    .response
    .on_hover_text("Versions of the edit. The shots are the same in all of them");
}

fn rename_field(app: &mut App, ui: &mut Ui, rect: Rect) -> Option<String> {
    let mut edit = app.film.view.rename.take()?;
    match name_field(ui, rect, &mut edit.1, &mut edit.2) {
        Typed::Still => app.film.view.rename = Some(edit),
        Typed::Dropped => {}
        Typed::Done => return Some(edit.1.trim().to_owned()).filter(|n| !n.is_empty()),
    }
    None
}

pub(super) enum Typed {
    Still,
    Done,
    Dropped,
}

pub(super) fn name_field(ui: &mut Ui, rect: Rect, text: &mut String, fresh: &mut bool) -> Typed {
    let field = egui::TextEdit::singleline(text).font(FontId::proportional(12.0)).margin(vec2(4.0, 2.0));
    let r = ui.put(rect, field);
    if std::mem::take(fresh) {
        r.request_focus();
        theme::select_all(ui.ctx(), r.id, text.chars().count());
        return Typed::Still;
    }
    match (r.lost_focus(), ui.input(|i| i.key_pressed(egui::Key::Escape))) {
        (false, _) => Typed::Still,
        (true, true) => Typed::Dropped,
        (true, false) => Typed::Done,
    }
}

// ---- Tracks --------------------------------------------------------------------

fn tracks(app: &mut App, ui: &mut Ui) {
    let area = ui.available_rect_before_wrap();
    ui.advance_cursor_after_rect(area);
    if area.height() < RULER + 10.0 {
        return;
    }
    let (top, below) = area.split_top_bottom_at_y(area.top() + RULER);
    let (corner, ruler) = top.split_left_right_at_x(area.left() + HEAD);
    let (heads, body) = below.split_left_right_at_x(area.left() + HEAD);
    ui.painter().rect_filled(area, 0.0, theme::PANEL);
    ui.painter().rect_filled(body, 0.0, theme::SUNKEN);
    app.film.view.body = body;

    let cut = app.cut();
    let (v, a) = (app.prefs.film.video, app.prefs.film.audio);
    let high = v * cut.video.len() as f32 + SPLIT + a * cut.audio.len() as f32;
    navigate(app, ui, below, body, &cut, high);
    let (view, rows) = (&app.film.view, rows(app, body));
    let mut g = Grid { rect: body, cell: view.cell, scroll: view.scroll.x, rows };

    paint_rows(app, ui, &g, &cut);
    drag::input(app, ui, &g);
    // It may have been changed just now, and have fewer tracks.
    let cut = app.cut();
    g.rows.retain(|r| cut.has_track(r.at));
    paint_strips(app, ui, &g, &cut);
    super::record::paint(app, ui, &g);
    drag::paint(app, ui, &g, &cut);
    ruler_input(app, ui, &g, ruler);
    let cut = app.cut();
    paint_ruler(app, ui, &g, ruler, &cut);
    paint_head(app, ui, &g, area);
    headers(app, ui, &g, heads, &cut);
    corner_time(app, ui, corner);
    scrollbar(app, ui, &g, &cut);
    ui.painter().vline(body.left(), area.y_range(), Stroke::new(1.0, theme::LINE));
    ui.painter().hline(area.x_range(), body.top(), Stroke::new(1.0, theme::LINE));
}

/// Where the tracks are, from above to below.
pub(super) fn rows(app: &App, body: Rect) -> Vec<Row> {
    let (cut, v, a) = (app.cut(), app.prefs.film.video, app.prefs.film.audio);
    let high = v * cut.video.len() as f32 + SPLIT + a * cut.audio.len() as f32;
    // If there is room, a bit of it above the uppermost track.
    let mut y = body.top() - app.film.view.scroll.y + (body.height() - high - 14.0).clamp(0.0, 22.0);
    let mut rows = Vec::new();
    for track in (0..cut.video.len()).rev() {
        rows.push(Row { at: Place::video(track), top: y, height: v });
        y += v;
    }
    y += SPLIT;
    for track in 0..cut.audio.len() {
        rows.push(Row { at: Place::audio(track), top: y, height: a });
        y += a;
    }
    rows
}

fn navigate(app: &mut App, ui: &Ui, area: Rect, body: Rect, cut: &Cut, high: f32) {
    let hovered = ui.rect_contains_pointer(area) && !egui::Popup::is_any_open(ui.ctx());
    let playing = app.film.play.as_ref().is_some_and(|p| !p.source);
    let frame = app.film.frame;
    let t = &mut app.film.view;
    match app.glide.step(glide::View::Film, area) {
        Some(Step::Pan(by)) => t.scroll -= by,
        Some(Step::Zoom(from, by)) => t.zoom_at(from.x, closer(by.x + by.y)),
        None => {}
    }
    if hovered {
        let pointer = ui.input(|i| i.pointer.hover_pos()).unwrap_or(body.center());
        for e in ui.input(|i| i.events.clone()) {
            let egui::Event::MouseWheel { unit, delta, modifiers, .. } = e else {
                if let egui::Event::Zoom(z) = e {
                    t.zoom_at(pointer.x, z);
                }
                continue;
            };
            let k = if unit == egui::MouseWheelUnit::Point { 1.0 } else { 40.0 };
            if modifiers.command || modifiers.alt {
                t.zoom_at(pointer.x, ((delta.y + delta.x) * k * 0.004).exp());
            } else if modifiers.shift || high <= body.height() - 14.0 {
                // With nothing to see above or below, the wheel goes along.
                t.scroll.x -= (delta.x + delta.y) * k;
            } else {
                t.scroll -= delta * k;
            }
        }
    }
    if std::mem::take(&mut t.fit) {
        t.zoom_to(0.0, (cut.len().max(24) as f32) * 1.06);
    }
    if let Some((a, b)) = t.fit_to.take() {
        let room = (b - a) * 0.03;
        t.zoom_to((a - room).max(0.0), b + room);
    }
    if std::mem::take(&mut t.reveal) && !ui.input(|i| i.pointer.any_down()) {
        let (x, w) = (frame as f32 * t.cell, body.width());
        if x < t.scroll.x {
            t.scroll.x = x - if playing { 0.0 } else { w * 0.1 };
        } else if x + 2.0 > t.scroll.x + w {
            // During playback turn the page instead of creeping along.
            t.scroll.x = if playing { x } else { x - w * 0.9 };
        }
    }
    t.scroll.y = t.scroll.y.min(high + 14.0 - body.height()).max(0.0);
    t.scroll.x = t.scroll.x.max(0.0);
}

fn scrollbar(app: &mut App, ui: &mut Ui, g: &Grid, cut: &Cut) {
    let (width, t) = (g.rect.width(), &mut app.film.view);
    let seen = t.scroll.x / t.cell..(t.scroll.x + width) / t.cell;
    let total = cut.len() as f32 * 1.06;
    if let Some(s) = glide::bar(ui, Id::unique("film-scroll"), g.rect, seen, total) {
        t.zoom_to(s.from, s.to);
        if s.left {
            t.scroll.x = (s.to * t.cell - width).max(0.0);
        }
        t.fit = false;
    }
}

fn paint_rows(app: &App, ui: &Ui, g: &Grid, cut: &Cut) {
    let p = ui.painter_at(g.rect);
    for row in &g.rows {
        let r = Rect::from_x_y_ranges(g.rect.x_range(), row.top..=row.top + row.height);
        let shade = if row.at.video { Color32::from_rgb(25, 26, 29) } else { Color32::from_rgb(23, 26, 27) };
        p.rect_filled(r, 0.0, shade);
        p.hline(r.x_range(), r.bottom(), Stroke::new(1.0, theme::LINE));
    }
    if let Some((at, frame)) = app.film.gap {
        let tracks = if at.video { &cut.video } else { &cut.audio };
        let gap = tracks.get(at.track).and_then(|t| t.gap(frame)).filter(|r| r.end != u32::MAX);
        if let (Some(gap), Some(row)) = (gap, g.rows.iter().find(|r| r.at == at)) {
            let x = g.x(gap.start as f64)..=g.x(gap.end as f64);
            let r = Rect::from_x_y_ranges(x, row.top + 1.0..=row.top + row.height - 1.0);
            p.rect_filled(r, 2.0, theme::ACCENT.gamma_multiply(0.25));
            p.rect_stroke(r, 2.0, Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
        }
    }
    // What is left out when there are marks.
    if let Some((a, b)) = cut.marks {
        let dark = Color32::from_black_alpha(70);
        let (a, b) = (g.x(a as f64), g.x(b as f64 + 1.0));
        p.rect_filled(Rect::from_x_y_ranges(g.rect.left()..=a.max(g.rect.left()), g.rect.y_range()), 0.0, dark);
        p.rect_filled(Rect::from_x_y_ranges(b.min(g.rect.right())..=g.rect.right(), g.rect.y_range()), 0.0, dark);
    }
}

fn color_of(s: &Strip, video: bool) -> Color32 {
    match (&s.source, s.tag) {
        (_, t) if t > 0 => theme::TAGS[t as usize % theme::TAGS.len()].lerp_to_gamma(Color32::BLACK, 0.25),
        (_, _) if !video => SOUND,
        (Source::Shot(_), _) => SHOT,
        (Source::Movie(_), _) => MOVIE,
        (Source::Linked(_) | Source::Part(_), _) => SCENE,
        (Source::Picture(_), _) => PICTURE,
        (Source::Title(_), _) => TITLE,
        (Source::Sound(_), _) => SOUND,
    }
}

/// The loudest and the quietest of a source between two moments, in seconds. If
/// it is a shot, that is given as well.
pub fn peak(s: &Source, shot: Option<&Shot>, fps: f64, a: f64, b: f64) -> Option<(f32, f32)> {
    let widest = |x: (f32, f32), y: (f32, f32)| (x.0.min(y.0), x.1.max(y.1));
    match s {
        Source::Sound(c) => c.ready()?.peak(a, b),
        Source::Movie(m) => m.sound.as_ref()?.ready()?.peak(a, b),
        Source::Shot(_) => {
            let of = |s: &anima_core::sound::Sound| {
                let from = s.start as f64 / fps;
                let (low, high) = s.clip.ready().filter(|_| !s.muted)?.peak((a - from).max(0.0), b - from)?;
                (b > from).then_some((low * s.volume, high * s.volume))
            };
            shot?.sounds.iter().filter_map(of).reduce(widest)
        }
        _ => None,
    }
}

/// The waveform of one sound in `r`. `time` says which second is at a distance
/// from its left end.
pub fn wave(
    p: &Painter,
    r: Rect,
    seen: Rect,
    time: &dyn Fn(f32) -> f64,
    audio: &Audio,
    gain: &dyn Fn(f32) -> f32,
    dim: f32,
) {
    let of = |a: f64, b: f64| audio.peak(a.min(b).max(0.0), a.max(b)).filter(|_| a.max(b) > 0.0);
    wave_of(p, r, seen, time, &of, gain, WAVE.gamma_multiply(dim));
}

pub fn wave_of(
    p: &Painter,
    r: Rect,
    seen: Rect,
    time: &dyn Fn(f32) -> f64,
    peak: &dyn Fn(f64, f64) -> Option<(f32, f32)>,
    gain: &dyn Fn(f32) -> f32,
    color: Color32,
) {
    let seen = seen.intersect(r);
    let step = 1.0 / p.ctx().pixels_per_point();
    let (mid, half) = (r.center().y, r.height() / 2.0 - 1.0);
    let mut mesh = Mesh::default();
    for i in 0..(seen.width().max(0.0) / step) as usize {
        let x = seen.left() + i as f32 * step;
        let n = x - r.left();
        let Some((low, high)) = peak(time(n), time(n + step)) else { continue };
        let y = |v: f32| mid - (v * gain(n)).clamp(-1.0, 1.0) * half;
        mesh.add_colored_rect(Rect::from_min_max(pos2(x, y(high) - 0.4), pos2(x + step, y(low) + 0.4)), color);
    }
    p.add(mesh);
}

/// Where the line for a volume is. In the middle it is as recorded.
pub fn volume_y(r: Rect, v: f32) -> f32 {
    r.bottom() - 3.0 - (v / 2.0).clamp(0.0, 1.0) * (r.height() - 6.0)
}
pub fn volume_at(r: Rect, y: f32) -> f32 {
    ((r.bottom() - 3.0 - y) / (r.height() - 6.0) * 2.0).clamp(0.0, 2.0)
}

/// The part of a sound clip that shows how loud it is.
pub fn wave_rect(r: Rect) -> Rect {
    if r.height() >= 34.0 {
        r.with_min_y(r.top() + NAME)
    } else {
        r
    }
}

fn paint_strips(app: &mut App, ui: &Ui, g: &Grid, cut: &Cut) {
    let mut flags: HashMap<u64, Vec<u32>> = HashMap::new();
    app.talks_seen().flags.iter().for_each(|f| flags.entry(f.strip).or_default().push(f.frame));
    let selected: HashSet<u64> = app.film.selected.iter().copied().collect();
    for row in &g.rows {
        if row.top > g.rect.bottom() || row.top + row.height < g.rect.top() {
            continue;
        }
        let track = cut.track(row.at);
        let (a, b) = (g.frame(g.rect.left()), g.frame(g.rect.right()));
        for (i, s) in track.strips.iter().enumerate() {
            if (s.end() as f64) < a || s.start as f64 > b {
                continue;
            }
            paint_strip(app, ui, g, cut, row.at, s, selected.contains(&s.id));
            for f in flags.get(&s.id).into_iter().flatten() {
                let at = pos2(g.x(*f as f64) + (g.cell / 2.0).min(5.0), row.top + 1.0 + NAME);
                super::notes::flag(&ui.painter_at(g.rect), at, (row.height - 2.0 - NAME).min(18.0));
            }
            if let Some((from, len)) = track.dissolve(i) {
                paint_dissolve(app, ui, g, row, s.id, from, len);
            }
        }
        if track.locked {
            let r = Rect::from_x_y_ranges(g.rect.x_range(), row.top..=row.top + row.height).intersect(g.rect);
            let p = ui.painter_at(r);
            p.rect_filled(r, 0.0, Color32::from_black_alpha(90));
            let mut x = r.left() - row.height;
            while x < r.right() {
                let line = [pos2(x, row.top + row.height), pos2(x + row.height, row.top)];
                p.line_segment(line, Stroke::new(1.0, Color32::from_white_alpha(22)));
                x += 14.0;
            }
        }
    }
}

fn paint_dissolve(app: &App, ui: &Ui, g: &Grid, row: &Row, id: u64, from: u32, len: u32) {
    let x = g.x(from as f64)..=g.x((from + len) as f64);
    let r = dissolve_rect(row, x);
    let p = ui.painter_at(g.rect);
    let on = app.film.joint == Some(id);
    p.rect_filled(r, 2.0, Color32::from_rgba_unmultiplied(196, 178, 226, 210));
    p.line_segment([r.left_bottom(), r.right_top()], Stroke::new(1.2, Color32::from_rgb(60, 50, 80)));
    p.rect_stroke(
        r,
        2.0,
        Stroke::new(if on { 2.0 } else { 1.0 }, if on { theme::ACCENT } else { theme::LINE }),
        StrokeKind::Inside,
    );
}

pub fn dissolve_rect(row: &Row, x: std::ops::RangeInclusive<f32>) -> Rect {
    let h = (row.height * 0.42).min(24.0);
    Rect::from_x_y_ranges(x, row.top + row.height - 2.0 - h..=row.top + row.height - 2.0)
}

fn paint_strip(app: &mut App, ui: &Ui, g: &Grid, cut: &Cut, at: Place, s: &Arc<Strip>, selected: bool) {
    let (track, project) = (cut.track(at), &app.project.clone());
    let Some(r) = g.strip(at, s) else { return };
    let seen = r.intersect(g.rect);
    let p = ui.painter_at(seen.expand(0.5));
    let dim = if s.on && track.on { 1.0 } else { 0.4 };
    let base = color_of(s, at.video);
    let base = if selected { base.lerp_to_gamma(Color32::WHITE, 0.18) } else { base };
    p.rect_filled(r, 3.0, base.gamma_multiply(dim));
    let (w, line) = if selected { (2.0, theme::ACCENT) } else { (1.0, theme::LINE) };
    let border = |p: &Painter| p.rect_stroke(r, 3.0, Stroke::new(w, line), StrokeKind::Inside);
    if r.width() < TINY {
        // Nobody could tell what is in it, and there may be thousands of them.
        if selected || r.width() > 3.0 {
            border(&p);
        }
        return;
    }
    let bar = r.height() >= 34.0;
    let picture = if bar { r.with_min_y(r.top() + NAME) } else { r };
    let fps = project.fps as f64;
    let shot = if let Source::Shot(id) = &s.source { app.shot_of(*id).cloned() } else { None };
    let have = shot.as_ref().map(|s| 0.0..s.len() as f64).or_else(|| s.available(project));

    let time = |x: f32| s.position((x / g.cell) as f64) / fps;
    let mix = app.scene_mix(&s.source);
    let mix = mix.as_ref().map(|m| m.peaks());
    let loud = |a: f64, b: f64| {
        let (a, b) = (a.min(b).max(0.0), a.max(b));
        match &mix {
            _ if b <= 0.0 => None,
            Some(m) => m.between(a, b),
            None => peak(&s.source, shot.as_deref(), fps, a, b),
        }
    };
    let title = match &s.source {
        Source::Title(t) if bar => Some(t),
        _ => None,
    };
    if let Some(t) = title {
        // Its words say more than small pictures of them.
        let text: Vec<&str> = t.text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
        let at = pos2(r.left().max(g.rect.left()) + 6.0, picture.center().y - 1.0);
        let color = Color32::WHITE.gamma_multiply(dim);
        p.text(at, Align2::LEFT_CENTER, text.join(" / "), FontId::proportional(15.0), color);
    } else if at.video {
        // One picture next to the other, as many as fit.
        let aspect = project.width as f32 / project.height as f32;
        let area = picture.shrink2(vec2(1.0, 1.0));
        let w = (area.height() * aspect).max(8.0);
        let per = (w / g.cell).max(1.0);
        // They stay the same ones when the zoom changes a little.
        let grain = 1u32 << (per.log2().floor() as u32).min(20);
        let first = ((seen.left() - area.left()) / w).floor().max(0.0) as i32;
        let last = ((seen.right() - area.left()) / w).ceil() as i32;
        let end = have.as_ref().map_or(1, |h| h.end.max(1.0) as i64);
        let looks = s.looks.max(cut.looks);
        for i in first..last.min(first + 60) {
            let x = area.left() + i as f32 * w;
            let n = ((x - r.left()) / g.cell).max(0.0) as i64;
            let f = s.source_frame(n).clamp(0, end - 1) as u32;
            // The first one is exact, as that is where a shot is recognised.
            let f = if i == 0 { f } else { f / grain * grain };
            let f = if matches!(s.source, Source::Picture(_) | Source::Title(_)) { 0 } else { f };
            let picture = app.film.stills.get(ui.ctx(), project, (&s.source, looks), f);
            if let Some(t) = picture {
                let to = Rect::from_min_size(pos2(x, area.top()), vec2(w, area.height()));
                let cut = to.with_max_x(to.right().min(area.right()));
                let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(cut.width() / to.width(), 1.0));
                if cut.is_positive() {
                    p.image(t, cut, uv, Color32::from_gray((255.0 * dim) as u8));
                }
            }
        }
        // What can be heard of it.
        if picture.height() > 24.0 && !s.silent && app.has_sound(s) {
            let area = picture.with_min_y(picture.bottom() - 13.0);
            p.rect_filled(area, 0.0, Color32::from_black_alpha(140));
            let gain = |x: f32| s.volume.at((x / g.cell) as i32) * track.sound.volume;
            wave_of(&p, area, g.rect, &time, &loud, &gain, WAVE.gamma_multiply(dim));
        }
    } else {
        let area = wave_rect(r);
        let gain = |x: f32| s.volume.at((x / g.cell) as i32) * track.sound.volume;
        wave_of(&p, area, g.rect, &time, &loud, &gain, WAVE.gamma_multiply(dim * 0.9));
        if area.height() > 22.0 && r.width() > 24.0 {
            let line = Color32::from_rgb(240, 214, 120).gamma_multiply(dim);
            let y = |f: i32| volume_y(area, s.volume.at(f));
            if s.volume.is_keyed() {
                let points = |x: f32| pos2(x, y(((x - r.left()) / g.cell) as i32));
                let n = (seen.width() / 3.0) as usize + 1;
                p.add(Shape::line(
                    (0..=n).map(|i| points(seen.left() + i as f32 * 3.0)).collect(),
                    Stroke::new(1.2, line),
                ));
                for k in s.volume.keys() {
                    let c = pos2(r.left() + (k.frame as f32 + 0.5) * g.cell, y(k.frame));
                    crate::keyrows::diamond(&p, c, 4.0, line, Stroke::new(1.0, theme::LINE));
                }
            } else {
                p.hline(r.x_range(), y(0), Stroke::new(1.0, line));
            }
        }
    }

    // Where the pictures of a scene are cut.
    if let Source::Linked(l) = &s.source {
        let now = l.loaded().filter(|_| bar && at.video && s.speed != 0.0);
        let rate = now.as_ref().map_or(1.0, |l| fps / l.project.fps as f64);
        let cuts = now.iter().flat_map(|l| l.cut.active(true)).flat_map(|t| &t.strips).map(|o| o.start as f64 * rate);
        for f in cuts {
            let x = r.left() + ((f - s.from) / s.speed) as f32 * g.cell;
            if x > r.left() + 3.0 && x < r.right() - 3.0 {
                p.vline(x, picture.y_range(), Stroke::new(1.0, Color32::from_black_alpha(190)));
            }
        }
    }

    // Past the end of what there is, the last picture stays.
    if let Some(have) = have.filter(|_| s.speed != 0.0) {
        for (edge, before) in [(have.start, true), (have.end, false)] {
            let n = (edge - s.from) / s.speed;
            let over = if before == (s.speed > 0.0) {
                r.left()..=r.left() + n as f32 * g.cell
            } else {
                r.left() + n as f32 * g.cell..=r.right()
            };
            let over = Rect::from_x_y_ranges(over, picture.y_range()).intersect(r);
            if n > 0.5 && n < s.len as f64 - 0.5 && over.is_positive() {
                p.rect_filled(over, 0.0, Color32::from_black_alpha(120));
                let line = Stroke::new(1.0, theme::DIM);
                let x = if before == (s.speed > 0.0) { over.right() } else { over.left() };
                p.vline(x, picture.y_range(), line);
                if over.width() > 34.0 && at.video {
                    p.text(over.center(), Align2::CENTER_CENTER, "holds", FontId::proportional(10.0), theme::TEXT);
                }
            }
        }
    }

    for (i, len) in s.fade.into_iter().enumerate().filter(|(_, l)| *l > 0) {
        let w = (len as f32 * g.cell).min(r.width());
        let (out, inner) = if i == 0 { (r.left(), r.left() + w) } else { (r.right(), r.right() - w) };
        let dark = [pos2(out, r.top()), pos2(inner, r.top()), pos2(out, r.bottom())];
        p.add(Shape::convex_polygon(dark.to_vec(), Color32::from_black_alpha(130), Stroke::NONE));
        p.line_segment([pos2(out, r.bottom()), pos2(inner, r.top())], Stroke::new(1.2, Color32::WHITE));
    }

    if bar {
        let strip = r.with_max_y(r.top() + NAME);
        p.rect_filled(strip.shrink2(vec2(1.0, 0.0)), 2.0, base.gamma_multiply(dim));
        let mut x = strip.left().max(g.rect.left()) + 5.0;
        let mut say = |t: &str, color: Color32| {
            let r = p.text(pos2(x, strip.center().y), Align2::LEFT_CENTER, t, FontId::proportional(10.5), color);
            x = r.right() + 7.0;
        };
        let name = match &shot {
            _ if title.is_some() => "Title",
            Some(shot) if s.name.is_empty() => &shot.name,
            _ => s.title(project),
        };
        say(name, theme::TEXT);
        if let Some(why) = crate::sounds::trouble(&s.source) {
            say(why, theme::DANGER);
        }
        if r.width() > 60.0 {
            let small = Color32::from_rgb(244, 208, 140);
            if let Some(l) = shot.as_ref().and_then(|s| project.home_of(s)) {
                say(&format!("new for {}", l.name), small);
            }
            match s.speed {
                0.0 => say("still", small),
                v if v != 1.0 => {
                    say(&format!("{:.0} %{}", v.abs() * 100.0, if v < 0.0 { " backwards" } else { "" }), small)
                }
                _ => {}
            }
            if at.video && !untouched(&s.view) {
                let push = s.view.is_keyed();
                say(if push { "push" } else { "punched in" }, small);
            }
            if s.silent && app.has_sound(s) {
                say("no sound", theme::DIM);
            }
        }
    }
    border(&p);
}

/// How an edge is shown that is selected or under the pointer.
pub fn paint_edge(p: &Painter, r: Rect, edge: Edge, trim: Trim, touching: bool) {
    let x = if edge == Edge::Start { r.left() } else { r.right() };
    let into = if edge == Edge::Start { 1.0 } else { -1.0 };
    let color = if trim == Trim::Ripple { Color32::from_rgb(250, 220, 90) } else { Color32::from_rgb(255, 96, 80) };
    let bracket = |dir: f32| {
        let line = Stroke::new(2.5, color);
        let points = [
            pos2(x + dir * 7.0, r.top() + 1.0),
            pos2(x + dir, r.top() + 1.0),
            pos2(x + dir, r.bottom() - 1.0),
            pos2(x + dir * 7.0, r.bottom() - 1.0),
        ];
        p.add(Shape::line(points.to_vec(), line));
    };
    bracket(into);
    if trim == Trim::Roll && touching {
        bracket(-into);
    }
}

// ---- Ruler and playhead ----------------------------------------------------------

#[derive(Clone, Copy)]
enum OnRuler {
    Head,
    In,
    Out,
    Marker(u32),
}

fn ruler_input(app: &mut App, ui: &mut Ui, g: &Grid, rect: Rect) {
    let r = ui.interact(rect, Id::unique("film-ruler"), Sense::click_and_drag());
    let cut = app.cut();
    let hit = |pos: Pos2| {
        let near = |f: f64| (g.x(f) - pos.x).abs() < 6.0;
        if let Some(m) = cut.markers.iter().find(|m| near(m.frame as f64) && pos.y < rect.top() + 13.0) {
            return OnRuler::Marker(m.frame);
        }
        match cut.marks {
            Some((a, _)) if near(a as f64) && pos.y < rect.top() + 13.0 => OnRuler::In,
            Some((_, b)) if near(b as f64 + 1.0) && pos.y < rect.top() + 13.0 => OnRuler::Out,
            _ => OnRuler::Head,
        }
    };
    if let Some(pos) = r.hover_pos() {
        match hit(pos) {
            OnRuler::Marker(f) => {
                let name = cut.markers.iter().find(|m| m.frame == f).map_or("", |m| &m.name);
                let tip = if name.is_empty() { "Double-click to name the marker, drag to move it" } else { name };
                r.clone().on_hover_text(tip);
            }
            OnRuler::In | OnRuler::Out => ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal),
            OnRuler::Head => {}
        }
    }
    // A quick tap goes down and up again within one frame.
    let pressed = (r.is_pointer_button_down_on() || r.clicked()) && ui.input(|i| i.pointer.primary_pressed());
    if pressed {
        app.stop_film();
        app.film.view.drags += 1;
        app.film.view.ruler = Some(app.cut());
        let on = ui.input(|i| i.pointer.press_origin()).or(r.interact_pointer_pos()).map_or(OnRuler::Head, hit);
        ui.data_mut(|d| d.insert_temp(r.id, on));
    }
    let down = ui.input(|i| i.pointer.primary_down());
    let pointer = r.interact_pointer_pos().filter(|_| (pressed || down) && app.film.view.ruler.is_some());
    if let (Some(pos), Some(on)) = (pointer, ui.data(|d| d.get_temp::<OnRuler>(r.id))) {
        let f = g.frame(pos.x).max(0.0);
        let key = app.film.view.drag_key();
        match on {
            OnRuler::Head => app.scrub_film(f as u32),
            _ if !r.dragged() => {}
            OnRuler::In => {
                _ = app.try_cut("Mark in", key, |_, c| {
                    c.marks = c.marks.map(|(_, b)| ((f.round() as u32).min(b), b));
                })
            }
            OnRuler::Out => {
                _ = app.try_cut("Mark out", key, |_, c| {
                    c.marks = c.marks.map(|(a, _)| (a, (f.round() as u32).max(a + 1) - 1));
                })
            }
            OnRuler::Marker(from) => {
                let to = f.round() as u32;
                let free = !cut.markers.iter().any(|m| m.frame == to);
                if free {
                    app.edit_cut("Move marker", key, |_, c| {
                        c.markers.iter_mut().filter(|m| m.frame == from).for_each(|m| m.frame = to);
                        c.markers.sort_by_key(|m| m.frame);
                    });
                    ui.data_mut(|d| d.insert_temp(r.id, OnRuler::Marker(to)));
                }
            }
        }
        // Past the end the film goes on scrolling by.
        let over = (pos.x - g.rect.right()).max(0.0) + (pos.x - g.rect.left()).min(0.0);
        if over != 0.0 {
            app.film.view.scroll.x = (app.film.view.scroll.x + over * 0.2).max(0.0);
            ui.ctx().request_repaint();
        }
    }
    if !down {
        app.film.view.ruler = None;
    }
    let on = ui.data(|d| d.get_temp::<OnRuler>(r.id));
    if let (true, Some(OnRuler::Marker(f))) = (r.double_clicked(), on) {
        let name = cut.markers.iter().find(|m| m.frame == f).map_or(String::new(), |m| m.name.clone());
        app.film.view.naming = Some((f, name, true));
    }
    if r.secondary_clicked() {
        let on = r.interact_pointer_pos().map_or(OnRuler::Head, hit);
        ui.data_mut(|d| d.insert_temp(r.id, on));
    }
    r.context_menu(|ui| {
        if let Some(OnRuler::Marker(f)) = on {
            if ui.button("Name the marker…").clicked() {
                let name = cut.markers.iter().find(|m| m.frame == f).map_or(String::new(), |m| m.name.clone());
                app.film.view.naming = Some((f, name, true));
                ui.close();
            }
            ui.horizontal(|ui| {
                for (i, c) in theme::TAGS.iter().enumerate() {
                    let (rect, b) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                    ui.painter().rect_filled(rect.shrink(1.0), 3.0, *c);
                    if b.on_hover_text(theme::TAG_NAMES[i]).clicked() {
                        app.edit_cut("Marker colour", 0, |_, c| {
                            c.markers.iter_mut().filter(|m| m.frame == f).for_each(|m| m.tag = i as u8);
                        });
                        ui.close();
                    }
                }
            });
            if ui.button("Remove marker").clicked() {
                app.edit_cut("Remove marker", 0, |_, c| c.markers.retain(|m| m.frame != f));
                ui.close();
            }
            ui.separator();
        }
        for d in [Do::MarkIn, Do::MarkOut, Do::ClearMarks, Do::Marker, Do::ZoomFit] {
            commands::item(app, ui, Cmd::Film(d));
        }
        if ui.add_enabled(!app.cut().markers.is_empty(), egui::Button::new("Remove all markers")).clicked() {
            app.edit_cut("Remove markers", 0, |_, c| c.markers.clear());
            ui.close();
        }
    });
}

fn paint_ruler(app: &mut App, ui: &mut Ui, g: &Grid, rect: Rect, cut: &Cut) {
    let p = ui.painter_at(rect);
    let fps = app.project.fps.round().max(1.0) as u32;
    if let Some((a, b)) = cut.marks {
        let r = Rect::from_x_y_ranges(g.x(a as f64)..=g.x(b as f64 + 1.0), rect.top()..=rect.top() + 6.0);
        p.rect_filled(r, 2.0, theme::ACCENT.gamma_multiply(0.75));
    }
    // Frames, then seconds, then minutes.
    let steps = [1, 2, 5, 10].into_iter().filter(|s| *s < fps);
    let steps = steps.chain([1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 1800].map(|s| s * fps));
    let step = steps.into_iter().find(|s| *s as f32 * g.cell >= 58.0).unwrap_or(3600 * fps);
    let small = [10, 5, 4, 2].into_iter().find(|k| step % k == 0 && (step / k) as f32 * g.cell >= 5.0).unwrap_or(1);
    let mut f = (g.frame(rect.left()).max(0.0) as u32) / step * step;
    while g.x(f as f64) < rect.right() {
        let x = g.x(f as f64);
        p.vline(x, rect.top() + 12.0..=rect.bottom(), Stroke::new(1.0, theme::HOVER));
        let at = pos2(x + 4.0, rect.center().y + 3.0);
        p.text(at, Align2::LEFT_CENTER, timecode(f, app.project.fps), FontId::proportional(10.0), theme::DIM);
        for i in 1..small {
            let x = g.x((f + step / small * i) as f64);
            p.vline(x, rect.bottom() - 4.0..=rect.bottom(), Stroke::new(1.0, theme::RAISED));
        }
        f += step;
    }
    let name = |x: f32, text: &str| {
        let g = p.layout_no_wrap(text.into(), FontId::proportional(10.0), Color32::WHITE);
        let r = Rect::from_min_size(pos2(x + 5.0, rect.top()), g.size() + vec2(6.0, 1.0));
        p.rect_filled(r, 2.0, theme::PANEL);
        p.galley(r.min + vec2(3.0, 0.0), g, Color32::WHITE);
    };
    let body = ui.painter_at(g.rect);
    for m in &cut.markers {
        let x = g.x(m.frame as f64);
        let color = if m.tag == 0 { Color32::from_rgb(110, 200, 130) } else { theme::TAGS[m.tag as usize % 9] };
        let y = rect.top();
        let flag =
            [pos2(x - 5.0, y), pos2(x + 5.0, y), pos2(x + 5.0, y + 7.0), pos2(x, y + 12.0), pos2(x - 5.0, y + 7.0)];
        p.add(Shape::convex_polygon(flag.to_vec(), color, Stroke::new(1.0, theme::LINE)));
        body.vline(x, g.rect.y_range(), Stroke::new(1.0, color.gamma_multiply(0.35)));
        if !m.name.is_empty() {
            name(x, &m.name);
        }
    }
    if let Some((frame, mut text, mut fresh)) = app.film.view.naming.take() {
        let field = Rect::from_min_size(pos2(g.x(frame as f64) + 6.0, rect.top()), vec2(150.0, 20.0));
        match name_field(ui, field, &mut text, &mut fresh) {
            Typed::Still => app.film.view.naming = Some((frame, text, fresh)),
            Typed::Dropped => {}
            Typed::Done => {
                app.edit_cut("Name marker", 0, |_, c| {
                    c.markers.iter_mut().filter(|m| m.frame == frame).for_each(|m| m.name = text.trim().to_owned());
                });
            }
        }
    }
}

fn paint_head(app: &App, ui: &Ui, g: &Grid, area: Rect) {
    let x = g.x(app.film.frame as f64);
    let p = ui.painter_at(area.with_min_x(g.rect.left() - 6.0));
    if x < g.rect.left() - 0.5 || x > g.rect.right() {
        return;
    }
    // With room for it, the frame it is on.
    if g.cell >= 4.0 {
        let w = Rect::from_x_y_ranges(x..=x + g.cell, area.top() + RULER - 5.0..=area.top() + RULER);
        p.rect_filled(w, 0.0, theme::ACCENT.gamma_multiply(0.5));
    }
    p.vline(x, area.top() + 8.0..=g.rect.bottom(), Stroke::new(1.5, theme::ACCENT));
    let y = area.top() + 6.0;
    let flag = [pos2(x - 5.5, y), pos2(x + 5.5, y), pos2(x + 5.5, y + 6.0), pos2(x, y + 12.0), pos2(x - 5.5, y + 6.0)];
    p.add(Shape::convex_polygon(flag.to_vec(), theme::ACCENT, Stroke::NONE));
}

fn corner_time(app: &mut App, ui: &mut Ui, r: Rect) {
    let fps = app.project.fps;
    let now = timecode(app.film.frame, fps);
    ui.painter().text(
        r.left_center() + vec2(10.0, 0.0),
        Align2::LEFT_CENTER,
        &now,
        FontId::monospace(13.0),
        theme::ACCENT,
    );
    let all = timecode(app.cut().len(), fps);
    ui.painter().text(
        r.right_center() - vec2(10.0, 0.0),
        Align2::RIGHT_CENTER,
        all,
        FontId::monospace(10.5),
        theme::DIM,
    );
    debug_assert!(from_timecode(&now, fps) == Some(app.film.frame));
}

// ---- Headers ---------------------------------------------------------------------

fn headers(app: &mut App, ui: &mut Ui, g: &Grid, area: Rect, cut: &Cut) {
    let p = ui.painter_at(area);
    p.rect_filled(area, 0.0, theme::PANEL);
    for row in &g.rows {
        let r = Rect::from_min_size(pos2(area.left(), row.top), vec2(area.width(), row.height));
        if !r.intersects(area) {
            continue;
        }
        let (at, t) = (row.at, cut.track(row.at));
        p.hline(r.x_range(), r.bottom(), Stroke::new(1.0, theme::LINE));
        let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(("track", t.id)).max_rect(r));
        ui.set_clip_rect(area);
        let ui = &mut ui;
        let whole = ui.interact(r.intersect(area), Id::unique(("track-head", t.id)), Sense::click());

        // Which one new clips go to.
        let on = app.film.targets[!at.video as usize] == at.track;
        let tag = Rect::from_min_size(r.min + vec2(5.0, 5.0), vec2(26.0, 17.0));
        let b = ui.interact(tag.intersect(area), Id::unique(("target", t.id)), Sense::click());
        let fill = match (on, b.hovered()) {
            (true, _) => theme::ACCENT_DIM,
            (_, true) => theme::HOVER,
            _ => theme::RAISED,
        };
        ui.painter().rect_filled(tag, 3.0, fill);
        let label = format!("{}{}", if at.video { "V" } else { "A" }, at.track + 1);
        let color = if on { theme::ACCENT } else { theme::DIM };
        ui.painter().text(tag.center(), Align2::CENTER_CENTER, &label, FontId::proportional(10.5), color);
        if b.on_hover_text("New clips go to this track").clicked() {
            app.film.targets[!at.video as usize] = at.track;
        }

        let name = Rect::from_min_max(pos2(tag.right() + 3.0, r.top() + 3.0), pos2(r.right() - 72.0, r.top() + 24.0));
        if app.film.view.rename.as_ref().is_some_and(|n| n.0 == Rename::Track(at)) {
            if let Some(n) = rename_field(app, ui, name.with_max_x(r.right() - 6.0)) {
                app.edit_cut("Rename track", 0, |_, c| c.track_mut(at).name = n);
            }
            continue;
        }
        if t.name != label {
            let p = ui.painter().with_clip_rect(name.intersect(area));
            p.text(
                name.left_center() + vec2(3.0, 0.0),
                Align2::LEFT_CENTER,
                &t.name,
                FontId::proportional(11.5),
                theme::TEXT,
            );
        }

        let mut x = r.right() - 6.0;
        let mut button = |ui: &mut Ui, key: &str, tip: &str, on: bool, paint: &dyn Fn(&Painter, Rect, Color32)| {
            x -= 20.0;
            let r = Rect::from_min_size(pos2(x, r.top() + 4.0), Vec2::splat(19.0));
            let b = ui.interact(r.intersect(area), Id::unique((key.to_owned(), t.id)), Sense::click());
            if on {
                ui.painter().rect_filled(r, 3.0, theme::ACCENT_DIM);
            } else if b.hovered() {
                ui.painter().rect_filled(r, 3.0, theme::HOVER);
            }
            paint(ui.painter(), r, if on { theme::ACCENT } else { theme::DIM });
            b.on_hover_text(tip).clicked()
        };
        let icon = |i: Icon| move |p: &Painter, r: Rect, c: Color32| i.paint(p, r.shrink(2.5), c);
        let solo = |p: &Painter, r: Rect, c: Color32| {
            p.text(r.center(), Align2::CENTER_CENTER, "S", FontId::proportional(12.0), c);
        };
        let tip = if at.video {
            "Only this and other tracks with S are seen"
        } else {
            "Only this and other tracks with S are heard"
        };
        let mut change = None;
        if button(ui, "solo", tip, t.solo, &solo) {
            change = Some(("Solo", 0));
        }
        let lock = if t.locked { Icon::Lock } else { Icon::Unlock };
        if button(ui, "lock", "Lock: nothing on it can be changed", t.locked, &icon(lock)) {
            change = Some(("Lock track", 1));
        }
        let (seen, tip) = match (at.video, t.on) {
            (true, true) => (Icon::Eye, "Hide"),
            (true, false) => (Icon::EyeOff, "Show"),
            (false, true) => (Icon::Sound, "Mute"),
            (false, false) => (Icon::Mute, "Hear"),
        };
        if button(ui, "on", tip, !t.on, &icon(seen)) {
            change = Some(("Track on / off", 2));
        }
        if let Some((label, what)) = change {
            app.edit_cut(label, 0, |_, c| {
                let t = c.track_mut(at);
                let v = [&mut t.solo, &mut t.locked, &mut t.on].into_iter().nth(what).expect("one of three");
                *v = !*v;
            });
        }
        if !at.video && row.height >= 40.0 {
            let mut v = (t.sound.volume * 100.0).round();
            let field = egui::DragValue::new(&mut v).range(0.0..=Track::MAX_VOLUME * 100.0).suffix(" %").speed(0.8);
            let place = Rect::from_min_size(pos2(r.right() - 66.0, r.top() + 24.0), vec2(60.0, 15.0));
            if ui.put(place, field.max_decimals(0)).on_hover_text("Volume of the track").changed() {
                app.edit_cut("Track volume", 0x62_0000_0000 ^ t.id, |_, c| c.track_mut(at).sound.volume = v / 100.0);
            }
        }
        if whole.double_clicked() {
            app.film.view.rename = Some((Rename::Track(at), t.name.clone(), true));
        }
        whole.context_menu(|ui| {
            if ui.button("Rename").clicked() {
                app.film.view.rename = Some((Rename::Track(at), t.name.clone(), true));
                ui.close();
            }
            commands::item(app, ui, Cmd::Film(Do::AddVideo));
            commands::item(app, ui, Cmd::Film(Do::AddAudio));
            let several = if at.video { cut.video.len() } else { cut.audio.len() } > 1;
            if ui.add_enabled(several, egui::Button::new("Delete track")).clicked() {
                app.edit_cut("Delete track", 0, |_, c| c.remove_track(at));
                ui.close();
            }
        });

        // Its lower border sets the height of all of its kind.
        let grip = Rect::from_x_y_ranges(r.x_range(), r.bottom() - 3.0..=r.bottom() + 2.0);
        let grip = ui.interact(grip.intersect(area), Id::unique(("track-height", t.id)), Sense::drag());
        if grip.hovered() || grip.dragged() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
        }
        if grip.dragged() {
            let h = if at.video { &mut app.prefs.film.video } else { &mut app.prefs.film.audio };
            *h = (*h + grip.drag_delta().y).clamp(*HEIGHT.start(), *HEIGHT.end());
        }
    }
}

//! The mixer: every track and every group of the film with its fader. It is
//! shown in the place of the timeline.

use super::timeline::{self, Typed};
use super::Do;
use crate::app::App;
use crate::commands::{self, Cmd};
use crate::theme::{self, Icon};
use anima_core::film::mixer::MAX_GROUPS;
use anima_core::film::{Cut, Group, Place, Track, MASTER};
use anima_core::sound::effects::{Effect, Kind, Knob, Preset, Unit, DUCK};
use anima_core::sound::{eq_at, Mix};
use anima_core::Project;
use egui::{
    pos2, vec2, Align2, Color32, FontId, Id, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use std::collections::HashMap;
use std::ops::RangeInclusive;
use std::sync::Arc;

/// How wide a channel is, and the one at the end.
const WIDE: f32 = 88.0;
const MASTER_WIDE: f32 = 104.0;
/// Below this a fader is all the way down.
const SILENT: f32 = -60.0;
/// Meters do not show what is quieter, in dB.
const QUIET: f32 = -54.0;
/// How fast they fall once nothing plays, in dB per second.
const FALL: f32 = 26.0;
/// How long they remember the loudest moment.
const HOLD: f64 = 1.5;
const CHIP: f32 = 17.0;

/// What a meter shows.
#[derive(Clone, Copy, Default)]
struct Shown {
    level: [f32; 2],
    top: [f32; 2],
    /// When that was.
    at: [f64; 2],
}

/// How loud a film was when it was measured.
struct Measured {
    of: Arc<Cut>,
    /// The sounds of the shots and scenes, as they were.
    sounds: Vec<[u64; 4]>,
    whole: Option<f32>,
    peak: f32,
}

#[derive(Default)]
pub struct Mixer {
    /// It is there instead of the timeline.
    pub open: bool,
    /// The channel whose settings are shown beside it.
    pub picked: Option<u64>,
    /// The effect of it that is unfolded.
    pub effect: Option<u64>,
    rename: Option<(u64, String, bool)>,
    shown: HashMap<u64, Shown>,
    /// What effects hold back just now, in dB.
    held: HashMap<u64, f32>,
    loudness: (Option<f32>, Option<f32>),
    /// It was louder than a file can be.
    clipped: bool,
    playing: bool,
    last: f64,
    measured: Option<Measured>,
    /// Which measurement is under way.
    measuring: Option<u64>,
}

impl Mixer {
    /// Forgets what is not there any more.
    pub fn tidy(&mut self, cut: &Cut) {
        self.picked = self.picked.filter(|id| cut.channel(*id).is_some());
        let channel = self.picked.and_then(|id| cut.channel(id));
        self.effect = self.effect.filter(|e| channel.is_some_and(|c| c.effect(*e).is_some()));
    }

    #[cfg(test)]
    pub fn is_measuring(&self) -> bool {
        self.measuring.is_some()
    }

    /// How loud the film was, if it was measured.
    #[cfg(test)]
    pub fn whole(&self) -> Option<Option<f32>> {
        self.measured.as_ref().map(|m| m.whole)
    }

    pub(super) fn pick(&mut self, channel: u64, effect: Option<u64>) {
        if self.picked != Some(channel) || effect.is_some() {
            self.effect = effect;
        }
        self.picked = Some(channel);
    }
}

fn db(gain: f32) -> f32 {
    20.0 * gain.max(1e-6).log10()
}
fn gain(db: f32) -> f32 {
    if db <= SILENT {
        0.0
    } else {
        10f32.powf(db / 20.0)
    }
}
fn db_text(v: f32) -> String {
    match v {
        v if v <= SILENT => "Silent".into(),
        v if v.abs() < 0.05 => "0.0 dB".into(),
        v => format!("{v:+.1} dB"),
    }
}

/// Where a fader is for a volume, from 0 to 1: there is more room where it
/// matters.
fn fader_at(volume: f32) -> f32 {
    (volume / Track::MAX_VOLUME).clamp(0.0, 1.0).powf(0.25)
}
fn volume_at(fader: f32) -> f32 {
    Track::MAX_VOLUME * fader.clamp(0.0, 1.0).powi(4)
}

/// The same for left and right: "Left 30", "R 20", "Middle", or a number from
/// -100 to 100.
fn typed_pan(text: &str) -> Option<f64> {
    let text = text.trim().to_lowercase();
    let side = text.chars().next()?;
    let number = || typed(text.trim_start_matches(|c: char| c.is_alphabetic() || c.is_whitespace())).map(f64::abs);
    match side {
        'm' | 'c' => Some(0.0),
        'l' => Some(-number().unwrap_or(100.0)),
        'r' => Some(number().unwrap_or(100.0)),
        _ => typed(&text),
    }
}

/// The same for a time. Seconds are a thousand times as much.
fn typed_ms(text: &str) -> Option<f64> {
    let seconds =
        text.trim().to_lowercase().trim_end_matches("ec").ends_with('s') && !text.to_lowercase().contains("ms");
    typed(text).map(|v| if seconds { v * 1000.0 } else { v })
}

/// A number that somebody typed, perhaps with what it counts.
fn typed(text: &str) -> Option<f64> {
    let text = text.trim().to_lowercase().replace(',', ".").replace('\u{2212}', "-");
    let end = text.find(|c: char| !(c.is_ascii_digit() || "+-.".contains(c))).unwrap_or(text.len());
    let v: f64 = text[..end].parse().ok()?;
    Some(if text[end..].trim_start().starts_with('k') { v * 1000.0 } else { v })
}

impl App {
    /// Listens to the whole film in the background, to say how loud it is.
    pub fn measure(&mut self) {
        let app = self;
        let (p, cut, fps) = (app.project.clone(), app.cut(), app.project.fps.max(1.0) as f64);
        let turn = anima_core::doc::new_id();
        app.film.mixer.measuring = Some(turn);
        app.files.task("Measuring how loud the film is".into(), None, move || {
            let r = cut.range();
            let (from, len) = (r.start as f64 / fps, r.len() as f64 / fps);
            // As much of it as is exported.
            let l = Mix::film(&p, &cut).loudness(from, len, &mut |_| Ok(()));
            let sounds = sounds_of(&p);
            Box::new(move |app| {
                // Another project may be open by now.
                if app.film.mixer.measuring != Some(turn) {
                    return;
                }
                app.film.mixer.measuring = None;
                match l {
                    Ok(l) => {
                        app.film.mixer.measured = Some(Measured { of: cut, sounds, whole: l.whole(), peak: l.peak() })
                    }
                    Err(e) => app.error(format!("Could not measure the film: {e}")),
                }
            })
        });
    }

    /// Whether the number still says how loud the film is.
    pub fn is_measured(&self) -> bool {
        let same = |m: &Measured| Arc::ptr_eq(&m.of, &self.cut()) && m.sounds == sounds_of(&self.project);
        self.film.mixer.measured.as_ref().is_some_and(same)
    }

    /// A change to the mixer, which is heard at once.
    fn mix(&mut self, label: &str, key: u64, f: impl FnOnce(&mut Cut)) {
        self.try_cut(label, key, |_, c| f(c));
    }

    /// Changes that come from the same drag are one step to undo.
    fn mix_key(&self, id: u64, field: u64) -> u64 {
        0x6B_0000_0000 ^ id.rotate_left(13) ^ field.rotate_left(47) ^ self.film.view.drags
    }

    pub fn toggle_mixer(&mut self) {
        let m = &mut self.film.mixer;
        m.open = !m.open;
        m.rename = None;
        if m.open {
            self.drop_drag();
            // Nobody should change what they do not see.
            let f = &mut self.film;
            f.select(Vec::new());
            f.on_source = false;
        }
    }

    /// Takes away the effect that is unfolded.
    pub fn delete_effect(&mut self) {
        let m = &mut self.film.mixer;
        if let (Some(channel), Some(id)) = (m.picked, m.effect.take()) {
            self.mix("Remove effect", 0, |c| {
                c.channel_mut(channel).into_iter().for_each(|c| c.effects.retain(|e| e.id != id))
            });
        }
    }

    /// Adds an effect at the end of a channel, or before the limiter there.
    fn add_effect(&mut self, channel: u64, kind: Kind, preset: Option<&Preset>) {
        if !self.has_room(channel) {
            return;
        }
        let mut e = Effect::new(kind);
        self.set_preset(channel, &mut e, preset);
        let id = e.id;
        self.mix("Add effect", 0, |cut| {
            cut.channel_mut(channel).into_iter().for_each(|c| c.insert(e.clone()));
        });
        self.film.mixer.pick(channel, Some(id));
    }

    /// Whether a channel can have one more effect, and says so if not.
    fn has_room(&mut self, channel: u64) -> bool {
        let room = self.cut().has_room(channel);
        if !room {
            self.toast("There are too many effects already");
        }
        room
    }

    /// A preset may be about another channel: music is turned down by speech.
    fn set_preset(&mut self, channel: u64, e: &mut Effect, preset: Option<&Preset>) {
        let Some(p) = preset else { return };
        e.use_preset(p);
        if p.name != DUCK {
            e.listens = None;
        } else if e.listens.is_none() {
            let cut = self.cut();
            let speech = cut.group_called("Dialogue").map(|g| g.id).filter(|id| *id != channel);
            let other = || cut.audio.iter().map(|t| t.id).find(|id| *id != channel);
            e.listens = speech.or_else(other);
            if speech.is_none() {
                self.toast("Choose who speaks in the settings of the compressor");
            }
        }
    }
}

/// What shots and scenes bring along, to see whether it is still the same.
fn sounds_of(p: &Project) -> Vec<[u64; 4]> {
    let shots = p.shots.iter().flat_map(|s| s.sounds.iter().map(|o| (s.id, o)));
    let shots =
        shots.map(|(id, o)| [id, o.clip.id, o.start as u64, if o.muted { 0 } else { o.volume.to_bits() as u64 }]);
    shots.chain(p.loaded_scenes().iter().map(|l| [Arc::as_ptr(&l.project) as u64, 0, 0, 0])).collect()
}

// ---- What is heard ---------------------------------------------------------------

/// Follows how loud everything is.
fn follow(app: &mut App, ui: &Ui) {
    let now = ui.input(|i| i.time);
    let playing = app.film.play.is_some();
    let meters = playing.then(|| app.speaker.meters()).flatten();
    let m = &mut app.film.mixer;
    let by = 10f32.powf(-FALL * (now - m.last).clamp(0.0, 0.5) as f32 / 20.0);
    m.last = now;
    if playing && !m.playing {
        m.clipped = false;
    }
    m.playing = playing;
    m.held.clear();
    if let Some(l) = meters {
        for (id, l) in &l.channels {
            let s = m.shown.entry(*id).or_default();
            s.level = [0, 1].map(|c| l.peak[c].max(s.level[c] * by));
        }
        m.clipped |= l.channels.get(&MASTER).is_some_and(|l| l.peak[0].max(l.peak[1]) > 1.0);
        (m.held, m.loudness) = (l.held, l.loudness);
    } else {
        m.shown.values_mut().for_each(|s| s.level = s.level.map(|v| v * by));
    }
    let mut moves = false;
    for s in m.shown.values_mut() {
        for c in 0..2 {
            if s.level[c] >= s.top[c] {
                (s.top[c], s.at[c]) = (s.level[c], now);
            } else if now - s.at[c] > HOLD {
                s.top[c] *= by;
            }
            moves |= db(s.top[c]) > QUIET;
        }
    }
    if moves {
        ui.ctx().request_repaint();
    } else {
        m.shown.clear();
    }
}

/// Where something of this many dB is on a meter, from 0 to 1. The numbers
/// beside the fader are for both.
fn on_scale(db: f32) -> f32 {
    fader_at(gain(db))
}

fn paint_meter(p: &Painter, r: Rect, s: Shown, dim: bool) {
    let y = |db: f32| r.bottom() - r.height() * on_scale(db);
    let half = (r.width() - 2.0) / 2.0;
    for c in 0..2 {
        let left = r.left() + c as f32 * (half + 2.0);
        let bar = |a: f32, b: f32| Rect::from_min_max(pos2(left, a), pos2(left + half, b));
        p.rect_filled(bar(r.top(), r.bottom()), 1.0, theme::LINE);
        let level = db(s.level[c]);
        for (from, to, color) in
            [(-90.0, -12.0, timeline::WAVE), (-12.0, 0.0, theme::ACCENT), (0.0, 90.0, theme::DANGER)]
        {
            if level > from {
                let color = if dim { color.gamma_multiply(0.4) } else { color };
                p.rect_filled(bar(y(level.min(to)), y(from)), 0.0, color);
            }
        }
        let top = db(s.top[c]);
        if top > QUIET {
            let color = if top > 0.0 { theme::DANGER } else { theme::TEXT };
            p.hline(left..=left + half, y(top), Stroke::new(1.0, color));
        }
    }
}

// ---- The panel --------------------------------------------------------------------

/// What there is a fader for.
#[derive(Clone, Copy, PartialEq)]
enum Sort {
    Track(Place),
    Group,
    Master,
}

struct Column {
    id: u64,
    sort: Sort,
    name: String,
    /// The colour of its group.
    color: Option<Color32>,
    heard: bool,
}

fn group_color(cut: &Cut, id: u64) -> Option<Color32> {
    let i = cut.groups.iter().position(|g| g.id == id)?;
    // They are as far apart as they can be, and the first is no colour.
    Some(theme::TAGS[[5, 7, 2, 6, 8, 4, 1, 3][i % 8]])
}

/// All channels but the master. Tracks with nothing but silent pictures are left
/// out.
fn columns(app: &App, cut: &Cut) -> Vec<Column> {
    let passes = cut.passes();
    let sounds = |at: Place, t: &Track| {
        !at.video || t.sound != Default::default() || t.strips.iter().any(|s| !s.silent && app.has_sound(s))
    };
    let tracks = cut.tracks().filter(|(at, t)| sounds(*at, t)).map(|(at, t)| Column {
        id: t.id,
        sort: Sort::Track(at),
        name: t.name.clone(),
        color: t.sound.to.and_then(|g| group_color(cut, g)),
        heard: passes.is_heard(t.id),
    });
    let groups = cut.groups.iter().map(|g| Column {
        id: g.id,
        sort: Sort::Group,
        name: g.name.clone(),
        color: group_color(cut, g.id),
        heard: passes.is_heard(g.id),
    });
    tracks.chain(groups).collect()
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(0.0);
    // The same place as that of the timeline, as large as that was.
    egui::Panel::bottom("film-timeline")
        .resizable(true)
        .default_size(330.0)
        .size_range(150.0..=800.0)
        .frame(frame)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            app.film.view.body = Rect::NOTHING;
            follow(app, ui);
            toolbar(app, ui);
            channels(app, ui);
        });
}

fn toolbar(app: &mut App, ui: &mut Ui) {
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(8, 4)).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.set_height(24.0);
            ui.spacing_mut().item_spacing = vec2(6.0, 0.0);
            let cut = app.cut();
            let usual = anima_core::film::mixer::USUAL_GROUPS;
            if !usual.iter().all(|n| cut.group_called(n).is_some()) {
                let tip = "Groups for Dialogue, Music and Effects, a reverb they can share, and a limiter at the end. \
                           Then choose for every track where it goes";
                if ui.button("Set up the usual groups").on_hover_text(tip).clicked() {
                    app.mix("Set up groups", 0, |c| c.set_up_groups());
                }
            }
            let tip = "Tracks that go to the same group are mixed there, and share its fader and its effects";
            if ui.button("New group").on_hover_text(tip).clicked() {
                new_group(app, None);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                commands::icon(app, ui, Cmd::Film(Do::Mixer), Icon::Mixer, 24.0);
                ui.add_space(8.0);
                timeline::versions(app, ui);
            });
        });
    });
}

/// A group for a track, or for whatever will be sent there.
pub(super) fn new_group(app: &mut App, track: Option<u64>) {
    if app.cut().groups.len() >= MAX_GROUPS {
        return app.toast(format!("There are {MAX_GROUPS} groups already"));
    }
    let mut id = 0;
    app.mix("New group", 0, |c| {
        id = c.add_group("Group");
        track.and_then(|t| c.channel_mut(t)).into_iter().for_each(|c| c.to = Some(id));
    });
    let name = app.cut().channel_name(id).unwrap_or_default().to_string();
    let m = &mut app.film.mixer;
    m.pick(id, None);
    m.rename = Some((id, name, true));
}

/// How the height of a channel is shared out.
struct Heights {
    /// Rows for effects, with the one to add some.
    chips: usize,
    fader: f32,
}

const NAME: f32 = 22.0;
const TO: f32 = 18.0;
const PAN: f32 = 17.0;
const BUTTONS: f32 = 21.0;
const VALUE: f32 = 18.0;

impl Heights {
    fn new(height: f32, most: usize) -> Heights {
        let rest = height - (3.0 + NAME + TO + PAN + BUTTONS + VALUE + 14.0);
        let room = ((rest - 92.0) / CHIP).floor().max(1.0) as usize;
        let chips = (most + 1).max(2).min(room);
        Heights { chips, fader: (rest - chips as f32 * CHIP).max(24.0) }
    }
}

fn channels(app: &mut App, ui: &mut Ui) {
    let area = ui.available_rect_before_wrap();
    ui.advance_cursor_after_rect(area);
    ui.painter().rect_filled(area, 0.0, theme::SUNKEN);
    ui.painter().hline(area.x_range(), area.top(), Stroke::new(1.0, theme::LINE));
    let cut = app.cut();
    let list = columns(app, &cut);
    let effects = |id: u64| cut.channel(id).map_or(0, |c| c.effects.len());
    let most = list.iter().map(|c| c.id).chain([MASTER]).map(effects).max().unwrap_or(0);
    let h = Heights::new(area.height() - 8.0, most);

    let (left, right) = area.split_left_right_at_x(area.right() - MASTER_WIDE);
    let mut inner = ui.new_child(egui::UiBuilder::new().id_salt("channels").max_rect(left));
    egui::ScrollArea::horizontal().auto_shrink(false).show(&mut inner, |ui| {
        let groups = list.iter().filter(|c| c.sort == Sort::Group).count();
        let gap = if groups > 0 && groups < list.len() { 10.0 } else { 0.0 };
        let size = vec2(list.len() as f32 * WIDE + gap, area.height());
        let (r, _) = ui.allocate_exact_size(size, Sense::hover());
        let mut x = r.left();
        for (i, c) in list.iter().enumerate() {
            x += if i > 0 && c.sort == Sort::Group && list[i - 1].sort != Sort::Group { gap } else { 0.0 };
            channel(app, ui, Rect::from_min_size(pos2(x, r.top()), vec2(WIDE, area.height())), c, &h, &cut);
            x += WIDE;
        }
    });
    ui.painter().vline(right.left(), area.y_range(), Stroke::new(1.0, theme::LINE));
    let master = Column { id: MASTER, sort: Sort::Master, name: "Master".into(), color: None, heard: true };
    let mut inner = ui.new_child(egui::UiBuilder::new().id_salt("master").max_rect(right));
    inner.set_clip_rect(right);
    channel(app, &mut inner, right, &master, &h, &cut);
}

/// To the right. The font has none.
fn arrow(ui: &Ui, at: Pos2, color: Color32) {
    let (tip, stroke) = (at + vec2(8.0, 0.0), Stroke::new(1.0, color));
    ui.painter().line_segment([at, tip], stroke);
    ui.painter().line(vec![tip + vec2(-3.0, -3.0), tip, tip + vec2(-3.0, 3.0)], stroke);
}

fn text(ui: &Ui, at: Pos2, align: Align2, text: impl ToString, size: f32, color: Color32) -> Rect {
    ui.painter().text(at, align, text, FontId::proportional(size), color)
}

/// Text that is cut off where there is no more room.
fn fitted(ui: &Ui, r: Rect, s: &str, size: f32, color: Color32) {
    let mut job = egui::text::LayoutJob::simple_singleline(s.into(), FontId::proportional(size), color);
    job.wrap = egui::text::TextWrapping::truncate_at_width(r.width());
    let g = ui.fonts_mut(|f| f.layout_job(job));
    ui.painter().galley(pos2(r.left(), r.center().y - g.size().y / 2.0), g, color);
}

fn channel(app: &mut App, ui: &mut Ui, r: Rect, c: &Column, h: &Heights, cut: &Cut) {
    let Some(ch) = cut.channel(c.id) else { return };
    let key = |what: &'static str| Id::unique((what, c.id));
    let picked = app.film.mixer.picked == Some(c.id);
    let body = r.shrink2(vec2(0.5, 0.0));
    let whole = ui.interact(r, key("mix-channel"), Sense::click());
    let fill = match (picked, c.sort) {
        (true, _) => theme::RAISED.gamma_multiply(0.75),
        (_, Sort::Track(_)) => theme::PANEL,
        _ => Color32::from_rgb(33, 34, 38),
    };
    ui.painter().rect_filled(body, 0.0, fill);
    let bright = if c.heard { theme::TEXT } else { theme::DIM.gamma_multiply(0.7) };
    if let Some(color) = c.color {
        ui.painter().rect_filled(Rect::from_min_size(body.min, vec2(body.width(), 3.0)), 0.0, color);
    }
    let inside = body.shrink2(vec2(6.0, 0.0));
    let mut y = r.top() + 3.0;
    let mut next = |height: f32| {
        let row = Rect::from_x_y_ranges(inside.x_range(), y..=y + height);
        y += height;
        row
    };

    // Its name.
    let name = next(NAME);
    if app.film.mixer.rename.as_ref().is_some_and(|n| n.0 == c.id) {
        rename(app, ui, name, c);
    } else {
        fitted(ui, name, &c.name, 12.0, bright);
    }

    // Its effects.
    let all = ch.effects.len();
    // The last row is for more, or for those there is no room for.
    let rows = if all < h.chips { all } else { h.chips - 1 };
    for i in 0..h.chips {
        let row = next(CHIP);
        match ch.effects.get(i).filter(|_| i < rows) {
            Some(e) => chip(app, ui, row, c.id, e),
            None if i == rows => more(app, ui, row, c.id, all - rows),
            None => {}
        }
    }

    // Where it goes.
    let to = next(TO);
    match c.sort {
        Sort::Track(_) => {
            let now = ch.to.and_then(|id| cut.group(id)).map_or("Master", |g| &g.name);
            let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(key("mix-to")).max_rect(to));
            ui.spacing_mut().button_padding = vec2(4.0, 0.0);
            ui.set_min_size(to.size());
            let color = c.color.unwrap_or(theme::DIM);
            // Room for the arrow.
            let label = egui::RichText::new(format!("    {now}")).size(11.0).color(color);
            let button = egui::Button::new(label).truncate().min_size(to.size()).fill(Color32::TRANSPARENT);
            let menu = egui::containers::menu::MenuButton::from_button(button);
            arrow(&ui, to.left_center() + vec2(4.0, 0.0), color);
            menu.ui(&mut ui, |ui| goes_to(app, ui, c.id, cut)).0.on_hover_text("Where its sound goes");
        }
        Sort::Group => {
            arrow(ui, to.left_center() + vec2(4.0, 0.0), theme::DIM);
            text(ui, to.left_center() + vec2(16.0, 0.0), Align2::LEFT_CENTER, "Master", 11.0, theme::DIM);
        }
        Sort::Master => {
            let now = app.film.mixer.loudness.0.filter(|_| app.film.play.is_some());
            let now = now.map_or("– LUFS".into(), |v| format!("{v:.1} LUFS"));
            text(ui, to.center(), Align2::CENTER_CENTER, now, 11.0, theme::DIM);
            let tip = "How loud the last three seconds were, the way it is measured for broadcast and streaming";
            ui.interact(to, key("mix-loud"), Sense::hover()).on_hover_text(tip);
        }
    }

    // Left and right.
    pan(app, ui, next(PAN).shrink2(vec2(2.0, 2.0)), c.id, ch.pan);

    // Mute and solo.
    let row = next(BUTTONS).shrink2(vec2(0.0, 2.0));
    if c.sort != Sort::Master {
        let half = (row.width() - 4.0) / 2.0;
        for (i, (letter, tip, on)) in [
            ("M", "Mute", cut.is_muted(c.id)),
            ("S", "Only this and others with S are heard, and what goes into them", cut.is_solo(c.id)),
        ]
        .into_iter()
        .enumerate()
        {
            let r = Rect::from_min_size(row.min + vec2(i as f32 * (half + 4.0), 0.0), vec2(half, row.height()));
            let b = ui.interact(r, key(["mix-mute", "mix-solo"][i]), Sense::click());
            let color = if i == 0 { theme::DANGER } else { theme::ACCENT };
            let fill = match (on, b.hovered()) {
                (true, _) => color.gamma_multiply(0.35),
                (_, true) => theme::HOVER,
                _ => theme::RAISED,
            };
            ui.painter().rect_filled(r, 3.0, fill);
            text(ui, r.center(), Align2::CENTER_CENTER, letter, 11.0, if on { color } else { theme::DIM });
            if b.on_hover_text(tip).clicked() {
                match i {
                    0 => app.mix("Mute", 0, |cut| cut.set_muted(c.id, !on)),
                    _ => app.mix("Solo", 0, |cut| cut.set_solo(c.id, !on)),
                }
            }
        }
    } else {
        lamp(app, ui, row, key("mix-lamp"));
    }

    // The fader with its meter.
    let row = next(h.fader + 14.0).shrink2(vec2(0.0, 7.0));
    let meter = row.with_min_x(row.right() - 15.0);
    let shown = app.film.mixer.shown.get(&c.id).copied().unwrap_or_default();
    paint_meter(ui.painter(), meter, shown, !c.heard);
    fader(app, ui, row.with_max_x(meter.left() - 6.0), c.id, ch.volume);
    let value = next(VALUE);
    let mut v = db(ch.volume).max(SILENT);
    let field = db_field(&mut v, SILENT..=db(Track::MAX_VOLUME));
    let field = ui.push_id(("mix-db", c.id), |ui| {
        ui.style_mut().override_font_id = Some(FontId::proportional(11.0));
        ui.spacing_mut().interact_size.y = VALUE - 2.0;
        ui.spacing_mut().button_padding.y = 0.0;
        ui.put(value.shrink2(vec2(4.0, 1.0)), field)
    });
    set_volume(app, &field.inner, c.id, v);

    if whole.clicked() || whole.secondary_clicked() {
        app.film.mixer.pick(c.id, None);
    }
    if whole.double_clicked() && name.contains(whole.interact_pointer_pos().unwrap_or_default()) {
        start_rename(app, c);
    }
    whole.context_menu(|ui| {
        if c.sort != Sort::Master && ui.button("Rename").clicked() {
            start_rename(app, c);
            ui.close();
        }
        if ui.button("Fader and pan back to the middle").clicked() {
            app.mix("Reset fader", 0, |cut| {
                if let Some(c) = cut.channel_mut(c.id) {
                    (c.volume, c.pan) = (1.0, 0.0);
                }
            });
            ui.close();
        }
        if ui.add_enabled(!ch.effects.is_empty(), egui::Button::new("Remove all effects")).clicked() {
            app.mix("Remove effects", 0, |cut| cut.channel_mut(c.id).into_iter().for_each(|c| c.effects.clear()));
            app.film_changed();
            ui.close();
        }
        if c.sort == Sort::Group && ui.button("Delete group").clicked() {
            delete_group(app, c.id);
            ui.close();
        }
    });
}

fn delete_group(app: &mut App, id: u64) {
    app.mix("Delete group", 0, |cut| cut.remove_group(id));
    app.film_changed();
}

fn start_rename(app: &mut App, c: &Column) {
    if c.sort != Sort::Master {
        app.film.mixer.rename = Some((c.id, c.name.clone(), true));
    }
}

fn rename(app: &mut App, ui: &mut Ui, r: Rect, c: &Column) {
    let Some((id, mut name, mut fresh)) = app.film.mixer.rename.take() else { return };
    match timeline::name_field(ui, r, &mut name, &mut fresh) {
        Typed::Still => app.film.mixer.rename = Some((id, name, fresh)),
        Typed::Dropped => {}
        Typed::Done => {
            let name = name.trim().to_owned();
            let taken = |g: &Group| g.id != id && Group::is_same(&g.name, &name);
            if name.is_empty() {
                return;
            }
            if c.sort == Sort::Group && app.cut().groups.iter().any(taken) {
                return app.toast(format!("There is a group “{name}” already"));
            }
            app.mix(if c.sort == Sort::Group { "Rename group" } else { "Rename track" }, 0, |cut| match c.sort {
                Sort::Track(at) => cut.track_mut(at).name = name,
                _ => cut.groups.iter_mut().filter(|g| g.id == id).for_each(|g| g.name = name.clone()),
            });
        }
    }
}

/// One effect of a channel, with a line for what it holds back.
fn chip(app: &mut App, ui: &mut Ui, r: Rect, channel: u64, e: &Effect) {
    let r = r.shrink2(vec2(0.0, 1.0));
    let b = ui.interact(r, Id::unique(("mix-chip", e.id)), Sense::click());
    let open = app.film.mixer.picked == Some(channel) && app.film.mixer.effect == Some(e.id);
    let fill = match (open, b.hovered()) {
        (true, _) => theme::ACCENT_DIM,
        (_, true) => theme::HOVER,
        _ => theme::RAISED,
    };
    ui.painter().rect_filled(r, 3.0, fill);
    let color = match (e.on, open) {
        (false, _) => theme::DIM.gamma_multiply(0.7),
        (_, true) => theme::ACCENT,
        _ => theme::TEXT,
    };
    fitted(ui, r.shrink2(vec2(5.0, 0.0)), e.kind.label(), 10.5, color);
    let held = app.film.mixer.held.get(&e.id).copied().unwrap_or(0.0).abs();
    if held > 0.1 {
        let w = r.width() * (held / 18.0).min(1.0);
        ui.painter().rect_filled(Rect::from_min_max(pos2(r.right() - w, r.bottom() - 2.0), r.max), 0.0, theme::ACCENT);
    }
    let name = e.preset().map_or(String::new(), |p| format!(": {}", p.name));
    let state = if e.on { "" } else { " (off)" };
    let tip = format!("{}{name}{state}. Click for its settings, Alt + click to switch it on or off", e.kind.label());
    let b = b.on_hover_text(tip);
    if b.clicked() && ui.input(|i| i.modifiers.alt) {
        switch(app, channel, e.id);
    } else if b.clicked() {
        app.film.mixer.pick(channel, Some(e.id));
    }
    b.context_menu(|ui| effect_menu(app, ui, channel, e));
}

fn switch(app: &mut App, channel: u64, id: u64) {
    app.mix("Effect on / off", 0, |cut| {
        if let Some(e) = cut.channel_mut(channel).and_then(|c| c.effect_mut(id)) {
            e.on = !e.on;
        }
    });
}

/// What can be done with an effect as a whole.
fn effect_menu(app: &mut App, ui: &mut Ui, channel: u64, e: &Effect) {
    let cut = app.cut();
    let Some(c) = cut.channel(channel) else { return };
    let Some(i) = c.effects.iter().position(|o| o.id == e.id) else { return };
    if ui.button(if e.on { "Switch off" } else { "Switch on" }).clicked() {
        switch(app, channel, e.id);
        ui.close();
    }
    for (text, there, to) in [("Earlier", i > 0, i.wrapping_sub(1)), ("Later", i + 1 < c.effects.len(), i + 1)] {
        if ui.add_enabled(there, egui::Button::new(text)).clicked() {
            app.mix("Move effect", 0, |cut| cut.channel_mut(channel).into_iter().for_each(|c| c.effects.swap(i, to)));
            ui.close();
        }
    }
    long_menu(ui, "Copy to", |ui| {
        let others = cut.tracks().map(|(_, t)| t.id).chain(cut.groups.iter().map(|g| g.id)).chain([MASTER]);
        for id in others.filter(|id| *id != channel) {
            if ui.button(cut.channel_name(id).unwrap_or_default()).clicked() {
                ui.close();
                if !app.has_room(id) {
                    return;
                }
                let mut copy = e.copy();
                // Nothing reacts to itself in this way.
                copy.listens = copy.listens.filter(|to| *to != id);
                app.mix("Copy effect", 0, |cut| cut.channel_mut(id).into_iter().for_each(|c| c.insert(copy.clone())));
            }
        }
    });
    if ui.button("Remove").clicked() {
        app.film.mixer.pick(channel, Some(e.id));
        app.delete_effect();
        ui.close();
    }
}

/// A menu of channels. If there are too many for the window, it scrolls.
fn long_menu(ui: &mut Ui, name: &str, add: impl FnOnce(&mut Ui)) -> egui::InnerResponse<Option<()>> {
    let height = (ui.ctx().content_rect().height() * 0.6).max(120.0);
    ui.menu_button(name, |ui| {
        egui::ScrollArea::vertical().max_height(height).show(ui, |ui| add(ui));
    })
}

/// The row below the effects: how many there are that have no room, and more.
fn more(app: &mut App, ui: &mut Ui, r: Rect, channel: u64, hidden: usize) {
    let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(("mix-more", channel)).max_rect(r));
    ui.spacing_mut().button_padding = vec2(5.0, 0.0);
    let label = if hidden > 0 { format!("{hidden} more") } else { "+ Effect".into() };
    let label = egui::RichText::new(label).size(10.5).color(theme::DIM);
    let button = egui::Button::new(label).min_size(r.shrink2(vec2(0.0, 1.0)).size()).fill(Color32::TRANSPARENT);
    if hidden > 0 {
        if ui.add(button).on_hover_text("Click to see all of them").clicked() {
            app.film.mixer.pick(channel, None);
        }
        return;
    }
    egui::containers::menu::MenuButton::from_button(button).ui(&mut ui, |ui| effects_menu(app, ui, channel));
}

/// All kinds of effects, each with its presets.
fn effects_menu(app: &mut App, ui: &mut Ui, channel: u64) {
    for kind in Kind::ALL {
        let r = ui.menu_button(kind.label(), |ui| {
            if ui.button("As it comes").clicked() {
                app.add_effect(channel, kind, None);
                ui.close();
            }
            ui.separator();
            for p in kind.presets() {
                if ui.button(p.name).clicked() {
                    app.add_effect(channel, kind, Some(p));
                    ui.close();
                }
            }
        });
        r.response.on_hover_text(kind.tip());
    }
}

/// The groups a track can go to.
fn goes_to(app: &mut App, ui: &mut Ui, id: u64, cut: &Cut) {
    let now = cut.channel(id).and_then(|c| c.to);
    let list = std::iter::once((None, "Master")).chain(cut.groups.iter().map(|g| (Some(g.id), &*g.name)));
    for (to, name) in list {
        if ui.selectable_label(now == to, name).clicked() {
            app.mix("Send track to", 0, |cut| {
                if let Some(c) = cut.channel_mut(id) {
                    c.to = to;
                    // It has all of it now.
                    to.into_iter().for_each(|to| c.send(to, None));
                }
            });
            ui.close();
        }
    }
    ui.separator();
    if ui.button("New group").clicked() {
        new_group(app, Some(id));
        ui.close();
    }
}

/// Red once it was too loud for a file.
fn lamp(app: &mut App, ui: &mut Ui, r: Rect, id: Id) {
    let on = app.film.mixer.clipped;
    let b = ui.interact(r, id, Sense::click());
    ui.painter().rect_filled(r, 3.0, if on { theme::DANGER } else { theme::RAISED });
    let (label, color) = if on { ("Too loud", Color32::WHITE) } else { ("Peaks", theme::DIM) };
    text(ui, r.center(), Align2::CENTER_CENTER, label, 10.5, color);
    let limited = app.cut().master.effects.iter().any(|e| e.kind == Kind::Limiter && e.on);
    let tip = match (on, limited) {
        (true, false) => "It was louder than a file can be, and that crackles. Turn it down, or add a limiter",
        (true, true) => "It was louder than a file can be. The limiter should be the last effect",
        _ => "Turns red when it gets louder than a file can be",
    };
    if b.on_hover_text(tip).clicked() {
        app.film.mixer.clipped = false;
    }
}

/// How far something was dragged, or None if it was not. Shift is for small
/// steps.
fn dragged(app: &mut App, ui: &Ui, b: &Response, value: f32, by: impl Fn(Vec2) -> f32) -> Option<f32> {
    if b.drag_started() {
        app.film.view.drags += 1;
        ui.data_mut(|d| d.insert_temp(b.id, value));
    }
    if !b.dragged() {
        return None;
    }
    let fine = if ui.input(|i| i.modifiers.shift) { 0.2 } else { 1.0 };
    let v = (ui.data(|d| d.get_temp::<f32>(b.id)).unwrap_or(value) + by(b.drag_delta()) * fine).clamp(0.0, 1.0);
    ui.data_mut(|d| d.insert_temp(b.id, v));
    Some(v)
}

fn fader(app: &mut App, ui: &mut Ui, r: Rect, id: u64, volume: f32) {
    let b = ui.interact(r.expand2(vec2(0.0, 7.0)), Id::unique(("mix-fader", id)), Sense::click_and_drag());
    let y = |v: f32| r.bottom() - r.height() * fader_at(v);
    let x = r.right() - 15.0;
    let p = ui.painter();
    if r.height() > 60.0 {
        let marks: &[f32] =
            if r.height() > 120.0 { &[12.0, 6.0, 0.0, -6.0, -12.0, -24.0, -40.0] } else { &[12.0, 0.0, -12.0, -40.0] };
        for v in marks {
            let y = y(10f32.powf(v / 20.0));
            let color = if *v == 0.0 { theme::DIM } else { theme::DIM.gamma_multiply(0.55) };
            p.hline(x - 13.0..=x - 8.0, y, Stroke::new(1.0, color));
            text(ui, pos2(x - 16.0, y), Align2::RIGHT_CENTER, format!("{}", v.abs()), 9.0, color);
        }
    }
    p.rect_filled(Rect::from_x_y_ranges(x - 1.5..=x + 1.5, r.top()..=r.bottom()), 1.5, theme::LINE);
    let knob = Rect::from_center_size(pos2(x, y(volume)), vec2(24.0, 13.0));
    let fill =
        if b.hovered() || b.dragged() { Color32::from_rgb(112, 117, 128) } else { Color32::from_rgb(84, 88, 97) };
    p.rect(knob, 3.0, fill, Stroke::new(1.0, theme::LINE), StrokeKind::Outside);
    p.hline(knob.shrink(4.0).x_range(), knob.center().y, Stroke::new(1.5, theme::TEXT));
    if b.hovered() || b.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeVertical);
    }
    if let Some(v) = dragged(app, ui, &b, fader_at(volume), |d| -d.y / r.height()) {
        // It rests where it changes nothing.
        let near = (v - fader_at(1.0)).abs() * r.height() < 2.0 && !ui.input(|i| i.modifiers.shift);
        let volume = if near { 1.0 } else { gain(db(volume_at(v))) };
        app.mix("Volume", app.mix_key(id, 1), |cut| cut.channel_mut(id).into_iter().for_each(|c| c.volume = volume));
    }
    if b.double_clicked() {
        app.mix("Volume", 0, |cut| cut.channel_mut(id).into_iter().for_each(|c| c.volume = 1.0));
    }
    if b.clicked() {
        app.film.mixer.pick(id, None);
    }
}

fn db_field(v: &mut f32, range: RangeInclusive<f32>) -> egui::DragValue<'_> {
    let field = egui::DragValue::new(v).range(range).speed(0.1);
    let read = |s: &str| if s.trim().to_lowercase().starts_with('s') { Some(SILENT as f64) } else { typed(s) };
    field.custom_formatter(|v, _| db_text(v as f32)).custom_parser(read).update_while_editing(false)
}

/// Whether a number was changed. One that was only clicked comes back as it is
/// shown, which is not as exact as it was.
fn is_new(field: &Response, was: &str, now: &str) -> bool {
    field.changed() && (field.dragged() || was != now)
}

fn set_volume(app: &mut App, field: &Response, id: u64, v: f32) {
    if field.drag_started() {
        app.film.view.drags += 1;
    }
    let was = app.cut().channel(id).map_or(1.0, |c| c.volume);
    if is_new(field, &db_text(db(was).max(SILENT)), &db_text(v)) {
        app.mix("Volume", app.mix_key(id, 1), |cut| cut.channel_mut(id).into_iter().for_each(|c| c.volume = gain(v)));
    }
}

fn pan_text(v: f32) -> String {
    let n = (v.abs() * 100.0).round();
    match v {
        _ if n == 0.0 => "Middle".into(),
        v if v < 0.0 => format!("Left {n}"),
        _ => format!("Right {n}"),
    }
}

fn pan(app: &mut App, ui: &mut Ui, r: Rect, id: u64, now: f32) {
    let b = ui.interact(r, Id::unique(("mix-pan", id)), Sense::click_and_drag());
    let p = ui.painter();
    p.rect_filled(r, 3.0, theme::LINE);
    let x = |v: f32| r.center().x + v * (r.width() / 2.0 - 2.0);
    let (a, z) = (x(now.min(0.0)), x(now.max(0.0)));
    p.rect_filled(Rect::from_x_y_ranges(a..=z, r.shrink(3.0).y_range()), 0.0, theme::ACCENT_DIM);
    let color = if b.hovered() || b.dragged() { theme::ACCENT } else { theme::TEXT };
    p.vline(r.center().x, r.y_range(), Stroke::new(1.0, theme::RAISED));
    p.vline(x(now), r.shrink(1.0).y_range(), Stroke::new(2.0, color));
    if b.hovered() || b.dragged() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
    }
    if let Some(v) = dragged(app, ui, &b, (now + 1.0) / 2.0, |d| d.x / r.width()) {
        let v = v * 2.0 - 1.0;
        let v = if v.abs() < 0.04 && !ui.input(|i| i.modifiers.shift) { 0.0 } else { (v * 100.0).round() / 100.0 };
        app.mix("Pan", app.mix_key(id, 2), |cut| cut.channel_mut(id).into_iter().for_each(|c| c.pan = v));
    }
    if b.double_clicked() {
        app.mix("Pan", 0, |cut| cut.channel_mut(id).into_iter().for_each(|c| c.pan = 0.0));
    }
    b.on_hover_text(format!("Left and right: {}. Double-click for the middle", pan_text(now).to_lowercase()));
}

// ---- The settings beside it ----------------------------------------------------------

const LABEL: f32 = 86.0;

fn row<R>(ui: &mut Ui, label: &str, tip: &str, add: impl FnOnce(&mut Ui) -> R) -> R {
    ui.horizontal(|ui| {
        let (r, b) = ui.allocate_exact_size(vec2(LABEL, 20.0), Sense::hover());
        fitted(ui, r, label, 12.0, theme::DIM);
        if !tip.is_empty() {
            b.on_hover_text(tip);
        }
        add(ui)
    })
    .inner
}

/// A slider with its number. True if it was moved.
fn slider(
    app: &mut App,
    ui: &mut Ui,
    v: &mut f32,
    range: (f32, f32),
    log: bool,
    text: impl Fn(f32) -> String,
    read: impl Fn(&str) -> Option<f64>,
) -> bool {
    let was = *v;
    ui.spacing_mut().slider_width = (ui.available_width() - 74.0).max(40.0);
    let a = ui.add(egui::Slider::new(v, range.0..=range.1).logarithmic(log).show_value(false));
    let speed = if log { (was * 0.01).max(0.01) } else { (range.1 - range.0) / 400.0 };
    let field = egui::DragValue::new(v).range(range.0..=range.1).speed(speed);
    let field = field.custom_formatter(|v, _| text(v as f32)).custom_parser(read).update_while_editing(false);
    let b = ui.add(field);
    if b.changed() && !is_new(&b, &text(was), &text(*v)) {
        *v = was;
    }
    if a.drag_started() || b.drag_started() {
        app.film.view.drags += 1;
    }
    (a.changed() || b.changed()) && *v != was
}

/// The settings of the channel that was clicked.
pub fn settings(app: &mut App, ui: &mut Ui) {
    let cut = app.cut();
    let Some((id, c)) = app.film.mixer.picked.and_then(|id| Some((id, cut.channel(id)?))) else {
        return nothing_picked(app, ui);
    };
    ui.horizontal(|ui| {
        let (r, _) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::hover());
        Icon::Mixer.paint(ui.painter(), r, theme::ACCENT);
        let name = if id == MASTER { "Master" } else { cut.channel_name(id).unwrap_or_default() };
        ui.add(egui::Label::new(egui::RichText::new(name).size(14.0).strong()).truncate());
    });
    let is_track = cut.place_of(id).is_some();
    row(ui, "Volume", "", |ui| {
        let (mut at, was) = (fader_at(c.volume), c.volume);
        ui.spacing_mut().slider_width = (ui.available_width() - 74.0).max(40.0);
        let a = ui.add(egui::Slider::new(&mut at, 0.0..=1.0).show_value(false));
        let mut v = db(was).max(SILENT);
        let b = ui.add(db_field(&mut v, SILENT..=db(Track::MAX_VOLUME)));
        if a.changed() {
            v = db(volume_at(at));
        }
        set_volume(app, &(a | b), id, v);
    });
    row(ui, "Pan", "", |ui| {
        let mut v = c.pan * 100.0;
        if slider(app, ui, &mut v, (-100.0, 100.0), false, |v| pan_text(v / 100.0), typed_pan) {
            // The middle is easy to find with the mouse.
            let near = v.abs() < 3.0 && ui.ctx().dragged_id().is_some() && !ui.input(|i| i.modifiers.shift);
            let v = if near { 0.0 } else { v.round() / 100.0 };
            app.mix("Pan", app.mix_key(id, 2), |cut| cut.channel_mut(id).into_iter().for_each(|c| c.pan = v));
        }
    });
    if is_track {
        row(ui, "Goes to", "", |ui| {
            let now = c.to.and_then(|id| cut.group(id)).map_or("Master", |g| &g.name);
            long_menu(ui, now, |ui| goes_to(app, ui, id, &cut));
        });
    }
    if id == MASTER {
        loudness(app, ui);
    } else {
        sends(app, ui, id, &cut);
    }

    super::inspector::section(ui, "Effects");
    // The same one until the end, or what is typed there would be lost by a click
    // on another one.
    let open = app.film.mixer.effect;
    for e in &c.effects {
        ui.push_id(e.id, |ui| effect(app, ui, id, e, &cut, open == Some(e.id)));
    }
    if c.effects.is_empty() {
        ui.weak("None yet. They are heard from above to below.");
    }
    ui.menu_button("Add effect", |ui| effects_menu(app, ui, id));

    if cut.group(id).is_some() {
        ui.add_space(8.0);
        ui.separator();
        let tip = "What went to it goes to the master";
        if ui.button("Delete group").on_hover_text(tip).clicked() {
            delete_group(app, id);
        }
    }
}

fn nothing_picked(app: &mut App, ui: &mut Ui) {
    ui.label(egui::RichText::new("Mixer").size(14.0).strong());
    ui.add_space(2.0);
    let key = Cmd::Film(Do::Mixer).key_or_name(ui.ctx());
    for t in [
        "Every track has a fader. Click a channel to see its settings and effects here.".to_owned(),
        "Tracks can go to a group: turn down all the music with one fader, or put one effect on all voices.".to_owned(),
        "In the end everything goes through the master.".to_owned(),
        "Double-click a fader to put it back. Shift is for small steps.".to_owned(),
        format!("{key} goes back to the timeline."),
    ] {
        ui.add(egui::Label::new(egui::RichText::new(t).color(theme::DIM)).wrap());
    }
    loudness(app, ui);
}

/// How much of a channel goes to groups besides where it goes anyway.
fn sends(app: &mut App, ui: &mut Ui, id: u64, cut: &Cut) {
    let Some(c) = cut.channel(id) else { return };
    super::inspector::section(ui, "Sends");
    for s in &c.sends {
        let Some(g) = cut.group(s.to) else { continue };
        let tip = "How much of it goes there as well";
        ui.push_id(s.to, |ui| {
            row(ui, &g.name, tip, |ui| {
                let mut v = db(s.amount).max(SILENT);
                ui.spacing_mut().slider_width = (ui.available_width() - 96.0).max(30.0);
                let a = ui.add(egui::Slider::new(&mut v, SILENT..=db(Track::MAX_VOLUME)).show_value(false));
                let b = ui.add(db_field(&mut v, SILENT..=db(Track::MAX_VOLUME)));
                if a.drag_started() || b.drag_started() {
                    app.film.view.drags += 1;
                }
                if a.changed() || is_new(&b, &db_text(db(s.amount).max(SILENT)), &db_text(v)) {
                    let key = app.mix_key(id ^ s.to.rotate_left(7), 3);
                    app.mix("Send", key, |cut| {
                        cut.channel_mut(id).into_iter().for_each(|c| c.send(s.to, Some(gain(v))))
                    });
                }
                if theme::icon_button(ui, Icon::Trash, 18.0, false, "Do not send it there").clicked() {
                    app.mix("Remove send", 0, |cut| cut.channel_mut(id).into_iter().for_each(|c| c.send(s.to, None)));
                }
            })
        });
    }
    let r = long_menu(ui, "Send to", |ui| {
        let free = |g: &&Group| c.sent_to(g.id).is_none() && cut.can_send(id, g.id);
        let mut to = None;
        for g in cut.groups.iter().filter(free) {
            if ui.button(&g.name).clicked() {
                to = Some(Some(g.id));
            }
        }
        let there = cut.can_send_on(id) && cut.groups.len() < MAX_GROUPS;
        let new = ui.add_enabled(there, egui::Button::new("New reverb"));
        let new = new.on_disabled_hover_text("What a group gets from another one does not go any further");
        if new.on_hover_text("A room that several tracks can share").clicked() {
            to = Some(None);
        }
        if let Some(to) = to {
            app.mix("Send", 0, |cut| {
                let to = to.unwrap_or_else(|| cut.add_reverb());
                // Not all of it at first: a reverb is soon too much.
                cut.channel_mut(id).into_iter().for_each(|c| c.send(to, Some(gain(-12.0))));
            });
            ui.close();
        }
    });
    r.response.on_hover_text("A part of it goes to a group as well, such as a reverb that others share");
}

fn effect(app: &mut App, ui: &mut Ui, channel: u64, e: &Effect, cut: &Cut, open: bool) {
    let frame = egui::Frame::NONE.fill(theme::SUNKEN).corner_radius(4.0).inner_margin(egui::Margin::symmetric(7, 5));
    frame.show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.horizontal(|ui| {
            let mut on = e.on;
            if ui.checkbox(&mut on, "").on_hover_text("On / off").changed() {
                switch(app, channel, e.id);
            }
            let color = if e.on { theme::TEXT } else { theme::DIM };
            let name = egui::RichText::new(e.kind.label()).strong().color(color);
            let name = ui.add(egui::Label::new(name).sense(Sense::click()).selectable(false));
            if name.on_hover_text(e.kind.tip()).clicked() {
                app.film.mixer.effect = (!open).then_some(e.id);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 3.0;
                let fold = if open { "Fold away" } else { "Show its settings" };
                let (r, b) = ui.allocate_exact_size(Vec2::splat(18.0), Sense::click());
                let c = r.center();
                let tip = |a: Vec2, b: Vec2, d: Vec2| vec![c + a, c + b, c + d];
                let points = match open {
                    true => tip(vec2(-4.0, -2.0), vec2(0.0, 2.0), vec2(4.0, -2.0)),
                    false => tip(vec2(2.0, -4.0), vec2(-2.0, 0.0), vec2(2.0, 4.0)),
                };
                let color = if b.hovered() { theme::TEXT } else { theme::DIM };
                ui.painter().line(points, Stroke::new(1.5, color));
                if b.on_hover_text(fold).clicked() {
                    app.film.mixer.effect = (!open).then_some(e.id);
                }
                ui.menu_button("…", |ui| effect_menu(app, ui, channel, e));
                let now = e.preset().map_or("Presets", |p| p.name);
                // The name of the effect is more important than all of this one.
                let button = egui::Button::new(egui::RichText::new(now).size(11.5)).truncate();
                egui::containers::menu::MenuButton::from_button(button).ui(ui, |ui| {
                    for p in e.kind.presets() {
                        if ui.selectable_label(now == p.name, p.name).clicked() {
                            let mut e = e.clone();
                            app.set_preset(channel, &mut e, Some(p));
                            set_effect(app, channel, 0, e);
                            ui.close();
                        }
                    }
                });
            });
        });
        if open {
            ui.add_space(2.0);
            match e.kind {
                Kind::Eq => curve(app, ui, channel, e),
                Kind::Compressor => {
                    listens(app, ui, channel, e, cut);
                    held(app, ui, e);
                }
                Kind::Limiter => held(app, ui, e),
                _ => {}
            }
            for (i, (k, v)) in e.shown().enumerate() {
                knob(app, ui, channel, e, i as u64, k, v);
            }
        }
    });
}

fn set_effect(app: &mut App, channel: u64, key: u64, new: Effect) {
    app.mix(new.kind.label(), key, |cut| {
        if let Some(e) = cut.channel_mut(channel).and_then(|c| c.effect_mut(new.id)) {
            *e = new;
        }
    });
}

fn knob(app: &mut App, ui: &mut Ui, channel: u64, e: &Effect, i: u64, k: &'static Knob, now: f32) {
    row(ui, k.label, k.tip, |ui| {
        let mut v = now;
        let changed = if k.unit == Unit::Switch {
            let mut on = now >= 0.5;
            let r = ui.checkbox(&mut on, "");
            v = on as u8 as f32;
            r.changed()
        } else {
            let off = if k.key == "high_cut" { k.range.1 } else { k.range.0 };
            let ms = k.unit == Unit::Milliseconds;
            let read = |s: &str| match s.trim() {
                s if s.eq_ignore_ascii_case("off") => Some(off as f64),
                s if ms => typed_ms(s),
                s => typed(s),
            };
            slider(app, ui, &mut v, k.range, k.is_log(), |v| k.text(v), read)
        };
        if changed {
            let mut e = e.clone();
            e.set(k.key, v);
            set_effect(app, channel, app.mix_key(e.id, 8 + i), e);
        }
    });
}

/// Which channel turns this one down.
fn listens(app: &mut App, ui: &mut Ui, channel: u64, e: &Effect, cut: &Cut) {
    row(ui, "Reacts to", "Its own sound, or another channel: music gets quieter while somebody speaks", |ui| {
        let name = |id: u64| cut.channel_name(id).unwrap_or_default().to_owned();
        let now = e.listens.map_or("Its own sound".into(), name);
        long_menu(ui, &now, |ui| {
            let others = cut.groups.iter().map(|g| g.id).chain(cut.tracks().map(|(_, t)| t.id));
            let list = std::iter::once(None).chain(others.filter(|id| *id != channel).map(Some));
            for to in list {
                let text = to.map_or("Its own sound".into(), name);
                if ui.selectable_label(e.listens == to, text).clicked() {
                    let mut new = e.clone();
                    new.listens = to;
                    set_effect(app, channel, 0, new);
                    ui.close();
                }
            }
        });
    });
}

/// How much it holds back just now.
fn held(app: &mut App, ui: &mut Ui, e: &Effect) {
    let v = app.film.mixer.held.get(&e.id).copied().unwrap_or(0.0).abs();
    row(ui, "Holds back", "How much quieter it makes the sound just now", |ui| {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width() - 62.0, 6.0), Sense::hover());
        ui.painter().rect_filled(r, 2.0, theme::LINE);
        let w = r.width() * (v / 24.0).min(1.0);
        ui.painter().rect_filled(r.with_max_x(r.left() + w), 2.0, theme::ACCENT);
        ui.weak(format!("{v:.1} dB"));
    });
}

const LOW: f32 = 20.0;
const HIGH: f32 = 20_000.0;
/// What the picture of an EQ shows, up and down.
const TALL: f32 = 20.0;

/// What an EQ does to every pitch, with points to drag.
fn curve(app: &mut App, ui: &mut Ui, channel: u64, e: &Effect) {
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 112.0), Sense::hover());
    let p = ui.painter_at(r);
    p.rect_filled(r, 3.0, theme::LINE);
    let x = |hz: f32| r.left() + r.width() * (hz / LOW).ln() / (HIGH / LOW).ln();
    let y = |db: f32| r.center().y - db / TALL * r.height() / 2.0;
    let grid = Stroke::new(1.0, theme::RAISED.gamma_multiply(0.6));
    for (hz, name) in [(100.0, "100"), (1000.0, "1k"), (10_000.0, "10k")] {
        p.vline(x(hz), r.y_range(), grid);
        p.text(pos2(x(hz) + 3.0, r.bottom() - 2.0), Align2::LEFT_BOTTOM, name, FontId::proportional(9.0), theme::DIM);
    }
    [-12.0, 0.0, 12.0].into_iter().for_each(|v| _ = p.hline(r.x_range(), y(v), grid));
    let n = (r.width() / 2.0) as usize;
    let hz = |i: usize| LOW * (HIGH / LOW).powf(i as f32 / n as f32);
    let points: Vec<Pos2> = (0..=n).map(|i| pos2(x(hz(i)), y(eq_at(e, hz(i)).clamp(-40.0, 40.0)))).collect();
    let color = if e.on { theme::ACCENT } else { theme::DIM };
    p.line(points, Stroke::new(1.8, color));

    // Which knobs a point turns: the pitch, and how much of it.
    let handles = [
        ("low_cut", None),
        ("low_at", Some("low")),
        ("mid_at", Some("mid")),
        ("high_at", Some("high")),
        ("high_cut", None),
    ];
    for (i, (at, much)) in handles.into_iter().enumerate() {
        let k = |key: &str| e.kind.knobs().iter().find(|k| k.key == key).expect("it has this knob");
        let real = pos2(x(e.value(at)), y(much.map_or(0.0, |m| e.value(m))));
        let c = real.clamp(r.min + Vec2::splat(6.0), r.max - Vec2::splat(6.0));
        let b = ui.interact(
            Rect::from_center_size(c, Vec2::splat(16.0)),
            Id::unique(("eq", e.id, at)),
            Sense::click_and_drag(),
        );
        let fill = if b.hovered() || b.dragged() { theme::ACCENT } else { theme::RAISED };
        p.circle(c, 4.5, fill, Stroke::new(1.3, color));
        if b.drag_started() {
            app.film.view.drags += 1;
            ui.data_mut(|d| d.insert_temp(b.id, real));
        }
        let mut new = e.clone();
        if b.dragged() {
            let by = b.drag_delta();
            let to = ui.data(|d| d.get_temp::<Pos2>(b.id)).unwrap_or(real) + by;
            ui.data_mut(|d| d.insert_temp(b.id, to));
            // A cut that is off is at the border, and stays off for a little.
            let part = match (to.x - r.left()) / r.width() {
                v if much.is_none() && v < 0.02 => 0.0,
                v if much.is_none() && v > 0.98 => 1.0,
                v => v,
            };
            if by.x != 0.0 {
                new.set(at, LOW * (HIGH / LOW).powf(part));
            }
            if let Some(m) = much.filter(|_| by.y != 0.0) {
                let v = (r.center().y - to.y) / (r.height() / 2.0) * TALL;
                new.set(m, if v.abs() < 0.4 { 0.0 } else { v });
            }
        }
        let wheel = ui.input(|i| i.smooth_scroll_delta().y);
        if at == "mid_at" && b.hovered() && wheel != 0.0 {
            new.set("mid_width", e.value("mid_width") * (wheel * 0.004).exp());
            ui.input_mut(|i| i.smooth_scroll_delta = Vec2::ZERO);
        }
        if b.double_clicked() {
            for key in [Some(at), much].into_iter().flatten() {
                new.set(key, k(key).usual);
            }
        }
        if new != *e {
            set_effect(app, channel, app.mix_key(e.id, 32 + i as u64), new);
        }
        let mut tip = format!("{}: {}", k(at).label, k(at).text(e.value(at)));
        if let Some(m) = much {
            tip = format!("{}: {} at {}", k(m).label, k(m).text(e.value(m)), k(at).text(e.value(at)));
        }
        let wide = if at == "mid_at" { ". The wheel makes it wider" } else { "" };
        b.on_hover_text(format!("{tip}{wide}. Double-click to put it back"));
    }
}

/// How loud the film is as a whole, for those who ask for a number.
fn loudness(app: &mut App, ui: &mut Ui) {
    super::inspector::section(ui, "Loudness");
    let m = &app.film.mixer;
    let number = |v: Option<f32>| v.map_or("–".to_owned(), |v| format!("{v:.1} LUFS"));
    if app.film.play.is_some() {
        row(ui, "Just now", "The last three seconds", |ui| ui.label(number(m.loudness.0)));
        row(ui, "Since play", "Everything since it began to play", |ui| ui.label(number(m.loudness.1)));
    }
    if let Some(done) = &m.measured {
        let old = !app.is_measured();
        ui.scope(|ui| {
            if old {
                ui.multiply_opacity(0.55);
            }
            let what = if done.of.marks.is_some() { "In to out" } else { "Whole film" };
            row(ui, what, "The number that broadcasters and streaming services ask for", |ui| {
                ui.strong(number(done.whole))
            });
            row(ui, "Loudest peak", "Should not be above -1 dB", |ui| {
                let color = if done.peak > -0.9 { theme::DANGER } else { theme::TEXT };
                ui.colored_label(color, format!("{:.1} dB", done.peak))
            });
        });
        if old {
            ui.weak("Before the last change");
        }
    }
    let busy = m.measuring.is_some();
    let label = match (busy, app.cut().marks) {
        (true, _) => "Measuring…",
        (_, Some(_)) => "Measure from in to out",
        _ => "Measure the whole film",
    };
    let there = !busy && !app.cut().is_empty();
    if ui.add_enabled(there, egui::Button::new(label)).clicked() {
        app.measure();
    }
    let hint = "Online about -14 LUFS. Television -23 in Europe, -24 in the US. Peaks not above -1 dB.";
    ui.add(egui::Label::new(egui::RichText::new(hint).size(11.5).color(theme::DIM)).wrap());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn faders_and_numbers_say_the_same() {
        for v in [0.0, 0.01, 0.5, 1.0, 2.0, 4.0] {
            assert!((volume_at(fader_at(v)) - v).abs() < 1e-3);
        }
        assert!((gain(db(0.5)) - 0.5).abs() < 1e-6);
        assert_eq!(
            (gain(SILENT), db_text(-70.0), db_text(-3.04), db_text(0.01)),
            (0.0, "Silent".into(), "-3.0 dB".into(), "0.0 dB".into())
        );
        assert_eq!(
            (typed("-6,5 dB"), typed(" 1.2 kHz"), typed("3k"), typed("x")),
            (Some(-6.5), Some(1200.0), Some(3000.0), None)
        );
        for (text, v) in
            [("Left 30", -30.0), ("l", -100.0), ("R 20", 20.0), ("Middle", 0.0), ("centre", 0.0), ("-7", -7.0)]
        {
            assert_eq!(typed_pan(text), Some(v), "{text}");
        }
        assert_eq!(typed_pan(&pan_text(-0.5)), Some(-50.0));
        assert_eq!(
            (typed_ms("2 s"), typed_ms("1,5sec"), typed_ms("20 ms"), typed_ms("7")),
            (Some(2000.0), Some(1500.0), Some(20.0), Some(7.0))
        );
        assert_eq!(
            (pan_text(0.0), pan_text(-0.5), pan_text(1.0)),
            ("Middle".into(), "Left 50".into(), "Right 100".into())
        );
    }

    #[test]
    fn there_is_always_room_for_a_fader() {
        for (height, most) in [(100.0, 0), (250.0, 1), (290.0, 9), (700.0, 9)] {
            let h = Heights::new(height, most);
            assert!(h.chips >= 1 && h.fader >= 24.0 && (height < 250.0 || h.fader >= 90.0), "{height}: {}", h.fader);
        }
        assert_eq!(Heights::new(700.0, 9).chips, 10);
    }
}

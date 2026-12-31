//! The film on screen, and next to it the source that a part is chosen from.
//!
//! Pictures are worked out in the background in the size they are seen in and
//! kept, so that playing never waits for one.

use super::{from_timecode, timecode, Do, Tool};
use crate::app::App;
use crate::graph::ease_choices;
use crate::theme::{self, Icon};
use anima_core::camera::{untouched, Pose, View};
use anima_core::comp::Memo;
use anima_core::film::movie::Progress;
use anima_core::film::Moment;
use anima_core::film::{Cut, Place, Source, Strip, Title};
use anima_core::Project;
use egui::{
    pos2, vec2, Align2, Color32, ColorImage, CursorIcon, FontId, Id, Pos2, Rect, Sense, Stroke, StrokeKind, Ui,
};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};

/// Seconds without a change before pictures are made ahead of time.
const IDLE: f64 = 0.6;
/// Width of the first, quick version.
const QUICK: f32 = 320.0;
/// Largest width while playing.
const MOVING: f32 = 960.0;
const KEEP: usize = 512 << 20;
const MEMO: usize = 192 << 20;
const SCALES: [f32; 9] = [0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 0.75, 0.875, 1.0];

fn step(zoom: f32) -> f32 {
    SCALES.into_iter().find(|s| *s >= zoom * 0.98).unwrap_or(1.0)
}

/// The places on screen that show a frame.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Slot {
    Film,
    Source,
    /// The two sides of a cut that is being trimmed.
    Before,
    After,
}

struct Item {
    scale: f32,
    used: u64,
    image: Arc<ColorImage>,
}

/// Finished pictures by their content.
#[derive(Default)]
struct Cache {
    items: HashMap<u64, Vec<Item>>,
    bytes: usize,
    clock: u64,
}

fn bytes(i: &Item) -> usize {
    i.image.pixels().len() * 4
}

impl Cache {
    /// The next larger one, or the largest there is.
    fn get(&mut self, content: u64, scale: f32) -> Option<(f32, Arc<ColorImage>)> {
        self.clock += 1;
        let list = self.items.get_mut(&content)?;
        let i = list.iter().position(|i| i.scale >= scale * 0.99).unwrap_or(list.len() - 1);
        list[i].used = self.clock;
        Some((list[i].scale, list[i].image.clone()))
    }

    fn has(&self, content: u64, scale: f32) -> bool {
        self.items.get(&content).is_some_and(|l| l.iter().any(|i| i.scale >= scale * 0.99))
    }

    fn put(&mut self, content: u64, scale: f32, image: Arc<ColorImage>, limit: usize) {
        self.clock += 1;
        let item = Item { scale, used: self.clock, image };
        self.bytes += bytes(&item);
        let list = self.items.entry(content).or_default();
        list.push(item);
        list.sort_by(|a, b| a.scale.total_cmp(&b.scale));
        while self.bytes > limit && self.items.len() > 1 {
            let last = |l: &Vec<Item>| l.iter().map(|i| i.used).max().unwrap_or(0);
            let oldest = *self.items.iter().min_by_key(|(_, l)| last(l)).expect("there is more than one").0;
            self.bytes -= self.items.remove(&oldest).map_or(0, |l| l.iter().map(bytes).sum());
        }
    }
}

#[derive(Clone)]
struct Want {
    slot: Slot,
    project: Arc<Project>,
    cut: Arc<Cut>,
    frame: u32,
    content: u64,
    scale: f32,
    quick: bool,
}

impl Want {
    fn is(&self, o: &Want) -> bool {
        self.content == o.content && self.scale == o.scale
    }
}

struct Run {
    want: Want,
    cancel: Arc<AtomicBool>,
}

struct Done {
    slot: Slot,
    content: u64,
    scale: f32,
    quick: bool,
    order: u64,
    seconds: f32,
    /// None if it was cancelled.
    image: Option<ColorImage>,
}

/// What a place shows at the moment.
struct Shown {
    texture: egui::TextureHandle,
    content: u64,
    scale: f32,
    order: u64,
}

type Stamps = (Weak<Project>, Weak<Cut>, HashMap<u32, u64>);

pub struct Monitor {
    tx: Sender<Done>,
    rx: Receiver<Done>,
    pool: Option<rayon::ThreadPool>,
    running: Vec<Run>,
    wants: Vec<Want>,
    cache: Cache,
    memo: Arc<Mutex<Memo>>,
    stamps: HashMap<Slot, Stamps>,
    shown: HashMap<Slot, Shown>,
    orders: u64,
    seconds: f32,
    playing: bool,
    last: Option<(Weak<Project>, Slot, u32)>,
    quiet_since: f64,
    /// Everything that there is room for is ready, in this size and from this
    /// frame on.
    ready: Option<(Weak<Project>, Weak<Cut>, u32, f32)>,
    /// What to say about how fast it is, with `ANIMA_STATS=1`.
    stats: Option<(Instant, u32, u32)>,
    /// The end of a slow push that is being changed.
    pub at_end: bool,
    grab: Option<Grab>,
    /// The time in the field while it is being typed.
    typed: Option<String>,
}

impl Default for Monitor {
    fn default() -> Self {
        let (tx, rx) = channel();
        Monitor {
            tx,
            rx,
            pool: None,
            running: Vec::new(),
            wants: Vec::new(),
            cache: Cache::default(),
            memo: Arc::new(Mutex::new(Memo::new(MEMO))),
            stamps: HashMap::new(),
            shown: HashMap::new(),
            orders: 0,
            seconds: 0.0,
            playing: false,
            last: None,
            quiet_since: 0.0,
            ready: None,
            stats: std::env::var_os("ANIMA_STATS").map(|_| (Instant::now(), 0, 0)),
            at_end: false,
            grab: None,
            typed: None,
        }
    }
}

impl Drop for Monitor {
    fn drop(&mut self) {
        self.running.iter().for_each(|r| r.cancel.store(true, Ordering::Relaxed));
    }
}

fn threads() -> usize {
    // One core stays free for the rest.
    std::thread::available_parallelism().map_or(2, |n| n.get()).saturating_sub(1).max(1)
}

impl Monitor {
    /// The same frames may look different now.
    pub fn forget(&mut self) {
        self.stamps.clear();
        self.ready = None;
    }

    /// Takes what the workers have finished.
    pub fn begin(&mut self, ctx: &egui::Context) {
        self.wants.clear();
        self.playing = false;
        while let Ok(done) = self.rx.try_recv() {
            self.running.retain(|r| r.want.content != done.content || r.want.scale != done.scale);
            let Some(image) = done.image.map(Arc::new) else { continue };
            if !done.quick {
                self.seconds = self.seconds * 0.8 + done.seconds * 0.2;
            }
            self.cache.put(done.content, done.scale, image.clone(), KEEP);
            self.ready = None;
            // While something is dragged, a picture that is a little behind is
            // better than one that is far behind.
            if let Some(s) = self.shown.get(&done.slot).filter(|s| s.order < done.order && done.quick) {
                let texture = s.texture.clone();
                self.set(ctx, done.slot, Some(texture), done.content, done.scale, image, done.order);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn set(
        &mut self,
        ctx: &egui::Context,
        slot: Slot,
        texture: Option<egui::TextureHandle>,
        content: u64,
        scale: f32,
        image: Arc<ColorImage>,
        order: u64,
    ) {
        let image = egui::ImageData::Color(image);
        let texture = match texture {
            Some(mut t) => {
                t.set(image, egui::TextureOptions::LINEAR);
                t
            }
            None => ctx.load_texture(format!("{slot:?}"), image, egui::TextureOptions::LINEAR),
        };
        self.shown.insert(slot, Shown { texture, content, scale, order });
    }

    fn stamp(&mut self, slot: Slot, project: &Arc<Project>, cut: &Arc<Cut>, frame: u32) -> u64 {
        let known = self.stamps.entry(slot).or_default();
        if known.0.as_ptr() != Arc::as_ptr(project) || known.1.as_ptr() != Arc::as_ptr(cut) {
            *known = (Arc::downgrade(project), Arc::downgrade(cut), HashMap::new());
        }
        *known.2.entry(frame).or_insert_with(|| Moment::new(project, cut, frame).stamp())
    }

    fn want(
        &mut self,
        slot: Slot,
        project: &Arc<Project>,
        cut: &Arc<Cut>,
        frame: u32,
        (scale, quick): (f32, bool),
    ) -> bool {
        let content = self.stamp(slot, project, cut, frame);
        if self.cache.has(content, scale) || Moment::new(project, cut, frame).waits() {
            return false;
        }
        let want = Want { slot, project: project.clone(), cut: cut.clone(), frame, content, scale, quick };
        if !self.wants.iter().any(|w| w.is(&want)) {
            self.wants.push(want);
        }
        true
    }

    /// The picture to show in a place that is `width` pixels wide. The last
    /// one stays until the right one is ready.
    pub fn picture(
        &mut self,
        ctx: &egui::Context,
        slot: Slot,
        (project, cut): (&Arc<Project>, &Arc<Cut>),
        frame: u32,
        width: f32,
        playing: bool,
    ) -> Option<egui::TextureId> {
        self.playing |= playing;
        let full = step(width / project.width as f32);
        let scale = if playing { full.min(step(MOVING / project.width as f32)) } else { full };
        let content = self.stamp(slot, project, cut, frame);
        let known = self.cache.get(content, scale);
        if let Some((have, image)) = known {
            let fits = |s: &Shown| s.content == content && s.scale == have;
            if !self.shown.get(&slot).is_some_and(fits) {
                self.orders += 1;
                let old = self.shown.remove(&slot).map(|s| s.texture);
                self.set(ctx, slot, old, content, have, image, self.orders);
            }
            if have < scale * 0.99 && !playing {
                self.want(slot, project, cut, frame, (scale, false));
            }
        } else if !playing {
            self.want(slot, project, cut, frame, (scale.min(step(QUICK / project.width as f32)), true));
            self.want(slot, project, cut, frame, (scale, false));
        }
        if let Some((_, frames, missed)) = self.stats.as_mut().filter(|_| playing) {
            *frames += 1;
            *missed += !self.cache.has(content, 0.0) as u32;
        }
        self.shown.get(&slot).map(|s| s.texture.id())
    }

    /// Asks for frames that will be needed soon.
    fn ahead(&mut self, slot: Slot, project: &Arc<Project>, cut: &Arc<Cut>, frames: &[u32], width: f32) {
        let scale = step(width / project.width as f32).min(step(MOVING / project.width as f32));
        // What is too close to be ready in time gets its turn when it comes
        // round again.
        let late = (self.seconds * project.fps / threads() as f32) as usize;
        for f in frames.iter().skip(late.min(frames.len() / 2)) {
            self.want(slot, project, cut, *f, (scale, false));
        }
    }

    /// The rest of the film, while nothing else goes on.
    fn idle(&mut self, now: f64, project: &Arc<Project>, cut: &Arc<Cut>, frame: u32, width: f32) -> f64 {
        let here = (Arc::downgrade(project), Slot::Film, frame);
        if !self.last.as_ref().is_some_and(|l| l.0.ptr_eq(&here.0) && l.2 == frame) {
            (self.last, self.quiet_since) = (Some(here), now);
        }
        let left = IDLE - (now - self.quiet_since);
        if left > 0.0 || !self.wants.is_empty() {
            return left.max(0.0);
        }
        let scale = step(width / project.width as f32).min(step(MOVING / project.width as f32));
        let ready = (Arc::downgrade(project), Arc::downgrade(cut), frame, scale);
        let same = |r: &(Weak<Project>, Weak<Cut>, u32, f32)| {
            r.0.ptr_eq(&ready.0) && r.1.ptr_eq(&ready.1) && (r.2, r.3) == (frame, scale)
        };
        if self.ready.as_ref().is_some_and(same) {
            return f64::MAX;
        }
        let size = (project.width as f32 * scale) * (project.height as f32 * scale) * 4.0;
        let room = (KEEP as f32 * 0.7 / size) as usize;
        let r = cut.range();
        let (a, b) = (r.start.min(frame), r.end.max(frame + 1));
        let (mut wanted, mut all) = (0, true);
        for f in (frame + 1..b).chain(a..frame).take(room) {
            let content = self.stamp(Slot::Film, project, cut, f);
            if self.cache.has(content, scale) {
                continue;
            }
            // Some still wait for a movie or a scene to be read.
            all = false;
            wanted += self.want(Slot::Film, project, cut, f, (scale, false)) as usize;
            if wanted >= 2 * threads() {
                break;
            }
        }
        if all {
            self.ready = Some(ready);
        }
        f64::MAX
    }

    /// Begins with what was asked for since `begin`.
    pub fn work(&mut self, ctx: &egui::Context) {
        let wants = std::mem::take(&mut self.wants);
        for r in &self.running {
            // Quick ones are let through even if something has changed: while
            // something is dragged it always has.
            let again = |w: &Want| w.quick && r.want.quick && w.slot == r.want.slot;
            if !self.playing && !wants.iter().any(|w| w.is(&r.want) || again(w)) {
                r.cancel.store(true, Ordering::Relaxed);
            }
        }
        // One after the other each is ready sooner than all at once. For
        // playing only the number of them counts.
        let most = if self.playing || wants.iter().all(|w| w.slot == Slot::Film && !w.quick) { threads() } else { 1 };
        for w in wants {
            if self.running.len() >= most {
                break;
            }
            let quick = |r: &Run| r.want.quick && w.quick && r.want.slot == w.slot;
            if !self.running.iter().any(|r| r.want.is(&w) || quick(r)) {
                self.start(w, ctx);
            }
        }
        if let Some((since, frames, missed)) = &mut self.stats {
            if since.elapsed().as_secs_f32() > 2.0 {
                if *frames > 0 {
                    let ms = self.seconds * 1000.0;
                    eprintln!("film: {frames} pictures shown, {missed} were late, {ms:.1} ms each");
                }
                (*since, *frames, *missed) = (Instant::now(), 0, 0);
            }
        }
    }

    fn start(&mut self, want: Want, ctx: &egui::Context) {
        let pool = self.pool.get_or_insert_with(|| {
            let name = |i| format!("film picture {i}");
            rayon::ThreadPoolBuilder::new().num_threads(threads()).thread_name(name).build().expect("threads")
        });
        self.orders += 1;
        let cancel = Arc::new(AtomicBool::new(false));
        self.running.push(Run { want: want.clone(), cancel: cancel.clone() });
        let (tx, ctx, memo, order) = (self.tx.clone(), ctx.clone(), self.memo.clone(), self.orders);
        pool.spawn(move || {
            let began = Instant::now();
            let m = Moment {
                scale: want.scale,
                cancel: Some(&cancel),
                memo: Some(&memo),
                ..Moment::new(&want.project, &want.cut, want.frame)
            };
            let (w, h) = m.size();
            let image = m.picture().map(|p| {
                let px = p.to_px().into_iter().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3]));
                ColorImage::new([w as usize, h as usize], px.collect())
            });
            let seconds = began.elapsed().as_secs_f32();
            let Want { slot, content, scale, quick, .. } = want;
            let _ = tx.send(Done { slot, content, scale, quick, order, seconds, image });
            ctx.request_repaint();
        });
    }
}

// ---- On screen ----------------------------------------------------------------

/// The largest rectangle of this shape, in the middle.
pub fn fitted(area: Rect, aspect: f32) -> Rect {
    let (w, h) = (area.width().max(1.0), area.height().max(1.0));
    let size = if w / h > aspect { vec2(h * aspect, h) } else { vec2(w, w / aspect) };
    Rect::from_center_size(area.center(), size)
}

fn text(ui: &Ui, at: Pos2, align: Align2, text: impl ToString, size: f32, color: Color32) -> Rect {
    ui.painter().text(at, align, text, FontId::proportional(size), color)
}

pub fn show(app: &mut App, ui: &mut Ui) -> Rect {
    let area = ui.available_rect_before_wrap();
    ui.advance_cursor_after_rect(area);
    ui.painter().rect_filled(area, 0.0, theme::CANVAS);
    let film = if app.film.source.is_some() && !app.hide_panels {
        let (left, right) = area.split_left_right_at_fraction(0.5);
        ui.painter().vline(right.left(), area.y_range(), Stroke::new(1.0, theme::LINE));
        view(app, ui, left, true);
        right
    } else {
        area
    };
    view(app, ui, film, false);
    // Messages do not cover the buttons.
    film.with_max_y(film.bottom() - if app.hide_panels { 0.0 } else { 36.0 })
}

/// One of the two views, with its buttons.
fn view(app: &mut App, ui: &mut Ui, area: Rect, source: bool) {
    let active = app.film.source.is_some() && app.film.on_source == source;
    let mut rest = area.shrink2(vec2(8.0, 4.0));
    if !app.hide_panels {
        let head = rest.split_top_bottom_at_y(rest.top() + 24.0);
        header(app, ui, head.0, source, active);
        let foot = head.1.split_top_bottom_at_y(head.1.bottom() - 32.0);
        transport(app, ui, foot.1, source);
        rest = foot.0;
        if source {
            let bar = rest.split_top_bottom_at_y(rest.bottom() - 26.0);
            scrubber(app, ui, bar.1.shrink2(vec2(2.0, 3.0)));
            rest = bar.0;
        }
        rest = rest.shrink2(vec2(0.0, 4.0));
    }
    if rest.width() < 40.0 || rest.height() < 30.0 {
        return;
    }
    if ui.rect_contains_pointer(area) && ui.input(|i| i.pointer.any_pressed()) && app.film.source.is_some() {
        app.film.on_source = source;
    }
    if source {
        source_picture(app, ui, rest);
    } else {
        film_picture(app, ui, rest);
        super::record::overlay(app, ui, rest);
    }
}

fn header(app: &mut App, ui: &mut Ui, r: Rect, source: bool, active: bool) {
    let color = if active { theme::ACCENT } else { theme::TEXT };
    let mid = r.left_center() + vec2(4.0, 0.0);
    if source {
        let Some(s) = &app.film.source else { return };
        let name = Strip::new(s.source.clone(), 0, 1).title(&app.project).to_owned();
        let clip = ui.painter().with_clip_rect(r.with_max_x(r.right() - 30.0));
        clip.text(mid, Align2::LEFT_CENTER, name, FontId::proportional(12.5), color);
        let close = Rect::from_center_size(r.right_center() - vec2(12.0, 0.0), egui::Vec2::splat(20.0));
        let b = ui.interact(close, Id::unique("close-source"), Sense::click()).on_hover_text("Close");
        if b.hovered() {
            ui.painter().rect_filled(close, 4.0, theme::HOVER);
        }
        let (c, l) = (close.center(), Stroke::new(1.4, theme::TEXT));
        ui.painter().line_segment([c - vec2(4.0, 4.0), c + vec2(4.0, 4.0)], l);
        ui.painter().line_segment([c - vec2(4.0, -4.0), c + vec2(4.0, -4.0)], l);
        if b.clicked() {
            app.close_source();
        }
        return;
    }
    if app.film.writing.is_some() {
        return super::notes::options(app, ui, r);
    }
    if app.film.tool == Tool::Punch {
        return punch_options(app, ui, r);
    }
    text(ui, mid, Align2::LEFT_CENTER, &app.cut().name, 12.5, color);
    let hint = app.film.tool.hint();
    let hint = ui.painter().layout_no_wrap(crate::keys::in_words(hint), FontId::proportional(10.5), theme::DIM);
    if hint.size().x < r.width() - 140.0 {
        let at = Align2::RIGHT_CENTER.anchor_size(r.right_center(), hint.size());
        ui.painter().galley(at.min, hint, theme::DIM);
    }
}

fn transport(app: &mut App, ui: &mut Ui, r: Rect, source: bool) {
    let fps = app.project.fps;
    let (head, marks, len) = match &app.film.source {
        Some(s) if source => (s.frame, s.marks, s.cut.len()),
        _ => (app.film.frame, app.cut().marks, app.cut().len()),
    };
    // The time on the left can be typed over.
    let field = Rect::from_min_size(r.left_center() - vec2(0.0, 11.0), vec2(74.0, 22.0));
    if source || app.film.monitor.typed.is_none() {
        let b = ui.interact(field, Id::unique(("time", source)), Sense::click());
        if b.hovered() && !source {
            ui.painter().rect_filled(field, 4.0, theme::RAISED);
        }
        let font = FontId::monospace(14.0);
        ui.painter().text(field.center(), Align2::CENTER_CENTER, timecode(head, fps), font, theme::ACCENT);
        let tip = format!("Frame {}. Click to type where to go: a time, or a number of frames", head + 1);
        if b.on_hover_text(tip).clicked() && !source {
            app.film.monitor.typed = Some(timecode(head, fps));
            ui.ctx().memory_mut(|m| m.request_focus(Id::unique("go-to-time")));
        }
    } else if let Some(mut t) = app.film.monitor.typed.take() {
        let id = Id::unique("go-to-time");
        let edit = egui::TextEdit::singleline(&mut t).id(id).font(egui::TextStyle::Monospace);
        let e = ui.put(field, edit);
        if e.gained_focus() {
            theme::select_all(ui.ctx(), id, t.chars().count());
        }
        if e.lost_focus() {
            if let (true, Some(f)) = (ui.input(|i| i.key_pressed(egui::Key::Enter)), from_timecode(&t, fps)) {
                app.film.on_source = false;
                app.go_to(f);
            }
        } else {
            app.film.monitor.typed = Some(t);
        }
    }

    let playing = app.film.play.as_ref().filter(|p| p.source == source);
    let speed = playing.map(|p| p.speed).filter(|s| *s != 1.0);
    let play = if playing.is_some() { Icon::Pause } else { Icon::Play };
    let mut list = vec![
        (Do::MarkIn, Icon::MarkIn),
        (Do::MarkOut, Icon::MarkOut),
        (Do::Start, Icon::First),
        (Do::PrevFrame, Icon::Prev),
        (Do::Play, play),
        (Do::NextFrame, Icon::Next),
        (Do::End, Icon::Last),
    ];
    if source {
        list.extend([(Do::Insert, Icon::Insert), (Do::Overwrite, Icon::Overwrite)]);
    } else {
        list.push((Do::Loop, Icon::Loop));
        if app.can(crate::commands::Cmd::Film(Do::Looks)) {
            list.push((Do::Looks, Icon::Final));
        }
    }
    let width = list.len() as f32 * 26.0;
    let left = (r.center().x - width / 2.0).max(field.right() + 4.0);
    let mut row = ui.new_child(
        egui::UiBuilder::new()
            .id_salt(("transport", source))
            .max_rect(r.with_min_x(left))
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    row.spacing_mut().item_spacing.x = 2.0;
    for (d, icon) in list {
        let cmd = crate::commands::Cmd::Film(d);
        let on = app.is_on_film(d) && matches!(d, Do::Loop | Do::Looks);
        if theme::icon_button(&mut row, icon, 24.0, on, &cmd.tip(ui.ctx())).clicked() {
            app.film.on_source = source;
            app.run(cmd, ui.ctx());
        }
    }
    let end = match (speed, marks) {
        (Some(s), _) => format!("{s:+}x"),
        (_, Some((a, b))) => format!("in to out {}", timecode(b + 1 - a, fps)),
        _ => timecode(len, fps),
    };
    if r.right() - (left + width) > 60.0 {
        text(ui, r.right_center(), Align2::RIGHT_CENTER, end, 12.0, theme::DIM);
    }
}

/// The bar under the source view: its length, the part chosen, where it is.
fn scrubber(app: &mut App, ui: &mut Ui, r: Rect) {
    let Some(s) = &app.film.source else { return };
    let len = s.cut.len().max(1);
    let k = r.width() / len as f32;
    let x = |f: u32| r.left() + f as f32 * k;
    let p = ui.painter_at(r.expand(6.0));
    p.rect_filled(r, 4.0, theme::SUNKEN);
    if let Source::Sound(c) = &s.source {
        if let Some(audio) = c.ready() {
            super::timeline::wave(&p, r, r, &|n| n as f64 / k as f64 / app.project.fps as f64, audio, &|_| 1.0, 1.0);
        }
    }
    if let Some((a, b)) = s.marks {
        let part = Rect::from_x_y_ranges(x(a)..=x(b + 1), r.y_range());
        p.rect_filled(part, 3.0, theme::ACCENT.gamma_multiply(0.22));
        p.rect_stroke(part, 3.0, Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
    }
    let at = x(s.frame) + (k / 2.0).min(4.0);
    p.vline(at, r.expand(3.0).y_range(), Stroke::new(2.0, theme::ACCENT));

    let (marks, clip) = (s.marks, s.cut.clone());
    let b = ui.interact(r.expand2(vec2(4.0, 3.0)), Id::unique("scrub-source"), Sense::click_and_drag());
    if let Some(pos) = b.interact_pointer_pos().filter(|_| b.is_pointer_button_down_on() || b.dragged() || b.clicked())
    {
        let f = (((pos.x - r.left()) / k).floor().max(0.0) as u32).min(len - 1);
        app.stop_film();
        let s = app.film.source.as_mut().expect("it is shown");
        app.film.on_source = true;
        // An end of the chosen part can be dragged.
        let near = |f: u32, edge: f32| (pos.x - (x(f) + edge * k)).abs() < 6.0;
        if b.drag_started() {
            let origin = marks.and_then(|(a, b)| near(b, 1.0).then_some(true).or(near(a, 0.0).then_some(false)));
            ui.data_mut(|d| d.insert_temp(b.id, origin));
        }
        let which = ui.data(|d| d.get_temp::<Option<bool>>(b.id)).flatten().filter(|_| b.dragged());
        match (which, &mut s.marks) {
            (Some(true), Some(m)) => m.1 = f.max(m.0),
            (Some(false), Some(m)) => m.0 = f.min(m.1),
            _ => {}
        }
        if s.frame != f {
            s.frame = f;
            let p = app.project.clone();
            app.scrub(|part| anima_core::sound::Mix::film_during(&p, &clip, part), f);
        }
    }
}

fn source_picture(app: &mut App, ui: &mut Ui, area: Rect) {
    let Some(s) = &app.film.source else { return };
    let (cut, frame, source) = (s.cut.clone(), s.frame, s.source.clone());
    let b = ui.interact(area, Id::unique("source-picture"), Sense::click_and_drag());
    if b.drag_started_by(egui::PointerButton::Primary) {
        app.stop_film();
        app.film.bin.carried = Some(super::bin::Carried { strips: app.picked_strips(), moved: false });
    }
    if b.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    b.on_hover_text("Drag into the timeline");
    if matches!(source, Source::Sound(_)) {
        Icon::Sound.paint(ui.painter(), Rect::from_center_size(area.center(), vec2(64.0, 64.0)), theme::DIM);
        return;
    }
    let (project, ctx) = (app.project.clone(), ui.ctx().clone());
    let r = fitted(area, project.width as f32 / project.height as f32);
    let play = app.film.play.as_ref().filter(|p| p.source);
    let width = r.width() * ctx.pixels_per_point();
    let ahead = play.map(|p| p.ahead(ctx.input(|i| i.time), project.fps, app.prefs.film.looped, 24));
    let m = &mut app.film.monitor;
    let picture = m.picture(&ctx, Slot::Source, (&project, &cut), frame, width, ahead.is_some());
    if let Some(list) = ahead {
        m.ahead(Slot::Source, &project, &cut, &list, width);
    }
    paint_picture(ui, r, picture);
    waiting(ui, r, &project, &cut, frame);
}

fn paint_picture(ui: &Ui, r: Rect, picture: Option<egui::TextureId>) {
    ui.painter().rect_filled(r, 0.0, Color32::BLACK);
    if let Some(t) = picture {
        ui.painter().image(t, r, theme::uv(), Color32::WHITE);
    }
}

/// Says so if a movie or a scene is not ready to be shown yet.
fn waiting(ui: &Ui, r: Rect, project: &Project, cut: &Cut, frame: u32) {
    let seen = cut.active(true).filter_map(|t| t.at(frame));
    let say = seen.filter_map(|s| match (&s.source, s.source.scene()) {
        (Source::Movie(m), _) => match m.progress() {
            Progress::Failed => Some((format!("“{}” cannot be read", m.name), false)),
            Progress::Working(k) if Moment::new(project, cut, frame).waits() => {
                Some((format!("Preparing “{}”: {:.0} %", m.name, k * 100.0), true))
            }
            _ => None,
        },
        (_, Some(l)) if l.is_waiting() => Some((format!("Loading “{}”", l.name), true)),
        (_, Some(l)) if l.loaded().is_none() => {
            Some((format!("“{}” cannot be shown: {}", l.name, l.trouble().unwrap_or_default()), false))
        }
        (Source::Part(o), _) if o.is_gone() => {
            Some((format!("“{}” is not in “{}” any more", o.which.name, o.scene.name), false))
        }
        _ => None,
    });
    let mut goes_on = false;
    for (i, (t, for_now)) in say.enumerate() {
        goes_on |= for_now;
        let at = r.center() + vec2(0.0, i as f32 * 26.0);
        let g = ui.painter().layout_no_wrap(t, FontId::proportional(13.0), Color32::WHITE);
        let back = Rect::from_center_size(at, g.size() + vec2(18.0, 10.0));
        ui.painter().rect_filled(back, 5.0, Color32::from_black_alpha(190));
        ui.painter().galley(at - g.size() / 2.0, g, Color32::WHITE);
    }
    if goes_on {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    }
}

fn film_picture(app: &mut App, ui: &mut Ui, mut area: Rect) {
    if app.film.writing.is_some() {
        area = super::notes::field(app, ui, area);
    }
    let (project, ctx, cut) = (app.project.clone(), ui.ctx().clone(), app.cut());
    let aspect = project.width as f32 / project.height as f32;
    let ppp = ctx.pixels_per_point();
    let r = fitted(area, aspect);
    if let Some((before, after)) = app.film.view.sides(&cut) {
        return two_up(app, ui, area, before, after);
    }
    if app.film.tool == Tool::Punch && app.film.play.is_none() && app.film.writing.is_none() {
        if let Some(s) = punched(app, &cut) {
            return punch(app, ui, area, &s);
        }
    }
    let frame = app.film.frame;
    let now = ctx.input(|i| i.time);
    let play = app.film.play.as_ref().filter(|p| !p.source);
    let ahead = play.map(|p| p.ahead(now, project.fps, app.prefs.film.looped, 24));
    let width = r.width() * ppp;
    let m = &mut app.film.monitor;
    let picture = m.picture(&ctx, Slot::Film, (&project, &cut), frame, width, ahead.is_some());
    if let Some(list) = ahead {
        m.ahead(Slot::Film, &project, &cut, &list, width);
    } else if app.film.play.is_none() && !ui.input(|i| i.pointer.any_down()) {
        let left = m.idle(now, &project, &cut, frame, width);
        if left < IDLE + 1.0 {
            ctx.request_repaint_after(Duration::from_secs_f64(left + 0.02));
        }
    }
    paint_picture(ui, r, picture);
    waiting(ui, r, &project, &cut, frame);
    if cut.is_empty() {
        let what = if project.scenes().is_empty() { "shots" } else { "scenes" };
        let hint = format!("Drag {what} from the left into the timeline");
        text(ui, r.center(), Align2::CENTER_CENTER, hint, 14.0, theme::DIM);
        return;
    }

    if app.film.writing.is_some() {
        return super::notes::draw(app, ui, r);
    }
    let b = ui.interact(r, Id::unique("film-picture"), Sense::click_and_drag());
    super::notes::show(app, ui, r);
    let top = cut.video.iter().enumerate().rev().filter(|(_, t)| t.on);
    let seen: Vec<(Place, Arc<Strip>)> =
        top.filter_map(|(i, t)| Some((Place::video(i), t.at(frame)?.clone()))).filter(|s| s.1.on).collect();
    // Titles are taken by their text, and what is below them beside it.
    let around = |t: &Title| {
        let [x0, y0, x1, y1] = t.bounds(r.width(), r.height());
        let at = |x: f32, y: f32| pos2(egui::lerp(r.x_range(), x), egui::lerp(r.y_range(), y));
        Rect::from_min_max(at(x0, y0), at(x1, y1)).expand(8.0)
    };
    let under = |pos: Pos2| {
        seen.iter().find(|(_, s)| match &s.source {
            Source::Title(t) if t.card.is_none() => around(t).contains(pos),
            _ => true,
        })
    };
    let is_title = |s: &Strip| matches!(s.source, Source::Title(_));
    if let Some((at, s)) = b.hover_pos().and_then(under).filter(|(_, s)| is_title(s)) {
        if !cut.track(*at).locked {
            ctx.set_cursor_icon(CursorIcon::Move);
        }
        if app.film.selected.contains(&s.id) {
            let Source::Title(t) = &s.source else { return };
            let line = Stroke::new(1.0, theme::ACCENT.gamma_multiply(0.7));
            ui.painter_at(r).rect_stroke(around(t), 2.0, line, StrokeKind::Inside);
        }
    }
    if b.drag_started_by(egui::PointerButton::Primary) {
        let on = ui.input(|i| i.pointer.press_origin()).and_then(under);
        let on = on.filter(|(at, s)| is_title(s) && !cut.track(*at).locked);
        if let Some((_, s)) = on {
            app.stop_film();
            app.film.view.drags += 1;
            app.select_strip(s.id, false);
        }
        let from = on.and_then(|(_, s)| match &s.source {
            Source::Title(t) => Some((s.id, t.x, t.y)),
            _ => None,
        });
        ui.data_mut(|d| d.insert_temp(b.id, from));
    }
    if b.dragged_by(egui::PointerButton::Primary) {
        move_title(app, ui, r, &b);
    }
    if b.clicked() {
        match b.interact_pointer_pos().and_then(under) {
            Some((_, s)) => app.select_strip(s.id, false),
            None => app.film.select(Vec::new()),
        }
    }
    if b.double_clicked() {
        match b.interact_pointer_pos().and_then(under) {
            Some((_, s)) if matches!(s.source, Source::Shot(_)) => app.draw_on(s.id, None),
            Some((_, s)) if s.source.scene().is_some() => {
                let n = s.source_frame(frame as i64 - s.start as i64).max(0) as u32;
                app.open_source(s.source.clone(), n);
            }
            Some((_, s)) => app.film.inspector.type_title = is_title(s),
            None => {}
        }
    }
    b.context_menu(|ui| {
        for d in [Do::Draw, Do::Note, Do::Use(Tool::Punch), Do::ResetZoom, Do::Freeze, Do::Match, Do::Title] {
            crate::commands::item(app, ui, crate::commands::Cmd::Film(d));
        }
    });
}

fn move_title(app: &mut App, ui: &mut Ui, r: Rect, b: &egui::Response) {
    let from = ui.data(|d| d.get_temp::<Option<(u64, f32, f32)>>(b.id)).flatten();
    let (Some((id, x, y)), Some(moved)) = (from, b.total_drag_delta()) else { return };
    ui.ctx().set_cursor_icon(CursorIcon::Move);
    let to = vec2(x + moved.x / r.width(), y + moved.y / r.height());
    // It stops at the middle of the frame.
    let snap = |v: f32, size: f32| if (v - 0.5).abs() * size < 6.0 { 0.5 } else { v };
    let (x, y) = (snap(to.x, r.width()), snap(to.y, r.height()));
    let line = Stroke::new(1.0, theme::ACCENT);
    if x == 0.5 {
        ui.painter().vline(r.center().x, r.y_range(), line);
    }
    if y == 0.5 {
        ui.painter().hline(r.x_range(), r.center().y, line);
    }
    let key = app.film.view.drag_key();
    app.edit_strip("Move title", key, id, |s| {
        if let Source::Title(t) = &mut s.source {
            let t = Arc::make_mut(t);
            (t.x, t.y) = (x.clamp(-0.5, 1.5), y.clamp(-0.5, 1.5));
        }
    });
}

/// The last frame of one clip and the first of the next, side by side.
fn two_up(app: &mut App, ui: &mut Ui, area: Rect, before: Option<u32>, after: Option<u32>) {
    let (project, ctx, cut) = (app.project.clone(), ui.ctx().clone(), app.cut());
    let aspect = project.width as f32 / project.height as f32;
    let (left, right) = area.split_left_right_at_fraction(0.5);
    for (r, slot, frame) in [(left, Slot::Before, before), (right, Slot::After, after)] {
        let r = fitted(r.shrink(3.0).with_max_y(r.bottom() - 18.0), aspect);
        let picture = frame.and_then(|f| {
            let width = r.width() * ctx.pixels_per_point();
            app.film.monitor.picture(&ctx, slot, (&project, &cut), f, width, false)
        });
        paint_picture(ui, r, picture);
        if let Some(f) = frame {
            let t = timecode(f, project.fps);
            text(ui, pos2(r.center().x, r.bottom() + 9.0), Align2::CENTER_CENTER, t, 11.0, theme::DIM);
        }
    }
}

// ---- Punch in -------------------------------------------------------------------

/// What is being done with the frame of a clip.
enum Part {
    New,
    Move,
    /// The corner that stays where it is.
    Size(Pos2),
}

struct Grab {
    part: Part,
    from: Pos2,
    pose: Pose,
}

/// Where the clip zooms from the first frame to the last.
fn is_push(c: &View, len: u32) -> bool {
    c.keys().iter().map(|k| k.frame).eq([0, len.max(2) as i32 - 1])
}

/// The clip to zoom in on: what is selected at the playhead, or the topmost.
fn punched(app: &App, cut: &Cut) -> Option<Arc<Strip>> {
    let id = app.subject()?;
    let (at, _) = cut.find(id)?;
    let s = cut.strip(id)?;
    (at.video && s.contains(app.film.frame)).then(|| s.clone())
}

/// The frame that shows a pose, in the picture of the whole clip.
fn frame_of(pose: &Pose, r: Rect, size: (f32, f32)) -> Rect {
    let k = r.width() / size.0;
    let c = r.center() + vec2(pose.x, pose.y) * k;
    Rect::from_center_size(c, r.size() / pose.zoom)
}

fn pose_of(f: Rect, r: Rect, size: (f32, f32), turn: f32) -> Pose {
    let k = r.width() / size.0;
    let c = (f.center() - r.center()) / k;
    Pose { x: c.x, y: c.y, zoom: r.width() / f.width().max(1.0), turn }.sane()
}

/// A rectangle in the shape of the picture, from one corner to about another.
fn shaped(from: Pos2, to: Pos2, aspect: f32) -> Rect {
    let d = to - from;
    let w = d.x.abs().max(d.y.abs() * aspect).max(1.0);
    let sign = |v: f32| if v < 0.0 { -1.0 } else { 1.0 };
    Rect::from_two_pos(from, from + vec2(w * sign(d.x), w / aspect * sign(d.y)))
}

fn punch(app: &mut App, ui: &mut Ui, area: Rect, s: &Arc<Strip>) {
    let (project, ctx) = (app.project.clone(), ui.ctx().clone());
    let size = (project.width as f32, project.height as f32);
    let aspect = size.0 / size.1;
    // Room around it, as a frame may reach past the picture.
    let r = fitted(area.shrink(area.height() * 0.05), aspect);
    let mut bare = Cut { looks: app.cut().looks, ..Cut::new("") };
    let whole = Strip {
        view: View::default(),
        opacity: anima_core::keyed::Keyed::new(1.0),
        fade: [0; 2],
        dissolve: 0,
        on: true,
        ..(**s).clone()
    };
    bare.video[0].strips.push(Arc::new(whole));
    let (bare, frame) = (Arc::new(bare), app.film.frame);
    let (push, last) = (is_push(&s.view, s.len), s.len as i32 - 1);
    // A push has two frames to set up, whatever the playhead is on.
    let end = push && app.film.monitor.at_end;
    let frame = match push {
        true => s.start + if end { last as u32 } else { 0 },
        false => frame,
    };
    let width = r.width() * ctx.pixels_per_point();
    let picture = app.film.monitor.picture(&ctx, Slot::Film, (&project, &bare), frame, width, false);
    paint_picture(ui, r, picture);

    let n = frame as i32 - s.start as i32;
    let ends: Vec<(i32, &str, Color32)> = if push {
        vec![(0, "Start", Color32::from_rgb(120, 200, 120)), (last, "End", theme::ACCENT)]
    } else {
        vec![(n, "", theme::ACCENT)]
    };
    let now = end as usize;
    let at = ends[now].0;
    let pose = s.view.at(at);
    let p = ui.painter_at(area);
    let shape = |pose: &Pose| {
        let k = r.width() / size.0;
        let c = pose.corners(project.canvas());
        let min = (project.canvas().x0 as f32, project.canvas().y0 as f32);
        c.map(|(x, y)| r.min + vec2(x - min.0, y - min.1) * k)
    };
    // The part that is left out is darker.
    let f = frame_of(&pose, r, size);
    if pose.turn == 0.0 && pose != Pose::default() {
        let dark = Color32::from_black_alpha(130);
        let i = f.intersect(r);
        for part in [
            Rect::from_min_max(r.min, pos2(r.right(), i.top())),
            Rect::from_min_max(pos2(r.left(), i.bottom()), r.max),
            Rect::from_min_max(pos2(r.left(), i.top()), pos2(i.left(), i.bottom())),
            Rect::from_min_max(pos2(i.right(), i.top()), pos2(r.right(), i.bottom())),
        ] {
            if part.is_positive() {
                p.rect_filled(part, 0.0, dark);
            }
        }
    }
    for (i, (at, name, color)) in ends.iter().enumerate() {
        let c = shape(&s.view.at(*at));
        let line =
            Stroke::new(if i == now { 2.0 } else { 1.2 }, if i == now { *color } else { color.gamma_multiply(0.6) });
        p.add(egui::Shape::closed_line(c.to_vec(), line));
        p.text(c[0] + vec2(6.0, 4.0), Align2::LEFT_TOP, name, FontId::proportional(12.0), *color);
    }
    if push {
        let c = |i: usize| {
            let c = shape(&s.view.at(ends[i].0));
            c[0] + (c[2] - c[0]) / 2.0
        };
        p.line_segment([c(0), c(1)], Stroke::new(1.0, theme::TEXT.gamma_multiply(0.5)));
    }
    let corners = shape(&pose);
    for c in corners {
        p.rect_filled(Rect::from_center_size(c, egui::Vec2::splat(7.0)), 1.0, ends[now].2);
    }

    let b = ui.interact(area, Id::unique("punch"), Sense::click_and_drag());
    let near = |pos: Pos2| corners.iter().position(|c| c.distance(pos) < 11.0);
    let whole = pose == Pose::default();
    if let Some(pos) = b.hover_pos() {
        ui.ctx().set_cursor_icon(match near(pos) {
            Some(0 | 2) => CursorIcon::ResizeNwSe,
            Some(_) => CursorIcon::ResizeNeSw,
            None if f.contains(pos) && !whole => CursorIcon::Move,
            None => CursorIcon::Crosshair,
        });
    }
    if b.drag_started_by(egui::PointerButton::Primary) {
        if let Some(from) = ui.input(|i| i.pointer.press_origin()) {
            let part = match near(from) {
                Some(i) => Part::Size(corners[(i + 2) % 4]),
                None if f.contains(from) && !whole => Part::Move,
                None => Part::New,
            };
            app.film.view.drags += 1;
            app.film.monitor.grab = Some(Grab { part, from, pose });
        }
    }
    if let (Some(g), Some(to), true) = (&app.film.monitor.grab, b.interact_pointer_pos(), b.dragged()) {
        let new = match g.part {
            Part::New => pose_of(shaped(g.from, to, aspect), r, size, 0.0),
            Part::Move => {
                let d = (to - g.from) * (size.0 / r.width());
                Pose { x: g.pose.x + d.x, y: g.pose.y + d.y, ..g.pose }.sane()
            }
            Part::Size(fixed) if g.pose.turn == 0.0 => pose_of(shaped(fixed, to, aspect), r, size, 0.0),
            Part::Size(fixed) => {
                let diagonal = (r.size() / g.pose.zoom).length();
                let k = to.distance(fixed) / diagonal;
                Pose { zoom: g.pose.zoom / k.max(0.01), ..g.pose }.sane()
            }
        };
        if to.distance(g.from) > 4.0 {
            let key = app.film.view.drag_key();
            app.edit_strip("Punch in", key, s.id, |s| s.view.set(at, new));
        }
    }
    if b.drag_stopped() {
        app.film.monitor.grab = None;
    }
    if b.clicked() && push {
        // The frame that was clicked, if it is only in one of them.
        let pos = b.interact_pointer_pos().unwrap_or(r.center());
        let on = |i: usize| frame_of(&s.view.at(ends[i].0), r, size).expand(4.0).contains(pos);
        if on(1 - now) && !on(now) {
            app.film.monitor.at_end = now == 0;
        }
    }
}

fn punch_options(app: &mut App, ui: &mut Ui, r: Rect) {
    let layout = egui::Layout::left_to_right(egui::Align::Center);
    let mut row = ui.new_child(egui::UiBuilder::new().id_salt("punch-options").max_rect(r).layout(layout));
    let ui = &mut row;
    let cut = app.cut();
    let Some(s) = punched(app, &cut) else {
        ui.label("Move the playhead to the clip to punch in on");
        return;
    };
    ui.label(egui::RichText::new("Punch in").strong());
    let (len, push) = (s.len as i32 - 1, is_push(&s.view, s.len));
    let n = app.film.frame as i32 - s.start as i32;
    let mut on = push;
    if s.len > 1 && ui.checkbox(&mut on, "Slow push").on_hover_text("Moves from one frame to another").changed() {
        let now = s.view.at(n);
        app.film.monitor.at_end = true;
        app.edit_strip("Slow push", 0, s.id, |s| {
            s.view = View::new(if on { Pose::default() } else { now });
            if on {
                s.view.add_key(0, Pose::default());
                s.view.add_key(len, now);
            }
        });
        return;
    }
    let mut at = n;
    if push {
        let end = &mut app.film.monitor.at_end;
        ui.selectable_value(end, false, "Start");
        ui.selectable_value(end, true, "End");
        at = if *end { len } else { 0 };
    }
    let pose = s.view.at(at);
    let mut zoom = pose.zoom * 100.0;
    let field = ui.push_id((s.id, at), |ui| super::inspector::percent(ui, &mut zoom, 5.0..=2000.0)).inner;
    if field.on_hover_text("How close it is").changed() {
        app.edit_strip("Punch in", 0x61_0000 ^ s.id, s.id, |s| s.view.set(at, Pose { zoom: zoom / 100.0, ..pose }));
    }
    if push {
        let ease = s.view.key_at(0).map_or(Default::default(), |k| k.ease);
        ui.menu_button(ease.label(), |ui| {
            if let Some(e) = ease_choices(ui, ease.into(), false) {
                app.edit_strip("Easing", 0, s.id, |s| s.view.set_ease(0, e));
                ui.close();
            }
        });
        if ui.button("Swap").on_hover_text("Start and end the other way round").clicked() {
            app.edit_strip("Swap push", 0, s.id, |s| {
                let (a, b) = (s.view.at(0), s.view.at(len));
                s.view.set(0, b);
                s.view.set(len, a);
            });
        }
    }
    if !untouched(&s.view) && ui.button("Reset").clicked() {
        app.edit_strip("Take the punch-in away", 0, s.id, |s| s.view = View::default());
    }
    if ui.button("Done").clicked() {
        app.film.tool = Tool::Select;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_drawn_frame_and_its_pose_are_the_same() {
        let (r, size) = (Rect::from_min_size(pos2(100.0, 50.0), vec2(960.0, 540.0)), (1920.0, 1080.0));
        let whole = frame_of(&Pose::default(), r, size);
        assert_eq!(whole, r);
        let f = shaped(pos2(100.0, 50.0), pos2(580.0, 60.0), 16.0 / 9.0);
        assert_eq!(f, Rect::from_min_size(pos2(100.0, 50.0), vec2(480.0, 270.0)), "in the shape of the picture");
        let pose = pose_of(f, r, size, 0.0);
        assert_eq!(pose, Pose { x: -480.0, y: -270.0, zoom: 2.0, turn: 0.0 });
        assert_eq!(frame_of(&pose, r, size), f);
        assert_eq!(shaped(pos2(10.0, 10.0), pos2(-150.0, 0.0), 1.6).max, pos2(10.0, 10.0), "to the upper left as well");
    }

    #[test]
    fn pictures_fit_the_view() {
        let area = Rect::from_min_size(pos2(0.0, 0.0), vec2(1000.0, 400.0));
        assert_eq!(fitted(area, 2.0), Rect::from_min_size(pos2(100.0, 0.0), vec2(800.0, 400.0)));
        assert_eq!(fitted(area, 4.0).height(), 250.0);
    }

    #[test]
    fn old_pictures_make_room() {
        let image = |n: usize| Arc::new(ColorImage::new([n, 1], vec![Color32::BLACK; n]));
        let mut c = Cache::default();
        c.put(1, 0.5, image(50), 1000);
        c.put(1, 1.0, image(100), 1000);
        assert_eq!((c.get(1, 0.25).unwrap().0, c.get(1, 0.6).unwrap().0, c.has(1, 0.6)), (0.5, 1.0, true));
        c.put(2, 1.0, image(100), 1000);
        c.get(1, 1.0);
        c.put(3, 1.0, image(100), 1000);
        assert!(c.has(1, 1.0) && !c.has(2, 0.1) && c.has(3, 1.0));
        assert_eq!(c.bytes, 1000);
    }
}

//! Speaking to the film: it plays, and what is said becomes a clip on a sound
//! track, exactly where it was said.

use super::timeline::Grid;
use crate::app::App;
use crate::audio::microphone::{Microphone, Take, PIECE};
use crate::theme;
use anima_core::film::{Place, Source, Strip};
use anima_core::sound::Clip;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, Stroke, Ui};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RED: Color32 = Color32::from_rgb(232, 58, 52);
/// Time to breathe in: three, two, one.
const STEP: f64 = 0.7;
/// The longest recording, in seconds. The film can end before.
const LONGEST: f32 = 3600.0;

pub struct Recording {
    mic: Microphone,
    /// Where in the film it begins.
    start: u32,
    track: usize,
    /// The microphone works, and the film starts then.
    go: Option<Instant>,
    /// The first frame was heard then.
    pub began: Option<Instant>,
}

impl super::Film {
    pub fn recording(&self) -> bool {
        self.record.is_some()
    }

    /// Clips are held on the timeline.
    pub fn is_dragging(&self) -> bool {
        self.on && self.view.live.is_some()
    }

    /// Something goes on that is not part of the project yet.
    pub fn is_in_the_middle(&self) -> bool {
        self.recording() || self.writing.is_some()
    }
}

impl App {
    /// Takes a recording or a note into the project that is not finished yet.
    pub fn finish_what_goes_on(&mut self) {
        if self.film.recording() {
            self.stop_film();
        }
        self.finish_note();
    }

    pub fn toggle_recording(&mut self) {
        if self.film.recording() {
            return self.stop_film();
        }
        self.stop_film();
        self.film.on_source = false;
        let cut = self.cut();
        let track = self.film.targets[1];
        if cut.audio.get(track).is_some_and(|t| t.locked) {
            return self.toast("The sound track for new clips is locked");
        }
        let start = self.film.frame;
        self.film.record = Some(Recording { mic: Microphone::open(), start, track, go: None, began: None });
        self.files.ctx.request_repaint();
    }

    /// Counts down, starts the film, and notices when something is wrong.
    pub fn work_recording(&mut self) {
        let Some(r) = &mut self.film.record else { return };
        self.files.ctx.request_repaint();
        if let Some(e) = r.mic.error() {
            if r.began.is_none() {
                self.film.record = None;
                self.stop_film();
                return self.error(format!("Could not record: {e}"));
            }
            // What was said until then is kept.
            self.stop_film();
            return self.error(format!("The recording has stopped: {e}"));
        }
        if r.began.is_some() {
            return;
        }
        match r.go {
            None if r.mic.first().is_some() => r.go = Some(Instant::now() + Duration::from_secs_f64(STEP * 3.0)),
            Some(t) if Instant::now() >= t => {
                let from = r.start;
                let end = from + (LONGEST * self.project.fps) as u32;
                self.film.frame = from;
                let delay = self.start_film(1.0, Some(from..end), self.prefs.film.hear);
                if let Some(r) = &mut self.film.record {
                    r.began = Some(Instant::now() + Duration::from_secs_f64(delay));
                }
            }
            _ => {}
        }
    }

    /// Makes a clip of what was recorded.
    pub fn finish_recording(&mut self) {
        let Some(r) = self.film.record.take() else { return };
        let Some(began) = r.began else { return self.toast("Nothing was recorded") };
        let len = Instant::now().saturating_duration_since(began).as_secs_f64();
        let take = match r.mic.finish() {
            Ok(t) => t,
            Err(e) => return self.error(format!("Could not record: {e}")),
        };
        let Take { wav, first, seconds } = take;
        let fps = self.project.fps as f64;
        // What was heard before the film began is kept, but not shown.
        let from = began.saturating_duration_since(first).as_secs_f64();
        let len = len.min(seconds - from) * fps;
        if len < 1.0 {
            return self.toast("Nothing was recorded");
        }
        let names: Vec<String> = self.project.clips().iter().map(|c| c.name.clone()).collect();
        let name = (1..).map(|i| format!("Voice {i}")).find(|n| !names.contains(n)).unwrap_or_default();
        let clip = Arc::new(Clip::new(name.clone(), wav));
        self.prepare_clip(clip.clone());
        let source = Source::Sound(clip);
        let strip = Strip { from: from * fps, ..Strip::new(source.clone(), r.start, len as u32) };
        let id = strip.id;
        self.edit("Record voice", |p, _| {
            p.add_media(source);
            let cut = p.film_mut();
            let track = cut.free_audio(&strip.range(), r.track);
            cut.place(vec![(Place::audio(track), strip)], false);
        });
        self.film.selected = vec![id];
        self.toast(format!("“{name}” is on the timeline"));
    }
}

/// The count-down and the light over the picture.
pub fn overlay(app: &App, ui: &Ui, area: Rect) {
    let Some(r) = &app.film.record else { return };
    let p = ui.painter();
    let light = |text: &str, on: bool| {
        let c = area.left_top() + vec2(20.0, 20.0);
        p.circle_filled(c, 7.0, if on { RED } else { RED.gamma_multiply(0.35) });
        p.text(c + vec2(14.0, 0.0), Align2::LEFT_CENTER, text, FontId::proportional(13.0), Color32::WHITE);
    };
    match (r.began, r.go) {
        (Some(_), _) => light("Recording. Space stops it", (ui.input(|i| i.time) * 1.6).fract() < 0.5),
        (None, Some(go)) => {
            light("Get ready", false);
            let left = go.saturating_duration_since(Instant::now()).as_secs_f64() / STEP;
            let n = left.ceil().max(1.0);
            p.circle_filled(area.center(), 58.0, Color32::from_black_alpha(170));
            // A ring that closes, as at the start of old films.
            let part = (left.fract() * std::f64::consts::TAU) as f32;
            let ring = |i: i32| {
                let a = -std::f32::consts::FRAC_PI_2 + part * i as f32 / 48.0;
                area.center() + vec2(a.cos(), a.sin()) * 50.0
            };
            p.line((0..=48).map(ring).collect(), Stroke::new(3.0, RED));
            p.text(area.center(), Align2::CENTER_CENTER, n, FontId::proportional(56.0), Color32::WHITE);
        }
        _ => light("Waiting for the microphone", false),
    }
    meter(ui, Rect::from_min_size(area.left_top() + vec2(13.0, 34.0), vec2(150.0, 5.0)), r.mic.level());
}

/// How loud it is, from -48 dB to 0.
fn meter(ui: &Ui, r: Rect, level: f32) {
    let p = ui.painter();
    p.rect_filled(r, 2.0, Color32::from_black_alpha(160));
    let k = (1.0 + 20.0 * level.max(1e-5).log10() / 48.0).clamp(0.0, 1.0);
    let color = if level > 0.98 { RED } else { theme::ACCENT };
    p.rect_filled(r.with_max_x(r.left() + r.width() * k), 2.0, color);
}

/// The clip that is growing on its track.
pub fn paint(app: &App, ui: &Ui, g: &Grid) {
    let Some(r) = &app.film.record else { return };
    let row = g.rows.iter().find(|row| row.at == Place::audio(r.track));
    let (Some(row), Some(began)) = (row, r.began) else { return };
    let p = ui.painter_at(g.rect);
    let (a, b) = (g.x(r.start as f64), g.x(app.film.frame as f64 + 1.0));
    let rect = Rect::from_x_y_ranges(a..=b.max(a + 2.0), row.top..=row.top + row.height);
    p.rect_filled(rect, 3.0, RED.gamma_multiply(0.55));
    let peaks = r.mic.peaks(began);
    let per = PIECE as f32 * app.project.fps * g.cell;
    let mid = rect.center().y;
    let mut x = a.max(g.rect.left() - 2.0);
    while x < b.min(g.rect.right()) {
        let from = ((x - a) / per) as usize;
        let to = (((x + 2.0 - a) / per).ceil() as usize).clamp(from + 1, peaks.len().max(from + 1));
        let loud = peaks.get(from..to).unwrap_or_default().iter().copied().fold(0.0, f32::max);
        let h = (loud * row.height * 0.5).max(0.5);
        p.line_segment([pos2(x, mid - h), pos2(x, mid + h)], Stroke::new(1.2, Color32::WHITE));
        x += 2.0;
    }
}

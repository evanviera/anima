//! Sounds in the timeline, below the layers.

use crate::app::App;
use crate::audio;
use crate::film;
use crate::theme::{self, Icon};
use crate::timeline::{Drag, Grid, ROW};
use anima_core::film::{self as cut, Source, Strip, Track};
use anima_core::sound::{Clip, Sound};
use anima_core::Project;
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::sync::Arc;

const CLIP: Color32 = Color32::from_rgb(58, 92, 104);
const WAVE: Color32 = Color32::from_rgb(142, 200, 214);

/// A sound of the shot, or of the whole project.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Place {
    pub project: bool,
    pub idx: usize,
}

fn list(p: &mut Project, shot: usize, project: bool) -> &mut Vec<Sound> {
    if project {
        &mut p.sounds
    } else {
        &mut p.shot_mut(shot).sounds
    }
}

impl App {
    pub fn sound_rows(&self) -> Vec<Place> {
        let row = |project: bool| move |idx: usize| Place { project, idx };
        (0..self.shot().sounds.len()).map(row(false)).chain((0..self.project.sounds.len()).map(row(true))).collect()
    }

    fn sound(&self, at: Place) -> &Sound {
        if at.project {
            &self.project.sounds[at.idx]
        } else {
            &self.shot().sounds[at.idx]
        }
    }

    /// Frames of this shot minus frames of the whole project.
    fn project_offset(&self) -> i64 {
        self.shot().range().start as i64 - self.project.shot_start(self.cursor.shot) as i64
    }

    fn edit_sound(&mut self, label: &str, key: u64, at: Place, f: impl FnOnce(&mut Sound)) {
        self.edit_keyed(label, key, |p, c| f(&mut list(p, c.shot, at.project)[at.idx]));
    }

    /// One past the last frame that the sound is heard in, on its own clock.
    fn sound_end(&self, s: &Sound) -> i64 {
        s.start + (s.clip.ready().map_or(0.0, |a| a.seconds()) * self.project.fps as f64).ceil() as i64
    }

    pub fn add_sound(&mut self, clip: Clip) {
        let clip = Arc::new(clip);
        let sound = Sound::new(clip.clone(), self.shot().range().start as i64);
        let end = self.sound_end(&sound);
        // Drawing to a line of dialogue starts with hearing all of it.
        let fresh = self.shot().marks.is_none() && self.shot().len() as i64 <= end.min(1);
        self.edit_shot("Import sound", |s, _| {
            s.sounds.push(sound);
            if fresh {
                s.marks = Some((0, end as u32 - 1));
            }
        });
        audio::prepare(vec![clip], &self.files.ctx);
        self.prepare_sounds();
        self.toast(match fresh {
            true => "The shot is as long as the sound now. Clear the in and out marks to change that.",
            false => "The sound is below the layers",
        });
    }
}

fn clip_rect(app: &App, g: &Grid, row: usize, at: Place) -> (Rect, f64) {
    let s = app.sound(at);
    let start = s.start + if at.project { app.project_offset() } else { 0 };
    let seconds = s.clip.ready().map_or(1.0, |a| a.seconds());
    let frames = seconds * app.project.fps as f64;
    let top = g.y(g.rows.len() + row);
    let r = Rect::from_x_y_ranges(g.x(start as f32)..=g.x((start as f64 + frames) as f32), top + 3.0..=top + ROW - 3.0);
    (r, seconds)
}

pub fn paint(app: &App, ui: &Ui, g: &Grid) {
    let p = ui.painter_at(g.rect);
    for (row, &at) in g.sounds.iter().enumerate() {
        let (r, seconds) = clip_rect(app, g, row, at);
        if r.top() > g.rect.bottom() || r.bottom() < g.rect.top() {
            continue;
        }
        p.hline(g.rect.x_range(), r.bottom() + 3.0, Stroke::new(1.0, theme::PANEL));
        let s = app.sound(at);
        let dim = if s.muted { 0.35 } else { 1.0 };
        p.rect_filled(r, 3.0, CLIP.gamma_multiply(dim));
        let Some(audio) = s.clip.ready() else { continue };
        let seen = r.intersect(g.rect);
        let ppp = ui.ctx().pixels_per_point();
        let (mid, half) = (r.center().y, r.height() / 2.0 - 1.0);
        let per_point = seconds / r.width().max(1e-3) as f64;
        let mut mesh = egui::Mesh::default();
        for i in 0..(seen.width().max(0.0) * ppp) as usize {
            let x = seen.left() + i as f32 / ppp;
            let from = (x - r.left()) as f64 * per_point;
            let Some((low, high)) = audio.peak(from, from + per_point / ppp as f64) else { continue };
            let y = |v: f32| mid - (v * s.volume).clamp(-1.0, 1.0) * half;
            let line = Rect::from_min_max(pos2(x, y(high) - 0.4), pos2(x + 1.0 / ppp, y(low) + 0.4));
            mesh.add_colored_rect(line, WAVE.gamma_multiply(dim));
        }
        p.add(mesh);
    }
}

pub fn input(app: &mut App, ui: &mut Ui, g: &Grid) {
    for (row, &at) in g.sounds.iter().enumerate() {
        let (r, _) = clip_rect(app, g, row, at);
        let seen = r.intersect(g.rect);
        if !seen.is_positive() {
            continue;
        }
        let id = app.sound(at).id;
        let response = ui.interact(seen, Id::unique(("sound", id)), Sense::click_and_drag());
        if response.hovered() {
            ui.painter_at(g.rect).rect_stroke(r, 3.0, Stroke::new(1.0, theme::TEXT), StrokeKind::Inside);
            ui.ctx().set_cursor_icon(CursorIcon::Grab);
        }
        if response.drag_started_by(egui::PointerButton::Primary) {
            app.stop();
            app.timeline.drag_id += 1;
            let grab = ui.input(|i| i.pointer.press_origin()).map_or(0, |o| g.frame(o.x));
            app.timeline.drag = Some(Drag::Sound { id, grab, start: app.sound(at).start });
        }
        if let (true, Some(pos)) = (response.dragged(), response.interact_pointer_pos()) {
            if let Some(Drag::Sound { id: moving, grab, start }) = app.timeline.drag {
                if moving == id {
                    ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                    let to = start + g.frame(pos.x) - grab;
                    app.edit_sound("Move sound", app.drag_key(), at, |s| s.start = to);
                }
            }
        }
        response.context_menu(|ui| menu(app, ui, at));
        if app.sound_rows() != g.sounds {
            return; // one was removed or moved
        }
    }
}

pub fn headers(app: &mut App, ui: &mut Ui, g: &Grid, area: Rect) {
    for (row, &at) in g.sounds.iter().enumerate() {
        let rect = Rect::from_min_size(pos2(area.left(), g.y(g.rows.len() + row)), vec2(area.width(), ROW));
        if !rect.intersects(area) {
            continue;
        }
        let s = app.sound(at);
        let (id, name, muted, mut volume) = (s.id, s.clip.name.clone(), s.muted, (s.volume * 100.0).round());
        let r = ui.interact(rect.intersect(area), Id::unique(("sound-head", id)), Sense::click());
        let p = ui.painter().clone();
        p.hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, theme::LINE));
        p.rect_filled(Rect::from_min_size(rect.min, vec2(4.0, ROW - 1.0)), 0.0, CLIP);
        let square = Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), Vec2::splat(20.0));
        let button = ui.interact(square, Id::unique(("mute", id)), Sense::click());
        if button.hovered() {
            p.rect_filled(square, 3.0, theme::HOVER);
        }
        let (icon, color) = if muted { (Icon::Mute, theme::DIM) } else { (Icon::Sound, theme::TEXT) };
        icon.paint(&p, square.shrink(2.0), color);
        if button.on_hover_text("Sound on / off").clicked() {
            app.edit_sound("Mute sound", 0, at, |s| s.muted = !s.muted);
        }
        let field = Rect::from_min_size(pos2(rect.right() - 54.0, rect.center().y - 10.0), vec2(48.0, 20.0));
        let drag = egui::DragValue::new(&mut volume).range(0.0..=Sound::MAX_VOLUME * 100.0).suffix("%").speed(0.8);
        if ui.put(field, drag.max_decimals(0)).on_hover_text("Volume").changed() {
            app.edit_sound("Volume", 0x50_0000_0000 + id, at, |s| s.volume = volume / 100.0);
        }
        let text = Rect::from_min_max(pos2(rect.left() + 34.0, rect.top()), pos2(field.left() - 4.0, rect.bottom()));
        let clip = p.with_clip_rect(text.intersect(p.clip_rect()));
        let color = if muted { theme::DIM } else { theme::TEXT };
        let up = vec2(0.0, 6.0);
        clip.text(text.left_center() - up, Align2::LEFT_CENTER, &name, FontId::proportional(12.0), color);
        let whose = if at.project { "Whole project" } else { "This shot" };
        clip.text(text.left_center() + up, Align2::LEFT_CENTER, whose, FontId::proportional(9.5), theme::DIM);
        r.context_menu(|ui| menu(app, ui, at));
        if app.sound_rows() != g.sounds {
            return;
        }
    }
}

// ---- The sound of the film ------------------------------------------------------

impl App {
    /// Sound tracks of the film that can be heard while this shot is on.
    pub fn film_sound_rows(&self) -> Vec<usize> {
        let (Some(cut), Some(place)) = (self.project.cut(), self.film_under()) else { return Vec::new() };
        let heard = |t: &&Track| t.strips.iter().any(|s| self.is_under(s, &place));
        (0..cut.audio.len()).filter(|i| cut.audio.get(*i).filter(heard).is_some()).collect()
    }

    /// Moves a sound of this shot to a track of the film.
    fn sound_to_film(&mut self, idx: usize) {
        let Some(place) = self.film_under() else { return };
        let end = self.sound_end(&self.shot().sounds[idx]);
        self.edit("Move sound to the film", |p, c| {
            let s = p.shot_mut(c.shot).sounds.remove(idx);
            let at = |f: i64| f - place.shift().unwrap_or(0.0) as i64;
            let start = at(s.start).max(0);
            let len = (at(end) - start).max(1) as u32;
            let mut strip = Strip::new(Source::Sound(s.clip), start as u32, len);
            strip.from = (start - at(s.start)) as f64;
            strip.volume.value = s.volume;
            strip.on = !s.muted;
            p.add_media(strip.source.clone());
            let edit = p.film_mut();
            let track = edit.free_audio(&strip.range(), 0);
            edit.place(vec![(cut::Place::audio(track), strip)], false);
        });
        self.toast("It is on a sound track of the film now");
    }

    /// Whether a strip is heard while `place` is seen. The sounds of the shot
    /// itself have rows of their own.
    fn is_under(&self, s: &Strip, place: &Strip) -> bool {
        let r = self.shot().range();
        let shift = place.shift().unwrap_or(0.0);
        let (from, to) = (s.start as f64 + shift, s.end() as f64 + shift);
        s.on && s.source != place.source && from < r.end as f64 && to > r.start as f64
    }
}

pub fn paint_film(app: &App, ui: &Ui, g: &Grid) {
    let (Some(cut), Some(place)) = (app.project.cut(), app.film_under()) else { return };
    let shift = place.shift().unwrap_or(0.0);
    let p = ui.painter_at(g.rect);
    let dim = if app.prefs.film.under { 1.0 } else { 0.35 };
    let fps = app.project.fps.max(1.0) as f64;
    for (row, &i) in g.film.iter().enumerate() {
        let top = g.y(g.rows.len() + g.sounds.len() + row);
        p.hline(g.rect.x_range(), top + ROW, Stroke::new(1.0, theme::PANEL));
        let Some(track) = cut.audio.get(i) else { continue };
        for s in track.strips.iter().filter(|s| app.is_under(s, &place)) {
            let x = g.x((s.start as f64 + shift) as f32)..=g.x((s.end() as f64 + shift) as f32);
            let r = Rect::from_x_y_ranges(x, top + 3.0..=top + ROW - 3.0);
            p.rect_filled(r, 3.0, film::SOUND.gamma_multiply(dim));
            let time = |x: f32| s.position((x / g.cell()) as f64) / fps;
            let loud = |a: f64, b: f64| {
                film::peak(&app.project, &s.source, a.min(b).max(0.0), a.max(b)).filter(|_| a.max(b) > 0.0)
            };
            let gain = |x: f32| s.volume.at((x / g.cell()) as i32) * track.volume;
            film::wave_of(&p, r, g.rect, &time, &loud, &gain, film::WAVE.gamma_multiply(dim));
        }
    }
}

pub fn film_headers(app: &mut App, ui: &mut Ui, g: &Grid, area: Rect) {
    let (cut, place) = (app.cut(), app.film_under());
    let Some(place) = place else { return };
    for (row, &i) in g.film.iter().enumerate() {
        let top = g.y(g.rows.len() + g.sounds.len() + row);
        let rect = Rect::from_min_size(pos2(area.left(), top), vec2(area.width(), ROW));
        let Some(track) = cut.audio.get(i).filter(|_| rect.intersects(area)) else { continue };
        let r = ui.interact(rect.intersect(area), Id::unique(("film-sound", i)), Sense::click());
        let r = r.on_hover_text("From the film. Double-click to change it in Edit");
        let p = ui.painter().clone();
        p.hline(rect.x_range(), rect.bottom(), Stroke::new(1.0, theme::LINE));
        p.rect_filled(Rect::from_min_size(rect.min, vec2(4.0, ROW - 1.0)), 0.0, film::SOUND);
        let square = Rect::from_center_size(pos2(rect.left() + 17.0, rect.center().y), Vec2::splat(20.0));
        let button = ui.interact(square, Id::unique(("film-mute", i)), Sense::click());
        if button.hovered() {
            p.rect_filled(square, 3.0, theme::HOVER);
        }
        let on = app.prefs.film.under;
        let (icon, color) = if on { (Icon::Sound, theme::TEXT) } else { (Icon::Mute, theme::DIM) };
        icon.paint(&p, square.shrink(2.0), color);
        if button.on_hover_text("Hear the film while drawing on / off").clicked() {
            app.prefs.film.under = !on;
            app.refresh_sound();
        }
        let text = Rect::from_min_max(pos2(rect.left() + 34.0, rect.top()), rect.max - vec2(4.0, 0.0));
        let clip = p.with_clip_rect(text.intersect(p.clip_rect()));
        let names: Vec<&str> =
            track.strips.iter().filter(|s| app.is_under(s, &place)).map(|s| s.title(&app.project)).collect();
        let up = vec2(0.0, 6.0);
        clip.text(text.left_center() - up, Align2::LEFT_CENTER, names.join(", "), FontId::proportional(12.0), color);
        let whose = format!("The film, {}", track.name);
        clip.text(text.left_center() + up, Align2::LEFT_CENTER, whose, FontId::proportional(9.5), theme::DIM);
        if r.double_clicked() {
            return app.set_editing(true);
        }
    }
}

fn menu(app: &mut App, ui: &mut Ui, at: Place) {
    let (offset, start) = (app.project_offset(), app.shot().range().start as i64);
    let (label, to_project) =
        if at.project { ("Use in this shot only", false) } else { ("Use in the whole project", true) };
    if to_project && !app.project.cuts.is_empty() {
        // The film has tracks of its own for this.
        let place = app.film_under();
        let r = ui.add_enabled(place.is_some(), egui::Button::new("Use in the film"));
        let r = r.on_hover_text("It gets a track there and stays in place in time");
        if r.on_disabled_hover_text("This shot is not in the film yet").clicked() {
            app.sound_to_film(at.idx);
            return ui.close();
        }
    } else if ui.button(label).on_hover_text("It stays in place in time").clicked() {
        app.edit("Move sound", |p, c| {
            let mut s = list(p, c.shot, at.project).remove(at.idx);
            s.start += if to_project { -offset } else { offset };
            list(p, c.shot, to_project).push(s);
        });
        return ui.close();
    }
    if ui.button("Start with the shot").clicked() {
        app.edit_sound("Move sound", 0, at, |s| s.start = if at.project { start - offset } else { start });
        return ui.close();
    }
    if ui.button("Start at the playhead").clicked() {
        let frame = app.cursor.frame as i64 - if at.project { offset } else { 0 };
        app.edit_sound("Move sound", 0, at, |s| s.start = frame);
        return ui.close();
    }
    if ui.button("End the shot with the sound").on_hover_text("Sets the out mark").clicked() {
        let end = app.sound_end(app.sound(at)) + if at.project { offset } else { 0 };
        if end > start {
            app.edit_shot("End with the sound", |s, _| s.marks = Some((start as u32, end as u32 - 1)));
        }
        return ui.close();
    }
    ui.separator();
    ui.checkbox(&mut app.prefs.scrub_sound, "Hear it while moving the playhead");
    ui.separator();
    if ui.button("Remove sound").clicked() {
        app.edit("Remove sound", |p, c| drop(list(p, c.shot, at.project).remove(at.idx)));
        ui.close();
    }
}

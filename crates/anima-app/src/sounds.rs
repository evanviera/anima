//! Sounds in the timeline, below the layers.

use crate::app::App;
use crate::audio;
use crate::theme::{self, Icon};
use crate::timeline::{Drag, Grid, ROW};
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

fn menu(app: &mut App, ui: &mut Ui, at: Place) {
    let (offset, start) = (app.project_offset(), app.shot().range().start as i64);
    let (label, to_project) =
        if at.project { ("Use in this shot only", false) } else { ("Use in the whole project", true) };
    if ui.button(label).on_hover_text("It stays in place in time").clicked() {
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

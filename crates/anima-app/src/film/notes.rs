//! Notes to whoever draws a shot: a few lines over its picture, and words.
//!
//! While editing they are written over the picture that stands still, which
//! itself cannot be touched. While drawing they are seen over the canvas until
//! they are done. They are in no export.

use super::commands::Do;
use super::timecode;
use crate::app::App;
use crate::commands::Cmd;
use crate::theme::{self, Icon};
use anima_core::film::note::now;
use anima_core::film::{Cut, Note, Stroke as Line};
use anima_core::geom::Affine;
use anima_core::Project;
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rect, RichText, Sense, Stroke, Ui};
use std::sync::Arc;

const COLOURS: [[u8; 3]; 4] = [[236, 58, 48], [42, 140, 255], [255, 214, 40], [255, 255, 255]];
/// How wide a line is, as a part of the width of the picture.
const WIDTH: f32 = 0.0035;
const RED: Color32 = Color32::from_rgb(236, 58, 48);

/// Where a note is in the film.
pub struct Flag {
    pub strip: u64,
    pub frame: u32,
    pub note: Arc<Note>,
}

/// How notes are shown.
#[derive(Default)]
pub struct View {
    /// The list of them, while drawing.
    pub open: bool,
    /// They are not seen over the canvas.
    pub hidden: bool,
    colour: usize,
    wipe: bool,
}

/// A note that is being written.
pub struct Writing {
    note: Note,
    /// The frame of the film.
    at: u32,
    /// From the picture that it is about to that of the film.
    place: Affine,
    line: Option<Line>,
    /// The words were not clicked yet.
    fresh: bool,
}

/// Where all notes are that are not done yet, and those among them that are
/// about something that is not in the film any more.
pub fn flags(p: &Project, cut: &Cut) -> (Vec<Flag>, Vec<Arc<Note>>) {
    let done = |n: &Note| {
        let there = n.scene.as_ref().and_then(|l| l.loaded());
        n.done || there.is_some_and(|l| l.project.notes.iter().any(|o| o.key == n.key && o.done && o.says(n)))
    };
    let (mut out, mut away) = (Vec::new(), Vec::new());
    for note in p.notes.iter().filter(|n| !done(n)) {
        let places = cut.places_of(p, note);
        if places.is_empty() {
            away.push(note.clone());
        }
        out.extend(places.into_iter().map(|(strip, frame)| Flag { strip, frame, note: note.clone() }));
    }
    (out, away)
}

/// A small flag that stands at a frame.
pub fn flag(p: &Painter, at: Pos2, height: f32) {
    p.vline(at.x, at.y..=at.y + height, Stroke::new(1.5, RED));
    let cloth = vec![at, at + vec2(9.0, 3.5), at + vec2(0.0, 7.0)];
    p.add(egui::Shape::convex_polygon(cloth, RED, Stroke::new(0.8, Color32::from_black_alpha(140))));
}

/// Lines as they were drawn. `to` leads from the picture to the screen.
fn paint(p: &Painter, lines: &[Line], to: &Affine) {
    let k = to.det().abs().sqrt();
    for l in lines {
        let color = Color32::from_rgb(l.colour[0], l.colour[1], l.colour[2]);
        let at = |v: &[f32; 3]| {
            let (x, y) = to.apply(v[0], v[1]);
            (pos2(x, y), (v[2] * k).max(1.2))
        };
        let mut last = None;
        for (c, w) in l.points.iter().map(at) {
            if let Some((c0, w0)) = last {
                p.line_segment([c0, c], Stroke::new((w0 + w) / 2.0, color));
            }
            if w > 2.0 || l.points.len() == 1 {
                p.circle_filled(c, w / 2.0, color);
            }
            last = Some((c, w));
        }
    }
}

/// How far a point is from a line.
fn distance(l: &Line, x: f32, y: f32) -> f32 {
    let to = |a: &[f32; 3], b: &[f32; 3]| {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx * dx + dy * dy;
        let t = if len > 0.0 { (((x - a[0]) * dx + (y - a[1]) * dy) / len).clamp(0.0, 1.0) } else { 0.0 };
        (a[0] + dx * t - x).hypot(a[1] + dy * t - y)
    };
    let dots = l.points.iter().map(|p| to(p, p));
    l.points.windows(2).map(|w| to(&w[0], &w[1])).chain(dots).fold(f32::MAX, f32::min)
}

/// From pixels of the film to the screen.
fn on_screen(app: &App, r: Rect) -> Affine {
    let k = r.width() / app.project.width as f32;
    Affine::scale(k, k).then(&Affine::translate(r.left(), r.top()))
}

/// What the pointer did, with how hard the pen was pressed. The button is only
/// told when it goes down or up.
fn moves(ui: &Ui, pressure: bool) -> Vec<(Pos2, Option<bool>, Option<f32>, bool)> {
    let (pens, current) = crate::tablet::take();
    let list: Vec<(Pos2, Option<bool>)> = ui.input(|i| {
        let of = |e: &egui::Event| match e {
            egui::Event::PointerMoved(p) => Some((*p, None)),
            egui::Event::PointerButton { pos, button: egui::PointerButton::Primary, pressed, .. } => {
                Some((*pos, Some(*pressed)))
            }
            _ => None,
        };
        i.events.iter().filter_map(of).collect()
    });
    let n = list.len();
    let pen = |k: usize| match pens.len() {
        0 => current,
        m => current.map(|_| pens[((k + 1) * m).div_ceil(n) - 1]),
    };
    let with = |(k, (pos, button)): (usize, (Pos2, Option<bool>))| {
        let pen = pen(k);
        (pos, button, pen.filter(|_| pressure).map(|p| p.pressure), pen.is_some_and(|p| p.eraser))
    };
    list.into_iter().enumerate().map(with).collect()
}

impl App {
    /// Writes a note about what is seen at the playhead, or goes on with the
    /// one that is there.
    pub(super) fn write_note(&mut self) {
        self.film.on_source = false;
        let (cut, frame) = (self.cut(), self.film.frame);
        let Some(pin) = cut.pin(&self.project, frame) else {
            return self.toast("There is no shot here that a note could be about");
        };
        let talks = self.talks();
        let about = |n: &Note| n.shot == pin.shot && n.frame == pin.frame;
        let there = talks.flags.iter().find(|f| f.strip == pin.strip && (f.frame == frame || about(&f.note)));
        let strip = pin.strip;
        let note = there.map_or_else(|| Note::new(pin), |f| (*f.note).clone());
        self.go_on_with(note, strip);
    }

    /// Changes a note that is seen at the playhead, in this clip.
    fn go_on_with(&mut self, note: Note, strip: u64) {
        let (cut, at) = (self.cut(), self.film.frame);
        let Some(s) = cut.strip(strip) else { return };
        let place = self.project.note_to_film(s, at as i32 - s.start as i32);
        self.film.notes.wipe = false;
        self.film.writing = Some(Writing { note, at, place, line: None, fresh: true });
    }

    /// Keeps the note that is being written.
    pub fn finish_note(&mut self) {
        let Some(w) = self.film.writing.take() else { return };
        let mut note = w.note;
        note.strokes.extend(w.line);
        note.text = note.text.trim().to_owned();
        let old = self.project.notes.iter().position(|n| n.key == note.key);
        match old {
            None if note.is_empty() => {}
            Some(i) if note.is_empty() => self.edit("Delete note", |p, _| _ = p.notes.remove(i)),
            Some(i) if self.project.notes[i].says(&note) => {}
            Some(i) => {
                note.time = now();
                self.edit("Change note", |p, _| p.notes[i] = Arc::new(note));
            }
            None => {
                if let Some(l) = &note.scene {
                    self.toast(format!("“{}” gets it when you choose “{}”", l.name, Cmd::Film(Do::Tell).label()));
                }
                self.edit("Note", |p, _| p.notes.push(Arc::new(note)));
            }
        }
    }

    /// Commands while a note is written. True if that was all there was to do.
    pub fn run_writing(&mut self, cmd: Cmd) -> bool {
        let Some(w) = &mut self.film.writing else { return false };
        match cmd {
            Cmd::Undo => {
                w.note.strokes.pop();
                return true;
            }
            Cmd::Redo | Cmd::Cut | Cmd::Copy | Cmd::Paste | Cmd::SelectAll => return true,
            _ => {}
        }
        self.finish_note();
        matches!(cmd, Cmd::Cancel | Cmd::Deselect | Cmd::Film(Do::Note))
    }

    fn drop_note(&mut self, key: u64) {
        self.film.writing = None;
        if let Some(i) = self.project.notes.iter().position(|n| n.key == key) {
            self.edit("Delete note", |p, _| _ = p.notes.remove(i));
        }
    }
}

/// The bar over the picture while a note is written.
pub(super) fn options(app: &mut App, ui: &mut Ui, r: Rect) {
    let Some(w) = &app.film.writing else { return };
    let (key, any) = (w.note.key, !w.note.strokes.is_empty());
    let old = app.project.notes.iter().any(|n| n.key == key);
    let builder = egui::UiBuilder::new().max_rect(r).layout(egui::Layout::left_to_right(egui::Align::Center));
    let mut row = ui.new_child(builder);
    let ui = &mut row;
    ui.add_space(4.0);
    ui.label(RichText::new("Note").strong());
    let v = &mut app.film.notes;
    for (i, c) in COLOURS.iter().enumerate() {
        let (r, b) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::click());
        ui.painter().circle_filled(r.center(), 6.5, Color32::from_rgb(c[0], c[1], c[2]));
        if i == v.colour && !v.wipe {
            ui.painter().circle_stroke(r.center(), 8.5, Stroke::new(1.5, theme::ACCENT));
        }
        if b.clicked() {
            (v.colour, v.wipe) = (i, false);
        }
    }
    if theme::icon_button(ui, Icon::Eraser, 22.0, v.wipe, "Take lines away").clicked() {
        v.wipe = !v.wipe;
    }
    if ui.add_enabled(any, egui::Button::new("Undo line")).clicked() {
        app.run_writing(Cmd::Undo);
    }
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        ui.add_space(4.0);
        let done = egui::Button::new(RichText::new("Done").color(Color32::BLACK)).fill(theme::ACCENT);
        if ui.add(done).clicked() {
            app.finish_note();
        }
        if ui.button("Cancel").on_hover_text("Leaves it as it was").clicked() {
            app.film.writing = None;
        }
        if old && ui.button("Delete").clicked() {
            app.drop_note(key);
        }
    });
}

/// The words, below the picture. Returns what is left for that.
pub(super) fn field(app: &mut App, ui: &mut Ui, area: Rect) -> Rect {
    if app.film.play.is_some() || app.film.writing.as_ref().is_some_and(|w| w.at != app.film.frame) {
        app.finish_note();
        return area;
    }
    let Some(w) = &mut app.film.writing else { return area };
    let (rest, below) = area.split_top_bottom_at_y(area.bottom() - 74.0);
    let (field, line) = below.split_top_bottom_at_y(below.bottom() - 20.0);
    let edit = egui::TextEdit::multiline(&mut w.note.text)
        .id(Id::unique("note-text"))
        .hint_text("What should be different here? Draw on the picture as well, if that says it better")
        .desired_rows(2);
    let e = ui.put(field.shrink2(vec2(2.0, 3.0)), edit);
    if std::mem::take(&mut w.fresh) {
        e.request_focus();
    }
    let what = match &w.note.scene {
        Some(l) => {
            format!("For whoever draws “{}” in “{}”. The scene itself is not touched.", w.note.shot.name, l.name)
        }
        None => format!(
            "About “{}”, frame {}. It is seen while drawing, and in no export.",
            w.note.shot.name,
            w.note.frame + 1
        ),
    };
    ui.painter().text(
        line.left_center() + vec2(4.0, 0.0),
        Align2::LEFT_CENTER,
        what,
        FontId::proportional(11.0),
        theme::DIM,
    );
    rest
}

/// Drawing on the picture, which itself stays as it is.
pub(super) fn draw(app: &mut App, ui: &mut Ui, r: Rect) {
    let b = ui.interact(r, Id::unique("note-picture"), Sense::click_and_drag());
    let screen = on_screen(app, r);
    let list = moves(ui, app.prefs.pen_pressure);
    let (colour, wipe) = (COLOURS[app.film.notes.colour.min(COLOURS.len() - 1)], app.film.notes.wipe);
    let Some(w) = &mut app.film.writing else { return };
    let to = w.place.then(&screen);
    let Some(back) = to.invert() else { return };
    let k = to.det().abs().sqrt();
    let width = w.note.scene.as_ref().map_or(app.project.width, |l| l.extent().size.0) as f32 * WIDTH;
    let down = b.is_pointer_button_down_on() || b.contains_pointer();
    for (pos, button, pressure, eraser) in list {
        let (x, y) = back.apply(pos.x, pos.y);
        if button == Some(true) && down && r.contains(pos) {
            ui.memory_mut(|m| m.surrender_focus(Id::unique("note-text")));
            w.line = Some(Line { colour, points: Vec::new() });
        }
        let Some(line) = &mut w.line else { continue };
        if wipe || eraser {
            // Whatever it touches is gone.
            w.note.strokes.retain(|l| distance(l, x, y) * k > 7.0);
        } else {
            let round = |v: f32| (v * 10.0).round() / 10.0;
            let point = [round(x), round(y), round(width * pressure.map_or(1.0, |p| 0.3 + 1.4 * p))];
            let far = |l: &[f32; 3]| (l[0] - x).hypot(l[1] - y) * k > 1.0;
            if line.points.last().is_none_or(far) {
                line.points.push(point);
            }
        }
        if button == Some(false) {
            w.note.strokes.extend(w.line.take().filter(|l| !l.points.is_empty()));
        }
    }
    let p = ui.painter_at(r);
    paint(&p, &w.note.strokes, &to);
    paint(&p, w.line.as_slice(), &to);
    p.rect_stroke(r, 0.0, Stroke::new(2.0, RED), egui::StrokeKind::Inside);
    if b.hovered() {
        ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
    }
}

/// The notes at the playhead, while nothing plays.
pub(super) fn show(app: &mut App, ui: &mut Ui, r: Rect) {
    if app.film.play.is_some() {
        return;
    }
    let (talks, frame, cut) = (app.talks_seen(), app.film.frame, app.cut());
    let screen = on_screen(app, r);
    let mut y = r.bottom() - 8.0;
    for f in talks.flags.iter().filter(|f| f.frame == frame) {
        let Some(s) = cut.strip(f.strip) else { continue };
        let to = app.project.note_to_film(s, frame as i32 - s.start as i32).then(&screen);
        let p = ui.painter_at(r);
        paint(&p, &f.note.strokes, &to);
        let text = f.note.text.trim();
        let text = if text.is_empty() { "Click to add some words" } else { text };
        let color = if f.note.text.is_empty() { theme::DIM } else { Color32::WHITE };
        let g = p.layout(text.to_owned(), FontId::proportional(13.0), color, (r.width() * 0.6).max(120.0));
        let size = g.size() + vec2(22.0, 10.0);
        let back = Rect::from_min_size(pos2(r.left() + 8.0, y - size.y), size);
        y = back.top() - 4.0;
        let b = ui.interact(back, Id::unique(("note", f.note.key, f.strip)), Sense::click());
        p.rect_filled(back, 4.0, Color32::from_black_alpha(if b.hovered() { 235 } else { 200 }));
        p.rect_filled(back.with_max_x(back.left() + 4.0), 2.0, RED);
        p.galley(back.min + vec2(13.0, 5.0), g, color);
        if b.on_hover_text("Click to change it").clicked() {
            app.go_on_with((*f.note).clone(), f.strip);
        }
    }
}

/// The notes of the film, for the inspector.
pub(super) fn list(app: &mut App, ui: &mut Ui) {
    let talks = app.talks_seen();
    let fps = app.project.fps;
    let mut open: Vec<&Flag> = talks.flags.iter().collect();
    open.sort_by_key(|f| f.frame);
    for f in open {
        let text = format!("{}  {}", timecode(f.frame, fps), f.note.title());
        let here = f.frame == app.film.frame;
        let r = ui.add(egui::Button::selectable(here, text).truncate());
        if r.on_hover_text(format!("“{}”: {}", f.note.shot.name, f.note.text)).clicked() {
            app.film.on_source = false;
            app.stop_film();
            app.go_to(f.frame);
        }
    }
    if talks.away.is_empty() {
        return;
    }
    ui.add_space(4.0);
    ui.weak("About what is not in the film any more:");
    for n in &talks.away {
        ui.horizontal(|ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button("Delete").clicked() {
                    app.drop_note(n.key);
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    let text = format!("{}: {}", n.shot.name, n.title());
                    let text = egui::Label::new(RichText::new(text).color(theme::DIM)).truncate();
                    ui.add(text).on_hover_text(n.text.as_str());
                });
            });
        });
    }
}

// ---- While drawing --------------------------------------------------------------

/// The frames of a shot that have notes that are not done.
pub fn frames(p: &Project, shot: usize) -> Vec<u32> {
    let key = p.shots.get(shot).map_or(0, |s| s.key);
    let ours = |n: &&Arc<Note>| n.scene.is_none() && !n.done && n.shot.key == key;
    p.notes.iter().filter(ours).map(|n| n.frame).collect()
}

/// The notes about the frame that is drawn on. `m` leads from the canvas to
/// the screen.
pub fn over_canvas(app: &mut App, ui: &Ui, rect: Rect, m: &Affine) {
    let (shot, frame) = (app.cursor.shot, app.cursor.frame);
    if app.project.notes.is_empty() || app.film.notes.hidden || app.player.is_some() || app.flip.is_some() {
        return;
    }
    let notes: Vec<Arc<Note>> = app.project.notes_at(shot, frame).filter(|n| !n.done).cloned().collect();
    if notes.is_empty() {
        return;
    }
    let to = app.project.note_to_canvas(shot, frame).then(m);
    let p = ui.painter_at(rect);
    notes.iter().for_each(|n| paint(&p, &n.strokes, &to));
    let area = egui::Area::new(Id::unique("canvas-notes")).order(egui::Order::Middle);
    area.fixed_pos(rect.min + vec2(10.0, 10.0)).show(ui.ctx(), |ui| {
        let frame = egui::Frame::NONE.fill(theme::PANEL.gamma_multiply(0.95)).corner_radius(5).inner_margin(8);
        frame.stroke(Stroke::new(1.0, RED)).show(ui, |ui| {
            ui.set_max_width(280.0);
            for n in &notes {
                row(app, ui, n);
            }
        });
    });
}

/// A note with what can be done about it.
fn row(app: &mut App, ui: &mut Ui, n: &Arc<Note>) {
    ui.horizontal_wrapped(|ui| {
        let mut done = n.done;
        if ui.checkbox(&mut done, "").on_hover_text("Done").changed() {
            let key = n.key;
            app.edit("Note done", |p, _| {
                if let Some(n) = p.notes.iter_mut().find(|n| n.key == key) {
                    Arc::make_mut(n).done = done;
                }
            });
        }
        let text = if n.text.trim().is_empty() { "See the lines on the picture" } else { n.text.trim() };
        let text = RichText::new(text);
        ui.label(if n.done { text.strikethrough().color(theme::DIM) } else { text });
        if !n.from.is_empty() {
            ui.weak(format!("from “{}”", n.from));
        }
    });
}

/// All notes about the shots of the project, while drawing.
pub fn window(app: &mut App, ctx: &egui::Context) {
    if !app.film.notes.open {
        return;
    }
    let mut open = true;
    let window = egui::Window::new("Notes").id(Id::unique("notes")).open(&mut open);
    let window = window.default_pos(app.canvas.rect.right_top() + vec2(-344.0, 24.0));
    window.collapsible(false).default_width(300.0).show(ctx, |ui| {
        let p = app.project.clone();
        let mut all: Vec<(usize, &Arc<Note>)> = p
            .notes
            .iter()
            .filter(|n| n.scene.is_none())
            .filter_map(|n| Some((p.shot_by_key(n.shot.key)?, n)))
            .collect();
        all.sort_by_key(|(shot, n)| (n.done, *shot, n.frame));
        if all.is_empty() {
            ui.weak("There are no notes about the shots of this project.");
        }
        egui::ScrollArea::vertical().max_height(420.0).show(ui, |ui| {
            for (shot, n) in &all {
                ui.push_id(n.key, |ui| {
                    ui.horizontal(|ui| {
                        let here = (app.cursor.shot, app.cursor.frame) == (*shot, n.frame);
                        let text = format!("{}, frame {}", p.shots[*shot].name, n.frame + 1);
                        if ui.selectable_label(here, text).on_hover_text("Go there").clicked() {
                            app.stop();
                            app.go_to_shot(*shot);
                            app.go_to_frame(n.frame);
                        }
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.small_button("Delete").clicked() {
                                let key = n.key;
                                app.edit("Delete note", |p, _| p.notes.retain(|n| n.key != key));
                            }
                        });
                    });
                    row(app, ui, n);
                    ui.add_space(4.0);
                });
            }
        });
        if !all.is_empty() {
            let mut seen = !app.film.notes.hidden;
            if ui.checkbox(&mut seen, "Show them on the canvas").changed() {
                app.film.notes.hidden = !seen;
            }
        }
    });
    app.film.notes.open = open;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_near_all_along() {
        let l = Line { colour: [0; 3], points: vec![[0.0, 0.0, 1.0], [10.0, 0.0, 1.0]] };
        assert_eq!((distance(&l, 5.0, 3.0), distance(&l, 13.0, 4.0)), (3.0, 5.0));
        let dot = Line { colour: [0; 3], points: vec![[2.0, 2.0, 1.0]] };
        assert_eq!(distance(&dot, 2.0, 5.0), 3.0);
        assert_eq!(distance(&Line { colour: [0; 3], points: Vec::new() }, 0.0, 0.0), f32::MAX);
    }
}

//! What the film can be made of: the shots, and files that were imported.

use super::{timecode, Do};
use crate::app::App;
use crate::commands::{self, Cmd};
use crate::dialogs::Dialog;
use crate::files::{Pick, PickKind, PICTURES};
use crate::theme::{self, Icon};
use anima_core::comp::Looks;
use anima_core::film::linked::same_file;
use anima_core::film::movie::{self, Progress};
use anima_core::film::{Place, Source, Strip};
use anima_core::sound;
use anima_core::{Project, Shot};
use egui::{pos2, vec2, Align2, Color32, FontId, Id, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::collections::HashSet;
use std::path::PathBuf;

/// Something on its way into the timeline.
pub struct Carried {
    pub strips: Vec<Strip>,
    /// It was moved far enough to be meant.
    pub moved: bool,
}

#[derive(Default)]
pub struct Bin {
    pub search: String,
    pub picked: Vec<Source>,
    /// Where a range begins.
    anchor: Option<Source>,
    pub carried: Option<Carried>,
    rename: Option<(u64, String, bool)>,
}

impl Bin {
    /// Forgets what is not in the project any more.
    pub fn tidy(&mut self, p: &Project) {
        if self.picked.is_empty() {
            return;
        }
        let shots: HashSet<u64> = p.shots.iter().map(|s| s.id).collect();
        self.picked.retain(|s| match s {
            Source::Shot(id) => shots.contains(id),
            Source::Sound(c) => p.clips().iter().any(|o| o.id == c.id),
            Source::Movie(m) => p.movies().iter().any(|o| o.id == m.id),
            Source::Linked(l) => p.scenes().iter().any(|o| o.id == l.id),
            s => p.media.contains(s),
        });
    }
}

const SECTIONS: [&str; 5] = ["Shots", "Scenes", "Sounds", "Pictures", "Movies"];

pub fn show(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(8);
    egui::Panel::left("film-bin").resizable(true).default_size(250.0).size_range(170.0..=560.0).frame(frame).show(
        ui,
        |ui| {
            ui.horizontal(|ui| {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let tip = Cmd::Film(Do::Import).tip(ui.ctx());
                    if ui.button("Import…").on_hover_text(tip).clicked() {
                        app.run(Cmd::Film(Do::Import), ui.ctx());
                    }
                    let field = egui::TextEdit::singleline(&mut app.film.bin.search).hint_text("Search");
                    ui.add_sized(vec2(ui.available_width(), 22.0), field);
                });
            });
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| sections(app, ui));
        },
    );
}

fn sections(app: &mut App, ui: &mut Ui) {
    let search = app.film.bin.search.trim().to_lowercase();
    let name = |app: &App, s: &Source| match s {
        Source::Shot(id) => app.shot_of(*id).map_or(String::new(), |s| s.name.to_lowercase()),
        _ => Strip::new(s.clone(), 0, 1).title(&app.project).to_lowercase(),
    };
    let of = |app: &App, kind: usize| -> Vec<Source> {
        let p = &app.project;
        let all: Vec<Source> = match kind {
            0 => p.shots.iter().map(|s| Source::Shot(s.id)).collect(),
            1 => app.scenes_by_name(),
            2 => {
                // Not those that belong to a movie.
                let own: HashSet<u64> = p.movies().iter().filter_map(|m| Some(m.sound.as_ref()?.id)).collect();
                p.clips().into_iter().filter(|c| !own.contains(&c.id)).cloned().map(Source::Sound).collect()
            }
            3 => p.media.iter().filter(|m| matches!(m, Source::Picture(_))).cloned().collect(),
            _ => p.movies().into_iter().cloned().map(Source::Movie).collect(),
        };
        all.into_iter().filter(|s| search.is_empty() || name(app, s).contains(&search)).collect()
    };
    let lists: Vec<Vec<Source>> = (0..SECTIONS.len()).map(|k| of(app, k)).collect();
    let all: Vec<Source> = lists.concat();
    let (missing, new_scenes): (HashSet<u64>, _) = (app.missing_shots().into_iter().collect(), app.missing_scenes());
    for (kind, list) in lists.iter().enumerate() {
        if list.is_empty() && kind > 0 {
            continue;
        }
        let title = SECTIONS[kind];
        let open = !app.prefs.film.folded.iter().any(|f| f == title);
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            let r = ui.add(egui::Label::new(theme_title(&format!("{title}  {}", list.len()))).sense(Sense::click()));
            if r.on_hover_text(if open { "Click to fold away" } else { "Click to show" }).clicked() {
                match open {
                    true => app.prefs.film.folded.push(title.into()),
                    false => app.prefs.film.folded.retain(|f| f != title),
                }
            }
            if kind == 0 && !missing.is_empty() && !app.project.cuts.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let text = format!("Add {} new", missing.len());
                    let tip = "Shots that are not in the film yet go to its end";
                    if ui.small_button(text).on_hover_text(tip).clicked() {
                        app.run(Cmd::Film(Do::AddMissing), ui.ctx());
                    }
                });
            }
            if kind == 1 && !new_scenes.is_empty() {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let text = format!("Add {} new", new_scenes.len());
                    let tip = "Scenes that are not in the film yet go to its end, by name";
                    if ui.small_button(text).on_hover_text(tip).clicked() {
                        app.add_missing_scenes();
                    }
                });
            }
        });
        if !open {
            continue;
        }
        if kind == 2 {
            for s in list {
                sound_row(app, ui, s, &all);
            }
            continue;
        }
        let gap = 6.0;
        let columns = ((ui.available_width() + gap) / 112.0).floor().max(1.0);
        let w = (ui.available_width() + gap) / columns - gap;
        let aspect = app.project.width as f32 / app.project.height as f32;
        let h = (w / aspect).min(w * 1.2) + 17.0;
        for line in list.chunks(columns as usize) {
            let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
            for (i, s) in line.iter().enumerate() {
                let r = Rect::from_min_size(row.min + vec2(i as f32 * (w + gap), 0.0), vec2(w, h));
                if ui.is_rect_visible(r) {
                    let new = matches!(s, Source::Shot(id) if missing.contains(id)) || new_scenes.contains(s);
                    tile(app, ui, r, s, &all, new);
                }
            }
        }
    }
    if lists[1..].iter().all(|l| l.is_empty()) && search.is_empty() {
        ui.add_space(12.0);
        ui.weak("Import sounds, pictures and movies here, or drop them on the window.");
        ui.weak("Other Anima projects too: they stay files of their own, and the film always shows how they are now.");
    }
}

fn theme_title(text: &str) -> egui::RichText {
    egui::RichText::new(text).size(11.0).color(theme::DIM).strong()
}

/// What a click and a drag do with something in the bin.
fn handle(app: &mut App, ui: &Ui, r: &egui::Response, s: &Source, all: &[Source]) {
    let keys = ui.input(|i| i.modifiers);
    let has = app.film.bin.picked.contains(s);
    if r.clicked() {
        let bin = &mut app.film.bin;
        // It may be hidden by the search.
        let at = |s: &Source| all.iter().position(|o| o == s);
        if keys.command {
            match has {
                true => bin.picked.retain(|p| p != s),
                false => bin.picked.push(s.clone()),
            }
        } else if let (true, Some(a), Some(b)) = (keys.shift, bin.anchor.as_ref().and_then(at), at(s)) {
            bin.picked = all[a.min(b)..=a.max(b)].to_vec();
        } else {
            bin.picked = vec![s.clone()];
        }
        if !keys.shift || bin.anchor.as_ref().and_then(at).is_none() {
            bin.anchor = Some(s.clone());
        }
        // What is looked at would otherwise be what gets inserted.
        if app.film.source.as_ref().is_some_and(|v| v.source != *s) {
            app.close_source();
        }
    }
    if r.double_clicked() {
        app.film.bin.picked = vec![s.clone()];
        app.open_source(s.clone(), 0);
    }
    if r.drag_started_by(egui::PointerButton::Primary) {
        if !has {
            app.film.bin.picked = vec![s.clone()];
        }
        app.stop_film();
        // In the order of the bin, not of the clicks.
        let list = all.iter().filter(|s| app.film.bin.picked.contains(s));
        let strips = list.map(|s| app.clip_of(s)).collect();
        app.film.bin.carried = Some(Carried { strips, moved: false });
    }
    if r.secondary_clicked() && !has {
        app.film.bin.picked = vec![s.clone()];
    }
    r.context_menu(|ui| menu(app, ui, s));
}

fn tile(app: &mut App, ui: &mut Ui, r: Rect, s: &Source, all: &[Source], new: bool) {
    let id = match s {
        Source::Shot(id) => *id,
        Source::Picture(f) => f.id,
        Source::Movie(m) => m.id,
        Source::Linked(l) => l.id,
        _ => 0,
    };
    let b = ui.interact(r, Id::unique(("bin", id)), Sense::click_and_drag());
    let picture = r.with_max_y(r.bottom() - 17.0);
    let (project, ctx) = (app.project.clone(), ui.ctx().clone());
    let texture = match s {
        Source::Shot(id) if app.looks_of(s) == Looks::All => {
            project.shot_by_id(*id).and_then(|shot| app.thumbs.shot(&project, shot, false))
        }
        s => {
            let looks = app.looks_of(s);
            // The same frame as with its looks.
            let shot = if let Source::Shot(id) = s { project.shot_by_id(*id) } else { None };
            let frame = shot.map_or(0, |s| crate::thumbs::middle(s));
            app.film.stills.get(&ctx, &project, (s, looks), frame)
        }
    };
    let p = ui.painter();
    p.rect_filled(picture, 3.0, theme::SUNKEN);
    if let Some(t) = texture {
        let at = super::monitor::fitted(picture, project.width as f32 / project.height as f32);
        p.image(t, at, theme::uv(), Color32::WHITE);
    }
    if app.film.bin.picked.contains(s) {
        p.rect_stroke(picture, 3.0, Stroke::new(2.0, theme::ACCENT), StrokeKind::Inside);
    } else if b.hovered() {
        p.rect_stroke(picture, 3.0, Stroke::new(1.0, theme::DIM), StrokeKind::Inside);
    }
    let strip = Strip::all_of(&project, s);
    let badge = |text: &str, color: Color32, left: bool| {
        let g = p.layout_no_wrap(text.into(), FontId::proportional(9.5), color);
        let size = g.size() + vec2(6.0, 2.0);
        let at = if left { picture.left_top() } else { picture.right_bottom() - size };
        let r = Rect::from_min_size(at + if left { vec2(3.0, 3.0) } else { vec2(-3.0, -3.0) }, size);
        p.rect_filled(r, 2.0, Color32::from_black_alpha(170));
        p.galley(r.min + vec2(3.0, 1.0), g, color);
    };
    if !matches!(s, Source::Picture(_)) {
        badge(&timecode(strip.len, project.fps), Color32::WHITE, false);
    }
    if new {
        badge("not in the film", theme::ACCENT, true);
    } else if let Source::Shot(id) = s {
        // Drawn here, but for a scene.
        let shot = project.shot_by_id(*id);
        if let Some((shot, l)) = shot.and_then(|s| Some((s, project.home_of(s)?))) {
            let short: String = l.name.chars().take(12).collect();
            match project.is_given(shot) {
                true => badge(&format!("in {short} now"), Color32::WHITE, true),
                false => badge(&format!("new for {short}"), theme::ACCENT, true),
            }
        }
    }
    if let Source::Movie(m) = s {
        match m.progress() {
            Progress::Working(k) => {
                badge(&format!("{:.0} %", k * 100.0), theme::ACCENT, true);
                ctx.request_repaint_after(std::time::Duration::from_millis(400));
            }
            Progress::Failed => badge("cannot be read", theme::DANGER, true),
            _ => {}
        }
    }
    if let Source::Linked(l) = s {
        match super::scenes::trouble(l) {
            Some(why) => badge(why, theme::DANGER, true),
            None if l.is_waiting() => badge("loading", theme::ACCENT, true),
            None if new => {}
            None => {
                if let Some((text, color)) = app.badge_of(l) {
                    badge(&text, color, true);
                }
            }
        }
    }
    let name = Rect::from_min_max(pos2(r.left(), picture.bottom()), r.max);
    if app.film.bin.rename.as_ref().is_some_and(|n| n.0 == id) {
        rename(app, ui, name);
    } else {
        let p = p.with_clip_rect(name.intersect(p.clip_rect()));
        let at = name.left_center() + vec2(2.0, 0.0);
        p.text(at, Align2::LEFT_CENTER, strip.title(&project), FontId::proportional(11.0), theme::TEXT);
    }
    let b = match s {
        Source::Linked(l) => b.on_hover_text(match l.trouble() {
            Some(why) => format!("{}\n{why}", l.path.display()),
            None => l.path.display().to_string(),
        }),
        _ => b,
    };
    handle(app, ui, &b, s, all);
}

/// Shots can be called something else from here.
fn rename(app: &mut App, ui: &mut Ui, r: Rect) {
    let Some((id, mut text, mut fresh)) = app.film.bin.rename.take() else { return };
    let field = egui::TextEdit::singleline(&mut text).font(FontId::proportional(11.0)).margin(vec2(2.0, 1.0));
    let e = ui.put(r, field);
    if std::mem::take(&mut fresh) {
        e.request_focus();
        theme::select_all(ui.ctx(), e.id, text.chars().count());
    } else if e.lost_focus() {
        let text = text.trim().to_owned();
        if !text.is_empty() && !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            app.edit("Rename shot", |p, _| {
                if let Some(i) = p.shots.iter().position(|s| s.id == id) {
                    p.shot_mut(i).name = text;
                }
            });
        }
        return;
    }
    app.film.bin.rename = Some((id, text, fresh));
}

fn sound_row(app: &mut App, ui: &mut Ui, s: &Source, all: &[Source]) {
    let Source::Sound(c) = s else { return };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 34.0), Sense::hover());
    if !ui.is_rect_visible(r) {
        return;
    }
    let b = ui.interact(r, Id::unique(("bin", c.id)), Sense::click_and_drag());
    let p = ui.painter_at(r);
    let on = app.film.bin.picked.contains(s);
    p.rect_filled(r, 3.0, if b.hovered() { theme::RAISED } else { theme::SUNKEN });
    if let Some(audio) = c.ready() {
        let area = r.with_min_y(r.top() + 14.0).shrink2(vec2(2.0, 1.0));
        let per = audio.seconds() / area.width() as f64;
        super::timeline::wave(&p, area, area, &|x| x as f64 * per, audio, &|_| 1.0, 0.8);
        let len = timecode((audio.seconds() * app.project.fps as f64).ceil() as u32, app.project.fps);
        p.text(r.right_top() + vec2(-4.0, 2.0), Align2::RIGHT_TOP, len, FontId::proportional(10.0), theme::DIM);
    } else if c.lost().is_some() {
        p.text(r.min + vec2(5.0, 18.0), Align2::LEFT_TOP, "Not found", FontId::proportional(10.0), theme::DANGER);
    }
    let text = p.with_clip_rect(r.with_max_x(r.right() - 46.0));
    text.text(r.min + vec2(5.0, 2.0), Align2::LEFT_TOP, &c.name, FontId::proportional(11.0), theme::TEXT);
    if on {
        p.rect_stroke(r, 3.0, Stroke::new(1.5, theme::ACCENT), StrokeKind::Inside);
    }
    let b = b.on_hover_text(crate::sounds::place_of(c));
    handle(app, ui, &b, s, all);
}

fn menu(app: &mut App, ui: &mut Ui, s: &Source) {
    if let Source::Shot(id) = s {
        if ui.button("Draw on this shot").clicked() {
            let cut = app.cut();
            match cut.first_of(*id) {
                Some(s) => app.draw_on(s.id, None),
                None => {
                    let i = app.project.shots.iter().position(|s| s.id == *id);
                    app.film.on = true;
                    app.set_editing(false);
                    app.go_to_shot(i.unwrap_or(0));
                }
            }
            return ui.close();
        }
    }
    if ui.button("Open as a source").on_hover_text("To choose a part of it").clicked() {
        app.open_source(s.clone(), 0);
        return ui.close();
    }
    // Also the parts of a scene that was broken up.
    let shows = |o: &Source| o == s || matches!(s, Source::Linked(l) if o.scene().is_some_and(|o| o.id == l.id));
    let used = app.cut().strips().filter(|(_, o)| shows(&o.source)).map(|(_, o)| (o.start, o.id)).min();
    if ui.add_enabled(used.is_some(), egui::Button::new("Show it in the film")).clicked() {
        if let Some((start, id)) = used {
            app.close_source();
            app.go_to(start);
            app.select_strip(id, false);
        }
        return ui.close();
    }
    ui.separator();
    for d in [Do::Insert, Do::Overwrite, Do::Append] {
        commands::item(app, ui, Cmd::Film(d));
    }
    ui.separator();
    if let Source::Shot(id) = s {
        if ui.button("Rename").clicked() {
            let name = app.project.shot_by_id(*id).map_or(String::new(), |s| s.name.clone());
            app.film.bin.rename = Some((*id, name, true));
            ui.close();
        }
        return;
    }
    app.file_items(ui, s);
    super::scenes::open_item(app, ui, s);
    let p = &app.project;
    // Shots that were drawn for it would not know where to go.
    let waits = |shot: &Shot| s.scene().is_some_and(|l| shot.home == Some(l.id)) && !p.is_given(shot);
    let used = p.cuts.iter().any(|c| c.strips().any(|(_, o)| shows(&o.source)));
    let free = !used && p.media.contains(s) && !p.shots.iter().any(|s| waits(s));
    let button = ui.add_enabled(free, egui::Button::new("Remove from the project"));
    if button.on_disabled_hover_text("It is used in the film or in a shot").clicked() {
        app.edit("Remove file", |p, _| p.media.retain(|m| m != s));
        app.film.bin.picked.clear();
        app.close_source();
        ui.close();
    }
}

/// Shows what is on its way next to the pointer.
pub fn carry(app: &mut App, ctx: &egui::Context) {
    let Some(c) = &mut app.film.bin.carried else { return };
    let (pos, from, up) = ctx.input(|i| (i.pointer.latest_pos(), i.pointer.press_origin(), !i.pointer.primary_down()));
    if up || ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        app.film.bin.carried = None;
        return;
    }
    let Some(pos) = pos else { return };
    c.moved |= from.is_none_or(|f| f.distance(pos) > 6.0);
    ctx.set_cursor_icon(egui::CursorIcon::Grabbing);
    if app.film.view.body.contains(pos) {
        return;
    }
    let text = match &c.strips[..] {
        [one] => one.title(&app.project).to_owned(),
        all => format!("{} clips", all.len()),
    };
    let p = ctx.layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("carried")));
    let g = p.layout_no_wrap(text, FontId::proportional(12.0), Color32::WHITE);
    let r = Rect::from_min_size(pos + vec2(12.0, 8.0), g.size() + Vec2::new(30.0, 10.0));
    p.rect_filled(r, 4.0, theme::ACCENT_DIM);
    Icon::Final.paint(&p, Rect::from_min_size(r.min + vec2(4.0, 3.0), Vec2::splat(18.0)), theme::ACCENT);
    p.galley(r.min + vec2(25.0, 5.0), g, Color32::WHITE);
}

// ---- Importing ------------------------------------------------------------------------

/// What can become part of the film.
pub fn is_media(e: &str) -> bool {
    sound::EXTENSIONS.contains(&e)
        || PICTURES.contains(&e)
        || movie::EXTENSIONS.contains(&e)
        || e == anima_core::file::EXTENSION
}

impl App {
    pub fn pick_media(&mut self) {
        let scene = [anima_core::file::EXTENSION];
        let all: Vec<&'static str> =
            sound::EXTENSIONS.iter().chain(&PICTURES).chain(&movie::EXTENSIONS).chain(&scene).copied().collect();
        self.pick(Pick {
            title: "Import into the film".into(),
            kind: PickKind::OpenMany,
            filters: vec![("Sounds, pictures, movies and scenes", all), ("Scenes", scene.to_vec())],
            then: Box::new(|app, paths| app.import_media(paths, None)),
        });
    }

    /// Reads files for the film. With a place they are put there, or else they
    /// are only in the bin.
    pub fn import_media(&mut self, mut paths: Vec<PathBuf>, at: Option<(Option<Place>, u32)>) {
        let n = paths.len();
        if n == 0 {
            return;
        }
        // Scene 9 comes before scene 10.
        let name = |p: &PathBuf| p.file_name().unwrap_or_default().to_string_lossy().into_owned();
        paths.sort_by_cached_key(|p| anima_core::export::natural_key(&name(p)));
        let label = if n == 1 {
            format!("Importing {}", paths[0].file_name().unwrap_or_default().to_string_lossy())
        } else {
            format!("Importing {n} files")
        };
        let own = self.path.clone();
        self.files.task_here(label, move || {
            let read = |path: &PathBuf| {
                if own.as_ref().is_some_and(|own| same_file(own, path)) {
                    return Err("A film cannot be a scene of itself".to_owned());
                }
                Source::read(path).map_err(|e| format!("Could not import {}: {e}", path.display()))
            };
            let (good, bad): (Vec<_>, Vec<_>) = paths.iter().map(read).partition(|r| r.is_ok());
            let good: Vec<Source> = good.into_iter().flatten().collect();
            let bad: Vec<String> = bad.into_iter().filter_map(|r| r.err()).collect();
            Box::new(move |app| {
                // More than a few would push each other away.
                match bad.len() {
                    0..=2 => bad.into_iter().for_each(|e| app.error(e)),
                    n => {
                        let title = format!("{n} files could not be imported");
                        app.dialog = Some(Dialog::Notes { title, lines: bad });
                    }
                }
                if !good.is_empty() {
                    app.add_sources(good, at);
                }
            })
        });
    }

    fn add_sources(&mut self, list: Vec<Source>, at: Option<(Option<Place>, u32)>) {
        let scenes = list.iter().any(|s| matches!(s, Source::Linked(_)));
        let list: Vec<Source> = self.edit("Import", |p, _| {
            // A new project begins with an empty shot. Nobody wants that in
            // front of their scenes.
            if scenes && p.cuts.is_empty() && p.shots.len() == 1 && p.shots[0].is_fresh(p.second()) {
                p.film_mut().video.iter_mut().for_each(|t| t.strips.clear());
            }
            list.into_iter().map(|s| p.add_media(s)).collect()
        });
        // Several are not selected, or dragging one of them takes all along.
        self.film.bin.picked = if list.len() == 1 { list.clone() } else { Vec::new() };
        for s in &list {
            let title = match s {
                Source::Linked(_) => SECTIONS[1],
                Source::Sound(_) => SECTIONS[2],
                Source::Picture(_) => SECTIONS[3],
                _ => SECTIONS[4],
            };
            self.prefs.film.folded.retain(|f| f != title);
        }
        self.film.bin.search.clear();
        self.prepare_film();
        if let Some((place, frame)) = at {
            let mut ends = [frame; 2];
            let clips = list.iter().map(|s| {
                let mut strip = self.clip_of(s);
                let to = self.track_for(s);
                let to = place.filter(|p| p.video == to.video).unwrap_or(to);
                let end = &mut ends[to.video as usize];
                strip.start = *end;
                *end += strip.len;
                (to, strip)
            });
            let clips = clips.collect();
            self.put_at("Import into the film", clips, false);
        } else if !self.film.on {
            self.toast("Movies are for the film. Switch to Edit at the top right to use it");
        } else if list.len() == 1 {
            self.toast("It is in the list on the left. Drag it into the timeline");
        } else {
            self.toast(format!("{} files are in the list on the left", list.len()));
        }
        self.compare_scenes(&list);
    }
}

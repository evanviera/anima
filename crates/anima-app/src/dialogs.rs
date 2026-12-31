//! Modal dialogs.

use crate::app::App;
use crate::files::{Pick, PickKind};
use crate::film;
use crate::prefs::NewProject;
use crate::{ai, motion_tool, presets, resizing, shortcuts, theme, timing, update};
use anima_core::comp::Looks;
use anima_core::export::{self, Progress, Range, Still};
use anima_core::sound::Bits;
use anima_core::Project;
use egui::{Id, Modal, RichText, Ui};
use std::path::PathBuf;
use std::sync::Arc;

/// What to do once unsaved work has been dealt with.
#[derive(Clone)]
pub enum After {
    New(NewProject),
    /// A project, and files to import into it. None to ask for one.
    Open(Vec<PathBuf>),
    Quit,
    /// Quit, and start the new version.
    Restart,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Mp4,
    Mov,
    Gif,
    /// Only the sound.
    Wav,
    Frame,
}

/// What is exported.
#[derive(Clone, Copy, PartialEq)]
enum What {
    Shot,
    Shots,
    Film,
}

pub struct Export {
    format: Format,
    what: What,
    background: bool,
    /// Of the sound: every group in a file of its own, and how fine it is.
    groups: bool,
    bits: Bits,
    ffmpeg: bool,
}

impl Export {
    pub fn new(app: &App) -> Export {
        let ffmpeg = export::has_ffmpeg();
        Export {
            format: if app.film.on && ffmpeg { Format::Mp4 } else { Format::Png },
            what: match app.project.shots.len() {
                _ if app.film.on || !app.project.cuts.is_empty() => What::Film,
                1 => What::Shot,
                _ => What::Shots,
            },
            background: true,
            groups: false,
            bits: Bits::TwentyFour,
            ffmpeg,
        }
    }
}

pub struct Settings {
    name: String,
    size: NewProject,
}

impl Settings {
    pub fn new(p: &Project) -> Settings {
        Settings {
            name: p.name.clone(),
            size: NewProject { width: p.width, height: p.height, fps: p.fps, background: p.background },
        }
    }
}

pub enum Dialog {
    New(NewProject),
    Settings(Settings),
    Resize(resizing::Sizes),
    Export(Export),
    Unsaved(After),
    /// To leave the film for one of its scenes.
    OpenScene(PathBuf),
    Recover(Vec<PathBuf>),
    Shortcuts(shortcuts::Editor),
    Presets(presets::Editor),
    Repeat(timing::Repeat),
    Stretch(timing::Stretch),
    Speed(film::Speed),
    /// What a film sends to its scenes.
    Tell(film::Sending),
    /// What a film has sent to this project.
    Letter(film::Reading),
    Bake(motion_tool::Bake),
    ConnectAi(ai::Setup),
    Update,
    /// A report to read, such as what an import had to leave out.
    Notes {
        title: String,
        lines: Vec<String>,
    },
}

/// What the buttons of a dialog decided.
pub enum Outcome {
    Stay,
    Close,
    Do(Box<dyn FnOnce(&mut App)>),
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut dialog) = app.dialog.take() else { return };
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(18);
    // An id each, or a dialog would start out with the size of the last one.
    let kind = std::mem::discriminant(&dialog);
    let id = Id::unique(("dialog", kind));
    // One level below menus. On the same one, a quick tap on a button raises
    // the dialog over the menu that it opens.
    let area = Modal::default_area(id).order(egui::Order::Middle);
    let modal = Modal::new(id).area(area).frame(frame).show(ctx, |ui| {
        ui.set_min_width(340.0);
        ui.spacing_mut().item_spacing.y = 8.0;
        match &mut dialog {
            Dialog::New(n) => new_project(ui, n),
            Dialog::Settings(s) => settings(ui, s, app),
            Dialog::Resize(s) => resizing::dialog(ui, s, app),
            Dialog::Export(e) => export_dialog(ui, e, app),
            Dialog::Unsaved(after) => unsaved(ui, after),
            Dialog::OpenScene(path) => film::open_scene_dialog(ui, path),
            Dialog::Recover(files) => recover(ui, files),
            Dialog::Shortcuts(e) => match shortcuts::show(ui, e, app) {
                true => Outcome::Close,
                false => Outcome::Stay,
            },
            Dialog::Presets(e) => match presets::show(ui, e, app) {
                true => Outcome::Close,
                false => Outcome::Stay,
            },
            Dialog::Repeat(r) => timing::repeat_dialog(ui, r, app),
            Dialog::Stretch(s) => timing::stretch_dialog(ui, s, app),
            Dialog::Speed(s) => film::speed_dialog(ui, s, app),
            Dialog::Tell(s) => film::tell_dialog(ui, s, app),
            Dialog::Letter(r) => film::letter_dialog(ui, r, app),
            Dialog::Bake(b) => motion_tool::bake_dialog(ui, b, app),
            Dialog::ConnectAi(s) => ai::setup_dialog(ui, s, app),
            Dialog::Update => update::dialog(ui, app),
            Dialog::Notes { title, lines } => notes(ui, title, lines),
        }
    });
    let outcome = match modal.inner {
        Outcome::Stay if modal.should_close() => Outcome::Close,
        o => o,
    };
    match outcome {
        Outcome::Stay => {
            // Something else may have opened a dialog in the meantime.
            if app.dialog.is_none() {
                app.dialog = Some(dialog);
            }
        }
        // What was set up there took some work.
        Outcome::Close if matches!(dialog, Dialog::Shortcuts(_) | Dialog::Presets(_)) => app.prefs.save(),
        Outcome::Close => {
            if let Dialog::Resize(s) = &dialog {
                s.stop();
            }
        }
        Outcome::Do(f) => f(app),
    }
}

pub fn buttons(ui: &mut Ui, ok: &str, enabled: bool) -> Option<bool> {
    ui.add_space(4.0);
    button_row(ui, |ui| {
        let enter = enabled && ui.input(|i| i.key_pressed(egui::Key::Enter)) && !ui.ctx().egui_wants_keyboard_input();
        let main = egui::Button::new(RichText::new(ok).color(egui::Color32::BLACK)).fill(theme::ACCENT);
        let ok = ui.add_enabled(enabled, main).clicked() || enter;
        let cancel = ui.button("Cancel").clicked();
        ok.then_some(true).or(cancel.then_some(false))
    })
}

/// Lays out buttons from the right.
pub fn button_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = egui::vec2(ui.min_rect().width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), add).inner
}

fn size_fields(ui: &mut Ui, n: &mut NewProject, new: bool) -> bool {
    let mut resize = false;
    if new {
        ui.horizontal_wrapped(|ui| {
            for (name, w, h) in resizing::SIZES {
                if ui.selectable_label((n.width, n.height) == (w, h), name).clicked() {
                    (n.width, n.height) = (w, h);
                }
            }
        });
    }
    egui::Grid::new("size").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Size");
        ui.horizontal(|ui| {
            if !new {
                ui.label(format!("{} × {} px", n.width, n.height));
                resize = ui.button("Resize…").clicked();
                return;
            }
            ui.add(egui::DragValue::new(&mut n.width).range(16..=Project::MAX_SIZE));
            ui.label("×");
            ui.add(egui::DragValue::new(&mut n.height).range(16..=Project::MAX_SIZE).suffix(" px"));
        });
        ui.end_row();
        ui.label("Frame rate");
        ui.horizontal(|ui| {
            ui.add(egui::DragValue::new(&mut n.fps).range(1.0..=120.0).max_decimals(3).suffix(" fps"));
            for f in [12.0, 24.0, 25.0, 30.0] {
                if ui.selectable_label(n.fps == f, f.to_string()).clicked() {
                    n.fps = f;
                }
            }
        });
        ui.end_row();
        ui.label("Paper");
        ui.horizontal(|ui| {
            let mut on = n.background.is_some();
            if ui.checkbox(&mut on, "").changed() {
                n.background = on.then_some([255; 3]);
            }
            match &mut n.background {
                Some(c) => {
                    ui.color_edit_button_srgb(c);
                }
                None => {
                    ui.weak("Transparent");
                }
            }
        });
        ui.end_row();
    });
    resize
}

fn new_project(ui: &mut Ui, n: &mut NewProject) -> Outcome {
    ui.heading("New project");
    size_fields(ui, n, true);
    match buttons(ui, "Create", true) {
        Some(true) => {
            let n = n.clone();
            Outcome::Do(Box::new(move |app| app.ask_then(After::New(n))))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

fn settings(ui: &mut Ui, s: &mut Settings, app: &App) -> Outcome {
    ui.heading("Project settings");
    ui.horizontal(|ui| {
        ui.label("Name");
        ui.add(egui::TextEdit::singleline(&mut s.name).desired_width(240.0));
    });
    let resize = size_fields(ui, &mut s.size, false);
    match buttons(ui, "Apply", true).or(resize.then_some(true)) {
        Some(true) => {
            let (name, n) = (s.name.trim().to_owned(), s.size.clone());
            let name = if name.is_empty() { app.project.name.clone() } else { name };
            let p = &app.project;
            let changed = (&name, n.fps, n.background) != (&p.name, p.fps, p.background);
            Outcome::Do(Box::new(move |app| {
                if changed {
                    app.edit("Project settings", |p, _| (p.name, p.fps, p.background) = (name, n.fps, n.background));
                }
                if resize {
                    app.open_resize();
                }
            }))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

fn export_dialog(ui: &mut Ui, e: &mut Export, app: &App) -> Outcome {
    ui.heading("Export");
    let movie = matches!(e.format, Format::Mp4 | Format::Mov);
    for (f, name, note) in [
        (Format::Png, "PNG sequence", "One picture per frame"),
        (Format::Mp4, "MP4 movie", "H.264, plays everywhere"),
        (Format::Mov, "QuickTime movie", "ProRes 4444, for editing and compositing"),
        (Format::Gif, "Animated GIF", "For previews"),
        (Format::Wav, "Sound", "Only the sound, as WAV"),
        (Format::Frame, "This frame", "A single PNG"),
    ] {
        ui.horizontal(|ui| {
            ui.radio_value(&mut e.format, f, name);
            ui.weak(note);
        });
    }
    ui.separator();
    if e.format != Format::Frame {
        ui.horizontal(|ui| {
            if app.film.on || !app.project.cuts.is_empty() {
                ui.radio_value(&mut e.what, What::Film, "The film as edited");
            }
            ui.radio_value(&mut e.what, What::Shot, format!("Only “{}”", app.shot().name));
            ui.radio_value(&mut e.what, What::Shots, format!("All {} shots", app.project.shots.len()));
        });
        if let (What::Film, Some(_)) = (e.what, app.cut().marks) {
            ui.weak("From in to out. Clear the marks for all of it.");
        }
        if e.what == What::Film && app.leaves_out_looks() {
            ui.label(match app.cut().looks {
                Looks::All => "Some clips are shown without their final look, and are exported like that.",
                _ => "The final look is turned off in the edit, so the film is exported without it.",
            });
        }
    }
    if matches!(e.format, Format::Png | Format::Frame) {
        ui.checkbox(&mut e.background, "Include the paper colour").on_hover_text("Off keeps the picture transparent");
    }
    if e.format == Format::Wav {
        // Groups belong to the film.
        if e.what == What::Film && !app.cut().groups.is_empty() {
            ui.horizontal(|ui| {
                ui.radio_value(&mut e.groups, false, "The mix");
                ui.radio_value(&mut e.groups, true, "The mix, and every group on its own")
                    .on_hover_text("Into a new folder. Groups are as they are before the effects of the master");
            });
        }
        ui.horizontal(|ui| {
            ui.radio_value(&mut e.bits, Bits::TwentyFour, "24 bit");
            ui.radio_value(&mut e.bits, Bits::Sixteen, "16 bit");
        });
    }
    if movie && !e.ffmpeg {
        ui.colored_label(theme::DANGER, "Movies need the free program ffmpeg, which was not found on this computer.");
        ui.hyperlink("https://ffmpeg.org/download.html");
    }
    match buttons(ui, "Export…", !movie || e.ffmpeg) {
        Some(true) => {
            let (format, what, background) = (e.format, e.what, e.background);
            let groups = e.groups && what == What::Film && !app.cut().groups.is_empty();
            let sound = (e.bits, groups);
            Outcome::Do(Box::new(move |app| start_export(app, format, what, background, sound)))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

/// `bits` and `groups` are for the sound only.
fn start_export(app: &mut App, format: Format, what: What, background: bool, (bits, groups): (Bits, bool)) {
    let base = app.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned());
    let base = base.unwrap_or_else(|| app.project.name.clone());
    let shot = app.shot().name.clone();
    let film = app.film.on;
    let name: String = match (what, format) {
        (_, Format::Frame) if film => base,
        (What::Shots, _) if format != Format::Frame => base,
        (What::Film, _) if format != Format::Frame => match app.project.cuts.len() {
            0 | 1 => base,
            _ => format!("{base} {}", app.cut().name),
        },
        _ => format!("{base} {shot}"),
    };
    let name: String = name.chars().map(|c| if "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let (kind, filter) = match format {
        Format::Png => (PickKind::Folder, None),
        Format::Mp4 => (PickKind::Save(format!("{name}.mp4")), Some(("MP4 movie", vec!["mp4"]))),
        Format::Mov => (PickKind::Save(format!("{name}.mov")), Some(("QuickTime movie", vec!["mov"]))),
        Format::Gif => (PickKind::Save(format!("{name}.gif")), Some(("GIF", vec!["gif"]))),
        Format::Wav if groups => (PickKind::Folder, None),
        Format::Wav => (PickKind::Save(format!("{name}.wav")), Some(("Wave file", vec!["wav"]))),
        Format::Frame => {
            let f = if film { app.film.frame } else { app.cursor.frame } + 1;
            (PickKind::Save(format!("{name} {f:04}.png")), Some(("PNG", vec!["png"])))
        }
    };
    app.commit_float();
    app.pick(Pick {
        title: match format {
            Format::Png => "Folder for the pictures".into(),
            Format::Wav if groups => "Folder for the sounds".into(),
            _ => "Export".into(),
        },
        kind,
        filters: filter.into_iter().collect(),
        then: Box::new(move |app, mut paths| {
            let mut path = paths.remove(0);
            let ext = match format {
                Format::Png => "",
                Format::Wav if groups => "",
                Format::Wav => "wav",
                Format::Mp4 => "mp4",
                Format::Mov => "mov",
                Format::Gif => "gif",
                Format::Frame => "png",
            };
            if !ext.is_empty() && crate::files::extension(&path) != ext {
                let mut p = path.into_os_string();
                p.push(format!(".{ext}"));
                path = p.into();
            }
            let (project, own) = (app.project.clone(), app.path.clone());
            let (s, frame) = (app.cursor.shot, app.cursor.frame);
            let range = match what {
                What::Film => Range::Film,
                What::Shots => Range::Project,
                What::Shot => Range::Shot(s),
            };
            let still = if film { Still::Film(app.film.frame) } else { Still::Shot(s, frame) };
            let of_film = if format == Format::Frame { film } else { range == Range::Film };
            let progress = Arc::new(Progress::default());
            let shown = (format != Format::Frame).then(|| progress.clone());
            app.files.task("Exporting".into(), shown, move || {
                let none = |()| Vec::new();
                let mut to = path.clone();
                let mut write = |project: &Project| match format {
                    Format::Wav if groups => {
                        let r = export::export_groups(project, range, &path, &name, bits, &progress);
                        r.map(|(folder, notes)| {
                            to = folder;
                            notes
                        })
                    }
                    Format::Wav => export::export_sound(project, range, &path, bits, &progress),
                    Format::Mp4 | Format::Mov => export::export_movie(project, range, &path, &progress),
                    Format::Png => {
                        export::export_sequence(project, range, background, &path, &name, &progress).map(none)
                    }
                    Format::Gif => export::export_gif(project, range, &path, &progress).map(none),
                    Format::Frame => export::export_frame(project, still, background, &path).map(none),
                };
                let r = match of_film {
                    // With the scenes that are linked, as they are now.
                    true => project.to_export(own.as_deref()).and_then(|(p, notes)| Ok([notes, write(&p)?].concat())),
                    false => write(&project),
                };
                Box::new(move |app| match r {
                    Ok(notes) => {
                        app.toast(format!("Exported to {}", to.display()));
                        if !notes.is_empty() {
                            app.dialog =
                                Some(Dialog::Notes { title: "Something is missing or old".into(), lines: notes });
                        }
                    }
                    Err(e) => app.error(e),
                })
            });
        }),
    });
}

fn unsaved(ui: &mut Ui, after: &After) -> Outcome {
    ui.heading("Save your changes?");
    ui.label("This project has changes that are not saved yet.");
    let mut out = Outcome::Stay;
    ui.add_space(4.0);
    button_row(ui, |ui| {
        let save = egui::Button::new(RichText::new("Save").color(egui::Color32::BLACK)).fill(theme::ACCENT);
        if ui.add(save).clicked() {
            let after = after.clone();
            out = Outcome::Do(Box::new(move |app| app.save(Some(after))));
        }
        if ui.button("Don't save").clicked() {
            let after = after.clone();
            out = Outcome::Do(Box::new(move |app| {
                app.saved = app.project.clone();
                app.files.forget_recovery();
                app.go_ahead(after);
            }));
        }
        if ui.button("Cancel").clicked() {
            out = Outcome::Close;
        }
    });
    out
}

fn recover(ui: &mut Ui, files: &[PathBuf]) -> Outcome {
    ui.heading("Recover unsaved work?");
    ui.label("Anima did not close normally last time. This was kept:");
    let mut out = Outcome::Stay;
    for f in files {
        ui.horizontal(|ui| {
            let when = f.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
            let ago = when.map_or("unknown time".into(), |d| match d.as_secs() / 60 {
                0 => "just now".to_owned(),
                m @ 1..60 => format!("{m} min ago"),
                m @ 60..2880 => format!("{} h ago", m / 60),
                m => format!("{} days ago", m / 1440),
            });
            ui.label(ago);
            if ui.button("Open").clicked() {
                let f = f.clone();
                out = Outcome::Do(Box::new(move |app| app.open_recovered(f)));
            }
            if ui.button("Delete").clicked() {
                let (f, rest) = (f.clone(), files.iter().filter(|o| *o != f).cloned().collect::<Vec<_>>());
                out = Outcome::Do(Box::new(move |app| {
                    crate::files::Recovery::delete(&f);
                    app.dialog = (!rest.is_empty()).then_some(Dialog::Recover(rest));
                }));
            }
        });
    }
    if ui.button("Not now").clicked() {
        out = Outcome::Close;
    }
    out
}

fn notes(ui: &mut Ui, title: &str, lines: &[String]) -> Outcome {
    ui.heading(title);
    ui.set_max_width(520.0);
    egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
        for l in lines {
            ui.label(l);
        }
    });
    let ok = egui::Button::new(RichText::new("OK").color(egui::Color32::BLACK)).fill(theme::ACCENT);
    if ui.add(ok).clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter)) {
        Outcome::Close
    } else {
        Outcome::Stay
    }
}

//! Modal dialogs.

use crate::app::App;
use crate::commands::TABLE;
use crate::files::{Pick, PickKind};
use crate::prefs::NewProject;
use crate::theme;
use anima_core::export::{self, Progress, Range};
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
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Png,
    Mp4,
    Mov,
    Gif,
    Frame,
}

pub struct Export {
    format: Format,
    whole_project: bool,
    background: bool,
    ffmpeg: bool,
}

impl Export {
    pub fn new(app: &App) -> Export {
        Export {
            format: Format::Png,
            whole_project: app.project.shots.len() > 1,
            background: true,
            ffmpeg: export::has_ffmpeg(),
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
    Export(Export),
    Unsaved(After),
    Recover(Vec<PathBuf>),
    Shortcuts,
    /// A report to read, such as what an import had to leave out.
    Notes {
        title: String,
        lines: Vec<String>,
    },
}

/// What the buttons of a dialog decided.
enum Outcome {
    Stay,
    Close,
    Do(Box<dyn FnOnce(&mut App)>),
}

pub fn show(app: &mut App, ctx: &egui::Context) {
    let Some(mut dialog) = app.dialog.take() else { return };
    let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(18);
    // An id each, or a dialog would start out with the size of the last one.
    let kind = std::mem::discriminant(&dialog);
    let modal = Modal::new(Id::unique(("dialog", kind))).frame(frame).show(ctx, |ui| {
        ui.set_min_width(340.0);
        ui.spacing_mut().item_spacing.y = 8.0;
        match &mut dialog {
            Dialog::New(n) => new_project(ui, n),
            Dialog::Settings(s) => settings(ui, s, app),
            Dialog::Export(e) => export_dialog(ui, e, app),
            Dialog::Unsaved(after) => unsaved(ui, after),
            Dialog::Recover(files) => recover(ui, files),
            Dialog::Shortcuts => shortcuts(ui),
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
        Outcome::Close => {}
        Outcome::Do(f) => f(app),
    }
}

fn buttons(ui: &mut Ui, ok: &str, enabled: bool) -> Option<bool> {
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
fn button_row<R>(ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> R {
    let size = egui::vec2(ui.min_rect().width(), ui.spacing().interact_size.y);
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), add).inner
}

fn size_fields(ui: &mut Ui, n: &mut NewProject, presets: bool) {
    if presets {
        ui.horizontal_wrapped(|ui| {
            for (name, w, h) in [
                ("HD", 1920, 1080),
                ("2K", 2048, 1080),
                ("4K UHD", 3840, 2160),
                ("HD 720", 1280, 720),
                ("Square", 1080, 1080),
                ("Vertical", 1080, 1920),
            ] {
                if ui.selectable_label((n.width, n.height) == (w, h), name).clicked() {
                    (n.width, n.height) = (w, h);
                }
            }
        });
    }
    egui::Grid::new("size").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Size");
        ui.horizontal(|ui| {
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
    size_fields(ui, &mut s.size, false);
    if (s.size.width, s.size.height) != (app.project.width, app.project.height) {
        ui.weak("Drawings keep their size and stay centred.");
    }
    match buttons(ui, "Apply", true) {
        Some(true) => {
            let (name, n) = (s.name.trim().to_owned(), s.size.clone());
            Outcome::Do(Box::new(move |app| {
                app.edit("Project settings", |p, _| {
                    if !name.is_empty() {
                        p.name = name;
                    }
                    p.fps = n.fps;
                    p.background = n.background;
                    App::resize_canvas(p, n.width, n.height);
                });
                app.selection = None;
                app.canvas.fit = true;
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
            ui.radio_value(&mut e.whole_project, false, "This shot");
            ui.radio_value(&mut e.whole_project, true, format!("All {} shots", app.project.shots.len()));
        });
    }
    if matches!(e.format, Format::Png | Format::Frame) {
        ui.checkbox(&mut e.background, "Include the paper colour").on_hover_text("Off keeps the picture transparent");
    }
    if movie && !e.ffmpeg {
        ui.colored_label(theme::DANGER, "Movies need the free program ffmpeg, which was not found on this computer.");
        ui.hyperlink("https://ffmpeg.org/download.html");
    }
    match buttons(ui, "Export…", !movie || e.ffmpeg) {
        Some(true) => {
            let (format, whole, background) = (e.format, e.whole_project, e.background);
            Outcome::Do(Box::new(move |app| start_export(app, format, whole, background)))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

fn start_export(app: &mut App, format: Format, whole: bool, background: bool) {
    let base = app.path.as_ref().and_then(|p| p.file_stem()).map(|s| s.to_string_lossy().into_owned());
    let base = base.unwrap_or_else(|| app.project.name.clone());
    let shot = app.shot().name.clone();
    let name: String = if whole && format != Format::Frame { base } else { format!("{base} {shot}") };
    let name: String = name.chars().map(|c| if "/\\:*?\"<>|".contains(c) { '-' } else { c }).collect();
    let (kind, filter) = match format {
        Format::Png => (PickKind::Folder, None),
        Format::Mp4 => (PickKind::Save(format!("{name}.mp4")), Some(("MP4 movie", vec!["mp4"]))),
        Format::Mov => (PickKind::Save(format!("{name}.mov")), Some(("QuickTime movie", vec!["mov"]))),
        Format::Gif => (PickKind::Save(format!("{name}.gif")), Some(("GIF", vec!["gif"]))),
        Format::Frame => {
            let f = app.cursor.frame + 1;
            (PickKind::Save(format!("{name} {f:04}.png")), Some(("PNG", vec!["png"])))
        }
    };
    app.commit_float();
    app.pick(Pick {
        title: if format == Format::Png { "Folder for the pictures".into() } else { "Export".into() },
        kind,
        filters: filter.into_iter().collect(),
        then: Box::new(move |app, mut paths| {
            let mut path = paths.remove(0);
            let ext = match format {
                Format::Png => "",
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
            let project = app.project.clone();
            let (s, frame) = (app.cursor.shot, app.cursor.frame);
            let range = if whole { Range::Project } else { Range::Shot(s) };
            let progress = Arc::new(Progress::default());
            let shown = (format != Format::Frame).then(|| progress.clone());
            app.files.task("Exporting".into(), shown, move || {
                let r = match format {
                    Format::Png => export::export_sequence(&project, range, background, &path, &name, &progress),
                    Format::Mp4 | Format::Mov => export::export_movie(&project, range, &path, &progress),
                    Format::Gif => export::export_gif(&project, range, &path, &progress),
                    Format::Frame => export::export_frame(&project, s, frame, background, &path),
                };
                Box::new(move |app| match r {
                    Ok(()) => app.toast(format!("Exported to {}", path.display())),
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

fn shortcuts(ui: &mut Ui) -> Outcome {
    ui.heading("Keyboard and mouse");
    ui.set_min_width(760.0);
    egui::ScrollArea::vertical().max_height(520.0).show(ui, |ui| {
        ui.columns(3, |cols| {
            for (i, (section, list)) in TABLE.iter().enumerate() {
                let ui = &mut cols[[0, 0, 1, 1, 2, 0, 2][i]];
                theme::title(ui, section);
                egui::Grid::new(*section).num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
                    for (cmd, label, keys) in *list {
                        if keys.is_empty() {
                            continue;
                        }
                        ui.label(RichText::new(cmd.shortcut(ui.ctx())).monospace().size(11.0).color(theme::ACCENT));
                        ui.label(RichText::new(*label).size(11.5));
                        ui.end_row();
                    }
                });
                ui.add_space(8.0);
            }
            let ui = &mut cols[2];
            theme::title(ui, "On the canvas");
            egui::Grid::new("mouse").num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
                for (key, what) in [
                    ("Right button", "Erase with the current brush"),
                    ("Shift + click", "Straight line from the last stroke"),
                    ("Alt", "Pick a colour"),
                    ("Wheel", "Zoom"),
                    ("Space + drag", "Pan"),
                    ("Ctrl + Space", "Zoom by dragging"),
                    ("R + drag", "Rotate the paper"),
                ] {
                    ui.label(RichText::new(key).monospace().size(11.0).color(theme::ACCENT));
                    ui.label(RichText::new(what).size(11.5));
                    ui.end_row();
                }
            });
            ui.add_space(8.0);
            theme::title(ui, "In the timeline");
            egui::Grid::new("timeline").num_columns(2).spacing([10.0, 3.0]).show(ui, |ui| {
                for (key, what) in [
                    ("Drag an edge", "Change how long a drawing is held"),
                    ("Alt + edge", "Move only the cut"),
                    ("Drag a drawing", "Reorder it, or move it to another layer"),
                    ("Alt + drag", "Copy it there"),
                    ("Ctrl + drag", "Move the whole layer in time"),
                    ("Shift + click", "Select several drawings"),
                    ("Ctrl + wheel", "Zoom the timeline"),
                ] {
                    ui.label(RichText::new(key).monospace().size(11.0).color(theme::ACCENT));
                    ui.label(RichText::new(what).size(11.5));
                    ui.end_row();
                }
            });
        });
    });
    if ui.button("Close").clicked() {
        Outcome::Close
    } else {
        Outcome::Stay
    }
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

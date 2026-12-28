//! The dialog that gives a project another picture size.

use crate::app::App;
use crate::dialogs::{self, Dialog, Outcome};
use crate::theme::{self, Icon};
use anima_core::export::Progress;
use anima_core::render;
use anima_core::resize::{Fit, Method, Resize};
use anima_core::Project;
use egui::{pos2, vec2, Color32, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, Ui};
use std::sync::atomic::Ordering;
use std::sync::Arc;

/// Common sizes of pictures.
pub const SIZES: [(&str, u32, u32); 6] = [
    ("HD 720", 1280, 720),
    ("HD", 1920, 1080),
    ("2K", 2048, 1080),
    ("4K UHD", 3840, 2160),
    ("Square", 1080, 1080),
    ("Vertical", 1080, 1920),
];

pub struct Sizes {
    new: Resize,
    /// Width and height change together.
    linked: bool,
    /// Drawings change with the frame.
    scales: bool,
    drawings: usize,
    /// What the project looks like now.
    picture: Option<TextureHandle>,
    running: Option<Arc<Progress>>,
}

impl Sizes {
    fn new(p: &Project) -> Sizes {
        Sizes {
            new: Resize { width: p.width, height: p.height, fit: Fit::Whole, method: Method::Sharp },
            linked: true,
            scales: true,
            drawings: Resize::drawings(p),
            picture: None,
            running: None,
        }
    }

    /// Nobody waits for it any more.
    pub fn stop(&self) {
        if let Some(p) = &self.running {
            p.cancel.store(true, Ordering::Relaxed);
        }
    }
}

impl App {
    pub fn open_resize(&mut self) {
        self.commit_float();
        self.dialog = Some(Dialog::Resize(Sizes::new(&self.project)));
        let (project, shot, frame) = (self.project.clone(), self.shot().clone(), self.cursor.frame);
        let ctx = self.files.ctx.clone();
        self.files.background(move || {
            let k = 480.0 / project.width.max(project.height) as f32;
            let size = [project.width, project.height].map(|v| ((v as f32 * k) as usize).max(1));
            let px = render::shot_thumbnail(&project, &shot, frame, size[0], size[1]);
            let px = px.iter().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect();
            let image = egui::ColorImage::new(size, px);
            let picture = ctx.load_texture("resize", image, egui::TextureOptions::LINEAR);
            Box::new(move |app| {
                if let Some(Dialog::Resize(s)) = &mut app.dialog {
                    s.picture = Some(picture);
                }
            })
        });
    }

    fn resize_project(&mut self, mut s: Sizes) {
        self.commit_float();
        if !s.scales {
            let (w, h) = (s.new.width, s.new.height);
            self.edit("Change the frame", |p, _| p.resize_canvas(w, h));
            return self.after_resize();
        }
        let (before, new, progress) = (self.project.clone(), s.new, Arc::new(Progress::default()));
        s.running = Some(progress.clone());
        self.dialog = Some(Dialog::Resize(s));
        self.files.background(move || {
            let result = new.run(&before, &progress);
            Box::new(move |app| {
                let waits = |s: &Sizes| s.running.as_ref().is_some_and(|p| Arc::ptr_eq(p, &progress));
                if matches!(&app.dialog, Some(Dialog::Resize(s)) if waits(s)) {
                    app.dialog = None;
                }
                let Ok((p, report)) = result else { return };
                if progress.cancel.load(Ordering::Relaxed) {
                    return;
                }
                if !Arc::ptr_eq(&before, &app.project) {
                    return app
                        .error("The project was changed in the meantime, so it kept its size. Please try again.");
                }
                app.edit("Resize project", |old, _| *old = p);
                app.after_resize();
                app.toast(format!("The project is {} × {} now", new.width, new.height));
                if !report.beyond.is_empty() {
                    let mut lines = vec![
                        "These layers reach further out than Anima can show while you draw. Nothing was cut off, and \
                         a camera that goes there films all of it in exports."
                            .to_owned(),
                    ];
                    lines.extend(report.beyond);
                    app.dialog = Some(Dialog::Notes { title: "Very large layers".into(), lines });
                }
            })
        });
    }

    fn after_resize(&mut self) {
        self.selection = None;
        self.canvas.fit = true;
    }
}

pub fn dialog(ui: &mut Ui, s: &mut Sizes, app: &App) -> Outcome {
    let p = &app.project;
    ui.heading("Resize project");
    ui.set_width(420.0);
    if let Some(progress) = &s.running {
        return running(ui, progress);
    }
    preview(ui, s, p);
    size(ui, s, p);
    ui.add_space(2.0);
    ui.separator();
    let changed = (s.new.width, s.new.height) != (p.width, p.height);
    ui.radio_value(&mut s.scales, true, "Scale the drawings with it");
    ui.indent("scales", |ui| {
        let k = s.new.factor(p);
        let what = "also what lies outside of the frame, camera moves, layer motion, guides and effects.";
        ui.weak(if changed {
            format!("Everything becomes {} of its size: {what}", percent(k))
        } else {
            format!("Everything grows or shrinks with the frame: {what}")
        });
        ui.add_enabled_ui(s.scales, |ui| scaling(ui, s, p));
    });
    ui.radio_value(&mut s.scales, false, "Only change the frame");
    ui.indent("frame", |ui| ui.weak("Drawings stay as large as they are, with more or less room around them."));
    let undo = "Undo brings the old size back.";
    ui.weak(match (s.scales && changed, s.drawings) {
        (true, 1) => format!("1 drawing will be scaled. {undo}"),
        (true, n) => format!("{n} drawings will be scaled. {undo}"),
        _ => undo.into(),
    });
    match dialogs::buttons(ui, "Resize", changed) {
        Some(true) => {
            let s = Sizes { picture: None, running: None, ..*s };
            Outcome::Do(Box::new(move |app| app.resize_project(s)))
        }
        Some(false) => Outcome::Close,
        None => Outcome::Stay,
    }
}

fn percent(k: f32) -> String {
    let k = (k * 1000.0).round() / 10.0;
    format!("{k} %")
}

fn running(ui: &mut Ui, progress: &Progress) -> Outcome {
    let (done, total) = (progress.done.load(Ordering::Relaxed), progress.total.load(Ordering::Relaxed));
    ui.label("Scaling the drawings");
    let bar = egui::ProgressBar::new(done as f32 / total.max(1) as f32);
    ui.add(bar.text(format!("{done} / {total}")));
    ui.ctx().request_repaint_after(std::time::Duration::from_millis(50));
    dialogs::button_row(ui, |ui| if ui.button("Cancel").clicked() { Outcome::Close } else { Outcome::Stay })
}

/// Width and height, together or not.
fn size(ui: &mut Ui, s: &mut Sizes, p: &Project) {
    let range = 16..=Project::MAX_SIZE;
    let bounded = |v: f32| (v.round() as u32).clamp(*range.start(), *range.end());
    egui::Grid::new("sizes").num_columns(2).spacing([16.0, 8.0]).show(ui, |ui| {
        ui.label("Now");
        ui.label(RichText::new(format!("{} × {} px", p.width, p.height)).color(theme::DIM));
        ui.end_row();
        ui.label("New size");
        ui.horizontal(|ui| {
            let (w, h) = (p.width as f32, p.height as f32);
            if ui.add(egui::DragValue::new(&mut s.new.width).range(range.clone())).changed() && s.linked {
                s.new.height = bounded(s.new.width as f32 * h / w);
            }
            ui.label("×");
            if ui.add(egui::DragValue::new(&mut s.new.height).range(range.clone())).changed() && s.linked {
                s.new.width = bounded(s.new.height as f32 * w / h);
            }
            ui.label("px");
            let tip = "Width and height keep their proportions";
            if theme::icon_button(ui, Icon::Link, 22.0, s.linked, tip).clicked() {
                s.linked = !s.linked;
                if s.linked {
                    s.new.height = bounded(s.new.width as f32 * h / w);
                }
            }
            let mut k = s.new.width as f32 / w * 100.0;
            let field = egui::DragValue::new(&mut k).range(1.0..=5000.0).speed(0.5).max_decimals(1).suffix(" %");
            if ui.add(field).on_hover_text("Of the size it has now").changed() {
                (s.new.width, s.new.height) = (bounded(w * k / 100.0), bounded(h * k / 100.0));
            }
        });
        ui.end_row();
        ui.label("");
        ui.horizontal(|ui| {
            for (name, w, h) in SIZES {
                if ui.selectable_label((s.new.width, s.new.height) == (w, h), name).clicked() {
                    (s.new.width, s.new.height) = (w, h);
                    // Within a pixel it is the same shape.
                    s.linked &= (w as f32 * p.height as f32 / p.width as f32 - h as f32).abs() < 1.0;
                }
            }
        });
        ui.end_row();
    });
}

/// How the drawings are scaled, as far as there is a choice.
fn scaling(ui: &mut Ui, s: &mut Sizes, p: &Project) {
    let (x, y) = (s.new.width as f32 / p.width as f32, s.new.height as f32 / p.height as f32);
    // Within a pixel or two it is the same shape.
    if (x - y).abs() * p.height.max(p.width) as f32 >= 2.0 {
        ui.horizontal(|ui| {
            ui.label("Other shape").on_hover_text("The new frame is wider or higher than the old one");
            ui.selectable_value(&mut s.new.fit, Fit::Whole, "Show all of it")
                .on_hover_text("With empty room on two sides");
            ui.selectable_value(&mut s.new.fit, Fit::Fill, "Fill the frame")
                .on_hover_text("Something goes out of the frame on two sides. It is not cut off");
        });
    }
    if s.new.factor(p) > 1.0 {
        ui.horizontal(|ui| {
            ui.label("Drawings get larger");
            for m in Method::ALL {
                ui.selectable_value(&mut s.new.method, m, m.label()).on_hover_text(m.about());
            }
        });
        ui.weak(format!("{}.", s.new.method.about()));
    }
}

/// The picture of now in the frame it is going to have.
fn preview(ui: &mut Ui, s: &Sizes, p: &Project) {
    let (area, _) = ui.allocate_exact_size(vec2(ui.available_width(), 170.0), Sense::hover());
    let painter = ui.painter().with_clip_rect(area);
    painter.rect_filled(area, 4.0, theme::SUNKEN);
    let (w, h) = (s.new.width as f32, s.new.height as f32);
    let old = (p.width as f32, p.height as f32);
    // Both are always shown at the same scale, so that one sees which is larger.
    let k = if s.scales { s.new.factor(p) } else { 1.0 };
    let pic = (old.0 * k, old.1 * k);
    let most = vec2(w.max(pic.0).max(old.0), h.max(pic.1).max(old.1));
    let zoom = ((area.width() - 24.0) / most.x).min((area.height() - 24.0) / most.y);
    let around = |(w, h): (f32, f32)| Rect::from_center_size(area.center(), vec2(w, h) * zoom);
    let (frame, pic) = (around((w, h)), around(pic));
    if let Some(c) = p.background {
        painter.rect_filled(frame, 0.0, Color32::from_rgb(c[0], c[1], c[2]));
    }
    if let Some(t) = &s.picture {
        // What is outside is still there, but not in the picture.
        painter.image(t.id(), pic, theme::uv(), Color32::from_white_alpha(70));
        painter.with_clip_rect(frame.intersect(area)).image(t.id(), pic, theme::uv(), Color32::WHITE);
    }
    painter.rect_stroke(frame, 0.0, Stroke::new(1.5, theme::ACCENT), StrokeKind::Outside);
    let changed = (s.new.width, s.new.height) != (p.width, p.height);
    if changed {
        let was = around(old);
        for (a, b) in [
            (was.left_top(), was.right_top()),
            (was.right_top(), was.right_bottom()),
            (was.right_bottom(), was.left_bottom()),
            (was.left_bottom(), was.left_top()),
        ] {
            painter.extend(egui::Shape::dashed_line(&[a, b], Stroke::new(1.0, Color32::from_gray(150)), 4.0, 4.0));
        }
    }
    let text = |at: egui::Pos2, align, t: &str, c| {
        let g = painter.layout_no_wrap(t.to_owned(), egui::FontId::proportional(11.0), c);
        let r = align_rect(align, at, g.size());
        painter.rect_filled(r.expand2(vec2(4.0, 2.0)), 3.0, Color32::from_black_alpha(170));
        painter.galley(r.min, g, c);
    };
    let corner = pos2(area.left() + 10.0, area.bottom() - 8.0);
    text(corner, egui::Align2::LEFT_BOTTOM, &format!("{} × {}", s.new.width, s.new.height), theme::ACCENT);
}

fn align_rect(align: egui::Align2, at: egui::Pos2, size: egui::Vec2) -> Rect {
    align.anchor_size(at, size)
}

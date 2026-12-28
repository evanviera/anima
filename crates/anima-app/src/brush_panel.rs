//! Everything that can be set about a brush.

use crate::app::{App, Tool};
use crate::library::OWN;
use crate::{held, theme};
use anima_core::brush::{
    Buildup, ColorDynamics, Control, DualBrush, Dynamic, MaskBlend, Pattern, Pose, Scatter, Shape, Texture, Tip,
};
use anima_core::{BlendMode, Brush};
use egui::Ui;
use std::sync::Arc;

fn grid(id: &str) -> egui::Grid {
    egui::Grid::new(id.to_owned()).num_columns(2).spacing([8.0, 5.0])
}

/// What a parameter follows. `id` is not shown.
fn dynamic(ui: &mut Ui, id: &str, d: &mut Dynamic, min_label: &str) {
    control(ui, id, d);
    if d.control != Control::Off && !min_label.is_empty() {
        percent(ui, min_label, &mut d.min, 1.0);
    }
    percent(ui, "   Jitter", &mut d.jitter, 1.0);
}

fn control(ui: &mut Ui, id: &str, d: &mut Dynamic) {
    ui.label("Control");
    egui::ComboBox::from_id_salt(id).width(104.0).selected_text(d.control.label()).show_ui(ui, |ui| {
        for c in Control::ALL {
            ui.selectable_value(&mut d.control, c, c.label());
        }
    });
    ui.end_row();
    if d.control == Control::Fade {
        ui.weak("   over");
        ui.add(egui::DragValue::new(&mut d.fade).range(1..=9999).suffix(" dabs"));
        ui.end_row();
    }
}

fn percent(ui: &mut Ui, label: &str, v: &mut f32, max: f32) {
    between(ui, label, v, 0.0, max);
}

fn between(ui: &mut Ui, label: &str, v: &mut f32, min: f32, max: f32) {
    ui.label(label);
    let mut shown = *v * 100.0;
    ui.spacing_mut().slider_width = 70.0;
    // Most of what is useful of a long range is at its beginning.
    let long = min >= 0.0 && max > 4.0;
    let s = egui::Slider::new(&mut shown, min * 100.0..=max * 100.0)
        .suffix("%")
        .max_decimals(0)
        .logarithmic(long)
        .smallest_positive(1.0);
    if ui.add(s).changed() {
        *v = shown / 100.0;
    }
    ui.end_row();
}

fn mask_blend(ui: &mut Ui, id: &str, mode: &mut MaskBlend) {
    ui.label("Mode");
    egui::ComboBox::from_id_salt(id).width(104.0).selected_text(mode.label()).show_ui(ui, |ui| {
        for m in MaskBlend::ALL {
            ui.selectable_value(mode, m, m.label());
        }
    });
    ui.end_row();
}

fn scatter(ui: &mut Ui, id: &str, scatter: &mut Option<Scatter>) {
    let mut on = scatter.is_some();
    if ui.checkbox(&mut on, "Scatter").changed() {
        *scatter = on.then_some(Scatter {
            amount: Dynamic::OFF.with_jitter(0.5),
            both_axes: true,
            count: 1,
            count_dynamics: Dynamic::OFF,
        });
    }
    let Some(s) = scatter else { return };
    grid(&format!("{id} scatter")).show(ui, |ui| {
        percent(ui, "Distance", &mut s.amount.jitter, 10.0);
        control(ui, "scatter distance", &mut s.amount);
        ui.label("Count");
        ui.add(egui::Slider::new(&mut s.count, 1..=16));
        ui.end_row();
        dynamic(ui, "scatter count", &mut s.count_dynamics, "   Least");
    });
    ui.checkbox(&mut s.both_axes, "Along the stroke, too");
}

/// Asks for one of the papers that the brushes in the library have.
fn pick_pattern(app: &App, ui: &mut Ui) -> Option<Arc<Pattern>> {
    let now = app.active_brush().texture.as_ref().map(|t| &t.pattern);
    let name = |p: &Pattern| if p.name.is_empty() { "Pattern".to_owned() } else { p.name.clone() };
    let mut picked = None;
    let title = now.map_or("Choose…".into(), |p| name(p));
    egui::ComboBox::from_id_salt("pattern").width(180.0).selected_text(title).truncate().show_ui(ui, |ui| {
        for p in app.library.patterns() {
            let is = now.is_some_and(|n| Arc::ptr_eq(n, &p) || (!n.id.is_empty() && n.id == p.id));
            if ui.selectable_label(is, name(&p)).clicked() {
                picked = Some(p);
            }
        }
    });
    picked
}

/// Asks for the tip of any brush in the library.
fn pick_tip(app: &App, ui: &mut Ui) -> Option<Shape> {
    let mut picked = None;
    ui.menu_button("Take the tip of…", |ui| {
        egui::ScrollArea::vertical().max_height(360.0).show(ui, |ui| {
            for g in &app.library.groups {
                ui.weak(&g.name);
                for b in &g.brushes {
                    if ui.button(&b.name).clicked() {
                        picked = Some(b.shape.clone());
                        ui.close();
                    }
                }
            }
        });
    });
    picked
}

fn texture(app: &mut App, ui: &mut Ui) {
    let mut on = app.active_brush().texture.is_some();
    let mut new = None;
    if ui.checkbox(&mut on, "Texture").changed() {
        match on {
            true => new = app.library.patterns().into_iter().next(),
            false => app.active_brush_mut().texture = None,
        }
    }
    if app.active_brush().texture.is_some() {
        new = pick_pattern(app, ui);
    }
    let b = app.active_brush_mut();
    if let Some(pattern) = new {
        match &mut b.texture {
            Some(t) => t.pattern = pattern,
            None => {
                b.texture = Some(Texture {
                    pattern,
                    scale: 1.0,
                    invert: false,
                    brightness: 0.0,
                    contrast: 0.0,
                    mode: MaskBlend::Subtract,
                    depth: 0.5,
                    depth_dynamics: Dynamic::OFF,
                    each_tip: false,
                })
            }
        }
    }
    let Some(t) = &mut b.texture else { return };
    grid("texture").show(ui, |ui| {
        mask_blend(ui, "texture mode", &mut t.mode);
        percent(ui, "Depth", &mut t.depth, 1.0);
        percent(ui, "Scale", &mut t.scale, 10.0);
        t.scale = t.scale.max(0.01);
        ui.label("Brightness");
        ui.add(egui::Slider::new(&mut t.brightness, -150.0..=150.0).max_decimals(0));
        ui.end_row();
        ui.label("Contrast");
        ui.add(egui::Slider::new(&mut t.contrast, -50.0..=100.0).max_decimals(0));
        ui.end_row();
    });
    ui.checkbox(&mut t.invert, "Invert");
    ui.checkbox(&mut t.each_tip, "For each mark of the tip")
        .on_hover_text("Off: the texture lies over the stroke as a whole");
    if t.each_tip {
        ui.weak("Depth follows");
        grid("texture depth").show(ui, |ui| dynamic(ui, "depth", &mut t.depth_dynamics, "   Least"));
    }
}

fn second_tip(app: &mut App, ui: &mut Ui) {
    let mut on = app.active_brush().dual.is_some();
    if ui.checkbox(&mut on, "Second tip").on_hover_text("Paint only comes through where both tips are").changed() {
        let b = app.active_brush_mut();
        let shape = Shape::round((b.shape.size * 0.5).max(1.0), 1.0, 0.8);
        b.dual = on.then_some(DualBrush { shape, scatter: None, mode: MaskBlend::Multiply, flip: false });
    }
    if app.active_brush().dual.is_none() {
        return;
    }
    let tip = pick_tip(app, ui);
    let Some(d) = &mut app.active_brush_mut().dual else { return };
    if let Some(shape) = tip {
        d.shape = Shape { size: d.shape.size, spacing: d.shape.spacing, ..shape };
    }
    grid("dual").show(ui, |ui| {
        mask_blend(ui, "second tip mode", &mut d.mode);
        ui.label("Size");
        ui.add(egui::DragValue::new(&mut d.shape.size).range(1.0..=5000.0).suffix(" px"));
        ui.end_row();
        percent(ui, "Spacing", &mut d.shape.spacing, 10.0);
        d.shape.spacing = d.shape.spacing.max(0.01);
    });
    ui.checkbox(&mut d.flip, "Flip at random");
    ui.push_id("second tip", |ui| scatter(ui, "dual", &mut d.scatter));
}

fn color(b: &mut Brush, ui: &mut Ui) {
    theme::title(ui, "Colour variation");
    let mut c = b.color.unwrap_or(ColorDynamics { per_tip: true, ..Default::default() });
    let before = c;
    grid("color").show(ui, |ui| {
        percent(ui, "Hue", &mut c.hue, 1.0);
        percent(ui, "Saturation", &mut c.saturation, 1.0);
        percent(ui, "Brightness", &mut c.brightness, 1.0);
        between(ui, "Purity", &mut c.purity, -1.0, 1.0);
    });
    ui.weak("To the background colour");
    grid("background").show(ui, |ui| dynamic(ui, "background", &mut c.fg_bg, ""));
    ui.checkbox(&mut c.per_tip, "Within a stroke")
        .on_hover_text("Every mark of the tip gets a colour of its own. Off: each stroke has one");
    if c != before {
        b.color = Some(c);
    }
}

fn pose(b: &mut Brush, ui: &mut Ui) {
    let mut on = b.pose.is_some();
    let r = ui.checkbox(&mut on, "Pose of the pen");
    if r.on_hover_text("For a mouse, which has none, and in place of what the pen says").changed() {
        b.pose = on.then(Pose::default);
    }
    let Some(p) = &mut b.pose else { return };
    grid("pose").show(ui, |ui| {
        percent(ui, "Pressure", &mut p.pressure, 1.0);
        between(ui, "Tilt sideways", &mut p.tilt.0, -1.0, 1.0);
        between(ui, "Tilt to you", &mut p.tilt.1, -1.0, 1.0);
        ui.label("Rotation");
        ui.drag_angle(&mut p.rotation);
        ui.end_row();
    });
    ui.weak("Instead of that of the pen");
    ui.horizontal_wrapped(|ui| {
        ui.checkbox(&mut p.override_pressure, "Pressure");
        let mut tilt = p.override_tilt.0 || p.override_tilt.1;
        if ui.checkbox(&mut tilt, "Tilt").changed() {
            p.override_tilt = (tilt, tilt);
        }
        ui.checkbox(&mut p.override_rotation, "Rotation");
    });
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let tool = app.tool;
    ui.horizontal(|ui| {
        let b = app.active_brush_mut();
        let field = egui::TextEdit::singleline(&mut b.name).desired_width(ui.available_width() - 106.0);
        ui.add(field);
        if ui.button("Save as preset").clicked() {
            let b = app.active_brush().clone();
            let b = app.library.save_preset(&b);
            if matches!(app.tool, Tool::Brush | Tool::Pencil | Tool::Line) {
                app.choose_brush(&b);
            }
            app.toast(format!("Saved “{}” under {OWN}", b.name));
        }
    });
    match tool {
        Tool::Pencil => drop(ui.weak("These are the settings of the pencil. It leaves out all that is soft.")),
        Tool::Eraser => drop(ui.weak("These are the settings of the eraser.")),
        Tool::Smudge => drop(ui.weak("These are the settings of the smudge tool.")),
        Tool::Push => drop(ui.weak("These are the settings of the push tool. Only the size and the flow count.")),
        _ => {}
    }
    let paints = !matches!(tool, Tool::Eraser | Tool::Smudge | Tool::Push);
    let b = app.active_brush_mut();
    ui.add_space(4.0);
    theme::title(ui, "Tip");
    grid("tip").show(ui, |ui| {
        ui.label("Size");
        let mut size = b.shape.size;
        ui.spacing_mut().slider_width = 70.0;
        let s = egui::Slider::new(&mut size, 1.0..=1000.0).logarithmic(true).suffix(" px").max_decimals(0);
        if ui.add(s).changed() {
            b.set_size(size);
        }
        ui.end_row();
        if let Tip::Round { hardness } = &mut b.shape.tip {
            percent(ui, "Hardness", hardness, 1.0);
        }
        percent(ui, "Roundness", &mut b.shape.roundness, 1.0);
        ui.label("Angle");
        ui.add(egui::DragValue::new(&mut b.shape.angle).range(-180.0..=180.0).suffix("°"));
        ui.end_row();
        percent(ui, "Spacing", &mut b.shape.spacing, 10.0);
        b.shape.spacing = b.shape.spacing.max(0.01);
        ui.label("Flip");
        ui.horizontal(|ui| {
            ui.checkbox(&mut b.shape.flip_x, "X");
            ui.checkbox(&mut b.shape.flip_y, "Y");
        });
        ui.end_row();
    });
    ui.add_space(6.0);
    theme::title(ui, "Paint");
    grid("paint").show(ui, |ui| {
        percent(ui, "Opacity", &mut b.opacity, 1.0);
        percent(ui, "Flow", &mut b.flow, 1.0);
        percent(ui, "Smoothing", &mut b.smoothing, 1.0);
        if paints {
            ui.label("Mixes as");
            egui::ComboBox::from_id_salt("blend").width(104.0).selected_text(b.blend.label()).show_ui(ui, |ui| {
                for (i, group) in BlendMode::GROUPS.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    for m in group.iter().filter(|m| **m != BlendMode::Erase) {
                        ui.selectable_value(&mut b.blend, *m, m.label());
                    }
                }
            });
            ui.end_row();
        }
    });
    let mut accumulate = b.buildup == Buildup::Accumulate;
    if ui.checkbox(&mut accumulate, "Build up within a stroke").changed() {
        b.buildup = if accumulate { Buildup::Accumulate } else { Buildup::Max };
    }
    ui.checkbox(&mut b.antialias, "Smooth edges").on_hover_text("Off gives hard pixel edges");
    if b.picture.is_some() {
        ui.checkbox(&mut b.own_colors, "Own colours").on_hover_text("Stamp the drawing as it is instead of tinting it");
    }
    ui.checkbox(&mut b.airbrush, "Keep spraying while resting");
    ui.checkbox(&mut b.wet_edges, "Wet edges");
    ui.checkbox(&mut b.noise, "Noise");
    if paints {
        ui.add_space(6.0);
        color(b, ui);
    }
    ui.add_space(6.0);
    theme::title(ui, "Draw and hold (all brushes)");
    held::settings(&mut app.prefs.hold, ui);
    let b = app.active_brush_mut();
    ui.add_space(6.0);
    theme::title(ui, "Size follows");
    grid("size").show(ui, |ui| dynamic(ui, "size", &mut b.dynamics.size, "   Smallest"));
    theme::title(ui, "Opacity follows");
    grid("opacity").show(ui, |ui| dynamic(ui, "opacity", &mut b.opacity_dynamics, "   Least"));
    theme::title(ui, "Flow follows");
    grid("flow").show(ui, |ui| dynamic(ui, "flow", &mut b.flow_dynamics, "   Least"));
    theme::title(ui, "Angle follows");
    grid("angle").show(ui, |ui| dynamic(ui, "angle", &mut b.dynamics.angle, ""));
    theme::title(ui, "Roundness follows");
    grid("roundness").show(ui, |ui| {
        dynamic(ui, "roundness", &mut b.dynamics.roundness, "   Flattest");
        ui.label("Flip at random");
        ui.horizontal(|ui| {
            ui.checkbox(&mut b.dynamics.flip_x, "X");
            ui.checkbox(&mut b.dynamics.flip_y, "Y");
        });
        ui.end_row();
    });
    ui.add_space(6.0);
    scatter(ui, "main", &mut b.scatter);
    ui.add_space(6.0);
    texture(app, ui);
    ui.add_space(6.0);
    second_tip(app, ui);
    ui.add_space(6.0);
    pose(app.active_brush_mut(), ui);
}

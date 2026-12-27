//! Menu bar, tool options, tool strip, colours and brushes.

use crate::app::{App, Form, Tool};
use crate::commands::{self, Cmd, Place, HELD, PAINT, TABLE};
use crate::dialogs::After;
use crate::library::{OWN, PREVIEW};
use crate::{camera, light_table, motion_tool, presets, rough, theme};
use anima_core::brush::{Buildup, Control, Dynamic, Scatter, Tip};
use anima_core::color::{hsv_to_rgb, to_u8};
use anima_core::{Brush, Mark, StrokeMode};
use egui::{pos2, vec2, Align2, Color32, FontId, Mesh, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2};
use std::sync::Arc;

pub fn menu_bar(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(6, 2));
    egui::Panel::top("menu").frame(frame).show(ui, |ui| {
        egui::MenuBar::new().ui(ui, |ui| {
            let now = if app.film.on { Place::Edit } else { Place::Draw };
            let fits = |c: Cmd| [now, Place::Both].contains(&c.place());
            for (section, list) in TABLE.iter().filter(|s| ![HELD, PAINT].contains(&s.0)) {
                if !list.iter().any(|c| fits(c.0)) {
                    continue;
                }
                ui.menu_button(*section, |ui| {
                    for (cmd, ..) in list.iter().filter(|c| fits(c.0)) {
                        // These two are in a menu of their own.
                        if matches!(cmd, Cmd::LayerPresets | Cmd::SavePreset) {
                            continue;
                        }
                        commands::item(app, ui, *cmd);
                        if *cmd == Cmd::Open {
                            recent_menu(app, ui);
                        }
                        if *cmd == Cmd::NewLayer {
                            ui.menu_button("New layer from a preset", |ui| presets::menu(app, ui));
                        }
                        let last = matches!(
                            cmd,
                            Cmd::SaveAs
                                | Cmd::Export
                                | Cmd::ImportBrushes
                                | Cmd::ProjectSettings
                                | Cmd::Repeat
                                | Cmd::CopyToLayer
                                | Cmd::ReplaceColors
                                | Cmd::InvertSelection
                                | Cmd::SwapSpare
                                | Cmd::Use(Tool::Hand)
                                | Cmd::RemoveDrawing
                                | Cmd::SetExposure
                                | Cmd::SelectDrawings
                                | Cmd::MarkAs(Mark::Fix)
                                | Cmd::SelectForward
                                | Cmd::LastFrame
                                | Cmd::PreviewAround
                                | Cmd::MovePegs
                                | Cmd::CarryColors
                                | Cmd::LockTiming
                                | Cmd::SplitLayer
                                | Cmd::ClipLayer
                                | Cmd::ClearMotionKeys
                                | Cmd::StillLayers
                                | Cmd::PasteMotion
                                | Cmd::ClearMotion
                                | Cmd::LayerLight
                                | Cmd::SplitShot
                                | Cmd::NextShot
                                | Cmd::ResetCamera
                                | Cmd::ResetRotation
                                | Cmd::LookThrough
                        );
                        if last {
                            ui.separator();
                        }
                    }
                    if *section == "View" && !app.film.on {
                        let changed = ui.checkbox(&mut app.prefs.pen_pressure, "Use pen pressure").changed();
                        if changed {
                            ui.close();
                        }
                    }
                });
            }
            modes(app, ui);
        });
    });
}

/// The switch between drawing and editing.
fn modes(app: &mut App, ui: &mut Ui) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 0.0);
        for (name, on, tip) in
            [("Edit", true, "Cut the film together from the shots"), ("Draw", false, "Draw and animate the shots")]
        {
            let (r, b) = ui.allocate_exact_size(vec2(64.0, 22.0), Sense::click());
            let is = app.film.on == on;
            let fill = match (is, b.hovered()) {
                (true, _) => theme::ACCENT,
                (_, true) => theme::HOVER,
                _ => theme::RAISED,
            };
            let corner = |on: bool| if on { 5 } else { 0 };
            let (west, east) = (corner(!on), corner(on));
            let round = egui::CornerRadius { nw: west, sw: west, ne: east, se: east };
            ui.painter().rect_filled(r, round, fill);
            let color = if is { Color32::BLACK } else { theme::TEXT };
            ui.painter().text(r.center(), Align2::CENTER_CENTER, name, FontId::proportional(12.5), color);
            if b.on_hover_text(Cmd::EditMode.explain(tip, ui.ctx())).clicked() {
                app.set_editing(on);
            }
        }
        if let Some(news) = app.updates.news() {
            ui.add_space(gap + 6.0);
            if ui.button(egui::RichText::new(news).color(theme::ACCENT)).clicked() {
                app.show_updates();
            }
        }
    });
}

fn recent_menu(app: &mut App, ui: &mut Ui) {
    if app.prefs.recent.is_empty() {
        return;
    }
    ui.menu_button("Open recent", |ui| {
        for path in app.prefs.recent.clone() {
            let name = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            if ui.button(name).on_hover_text(path.display().to_string()).clicked() {
                ui.close();
                app.ask_then(After::Open(vec![path]));
            }
        }
    });
}

pub fn tool_strip(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(5, 6));
    let (columns, size) = tool_sizes(ui.available_height() - 12.0);
    let width = 10.0 + columns as f32 * (size + 3.0) - 3.0;
    egui::Panel::left("tools").resizable(false).exact_size(width).frame(frame).show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(3.0);
        for tools in Tool::ALL.chunks(columns) {
            ui.horizontal(|ui| {
                ui.set_height(size);
                for (tool, icon) in tools {
                    commands::icon(app, ui, Cmd::Use(*tool), *icon, size);
                }
            });
            if columns == 1 && matches!(tools[0].0, Tool::Picker | Tool::Lasso) {
                ui.add_space(5.0);
            }
        }
        ui.add_space(8.0);
        swatches(app, ui, size);
    });
}

/// In how many columns the tools have room in this height, and how large.
fn tool_sizes(height: f32) -> (usize, f32) {
    let size = |columns| {
        let rows = Tool::ALL.len().div_ceil(columns) + 1;
        ((height - 18.0) / rows as f32 - 3.0).floor().clamp(18.0, 32.0)
    };
    if size(1) >= 24.0 {
        (1, size(1))
    } else {
        (2, size(2))
    }
}

/// Foreground over background, click to swap.
fn swatches(app: &mut App, ui: &mut Ui, size: f32) {
    let (rect, r) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    let k = size * 0.66;
    let p = ui.painter();
    for (at, c) in [(rect.max - Vec2::splat(k), app.prefs.bg), (rect.min, app.prefs.fg)] {
        let r = Rect::from_min_size(at, Vec2::splat(k));
        p.rect(r, 3.0, rgb(c), Stroke::new(1.0, Color32::from_gray(90)), StrokeKind::Inside);
    }
    let tip = Cmd::SwapColors.tip(ui.ctx());
    if r.on_hover_text(tip).clicked() {
        app.run(Cmd::SwapColors, ui.ctx());
    }
}

fn rgb(c: [f32; 3]) -> Color32 {
    let c = c.map(to_u8);
    Color32::from_rgb(c[0], c[1], c[2])
}

// ---- Options bar ----------------------------------------------------------------

/// A labelled slider that fits into a bar. `scale` converts to shown units.
fn bar_slider(
    ui: &mut Ui,
    label: &str,
    v: &mut f32,
    range: std::ops::RangeInclusive<f32>,
    log: bool,
    unit: &str,
) -> bool {
    ui.label(egui::RichText::new(label).color(theme::DIM));
    let percent = unit == "%";
    let k = if percent { 100.0 } else { 1.0 };
    let mut shown = *v * k;
    let range = range.start() * k..=range.end() * k;
    let decimals = if percent || shown >= 10.0 { 0 } else { 1 };
    let s = egui::Slider::new(&mut shown, range).logarithmic(log).suffix(unit).max_decimals(decimals);
    let changed = ui.add(s).changed();
    if changed {
        *v = shown / k;
    }
    ui.add_space(6.0);
    changed
}

pub fn options_bar(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 4));
    egui::Panel::top("options").exact_size(32.0).frame(frame).show(ui, |ui| {
        ui.horizontal_centered(|ui| {
            // Shorter where the window is narrow.
            ui.spacing_mut().slider_width = ((ui.available_width() - 715.0) / 4.0).clamp(30.0, 90.0);
            match app.tool {
                Tool::Brush | Tool::Eraser | Tool::Smudge | Tool::Line => brush_options(app, ui),
                Tool::Shape => shape_options(app, ui),
                Tool::Pegs => light_table::pegs_options(app, ui),
                Tool::Camera => camera::options(app, ui),
                Tool::Motion => motion_tool::options(app, ui),
                Tool::Fill => fill_options(app, ui),
                Tool::Transform => transform_options(app, ui),
                Tool::Rect | Tool::Lasso => {
                    for c in [Cmd::SelectAll, Cmd::Deselect, Cmd::InvertSelection] {
                        if ui.add_enabled(app.can(c), egui::Button::new(c.label())).clicked() {
                            app.run(c, ui.ctx());
                        }
                    }
                    ui.add_space(8.0);
                    let key = Cmd::Use(Tool::Transform).key_or_name(ui.ctx());
                    ui.weak(format!("Shift adds, Alt subtracts. {key} moves what is selected."));
                }
                Tool::Picker => {
                    ui.weak("Click to pick a colour from the picture. Hold Alt to do this from any painting tool.");
                }
                Tool::Hand => {
                    let all = [(Cmd::Pan, "pan"), (Cmd::Zoom, "zoom"), (Cmd::Rotate, "rotate")];
                    let all = all.map(|(c, what)| (c.shortcut(ui.ctx()), what));
                    let held: Vec<_> =
                        all.iter().filter(|a| !a.0.is_empty()).map(|(k, w)| format!("{k} to {w}")).collect();
                    ui.weak(match held.is_empty() {
                        true => "Drag to pan.".to_owned(),
                        false => format!("Drag to pan. With any tool: hold {}.", held.join(", ")),
                    });
                }
            }
        });
    });
}

fn brush_options(app: &mut App, ui: &mut Ui) {
    let name = match app.tool {
        Tool::Eraser => "Eraser".to_owned(),
        Tool::Smudge => "Smudge".to_owned(),
        _ => app.brush.name.clone(),
    };
    ui.allocate_ui_with_layout(egui::vec2(104.0, 20.0), egui::Layout::left_to_right(egui::Align::Center), |ui| {
        ui.set_min_width(104.0);
        ui.add(egui::Label::new(egui::RichText::new(name).strong()).truncate());
    });
    let (tool, colouring) = (app.tool, app.layer().coloring.is_some());
    let b = app.active_brush_mut();
    let mut size = b.shape.size;
    if bar_slider(ui, "Size", &mut size, 1.0..=1000.0, true, " px") {
        b.set_size(size);
    }
    if tool == Tool::Smudge {
        bar_slider(ui, "Strength", &mut b.flow, 0.05..=1.0, false, "%");
        bar_slider(ui, "Smoothing", &mut b.smoothing, 0.0..=1.0, false, "%");
        return;
    }
    if colouring {
        return colouring_options(app, ui);
    }
    bar_slider(ui, "Opacity", &mut b.opacity, 0.01..=1.0, false, "%");
    bar_slider(ui, "Flow", &mut b.flow, 0.01..=1.0, false, "%");
    bar_slider(ui, "Smoothing", &mut b.smoothing, 0.0..=1.0, false, "%");
    if tool != Tool::Eraser {
        return mode_menu(app, ui);
    }
    let on = app.prefs.rough.erase;
    let text = if on { "Only rough lines" } else { "Rough lines" };
    let text = egui::RichText::new(text).color(if on { theme::ACCENT } else { theme::TEXT });
    let config =
        egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    egui::containers::menu::MenuButton::new(text).config(config).ui(ui, |ui| rough::menu(app, ui));
}

fn mode_menu(app: &mut App, ui: &mut Ui) {
    ui.label(egui::RichText::new("Mode").color(theme::DIM));
    egui::ComboBox::from_id_salt("mode").width(84.0).selected_text(app.mode.label()).show_ui(ui, |ui| {
        for m in StrokeMode::ALL {
            let what = match m {
                StrokeMode::Color => "Paint normally",
                StrokeMode::Behind => "Paint under what is already on the layer",
                StrokeMode::Erase => "Remove paint",
                StrokeMode::Recolor => "Change the colour of existing paint",
                StrokeMode::Shade => "Darken existing paint",
                StrokeMode::Light => "Lighten existing paint",
                StrokeMode::Smudge => "Drag existing paint along, with the shape of this brush",
            };
            let tip = Cmd::Mode(m).explain(what, ui.ctx());
            ui.selectable_value(&mut app.mode, m, m.label()).on_hover_text(tip);
        }
    });
}

fn shape_options(app: &mut App, ui: &mut Ui) {
    for (form, name) in [(Form::Free, "Freehand"), (Form::Rect, "Rectangle"), (Form::Ellipse, "Ellipse")] {
        ui.selectable_value(&mut app.shape.0, form, name);
    }
    ui.add_space(6.0);
    for (filled, name) in [(true, "Filled"), (false, "Outline")] {
        ui.selectable_value(&mut app.shape.1, filled, name);
    }
    ui.add_space(6.0);
    if !app.shape.1 {
        let mut size = app.brush.shape.size;
        if bar_slider(ui, "Size", &mut size, 1.0..=1000.0, true, " px") {
            app.brush.set_size(size);
        }
    }
    mode_menu(app, ui);
    ui.add_space(6.0);
    ui.weak(match app.shape.0 {
        Form::Free => "Draw around an area. The right button cuts it out.",
        _ => "Shift keeps it even, Alt draws from the middle. The right button cuts it out.",
    });
}

/// How the current colour layer finds its areas.
fn colouring_options(app: &mut App, ui: &mut Ui) {
    let (layer, l) = (app.cursor.layer, app.layer());
    let (id, Some(old)) = (l.id, l.coloring.clone()) else { return };
    let mut c = old.clone();
    ui.label(egui::RichText::new("Close gaps").color(theme::DIM));
    ui.add(egui::DragValue::new(&mut c.gaps).range(0..=60).suffix(" px"))
        .on_hover_text("Do not leak through openings in the lines up to this wide");
    ui.add_space(6.0);
    bar_slider(ui, "Lines from", &mut c.threshold, 0.02..=1.0, false, "%");
    if c != old {
        app.edit_keyed("Colouring", 0xC0_0000_0000 + id, |p, at| {
            p.shot_mut(at.shot).layer_mut(layer).coloring = Some(c);
        });
    }
    if ui.button("Carry to the next drawings").on_hover_text(Cmd::CarryColors.label()).clicked() {
        app.run(Cmd::CarryColors, ui.ctx());
    }
    ui.weak("Dab a colour on each area; the right button takes it away. White is a colour, too.");
}

fn fill_options(app: &mut App, ui: &mut Ui) {
    let f = &mut app.prefs.fill;
    bar_slider(ui, "Tolerance", &mut f.tolerance, 0.0..=1.0, false, "%");
    ui.label(egui::RichText::new("Expand").color(theme::DIM));
    ui.add(egui::DragValue::new(&mut f.expand).range(0..=40).suffix(" px")).on_hover_text("Grow under the line");
    ui.add_space(6.0);
    ui.label(egui::RichText::new("Close gaps").color(theme::DIM));
    ui.add(egui::DragValue::new(&mut f.close_gaps).range(0..=60).suffix(" px"))
        .on_hover_text("Do not leak through openings in the line up to this wide");
    ui.add_space(6.0);
    ui.checkbox(&mut f.contiguous, "Connected area only");
    ui.checkbox(&mut f.all_layers, "Look at all layers")
        .on_hover_text("Stop at lines on other layers, too, so colour can go on a layer of its own");
    ui.checkbox(&mut f.behind, "Behind").on_hover_text("Fill under what is already on the layer");
}

fn transform_options(app: &mut App, ui: &mut Ui) {
    if let Some((mut w, mut h, mut deg)) = app.float_numbers() {
        let before = (w, h, deg);
        for (label, v, unit) in [("W", &mut w, "%"), ("H", &mut h, "%"), ("Angle", &mut deg, "°")] {
            ui.label(egui::RichText::new(label).color(theme::DIM));
            ui.add(egui::DragValue::new(v).speed(0.5).suffix(unit).max_decimals(1));
        }
        if (w, h, deg) != before {
            app.set_float_numbers((w, h, deg));
        }
        ui.add_space(4.0);
        if ui.button("Flip H").clicked() {
            app.flip_float(true);
        }
        if ui.button("Flip V").clicked() {
            app.flip_float(false);
        }
    }
    let reach = app.transform_reach();
    ui.label(reach);
    let all = if app.several() { "Every drawing of these layers" } else { "Every drawing of the layer" };
    ui.checkbox(&mut app.transform_all, all);
    ui.add_space(6.0);
    let on = app.canvas.touched();
    let apply = egui::Button::new("Apply").fill(if on { theme::ACCENT_DIM } else { theme::RAISED });
    if ui.add_enabled(on, apply).on_hover_text("Enter").clicked() {
        app.commit_float();
    }
    if ui.add_enabled(on, egui::Button::new("Cancel")).on_hover_text("Esc").clicked() {
        app.cancel_float();
    }
    ui.weak("Shift keeps proportions, Alt scales from the middle. Selected drawings are changed together.");
}

// ---- Colour and brushes ----------------------------------------------------------

pub fn side_panel(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 8));
    egui::Panel::right("side").resizable(true).default_size(246.0).size_range(200.0..=420.0).frame(frame).show(
        ui,
        |ui| {
            color_picker(app, ui);
            ui.add_space(6.0);
            let id = egui::Id::unique("brush-tab");
            let mut settings = ui.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut settings, false, "Brushes");
                ui.selectable_value(&mut settings, true, "Brush settings");
            });
            ui.data_mut(|d| d.insert_temp(id, settings));
            ui.separator();
            if settings {
                egui::ScrollArea::vertical().id_salt("settings").auto_shrink([false, false]).show(ui, |ui| {
                    brush_settings(app, ui);
                });
            } else {
                brush_list(app, ui);
            }
        },
    );
}

fn color_picker(app: &mut App, ui: &mut Ui) {
    let w = ui.available_width();
    let height = (w * 0.62).clamp(110.0, 190.0);
    let (all, _) = ui.allocate_exact_size(vec2(w, height), Sense::hover());
    let square = Rect::from_min_max(all.min, pos2(all.right() - 26.0, all.bottom()));
    let bar = Rect::from_min_max(pos2(all.right() - 18.0, all.top()), all.max);
    let [h, s, v] = app.hsv;
    let mut hsv = app.hsv;

    let r = ui.interact(square, ui.scope_id().with("sv"), Sense::click_and_drag());
    if let Some(p) = r.interact_pointer_pos() {
        hsv[1] = ((p.x - square.left()) / square.width()).clamp(0.0, 1.0);
        hsv[2] = (1.0 - (p.y - square.top()) / square.height()).clamp(0.0, 1.0);
    }
    let r = ui.interact(bar, ui.scope_id().with("hue"), Sense::click_and_drag());
    if let Some(p) = r.interact_pointer_pos() {
        hsv[0] = ((p.y - bar.top()) / bar.height()).clamp(0.0, 0.9999);
    }
    if hsv != app.hsv {
        app.hsv = hsv;
        app.prefs.fg = hsv_to_rgb(hsv);
    }

    let p = ui.painter();
    const N: usize = 24;
    let mut mesh = Mesh::default();
    for y in 0..=N {
        for x in 0..=N {
            let (a, b) = (x as f32 / N as f32, y as f32 / N as f32);
            let at = square.min + square.size() * vec2(a, b);
            mesh.colored_vertex(at, rgb(hsv_to_rgb([h, a, 1.0 - b])));
        }
    }
    let quad = |mesh: &mut Mesh, i: usize, row: usize| {
        let i = i as u32;
        let row = row as u32;
        mesh.add_triangle(i, i + 1, i + row);
        mesh.add_triangle(i + 1, i + row, i + row + 1);
    };
    for y in 0..N {
        (0..N).for_each(|x| quad(&mut mesh, y * (N + 1) + x, N + 1));
    }
    p.add(Shape::mesh(mesh));
    let mut mesh = Mesh::default();
    for i in 0..=36 {
        let t = i as f32 / 36.0;
        let y = bar.top() + bar.height() * t;
        let c = rgb(hsv_to_rgb([t.min(0.9999), 1.0, 1.0]));
        mesh.colored_vertex(pos2(bar.left(), y), c);
        mesh.colored_vertex(pos2(bar.right(), y), c);
    }
    (0..36).for_each(|i| quad(&mut mesh, i * 2, 2));
    p.add(Shape::mesh(mesh));

    let at = square.min + square.size() * vec2(s, 1.0 - v);
    p.circle(at, 6.0, rgb(app.prefs.fg), Stroke::new(2.5, Color32::from_black_alpha(140)));
    p.circle_stroke(at, 6.0, Stroke::new(1.5, Color32::WHITE));
    let y = bar.top() + bar.height() * h;
    let mark = Rect::from_center_size(pos2(bar.center().x, y), vec2(bar.width() + 4.0, 5.0));
    p.rect_stroke(mark, 2.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);

    ui.horizontal(|ui| {
        swatches(app, ui, 26.0);
        // While typing, keep what was typed.
        let id = ui.scope_id().with("hex");
        let c = app.prefs.fg.map(to_u8);
        let now = format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2]);
        let mut text = ui.data(|d| d.get_temp::<String>(id)).unwrap_or(now);
        let field = egui::TextEdit::singleline(&mut text).desired_width(62.0).font(egui::TextStyle::Monospace);
        let r = ui.add(field).on_hover_text("Hex colour");
        if r.has_focus() {
            ui.data_mut(|d| d.insert_temp(id, text.clone()));
        } else {
            ui.data_mut(|d| d.remove::<String>(id));
        }
        if r.lost_focus() {
            if let Some(c) = parse_hex(&text) {
                app.set_color(c.map(|c| c as f32 / 255.0));
            }
        }
        for (i, name) in ["R", "G", "B"].into_iter().enumerate() {
            let mut c = app.prefs.fg.map(to_u8);
            if ui.add(egui::DragValue::new(&mut c[i]).speed(0.7)).on_hover_text(name).changed() {
                app.set_color(c.map(|c| c as f32 / 255.0));
            }
        }
    });
    if !app.prefs.palette.is_empty() {
        let n = ((w + 3.0) / 19.0).floor().max(1.0) as usize;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            for c in app.prefs.palette.clone().into_iter().take(n) {
                let (r, resp) = ui.allocate_exact_size(Vec2::splat(16.0), Sense::click());
                let edge = if resp.hovered() { Color32::WHITE } else { theme::RAISED };
                let fill = Color32::from_rgb(c[0], c[1], c[2]);
                ui.painter().rect(r, 3.0, fill, Stroke::new(1.0, edge), StrokeKind::Inside);
                if resp.on_hover_text("Recent colour").clicked() {
                    app.set_color(c.map(|c| c as f32 / 255.0));
                }
            }
        });
    }
}

fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let s = s.trim().trim_start_matches('#');
    let full: String = if s.len() == 3 { s.chars().flat_map(|c| [c, c]).collect() } else { s.to_owned() };
    if full.len() != 6 || !full.is_ascii() {
        return None;
    }
    let v = u32::from_str_radix(&full, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn brush_list(app: &mut App, ui: &mut Ui) {
    let size = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
    // From the right, so that the field takes what the buttons leave.
    ui.allocate_ui_with_layout(size, egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if ui.button("Import").on_hover_text("Import Photoshop brushes (.abr)").clicked() {
            app.pick_brushes();
        }
        if ui.button("From art").on_hover_text(Cmd::BrushFromDrawing.tip(ui.ctx())).clicked() {
            app.run(Cmd::BrushFromDrawing, ui.ctx());
        }
        let field = egui::TextEdit::singleline(&mut app.library.search).hint_text("Search brushes");
        ui.add(field.desired_width(ui.available_width()));
    });
    let search = app.library.search.trim().to_lowercase();
    egui::ScrollArea::vertical().id_salt("brushes").auto_shrink([false, false]).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        let open = app.library.open_group.take();
        for g in 0..app.library.groups.len() {
            let Some(group) = app.library.groups.get(g) else { break };
            let (name, imported) = (group.name.clone(), group.imported);
            let list: Vec<Arc<Brush>> = group
                .brushes
                .iter()
                .filter(|b| search.is_empty() || b.name.to_lowercase().contains(&search))
                .cloned()
                .collect();
            if list.is_empty() {
                continue;
            }
            let title = egui::RichText::new(format!("{name}  ({})", list.len())).size(11.5).color(theme::DIM);
            let mut header = egui::CollapsingHeader::new(title).id_salt(("group", &name)).default_open(!imported);
            if open.as_ref() == Some(&name) || !search.is_empty() {
                header = header.open(Some(true));
            }
            let r = header.show_unindented(ui, |ui| {
                let h = PREVIEW.1 as f32;
                for b in &list {
                    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover());
                    if ui.is_rect_visible(rect) {
                        brush_row(app, ui, rect, b);
                    }
                }
            });
            if open.as_ref() == Some(&name) {
                r.header_response.scroll_to_me(Some(egui::Align::TOP));
            }
            if imported {
                r.header_response.context_menu(|ui| {
                    if ui.button("Remove this set").clicked() {
                        app.library.remove_group(&name);
                        ui.close();
                    }
                });
            }
        }
    });
}

fn brush_row(app: &mut App, ui: &mut Ui, rect: Rect, b: &Arc<Brush>) {
    let r = ui.interact(rect, ui.scope_id().with(Arc::as_ptr(b)), Sense::click());
    let on = app.library.current.as_ref().is_some_and(|c| Arc::ptr_eq(c, b));
    let p = ui.painter();
    if on {
        p.rect_filled(rect, 4.0, theme::ACCENT_DIM);
    } else if r.hovered() {
        p.rect_filled(rect, 4.0, theme::RAISED);
    }
    if let Some(t) = app.library.preview(b) {
        let w = rect.width().min(PREVIEW.0 as f32);
        let at =
            Rect::from_center_size(rect.center() + vec2(0.0, 6.0), vec2(w, w * PREVIEW.1 as f32 / PREVIEW.0 as f32));
        let p = p.with_clip_rect(rect.intersect(p.clip_rect()));
        p.image(t, at, theme::uv(), theme::TEXT.gamma_multiply(if on { 1.0 } else { 0.8 }));
    }
    let clip = p.with_clip_rect(rect.shrink2(vec2(6.0, 0.0)).intersect(p.clip_rect()));
    let color = if on { Color32::WHITE } else { theme::DIM };
    clip.text(rect.min + vec2(7.0, 3.0), Align2::LEFT_TOP, &b.name, FontId::proportional(10.5), color);
    let size = format!("{:.0}", b.shape.size);
    p.text(rect.right_top() + vec2(-6.0, 3.0), Align2::RIGHT_TOP, size, FontId::proportional(10.0), theme::DIM);
    if r.clicked() {
        app.brush = Brush::clone(b);
        app.library.current = Some(b.clone());
        if !matches!(app.tool, Tool::Brush | Tool::Line) {
            app.run(Cmd::Use(Tool::Brush), ui.ctx());
        }
    }
    r.context_menu(|ui| {
        if ui.button("Use as eraser").clicked() {
            app.eraser = Brush::clone(b);
            ui.close();
        }
        if b.group == OWN && ui.button("Delete preset").clicked() {
            app.library.remove_preset(b);
            ui.close();
        }
    });
}

fn dynamic(ui: &mut Ui, label: &str, d: &mut Dynamic, min_label: &str) {
    ui.label(label);
    egui::ComboBox::from_id_salt(label).width(104.0).selected_text(d.control.label()).show_ui(ui, |ui| {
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
    if d.control != Control::Off && !min_label.is_empty() {
        percent(ui, min_label, &mut d.min, 1.0);
    }
    percent(ui, "   Jitter", &mut d.jitter, 1.0);
}

fn percent(ui: &mut Ui, label: &str, v: &mut f32, max: f32) {
    ui.label(label);
    let mut shown = *v * 100.0;
    ui.spacing_mut().slider_width = 70.0;
    if ui.add(egui::Slider::new(&mut shown, 0.0..=max * 100.0).suffix("%").max_decimals(0)).changed() {
        *v = shown / 100.0;
    }
    ui.end_row();
}

fn brush_settings(app: &mut App, ui: &mut Ui) {
    let grid = |id: &str| egui::Grid::new(id.to_owned()).num_columns(2).spacing([8.0, 5.0]);
    let tool = app.tool;
    ui.horizontal(|ui| {
        let b = app.active_brush_mut();
        let field = egui::TextEdit::singleline(&mut b.name).desired_width(ui.available_width() - 106.0);
        ui.add(field);
        if ui.button("Save as preset").clicked() {
            let b = app.active_brush().clone();
            app.library.save_preset(&b);
            app.toast(format!("Saved “{}” under {OWN}", b.name));
        }
    });
    match tool {
        Tool::Eraser => drop(ui.weak("These are the settings of the eraser.")),
        Tool::Smudge => drop(ui.weak("These are the settings of the smudge tool.")),
        _ => {}
    }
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
        percent(ui, "Spacing", &mut b.shape.spacing, 3.0);
        b.shape.spacing = b.shape.spacing.max(0.01);
    });
    ui.add_space(6.0);
    theme::title(ui, "Paint");
    grid("paint").show(ui, |ui| {
        percent(ui, "Opacity", &mut b.opacity, 1.0);
        percent(ui, "Flow", &mut b.flow, 1.0);
        percent(ui, "Smoothing", &mut b.smoothing, 1.0);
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
    ui.add_space(6.0);
    theme::title(ui, "Size follows");
    grid("size").show(ui, |ui| dynamic(ui, "Control", &mut b.dynamics.size, "   Smallest"));
    theme::title(ui, "Opacity follows");
    grid("opacity").show(ui, |ui| dynamic(ui, "Control ", &mut b.opacity_dynamics, "   Least"));
    theme::title(ui, "Flow follows");
    grid("flow").show(ui, |ui| dynamic(ui, "Control  ", &mut b.flow_dynamics, "   Least"));
    theme::title(ui, "Angle follows");
    grid("angle").show(ui, |ui| dynamic(ui, "Control   ", &mut b.dynamics.angle, ""));
    ui.add_space(6.0);
    let mut on = b.scatter.is_some();
    if ui.checkbox(&mut on, "Scatter").changed() {
        b.scatter = on.then_some(Scatter {
            amount: Dynamic::OFF.with_jitter(0.5),
            both_axes: true,
            count: 1,
            count_dynamics: Dynamic::OFF,
        });
    }
    if let Some(s) = &mut b.scatter {
        grid("scatter").show(ui, |ui| {
            percent(ui, "Distance", &mut s.amount.jitter, 10.0);
            ui.label("Count");
            ui.add(egui::Slider::new(&mut s.count, 1..=16));
            ui.end_row();
        });
        ui.checkbox(&mut s.both_axes, "Along the stroke, too");
    }
    if let Some(t) = &mut b.texture {
        ui.add_space(6.0);
        theme::title(ui, "Texture");
        grid("texture").show(ui, |ui| {
            percent(ui, "Depth", &mut t.depth, 1.0);
            percent(ui, "Scale", &mut t.scale, 4.0);
            t.scale = t.scale.max(0.01);
        });
        ui.checkbox(&mut t.invert, "Invert");
    }
    if let Some(d) = &mut b.dual {
        ui.add_space(6.0);
        theme::title(ui, "Second tip");
        grid("dual").show(ui, |ui| {
            ui.label("Size");
            ui.add(egui::DragValue::new(&mut d.shape.size).range(1.0..=1000.0).suffix(" px"));
            ui.end_row();
            percent(ui, "Spacing", &mut d.shape.spacing, 3.0);
            d.shape.spacing = d.shape.spacing.max(0.01);
        });
    }
    if let Some(c) = &mut b.color {
        ui.add_space(6.0);
        theme::title(ui, "Colour variation");
        grid("color").show(ui, |ui| {
            percent(ui, "To background", &mut c.fg_bg.jitter, 1.0);
            percent(ui, "Hue", &mut c.hue, 1.0);
            percent(ui, "Saturation", &mut c.saturation, 1.0);
            percent(ui, "Brightness", &mut c.brightness, 1.0);
        });
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tools_fit_into_any_window() {
        use super::*;
        assert_eq!(tool_sizes(600.0), (1, 32.0));
        for height in 218..900 {
            let (columns, size) = tool_sizes(height as f32);
            let rows = Tool::ALL.len().div_ceil(columns) as f32 + 1.0;
            assert!(rows * (size + 3.0) + 18.0 <= height as f32, "{height}: {columns} columns of {size}");
        }
    }

    use super::*;

    #[test]
    fn hex() {
        assert_eq!(parse_hex("#ff8000"), Some([255, 128, 0]));
        assert_eq!(parse_hex(" 0F8 "), Some([0, 255, 136]));
        assert_eq!(parse_hex("12345"), None);
        assert_eq!(parse_hex("ééé"), None);
    }
}

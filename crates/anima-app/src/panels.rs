//! Menu bar, tool options, tool strip, colours and brushes.

use crate::app::{App, Form, Mode, Tool};
use crate::commands::{self, Cmd};
use crate::dialogs::After;
use crate::keys::in_words;
use crate::library::{OWN, PREVIEW};
use crate::select::{self, Edge};
use crate::transform_tool::Way;
use crate::{camera, gradients, guides, held, light_table, menus, motion_tool, palettes, picker, rough, theme};
use anima_core::brush::{Buildup, ColorDynamics, Control, Dynamic, Scatter, Tip};
use anima_core::color::{hsv_to_rgb, to_u8};
use anima_core::{Brush, StrokeMode};
use egui::{vec2, Align2, Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, Vec2};
use std::sync::Arc;

pub fn menu_bar(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(6, 2));
    egui::Panel::top("menu").frame(frame).show(ui, |ui| {
        egui::MenuBar::new().ui(ui, |ui| {
            menus::bar(app, ui);
            modes(app, ui);
        });
    });
}

/// The switch between animating, painting and editing.
fn modes(app: &mut App, ui: &mut Ui) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let gap = std::mem::replace(&mut ui.spacing_mut().item_spacing.x, 0.0);
        for mode in Mode::ALL.into_iter().rev() {
            let (r, b) = ui.allocate_exact_size(vec2(66.0, 22.0), Sense::click());
            let is = app.now() == mode;
            let fill = match (is, b.hovered()) {
                (true, _) => theme::ACCENT,
                (_, true) => theme::HOVER,
                _ => theme::RAISED,
            };
            let corner = |on: bool| if on { 5 } else { 0 };
            let (west, east) = (corner(mode == Mode::Animate), corner(mode == Mode::Edit));
            let round = egui::CornerRadius { nw: west, sw: west, ne: east, se: east };
            ui.painter().rect_filled(r, round, fill);
            let color = if is { Color32::BLACK } else { theme::TEXT };
            ui.painter().text(r.center(), Align2::CENTER_CENTER, mode.label(), FontId::proportional(12.5), color);
            let tip = match mode {
                Mode::Animate => "Draw and animate the shots",
                Mode::Paint => "Paint on all layers of the shot, with a large canvas and no timeline",
                Mode::Edit => "Cut the film together from the shots",
            };
            if b.on_hover_text(Cmd::Go(mode).explain(tip, ui.ctx())).clicked() {
                app.go(mode);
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

pub fn recent_menu(app: &mut App, ui: &mut Ui) {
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
    let mode = app.now();
    let tools: Vec<_> = Tool::ALL.into_iter().filter(|t| mode.has(t.0)).collect();
    let (columns, size) = tool_sizes(ui.available_height() - 12.0, tools.len());
    let width = 10.0 + columns as f32 * (size + 3.0) - 3.0;
    egui::Panel::left("tools").resizable(false).exact_size(width).frame(frame).show(ui, |ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(3.0);
        for tools in tools.chunks(columns) {
            ui.horizontal(|ui| {
                ui.set_height(size);
                for (tool, icon) in tools {
                    commands::icon(app, ui, Cmd::Use(*tool), *icon, size);
                }
            });
            let last = if mode.has(Tool::Wand) { Tool::Wand } else { Tool::Lasso };
            if columns == 1 && (tools[0].0 == Tool::Picker || tools[0].0 == last) {
                ui.add_space(5.0);
            }
        }
        ui.add_space(8.0);
        swatches(app, ui, size);
    });
}

/// In how many columns the tools have room in this height, and how large.
fn tool_sizes(height: f32, tools: usize) -> (usize, f32) {
    let size = |columns: usize| {
        let rows = tools.div_ceil(columns) + 1;
        ((height - 18.0) / rows as f32 - 3.0).floor().min(32.0)
    };
    match (size(1), size(2)) {
        (one, _) if one >= 24.0 => (1, one),
        (_, two) if two >= 20.0 => (2, two),
        _ => (3, size(3).max(18.0)),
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
pub fn bar_slider(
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
                Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::Smudge | Tool::Line => brush_options(app, ui),
                Tool::Shape => shape_options(app, ui),
                Tool::Pegs => light_table::pegs_options(app, ui),
                Tool::Camera => camera::options(app, ui),
                Tool::Guide => guides::options(app, ui),
                Tool::Push => push_options(app, ui),
                Tool::Motion => motion_tool::options(app, ui),
                Tool::Fill => fill_options(app, ui),
                Tool::Gradient => gradients::options(app, ui),
                Tool::Transform => transform_options(app, ui),
                Tool::Rect | Tool::Lasso | Tool::Wand => {
                    if app.tool == Tool::Wand {
                        select::wand_options(app, ui);
                    }
                    for c in [Cmd::SelectAll, Cmd::Deselect, Cmd::InvertSelection] {
                        if ui.add_enabled(app.can(c), egui::Button::new(c.label())).clicked() {
                            app.run(c, ui.ctx());
                        }
                    }
                    if app.painting {
                        ui.add_space(4.0);
                        for c in [Edge::Feather, Edge::Grow, Edge::Shrink].map(Cmd::Selected) {
                            if ui.add_enabled(app.can(c), egui::Button::new(c.label())).clicked() {
                                app.run(c, ui.ctx());
                            }
                        }
                    }
                    ui.add_space(8.0);
                    let key = Cmd::Use(Tool::Transform).key_or_name(ui.ctx());
                    ui.weak(match app.tool {
                        Tool::Wand => in_words("Drag after the click to find more. Shift adds, Alt subtracts."),
                        _ => in_words("Shift adds, Alt subtracts.") + &format!(" {key} moves what is selected."),
                    });
                }
                Tool::Picker => {
                    let tip = "Click to pick a colour from the picture. Hold Alt to do this from any painting tool.";
                    ui.weak(in_words(tip));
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
        _ => app.active_brush().name.clone(),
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
    guides::drawing_options(app, ui);
    let hard = app.stroke_params(tool, false, 0).hard;
    let b = app.active_brush_mut();
    // Paint is all or nothing with hard edges.
    if !hard {
        bar_slider(ui, "Opacity", &mut b.opacity, 0.01..=1.0, false, "%");
        bar_slider(ui, "Flow", &mut b.flow, 0.01..=1.0, false, "%");
    }
    bar_slider(ui, "Smoothing", &mut b.smoothing, 0.0..=1.0, false, "%");
    match tool {
        Tool::Eraser => hard_edges(&mut app.prefs.hard.eraser, ui),
        Tool::Line => hard_edges(&mut app.prefs.hard.shapes, ui),
        _ => {}
    }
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

fn hard_edges(on: &mut bool, ui: &mut Ui) {
    ui.checkbox(on, "Hard edges").on_hover_text("As with the pencil: pixels change completely or not at all");
}

fn push_options(app: &mut App, ui: &mut Ui) {
    let b = &mut app.pusher;
    let mut size = b.shape.size;
    if bar_slider(ui, "Size", &mut size, 4.0..=1000.0, true, " px") {
        b.set_size(size);
    }
    bar_slider(ui, "Strength", &mut b.flow, 0.05..=1.0, false, "%");
    let what = if app.several() { "the lines of all selected layers" } else { "lines" };
    ui.weak(format!("Drag {what} into place. Only what is selected moves, if there is a selection."));
}

pub fn mode_menu(app: &mut App, ui: &mut Ui) {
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
    hard_edges(&mut app.prefs.hard.shapes, ui);
    mode_menu(app, ui);
    guides::drawing_options(app, ui);
    ui.add_space(6.0);
    ui.weak(in_words(match app.shape.0 {
        Form::Free => "Draw around an area. The right button cuts it out.",
        _ => "Shift keeps it even, Alt draws from the middle. The right button cuts it out.",
    }));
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
    let way = app.transform_way;
    for (w, name, tip) in Way::ALL {
        if ui.selectable_label(way == w, name).on_hover_text(in_words(tip)).clicked() {
            app.set_transform_way(w);
        }
    }
    ui.add_space(6.0);
    if let Some((mut w, mut h, mut deg)) = app.float_numbers().filter(|_| way == Way::Free) {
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
    ui.weak(in_words(match way {
        Way::Free => "Shift keeps proportions, Alt scales from the middle. Selected drawings are changed together.",
        Way::Distort => "Drag a corner or a side. Shift goes straight, Alt moves both sides evenly, as in perspective.",
        Way::Warp => "Drag anywhere on it, or a point at the edge.",
    }));
}

// ---- Colour and brushes ----------------------------------------------------------

pub fn side_panel(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(10, 8));
    egui::Panel::right("side").resizable(true).default_size(246.0).size_range(200.0..=420.0).frame(frame).show(
        ui,
        |ui| {
            color_picker(app, ui);
            ui.add_space(6.0);
            brushes(app, ui);
        },
    );
}

/// The list of brushes, and on another page what the current one is like.
pub fn brushes(app: &mut App, ui: &mut Ui) {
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
}

pub fn color_picker(app: &mut App, ui: &mut Ui) {
    let w = ui.available_width();
    if picker::show(&mut app.prefs.picker, &mut app.hsv, ui) {
        app.prefs.fg = hsv_to_rgb(app.hsv);
    }
    ui.horizontal(|ui| {
        swatches(app, ui, 26.0);
        // While typing, keep what was typed.
        let id = ui.scope_id().with("hex");
        let now = hex(app.prefs.fg.map(to_u8));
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
        // The sliders have these next to them.
        let numbers = if app.prefs.picker.style == picker::Style::Sliders { 0 } else { 3 };
        for (i, name) in ["R", "G", "B"].into_iter().enumerate().take(numbers) {
            let mut c = app.prefs.fg.map(to_u8);
            if ui.add(egui::DragValue::new(&mut c[i]).speed(0.7)).on_hover_text(name).changed() {
                app.set_color(c.map(|c| c as f32 / 255.0));
            }
        }
    });
    let n = ((w - 22.0) / 19.0).floor().max(1.0) as usize;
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
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let b = theme::icon_button(ui, theme::Icon::Triangle, 18.0, false, "Change the colour picker");
            egui::Popup::menu(&b).show(|ui| picker::menu(&mut app.prefs.picker, ui));
        });
    });
    palettes::show(app, ui);
}

pub fn hex(c: [u8; 3]) -> String {
    format!("{:02X}{:02X}{:02X}", c[0], c[1], c[2])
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
    let now = if app.tool == Tool::Pencil { &app.library.pencil } else { &app.library.current };
    let on = now.as_ref().is_some_and(|c| Arc::ptr_eq(c, b));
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
        if !matches!(app.tool, Tool::Brush | Tool::Pencil | Tool::Line) {
            app.run(Cmd::Use(Tool::Brush), ui.ctx());
        }
        app.choose_brush(b);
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
    theme::title(ui, "Draw and hold (all brushes)");
    held::settings(&mut app.prefs.hold, ui);
    let b = app.active_brush_mut();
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
    if matches!(tool, Tool::Eraser | Tool::Smudge | Tool::Push) {
        return;
    }
    ui.add_space(6.0);
    theme::title(ui, "Colour variation");
    let mut c = b.color.unwrap_or(ColorDynamics { per_tip: true, ..Default::default() });
    let same = |a: &ColorDynamics, b: &ColorDynamics| {
        let list = |c: &ColorDynamics| [c.fg_bg.jitter, c.hue, c.saturation, c.brightness];
        list(a) == list(b) && a.per_tip == b.per_tip
    };
    let before = c;
    grid("color").show(ui, |ui| {
        percent(ui, "Hue", &mut c.hue, 1.0);
        percent(ui, "Saturation", &mut c.saturation, 1.0);
        percent(ui, "Brightness", &mut c.brightness, 1.0);
        percent(ui, "To background", &mut c.fg_bg.jitter, 1.0);
    });
    ui.checkbox(&mut c.per_tip, "Within a stroke")
        .on_hover_text("Every mark of the tip gets a colour of its own. Off: each stroke has one");
    if !same(&c, &before) {
        b.color = Some(c);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_tools_fit_into_any_window() {
        use super::*;
        let all = Tool::ALL.iter().filter(|t| Mode::Animate.has(t.0)).count();
        assert_eq!(tool_sizes(700.0, all), (1, 32.0));
        for height in 218..900 {
            let (columns, size) = tool_sizes(height as f32, all);
            let rows = all.div_ceil(columns) as f32 + 1.0;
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

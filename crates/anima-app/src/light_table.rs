//! Settings of the light table and of flipping.

use crate::app::{App, Tool};
use crate::commands::{self, Cmd};
use crate::prefs::{Table, Which, LEVELS};
use crate::theme;
use egui::{pos2, vec2, Align2, Color32, FontId, Rect, RichText, Sense, Stroke, Ui};

/// One bar for each neighbour; drag them to the strength you want.
fn bars(ui: &mut Ui, t: &mut Table, colors: [[u8; 3]; 2]) {
    const W: f32 = 19.0;
    const H: f32 = 74.0;
    const GAP: f32 = 26.0;
    let size = vec2(2.0 * W * LEVELS as f32 + GAP, H + 16.0);
    let (rect, r) = ui.allocate_exact_size(size, Sense::click_and_drag());
    let slot = |side: usize, i: usize| {
        let x = match side {
            0 => rect.left() + W * (LEVELS - 1 - i) as f32,
            _ => rect.left() + W * (LEVELS + i) as f32 + GAP,
        };
        Rect::from_min_size(pos2(x, rect.top()), vec2(W, H)).shrink2(vec2(1.5, 0.0))
    };
    if let Some(p) = r.interact_pointer_pos() {
        for side in 0..2 {
            for i in 0..LEVELS {
                if slot(side, i).expand2(vec2(1.5, 0.0)).x_range().contains(p.x) {
                    let v = ((rect.top() + H - p.y) / H).clamp(0.0, 1.0);
                    let v = if v < 0.06 { 0.0 } else { v };
                    *(if side == 0 { &mut t.before[i] } else { &mut t.after[i] }) = v;
                }
            }
        }
    }
    let p = ui.painter();
    for side in 0..2 {
        let c = colors[side];
        let color = Color32::from_rgb(c[0], c[1], c[2]);
        for i in 0..LEVELS {
            let v = if side == 0 { t.before[i] } else { t.after[i] };
            let s = slot(side, i);
            p.rect_filled(s, 2.0, theme::SUNKEN);
            let bar = Rect::from_min_max(pos2(s.left(), s.bottom() - H * v), s.max);
            p.rect_filled(bar, 2.0, color);
            let text = if v > 0.0 { theme::TEXT } else { theme::DIM };
            let at = pos2(s.center().x, rect.bottom() - 6.0);
            p.text(at, Align2::CENTER_CENTER, i + 1, FontId::proportional(9.5), text);
        }
    }
    let x = rect.left() + W * LEVELS as f32 + GAP / 2.0;
    p.vline(x, rect.top()..=rect.top() + H, Stroke::new(2.0, theme::ACCENT));
    r.on_hover_text("Drag a bar to set how strongly that drawing shows. All the way down turns it off.");
}

fn which(ui: &mut Ui, w: &mut Which) {
    ui.horizontal(|ui| {
        for v in Which::ALL {
            ui.selectable_value(w, v, v.label());
        }
    });
}

pub fn settings(app: &mut App, ui: &mut Ui) {
    let o = &mut app.prefs.onion;
    ui.set_width(330.0);
    ui.checkbox(&mut o.on, "Show neighbouring drawings");
    ui.horizontal(|ui| {
        ui.color_edit_button_srgb(&mut o.prev_color);
        ui.label("Before");
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.color_edit_button_srgb(&mut o.next_color);
            ui.label("After");
        });
    });
    bars(ui, &mut o.table, [o.prev_color, o.next_color]);
    which(ui, &mut o.table.which);
    ui.horizontal(|ui| {
        ui.checkbox(&mut o.table.tint, "Colour them");
        ui.checkbox(&mut o.table.in_front, "In front of the drawing");
    });
    let hint = "Also shows how the shot before this one ends and how the next one begins, on layers of the same name";
    ui.checkbox(&mut o.across, "Across cuts").on_hover_text(hint);
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        for (name, table) in Table::presets() {
            if ui.selectable_label(o.table == table, name).clicked() {
                (o.on, o.table) = (true, table);
            }
        }
        let mut gone = None;
        for (i, (name, table)) in o.saved.iter().enumerate() {
            let r = ui.selectable_label(o.table == *table, name).on_hover_text("Right-click to delete");
            if r.clicked() {
                (o.on, o.table) = (true, table.clone());
            }
            if r.secondary_clicked() {
                gone = Some(i);
            }
        }
        if let Some(i) = gone {
            o.saved.remove(i);
        }
    });
    ui.horizontal(|ui| {
        let id = ui.scope_id().with("preset-name");
        let mut name = ui.data(|d| d.get_temp::<String>(id)).unwrap_or_default();
        ui.add(egui::TextEdit::singleline(&mut name).hint_text("Name").desired_width(150.0));
        let ready = !name.trim().is_empty();
        if ui.add_enabled(ready, egui::Button::new("Save these settings")).clicked() {
            o.saved.retain(|s| s.0 != name.trim());
            o.saved.push((name.trim().to_owned(), o.table.clone()));
            name.clear();
        }
        ui.data_mut(|d| d.insert_temp(id, name));
    });
    ui.separator();
    commands::item(app, ui, Cmd::Use(Tool::Pegs));
    commands::item(app, ui, Cmd::MovePegs);
    commands::item(app, ui, Cmd::LayerLight);
}

pub fn flip_settings(app: &mut App, ui: &mut Ui) {
    ui.set_width(330.0);
    let (flip, around) = (Cmd::Flip.key_or_name(ui.ctx()), Cmd::PreviewAround.key_or_name(ui.ctx()));
    let hint = |ui: &mut Ui, text: String| ui.label(RichText::new(text).color(theme::DIM));
    let f = &mut app.prefs.flip;
    hint(ui, format!("Tap {flip} to roll through the drawings next to this one.\nHold {flip} and move the pen sideways to flip further."));
    which(ui, &mut f.which);
    ui.checkbox(&mut f.back, "Come back when the key is let go");
    ui.separator();
    ui.horizontal(|ui| {
        hint(ui, format!("{around} plays"));
        ui.add(egui::DragValue::new(&mut f.around).range(1..=24));
        hint(ui, "drawings on each side in a loop.".into());
    });
}

/// Options of the shift and trace tool.
pub fn pegs_options(app: &mut App, ui: &mut Ui) {
    let l = app.layer();
    let mut list: Vec<(i32, u64)> =
        app.neighbours(app.cursor.layer).into_iter().map(|(i, step, _)| (step, l.instances[i].id)).collect();
    list.sort();
    if !app.prefs.onion.on || list.is_empty() {
        ui.weak(if app.prefs.onion.on {
            "There are no other drawings on the light table here."
        } else {
            "Turn the light table on, then move the drawings on it to trace between them."
        });
        if !app.prefs.onion.on && ui.button("Light table on").clicked() {
            app.prefs.onion.on = true;
        }
        return;
    }
    ui.label(RichText::new("Drawing").color(theme::DIM));
    for (step, id) in &list {
        let on = app.pegs.chosen == Some(*id);
        let moved = if app.pegs.is_moved(*id) { " •" } else { "" };
        if ui.selectable_label(on, format!("{step:+}{moved}")).clicked() {
            app.pegs.chosen = Some(*id);
        }
    }
    ui.add_space(6.0);
    let chosen = app.pegs.chosen.filter(|id| app.pegs.is_moved(*id));
    if ui.add_enabled(chosen.is_some(), egui::Button::new("Put back")).clicked() {
        app.pegs.reset(chosen);
    }
    if ui.add_enabled(app.pegs.any_moved(), egui::Button::new("Put all back")).clicked() {
        app.pegs.reset(None);
    }
    ui.add_space(6.0);
    ui.checkbox(&mut app.pegs.on, "Shifted").on_hover_text(Cmd::MovePegs.tip(ui.ctx()));
    ui.weak("Drag to move, a corner to scale, outside to turn. The drawings themselves stay as they are.");
}

//! The bar above the curves: how they go from key to key, their handles, and
//! the key in hand in numbers.

use super::act::{choose_ease, ease_sketch, handle_choices, Act};
use super::{color, unit, Spot, FIELD, ROW};
use crate::app::App;
use crate::commands::Cmd;
use crate::theme;
use anima_core::keyed::Ease;
use anima_core::motion::{Curve, Side};
use egui::{pos2, vec2, Align2, Color32, DragValue, FontId, Rect, RichText, Sense, Shape, Stroke, Ui};

/// Those that everybody needs. The others are in a list.
const MAIN: [Ease; 3] = [Ease::Hold, Ease::Linear, Ease::Smooth];
/// Shorter handles could not be taken hold of any more.
const SHORT: f32 = 0.1;

pub(super) fn show(app: &mut App, ui: &mut Ui, area: Rect) {
    ui.painter().rect_filled(area, 0.0, theme::PANEL);
    ui.painter().hline(area.x_range(), area.bottom(), Stroke::new(1.0, theme::LINE));
    let mut ui = ui.new_child(egui::UiBuilder::new().max_rect(area.shrink2(vec2(6.0, 0.0))));
    ui.set_clip_rect(area.intersect(ui.clip_rect()));
    let hidden = egui::scroll_area::ScrollBarVisibility::AlwaysHidden;
    let scroll = egui::ScrollArea::horizontal().id_salt("graph-bar").scroll_bar_visibility(hidden);
    scroll.auto_shrink([false, false]).show(&mut ui, |ui| {
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 3.0;
            ui.spacing_mut().interact_size.y = ROW - 2.0;
            ways(app, ui);
            ui.add_space(8.0);
            numbers(app, ui);
        });
    });
}

/// A button with a little picture of what it does.
fn sketched(ui: &mut Ui, e: Ease, on: bool) -> egui::Response {
    let font = FontId::proportional(12.0);
    let color = match (ui.is_enabled(), on) {
        (false, _) => theme::DIM.gamma_multiply(0.6),
        (_, true) => Color32::WHITE,
        _ => theme::TEXT,
    };
    let text = ui.painter().layout_no_wrap(e.curve_label().into(), font, color);
    let (rect, r) = ui.allocate_exact_size(vec2(text.size().x + 34.0, ROW - 1.0), Sense::click());
    let p = ui.painter();
    if on || r.hovered() && ui.is_enabled() {
        p.rect_filled(rect, 4.0, if on { theme::ACCENT_DIM } else { theme::HOVER });
    }
    let picture = Rect::from_min_size(rect.left_center() + vec2(7.0, -5.0), vec2(16.0, 10.0));
    let at = |(x, y): (f32, f32)| pos2(picture.left() + x * picture.width(), picture.bottom() - y * picture.height());
    p.add(Shape::line(ease_sketch(e).into_iter().map(at).collect(), Stroke::new(1.5, color)));
    p.galley(Align2::LEFT_CENTER.anchor_size(rect.left_center() + vec2(28.0, 0.0), text.size()).min, text, color);
    r
}

/// Space for the arrow after the name of a list.
const ROOM: &str = "     ";

/// The sign that a button opens a list, at its right end.
fn arrow(ui: &Ui, button: Rect) {
    let c = button.right_center() - vec2(10.0, 0.0);
    let points = [(-3.5, -2.0), (3.5, -2.0), (0.0, 2.5)].map(|(x, y)| c + vec2(x, y));
    let color = if ui.is_enabled() { theme::TEXT } else { theme::DIM.gamma_multiply(0.6) };
    ui.painter().add(Shape::convex_polygon(points.to_vec(), color, Stroke::NONE));
}

fn ways(app: &mut App, ui: &mut Ui) {
    let (any, ease) = (!app.graph_targets().is_empty(), app.graph_ease());
    let which = "\n\nFor the selected keys, or for all keys of the curve in hand if none is selected.";
    let tip = |ui: &Ui, text: &str, act: Act| Cmd::Curve(act).explain(&format!("{text}{which}"), ui.ctx());
    ui.add_enabled_ui(any, |ui| {
        for e in MAIN {
            let more = if e == Ease::Smooth { ". Shape it with the handles of the keys" } else { "" };
            let text = format!("{}{more}.", e.about());
            if sketched(ui, e, ease == Some(e)).on_hover_text(tip(ui, &text, Act::Interpolation)).clicked() {
                app.set_graph_ease(e);
            }
        }
        let rest: Vec<Ease> = Ease::ALL.into_iter().filter(|e| !MAIN.contains(e)).collect();
        let other = ease.filter(|e| rest.contains(e));
        let text = RichText::new(other.map_or("Presets", Ease::label).to_owned() + ROOM);
        let text = if other.is_some() { text.color(theme::ACCENT) } else { text };
        let r = ui.menu_button(text, |ui| {
            ui.set_width(200.0);
            choose_ease(ui, &rest, Ease::label, ease, false)
        });
        if let Some(e) = r.inner.flatten() {
            app.set_graph_ease(e);
        }
        arrow(ui, r.response.rect);
        r.response.on_hover_text(tip(ui, "Ready-made ways to the next key.", Act::Interpolation));
        ui.add_space(8.0);
        let now = app.graph_handles();
        let r = ui.menu_button(format!("Handles: {}{ROOM}", now.map_or("–", |h| h.label())), |ui| {
            ui.set_width(200.0);
            handle_choices(ui, now, false)
        });
        if let Some(h) = r.inner.flatten() {
            app.set_graph_handles(h);
        }
        arrow(ui, r.response.rect);
        let text =
            "How the handles of the keys behave. Drag their ends in the graph to bend the curve: further out is \
                    stronger. Shift keeps them flat, Alt moves only one of the two.";
        r.response.on_hover_text(tip(ui, text, Act::Handles));
    });
}

/// The key that the numbers are about: the only one that is selected, or the
/// one of the curve in hand at the playhead.
fn in_hand(app: &App) -> Option<(Spot, Curve)> {
    let m = app.graph_motion();
    let spot = match app.graph.selected[..] {
        [one] => one,
        _ => (app.graph.active, app.cursor.frame as i32),
    };
    let curve = m.curve(spot.0);
    curve.key_at(spot.1)?;
    Some((spot, curve.clone()))
}

fn numbers(app: &mut App, ui: &mut Ui) {
    let Some((spot, curve)) = in_hand(app) else { return };
    let (c, frame) = spot;
    let Some(i) = curve.keys().iter().position(|k| k.frame == frame) else { return };
    let (key, u) = (curve.keys()[i], unit(c));
    let dim = |ui: &mut Ui, text: &str| drop(ui.label(RichText::new(text).size(11.0).color(theme::DIM)));
    let field = |ui: &mut Ui, v: DragValue, tip: &str| ui.add_sized([58.0, ROW - 3.0], v).on_hover_text(tip).changed();
    let speed = if u.shown() == 1.0 { 0.5 } else { 0.3 };

    ui.label(RichText::new(app.graph.label(c)).color(color(c)));
    let mut at = frame + 1;
    if field(ui, DragValue::new(&mut at).speed(0.1).prefix("F "), "Frame of the key") {
        let near = |k: Option<usize>| k.and_then(|k| curve.keys().get(k)).map(|k| k.frame);
        // It stays between the keys next to it.
        let low = near(i.checked_sub(1)).map_or(frame.min(0), |f| f + 1);
        let high = near(Some(i + 1)).map_or(99_999, |f| f - 1);
        let to = (at - 1).clamp(low, high.max(low));
        app.edit_graph("Move key", FIELD + 1, |m| m.curve_mut(c).move_keys(&[frame], to - frame, 0.0));
        (app.graph.active, app.graph.selected) = (c, vec![(c, to)]);
        if to >= 0 {
            app.go_to_frame(to as u32);
        }
        return;
    }
    let mut v = neat(key.value * u.shown());
    if field(ui, DragValue::new(&mut v).speed(speed).max_decimals(1).suffix(u.suffix()), "Value of the key") {
        app.see_graph_moves();
        let v = c.sane(v / u.shown());
        app.edit_graph("Change key", FIELD + 2, |m| m.curve_mut(c).add_key(frame, v));
    }
    for (side, name) in [(Side::Left, "In"), (Side::Right, "Out")] {
        let Some(h) = curve.handle(i, side) else { continue };
        ui.add_space(5.0);
        dim(ui, name);
        let next = if side == Side::Left { i - 1 } else { i + 1 };
        let gap = (curve.keys()[next].frame - frame).abs() as f32;
        let sign = if side == Side::Left { -1.0 } else { 1.0 };
        let (mut long, mut rise) = (h.0.abs(), neat(h.1 * u.shown()));
        let join = curve.joined(i);
        let bend = |app: &mut App, to: (f32, f32), n: u64| {
            app.see_graph_moves();
            app.edit_graph("Bend curve", FIELD + n, |m| m.curve_mut(c).set_handle(frame, side, to, join));
        };
        let n = 3 + 2 * side as u64;
        let tip = "Length of the handle in frames: the longer, the stronger it pulls. It keeps its direction";
        if field(
            ui,
            DragValue::new(&mut long).range(SHORT..=gap.max(SHORT)).speed(0.05).max_decimals(1).suffix(" f"),
            tip,
        ) {
            bend(app, longer(h, sign * long), n);
        }
        let tip = "How far the end of the handle lies above or below the key. 0 is flat";
        if field(ui, DragValue::new(&mut rise).speed(speed).max_decimals(1).suffix(u.suffix()), tip) {
            bend(app, (sign * h.0.abs().max(SHORT), rise / u.shown()), n + 1);
        }
    }
}

/// As it is shown, so that there is no "-0".
fn neat(v: f32) -> f32 {
    (v * 10.0).round() / 10.0 + 0.0
}

/// A handle that reaches as far as `long` in time, in the same direction.
fn longer(h: (f32, f32), long: f32) -> (f32, f32) {
    (long, if h.0 == 0.0 { h.1 } else { h.1 * long / h.0 })
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::motion::{Handles, Key};

    #[test]
    fn a_longer_handle_pulls_stronger_and_keeps_its_direction() {
        let mut c = Curve::with_keys(0.0, [Key::new(0, 0.0), Key::new(10, 100.0), Key::new(20, 0.0)]);
        c.set_handle(10, Side::Left, (-2.0, -10.0), false);
        let h = c.handle(1, Side::Left).unwrap();
        assert_eq!(longer(h, -6.0), (-6.0, -30.0));
        let before = c.at(5.0);
        c.set_handles(0, Handles::Level);
        let flat = c.at(5.0);
        let h = c.handle(0, Side::Right).unwrap();
        c.set_handle(0, Side::Right, longer(h, 9.0), true);
        assert!(c.at(5.0) < flat && before.is_finite());
        assert_eq!(longer((0.0, 5.0), 2.0), (2.0, 5.0));
        assert_eq!([-0.0, -0.01, 12.34].map(neat).map(|v| v.to_string()), ["0", "0", "12.3"]);
    }
}

//! The colour picker, in the shapes that people know from other programs.

use crate::theme;
use anima_core::color::{hsv_to_rgb, rgb_to_hsv_near, to_u8};
use egui::{
    pos2, vec2, Align2, Color32, FontId, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Ui, Vec2,
};
use serde::{Deserialize, Serialize};
use std::f32::consts::TAU;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Style {
    #[default]
    Square,
    Triangle,
    RingSquare,
    Wheel,
    Sliders,
}

impl Style {
    pub const ALL: [Style; 5] = [Style::Square, Style::Triangle, Style::RingSquare, Style::Wheel, Style::Sliders];

    pub fn label(self) -> &'static str {
        match self {
            Style::Square => "Square and hue bar",
            Style::Triangle => "Triangle in a hue ring",
            Style::RingSquare => "Square in a hue ring",
            Style::Wheel => "Colour wheel and brightness",
            Style::Sliders => "Sliders: HSB and RGB",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PickerPrefs {
    pub style: Style,
    /// The triangle points at the hue instead of staying where it is.
    pub turns: bool,
}

/// The choices, for a menu.
pub fn menu(p: &mut PickerPrefs, ui: &mut Ui) {
    for s in Style::ALL {
        if ui.radio_value(&mut p.style, s, s.label()).clicked() {
            ui.close();
        }
    }
    ui.separator();
    let turn = egui::Checkbox::new(&mut p.turns, "Triangle turns with the hue");
    ui.add_enabled(p.style == Style::Triangle, turn);
}

/// What the pen took hold of. It keeps it until it is lifted.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Part {
    Hue,
    Shade,
    Value,
    /// Hue, saturation, brightness, red, green, blue.
    Slider(usize),
}

/// Just short of 1, which would be 0 again.
const LAST_HUE: f32 = 0.9999;
const ROW: f32 = 24.0;
const NAMES: [&str; 6] = ["H", "S", "B", "R", "G", "B"];

/// Where everything is.
struct Layout {
    prefs: PickerPrefs,
    all: Rect,
    center: Pos2,
    /// Outer and inner radius of the ring, or of the wheel and 0.
    outer: f32,
    inner: f32,
}

impl Layout {
    fn new(prefs: PickerPrefs, all: Rect) -> Layout {
        let outer = match prefs.style {
            Style::Wheel => (all.width() - 26.0).min(all.height()) / 2.0,
            _ => all.width().min(all.height()) / 2.0,
        }
        .max(1.0);
        let inner = if prefs.style == Style::Wheel { 0.0 } else { outer - (outer * 0.17).clamp(11.0, 20.0) };
        let x = if prefs.style == Style::Wheel { all.center().x - 13.0 } else { all.center().x };
        Layout { prefs, all, center: pos2(x, all.center().y), outer, inner: inner.max(0.0) }
    }

    /// The square for saturation and brightness.
    fn square(&self) -> Rect {
        match self.prefs.style {
            Style::RingSquare => Rect::from_center_size(self.center, Vec2::splat((self.inner - 5.0) * 2f32.sqrt())),
            _ => Rect::from_min_max(self.all.min, pos2(self.all.right() - 26.0, self.all.bottom())),
        }
    }

    /// The bar at the right: hue, or brightness next to the wheel.
    fn bar(&self) -> Rect {
        Rect::from_min_max(pos2(self.all.right() - 18.0, self.all.top()), self.all.max)
    }

    /// The pure hue, white and black.
    fn triangle(&self, hue: f32) -> [Pos2; 3] {
        let from = if self.prefs.turns { angle(hue) } else { 0.0 };
        [0.0, 2.0, 1.0].map(|i| self.center + (self.inner - 4.0) * Vec2::angled(from + i * TAU / 3.0))
    }

    fn slider(&self, i: usize) -> Rect {
        // A little more room between the two kinds.
        let y = self.all.top() + i as f32 * ROW + if i > 2 { 6.0 } else { 0.0 };
        Rect::from_min_max(pos2(self.all.left() + 14.0, y + 4.0), pos2(self.all.right() - 46.0, y + ROW - 4.0))
    }

    fn part_at(&self, p: Pos2) -> Option<Part> {
        let far = p.distance(self.center);
        match self.prefs.style {
            Style::Square if p.x > self.square().right() + 4.0 => Some(Part::Hue),
            Style::Square => Some(Part::Shade),
            Style::Triangle | Style::RingSquare => match far {
                f if f < self.inner - 2.0 => Some(Part::Shade),
                f if f < self.outer + 4.0 => Some(Part::Hue),
                _ => None,
            },
            Style::Wheel if p.x > self.bar().left() - 4.0 => Some(Part::Value),
            Style::Wheel => (far < self.outer + 4.0).then_some(Part::Shade),
            Style::Sliders => (0..6).find(|i| self.slider(*i).expand2(vec2(6.0, 4.0)).contains(p)).map(Part::Slider),
        }
    }

    /// The colour once the pen is at `p`.
    fn drag(&self, part: Part, p: Pos2, [h, s, v]: [f32; 3]) -> [f32; 3] {
        let from_center = p - self.center;
        let hue = || if from_center.length() < 0.5 { h } else { hue_of(from_center) };
        match (part, self.prefs.style) {
            (Part::Hue, Style::Square) => [along_y(self.bar(), p).min(LAST_HUE), s, v],
            (Part::Hue, _) => [hue(), s, v],
            (Part::Value, _) => [h, s, 1.0 - along_y(self.bar(), p)],
            (Part::Shade, Style::Wheel) => [hue(), (from_center.length() / self.outer).min(1.0), v],
            (Part::Shade, Style::Triangle) => {
                let [pure, white, _] = weights(self.triangle(h), p);
                let v = (pure + white).clamp(0.0, 1.0);
                // Black has no saturation of its own: keep the old one.
                [h, if v > 1e-4 { (pure / v).clamp(0.0, 1.0) } else { s }, v]
            }
            (Part::Shade, _) => {
                let r = self.square();
                [h, ((p.x - r.left()) / r.width()).clamp(0.0, 1.0), 1.0 - along_y(r, p)]
            }
            (Part::Slider(i), _) => {
                let r = self.slider(i);
                set([h, s, v], i, ((p.x - r.left()) / r.width()).clamp(0.0, 1.0))
            }
        }
    }

    /// Where the colour is within the triangle, the square or the wheel.
    fn mark(&self, [h, s, v]: [f32; 3]) -> Pos2 {
        match self.prefs.style {
            Style::Triangle => {
                let [pure, white, black] = self.triangle(h).map(Pos2::to_vec2);
                (pure * (s * v) + white * (v * (1.0 - s)) + black * (1.0 - v)).to_pos2()
            }
            Style::Wheel => self.center + s * self.outer * Vec2::angled(angle(h)),
            _ => self.square().min + self.square().size() * vec2(s, 1.0 - v),
        }
    }
}

/// Red is at the top, and the others follow clockwise.
fn angle(hue: f32) -> f32 {
    (hue - 0.25) * TAU
}

fn hue_of(v: Vec2) -> f32 {
    (v.angle() / TAU + 0.25).rem_euclid(1.0).min(LAST_HUE)
}

fn along_y(r: Rect, p: Pos2) -> f32 {
    ((p.y - r.top()) / r.height()).clamp(0.0, 1.0)
}

/// How much of each corner there is at the point of the triangle that is
/// closest to `p`.
fn weights(t: [Pos2; 3], p: Pos2) -> [f32; 3] {
    let (a, b, q) = (t[1] - t[0], t[2] - t[0], p - t[0]);
    let area = a.x * b.y - a.y * b.x;
    let (v, w) = ((q.x * b.y - q.y * b.x) / area, (a.x * q.y - a.y * q.x) / area);
    if v >= 0.0 && w >= 0.0 && v + w <= 1.0 {
        return [1.0 - v - w, v, w];
    }
    let mut best = (f32::INFINITY, [0.0; 3]);
    for (i, j) in [(0, 1), (1, 2), (2, 0)] {
        let edge = t[j] - t[i];
        let k = ((p - t[i]).dot(edge) / edge.length_sq()).clamp(0.0, 1.0);
        let far = p.distance_sq(t[i] + edge * k);
        if far < best.0 {
            best = (far, [0.0; 3]);
            best.1[i] = 1.0 - k;
            best.1[j] = k;
        }
    }
    best.1
}

/// The colour with one of the sliders at `to`, from 0 to 1.
fn set(mut hsv: [f32; 3], slider: usize, to: f32) -> [f32; 3] {
    match slider {
        0 => hsv[0] = to.min(LAST_HUE),
        1 | 2 => hsv[slider] = to,
        _ => {
            let mut rgb = hsv_to_rgb(hsv);
            rgb[slider - 3] = to;
            return rgb_to_hsv_near(rgb, hsv);
        }
    }
    hsv
}

/// Shows the picker over the whole width. True if it changed the colour.
pub fn show(prefs: &mut PickerPrefs, hsv: &mut [f32; 3], ui: &mut Ui) -> bool {
    let w = ui.available_width();
    let height = match prefs.style {
        Style::Square => (w * 0.62).clamp(110.0, 190.0),
        Style::Sliders => 6.0 * ROW + 6.0,
        // Round ones need more, but the brushes have to keep some room.
        Style::Wheel => (w - 26.0).min(ui.available_height() * 0.4).clamp(110.0, 240.0),
        _ => w.min(ui.available_height() * 0.4).clamp(120.0, 260.0),
    };
    let before = *hsv;
    let (all, r) = ui.allocate_exact_size(vec2(w, height), Sense::click_and_drag());
    r.context_menu(|ui| menu(prefs, ui));
    let shape = Layout::new(*prefs, all);

    let held = r.id.with("held");
    // The right button is for the menu.
    let (origin, right) = ui.input(|i| (i.pointer.press_origin(), i.pointer.secondary_down()));
    match r.interact_pointer_pos().filter(|_| !right && !r.secondary_clicked()) {
        Some(p) => {
            let known = ui.data(|d| d.get_temp::<Option<Part>>(held));
            let part = known.unwrap_or_else(|| shape.part_at(origin.unwrap_or(p)));
            ui.data_mut(|d| d.insert_temp(held, part));
            if let Some(part) = part {
                *hsv = shape.drag(part, p, *hsv);
            }
        }
        None => ui.data_mut(|d| d.remove::<Option<Part>>(held)),
    }
    if prefs.style == Style::Sliders {
        numbers(&shape, hsv, ui);
    }
    paint(&shape, *hsv, ui.painter());
    *hsv != before
}

/// The numbers next to the sliders.
fn numbers(shape: &Layout, hsv: &mut [f32; 3], ui: &mut Ui) {
    for i in 0..6 {
        let rgb = hsv_to_rgb(*hsv);
        let (now, most) = match i {
            0 => (hsv[0], 360.0),
            1 | 2 => (hsv[i], 100.0),
            _ => (rgb[i - 3], 255.0),
        };
        let mut shown = (now * most).round();
        let bar = shape.slider(i);
        let place =
            Rect::from_min_max(pos2(bar.right() + 6.0, bar.top() - 3.0), pos2(shape.all.right(), bar.bottom() + 3.0));
        let field = egui::DragValue::new(&mut shown).speed(0.7).range(0.0..=most).max_decimals(0);
        if ui.put(place, field).changed() {
            *hsv = set(*hsv, i, shown / most);
        }
    }
}

// ---- Painting ----------------------------------------------------------------------

fn color(hsv: [f32; 3]) -> Color32 {
    let c = hsv_to_rgb(hsv).map(to_u8);
    Color32::from_rgb(c[0], c[1], c[2])
}

fn paint(shape: &Layout, hsv: [f32; 3], p: &Painter) {
    let [h, s, v] = hsv;
    match shape.prefs.style {
        Style::Square => {
            shades(shape.square(), h, p);
            strip(shape.bar(), true, 36, |t| color([t.min(LAST_HUE), 1.0, 1.0]), p);
            bar_mark(shape.bar(), h, p);
        }
        Style::Triangle => {
            ring(shape, h, p);
            let corners = shape.triangle(h);
            let mut mesh = Mesh::default();
            for (at, c) in corners.into_iter().zip([color([h, 1.0, 1.0]), Color32::WHITE, Color32::BLACK]) {
                mesh.colored_vertex(at, c);
            }
            mesh.add_triangle(0, 1, 2);
            p.add(Shape::mesh(mesh));
            // Meshes have rough edges. This smooths them.
            p.add(Shape::closed_line(corners.to_vec(), Stroke::new(1.5, theme::PANEL)));
        }
        Style::RingSquare => {
            ring(shape, h, p);
            shades(shape.square(), h, p);
        }
        Style::Wheel => {
            round(shape.center, shape.outer, 0.0, |h, s| color([h, s, 1.0]), p);
            strip(shape.bar(), true, 1, |t| color([h, s, 1.0 - t]), p);
            bar_mark(shape.bar(), 1.0 - v, p);
        }
        Style::Sliders => {
            let rgb = hsv_to_rgb(hsv);
            for i in 0..6 {
                let bar = shape.slider(i);
                let at = pos2(shape.all.left(), bar.center().y);
                p.text(at, Align2::LEFT_CENTER, NAMES[i], FontId::proportional(11.5), theme::DIM);
                strip(bar, false, if i == 0 { 36 } else { 1 }, |t| slider_color(hsv, i, t), p);
                let now = if i < 3 { hsv[i] } else { rgb[i - 3] };
                let x = bar.left() + bar.width() * now.clamp(0.0, 1.0);
                handle(Rect::from_center_size(pos2(x, bar.center().y), vec2(5.0, bar.height() + 4.0)), p);
            }
            return;
        }
    }
    let at = shape.mark(hsv);
    p.circle(at, 6.0, color(hsv), Stroke::new(2.5, Color32::from_black_alpha(140)));
    p.circle_stroke(at, 6.0, Stroke::new(1.5, Color32::WHITE));
}

/// What a slider shows at `t`. The one for the hue always shows pure ones.
fn slider_color(hsv: [f32; 3], slider: usize, t: f32) -> Color32 {
    color(if slider == 0 { [t.min(LAST_HUE), 1.0, 1.0] } else { set(hsv, slider, t) })
}

fn handle(r: Rect, p: &Painter) {
    p.rect_stroke(r.expand(1.0), 2.0, Stroke::new(1.0, Color32::from_black_alpha(140)), StrokeKind::Inside);
    p.rect_stroke(r, 2.0, Stroke::new(1.5, Color32::WHITE), StrokeKind::Inside);
}

fn bar_mark(bar: Rect, t: f32, p: &Painter) {
    handle(Rect::from_center_size(pos2(bar.center().x, bar.top() + bar.height() * t), vec2(bar.width() + 4.0, 5.0)), p);
}

/// Two triangles between the points `i` and `i + 1` of two neighbouring rows.
fn quad(mesh: &mut Mesh, i: usize, row: usize) {
    let (i, row) = (i as u32, row as u32);
    mesh.add_triangle(i, i + 1, i + row);
    mesh.add_triangle(i + 1, i + row, i + row + 1);
}

/// Saturation to the right and brightness upwards.
fn shades(square: Rect, hue: f32, p: &Painter) {
    const N: usize = 24;
    let mut mesh = Mesh::default();
    for y in 0..=N {
        for x in 0..=N {
            let (a, b) = (x as f32 / N as f32, y as f32 / N as f32);
            mesh.colored_vertex(square.min + square.size() * vec2(a, b), color([hue, a, 1.0 - b]));
        }
    }
    for y in 0..N {
        (0..N).for_each(|x| quad(&mut mesh, y * (N + 1) + x, N + 1));
    }
    p.add(Shape::mesh(mesh));
}

/// A bar with a gradient in `n` steps.
fn strip(bar: Rect, upright: bool, n: usize, at: impl Fn(f32) -> Color32, p: &Painter) {
    let mut mesh = Mesh::default();
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let ends = if upright {
            let y = bar.top() + bar.height() * t;
            [pos2(bar.left(), y), pos2(bar.right(), y)]
        } else {
            let x = bar.left() + bar.width() * t;
            [pos2(x, bar.top()), pos2(x, bar.bottom())]
        };
        ends.into_iter().for_each(|e| mesh.colored_vertex(e, at(t)));
    }
    (0..n).for_each(|i| quad(&mut mesh, i * 2, 2));
    p.add(Shape::mesh(mesh));
}

/// A ring, or a disc if `inner` is 0. `at` gets the hue and how far out it is.
fn round(center: Pos2, outer: f32, inner: f32, at: impl Fn(f32, f32) -> Color32, p: &Painter) {
    const N: usize = 120;
    let mut mesh = Mesh::default();
    for i in 0..=N {
        let hue = i as f32 / N as f32;
        for (r, t) in [(inner, 0.0), (outer, 1.0)] {
            mesh.colored_vertex(center + r * Vec2::angled(angle(hue)), at(hue.min(LAST_HUE), t));
        }
    }
    (0..N).for_each(|i| quad(&mut mesh, i * 2, 2));
    p.add(Shape::mesh(mesh));
    // Meshes have rough edges. This smooths them.
    p.circle_stroke(center, outer + 0.5, Stroke::new(2.0, theme::PANEL));
    if inner > 0.0 {
        p.circle_stroke(center, inner - 0.5, Stroke::new(2.0, theme::PANEL));
    }
}

fn ring(shape: &Layout, hue: f32, p: &Painter) {
    round(shape.center, shape.outer, shape.inner, |h, _| color([h, 1.0, 1.0]), p);
    let middle = shape.center + (shape.outer + shape.inner) / 2.0 * Vec2::angled(angle(hue));
    let r = (shape.outer - shape.inner) / 2.0 - 1.0;
    p.circle_stroke(middle, r, Stroke::new(3.0, Color32::from_black_alpha(140)));
    p.circle_stroke(middle, r, Stroke::new(1.5, Color32::WHITE));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shapes() -> impl Iterator<Item = Layout> {
        let all = Rect::from_min_size(pos2(10.0, 20.0), vec2(226.0, 200.0));
        let of = move |style, turns| Layout::new(PickerPrefs { style, turns }, all);
        Style::ALL.into_iter().flat_map(move |s| [of(s, false), of(s, true)])
    }

    fn close(a: [f32; 3], b: [f32; 3]) -> bool {
        a.iter().zip(b).all(|(a, b)| (a - b).abs() < 0.004)
    }

    #[test]
    fn the_mark_is_where_the_colour_is_picked() {
        for shape in shapes().filter(|s| s.prefs.style != Style::Sliders) {
            for c in [[0.0, 0.5, 0.5], [0.3, 1.0, 1.0], [0.7, 0.2, 0.9], [0.55, 0.8, 0.1], [0.9, 0.0, 1.0]] {
                let at = shape.mark(c);
                // At the rim the ring is close, but what counts is what is held.
                let back = shape.drag(Part::Shade, at, c);
                assert!(close(back, c), "{:?}: {c:?} -> {back:?}", shape.prefs);
                if c[1] < 0.9 {
                    assert_eq!(shape.part_at(at), Some(Part::Shade), "{:?}: {c:?}", shape.prefs);
                }
            }
        }
    }

    #[test]
    fn hues_are_found_again() {
        for shape in shapes().filter(|s| matches!(s.prefs.style, Style::Triangle | Style::RingSquare)) {
            for h in [0.0, 0.2, 0.25, 0.6, 0.99] {
                let at = shape.center + (shape.outer + shape.inner) / 2.0 * Vec2::angled(angle(h));
                assert_eq!(shape.part_at(at), Some(Part::Hue));
                assert!(close(shape.drag(Part::Hue, at, [0.5, 0.4, 0.3]), [h, 0.4, 0.3]));
            }
        }
    }

    #[test]
    fn outside_of_it_the_nearest_colour_counts() {
        for shape in shapes() {
            let parts = [Part::Hue, Part::Shade, Part::Value, Part::Slider(0), Part::Slider(4)];
            for part in parts {
                for p in [pos2(-900.0, -900.0), pos2(900.0, -900.0), pos2(120.0, 900.0), shape.center] {
                    let c = shape.drag(part, p, [0.4, 0.5, 0.6]);
                    assert!(c.iter().all(|c| (0.0..=1.0).contains(c)), "{:?} {part:?}: {c:?}", shape.prefs);
                    assert!(c[0] < 1.0);
                }
            }
        }
        let shape = shapes().find(|s| s.prefs.style == Style::Triangle).unwrap();
        let [pure, white, black] = shape.triangle(0.4);
        let beyond = |corner: Pos2| shape.center + (corner - shape.center) * 5.0;
        assert!(close(shape.drag(Part::Shade, beyond(pure), [0.4, 0.1, 0.1]), [0.4, 1.0, 1.0]));
        assert!(close(shape.drag(Part::Shade, beyond(white), [0.4, 0.1, 0.1]), [0.4, 0.0, 1.0]));
        assert!(close(shape.drag(Part::Shade, beyond(black), [0.4, 0.7, 0.1]), [0.4, 0.7, 0.0]));
    }

    #[test]
    fn greys_keep_their_hue_on_the_sliders() {
        let grey = set(set(set([0.6, 0.5, 0.5], 3, 0.2), 4, 0.2), 5, 0.2);
        assert!((grey[1]).abs() < 1e-4 && grey[0] > 0.0);
        assert_eq!(set([0.6, 0.5, 0.0], 2, 0.0)[1], 0.5);
    }

    /// Presses at `from`, drags to `to` and lets go.
    fn drag(style: Style, from: impl Fn(&Layout) -> Pos2, to: impl Fn(&Layout) -> Pos2, c: [f32; 3]) -> [f32; 3] {
        let ctx = egui::Context::default();
        let mut prefs = PickerPrefs { style, turns: false };
        let mut hsv = c;
        let mut all = Rect::NOTHING;
        let mut step = |events: Vec<egui::Event>| {
            let screen = Some(Rect::from_min_size(Pos2::ZERO, vec2(226.0, 600.0)));
            let input = egui::RawInput { screen_rect: screen, events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                let top = ui.cursor().min;
                show(&mut prefs, &mut hsv, ui);
                all = Rect::from_min_max(top, pos2(ui.min_rect().right(), ui.min_rect().bottom()));
            });
            out.textures_delta.clear();
            Layout::new(prefs, all)
        };
        let shape = step(vec![]);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (from, to) = (from(&shape), to(&shape));
        step(vec![egui::Event::PointerMoved(from)]);
        step(vec![button(from, true)]);
        step(vec![egui::Event::PointerMoved(to)]);
        step(vec![button(to, false)]);
        step(vec![]);
        hsv
    }

    #[test]
    fn a_drag_keeps_what_it_took_hold_of() {
        let start = [0.5, 0.4, 0.3];
        let on_ring = |s: &Layout| s.center + (s.outer + s.inner) / 2.0 * Vec2::angled(angle(0.0));
        for style in [Style::Triangle, Style::RingSquare] {
            let across = drag(style, on_ring, |s| s.center + vec2(8.0, 0.0), start);
            assert!(close(across, [0.25, 0.4, 0.3]), "{style:?}: {across:?}");
            let shade = drag(style, |s| s.center, on_ring, start);
            assert_eq!(shade[0], 0.5, "{style:?}");
            assert_ne!(shade, start, "{style:?}");
        }
        let corner = |s: &Layout| s.all.min + vec2(1.0, 1.0);
        assert_eq!(drag(Style::Triangle, corner, |s| s.center, start), start, "nothing is in the corners");
        let slid = drag(Style::Sliders, |s| s.slider(1).center(), |s| s.slider(5).right_center(), start);
        assert!(close(slid, [0.5, 1.0, 0.3]), "{slid:?}");
    }

    #[test]
    fn the_right_button_offers_the_others_and_picks_nothing() {
        let ctx = egui::Context::default();
        let (mut prefs, mut hsv) = (PickerPrefs::default(), [0.5, 0.4, 0.3]);
        let mut step = |events: Vec<egui::Event>| {
            let screen = Some(Rect::from_min_size(Pos2::ZERO, vec2(600.0, 600.0)));
            let input = egui::RawInput { screen_rect: screen, events, ..Default::default() };
            let mut out = ctx.run_ui(input, |ui| {
                show(&mut prefs, &mut hsv, ui);
            });
            out.textures_delta.clear();
            let label = |s: &egui::epaint::ClippedShape| match &s.shape {
                Shape::Text(t) if t.galley.text() == Style::Triangle.label() => Some(t.visual_bounding_rect().center()),
                _ => None,
            };
            (out.shapes.iter().find_map(label), prefs.style, hsv)
        };
        let click = |pos, button| {
            let event = |pressed| egui::Event::PointerButton { pos, button, pressed, modifiers: egui::Modifiers::NONE };
            [vec![egui::Event::PointerMoved(pos)], vec![event(true)], vec![event(false)], vec![], vec![]]
        };
        step(vec![]);
        let mut last = (None, Style::Square, [0.0; 3]);
        for e in click(pos2(60.0, 60.0), egui::PointerButton::Secondary) {
            last = step(e);
        }
        assert_eq!(last.2, [0.5, 0.4, 0.3]);
        for e in click(last.0.expect("the menu is open"), egui::PointerButton::Primary) {
            last = step(e);
        }
        assert_eq!(last, (None, Style::Triangle, [0.5, 0.4, 0.3]));
    }
}

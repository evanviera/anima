//! The values on a node: one row for each, with a diamond for its keys.

use crate::app::App;
use crate::graph::ease_choices;
use crate::keyrows::diamond;
use crate::nodes::dropper;
use crate::theme::{self, Icon};
use anima_core::color::to_u8;
use anima_core::comp::group::{shown, Shown};
use anima_core::comp::{curve_at, gradient_at, Curve, Gradient, Kind, Look, Node, Param, Source, Unit, Value, What};
use anima_core::BlendMode;
use egui::{pos2, vec2, Align2, Color32, FontId, Mesh, PointerButton, Pos2, Rect, Sense, Shape, Stroke, Ui};
use std::sync::Arc;

pub const ROW: f32 = 22.0;
/// Room for the diamond on the right.
const KEY: f32 = 16.0;

/// What was done with a value.
pub enum Change {
    Set(Value),
    /// Pictures are to be chosen.
    Files,
}

/// Whether a value does anything, going by the others of its node.
fn matters(node: &Node, key: &str, frame: i32) -> bool {
    let is = |k: &str| match node.value(k) {
        Some(Value::Number(v)) => v.at(frame).round() as i32,
        Some(Value::Pictures(p)) => p.len() as i32,
        _ => 0,
    };
    match (node.kind, key) {
        (Kind::Picture, "hold" | "after") => is("files") > 1,
        (Kind::Colour, "b" | "b_opacity" | "length" | "x" | "y") => is("type") > 0,
        (Kind::Colour, "angle") => is("type") == 1,
        (Kind::Rim, "angle") => is("round") == 0,
        (Kind::Shadow, "ground") => is("feet") == 0,
        (Kind::Shape, "round") => is("type") == 1,
        (Kind::Glow, "from") => is("type") != 1,
        (Kind::Glare, "rays" | "colour") if is("type") == 1 => false,
        (Kind::Glare, "rays" | "length") => is("type") < 2,
        (Kind::Glare, "disc") => is("type") == 2,
        (Kind::Glare, "streak") => is("type") == 1,
        (Kind::Rays, "speed") => is("shimmer") > 0,
        (Kind::Blur, "angle") => is("type") == 1,
        (Kind::Blur, "x" | "y") => is("type") == 2,
        (Kind::LensBlur, "turn") => !matches!(is("shape"), 0 | 5),
        (Kind::LensBlur, "round") => (1..=4).contains(&is("shape")),
        (Kind::Focus, "x") => is("type") < 2 && (is("type") == 1 || is("turn") != 0),
        (Kind::Focus, "y") => is("type") < 2,
        (Kind::Focus, "turn") => is("type") == 0,
        (Kind::Focus, "focus") => is("type") == 2,
        (Kind::Fringes, "angle") => is("type") == 1,
        (Kind::Fringes, "x" | "y") => is("type") == 0,
        (Kind::Letterbox, "ratio") => is("format") == 5,
        (Kind::Distort, "speed") => is("type") < 2,
        (Kind::Distort, "hold") => is("type") == 2,
        (Kind::Halftone, "ink") => is("mode") < 2,
        (Kind::Halftone, "paper") => is("mode") != 1,
        (Kind::Outline, "place") => is("follow") < 2,
        (Kind::Outline, "gap") => is("follow") == 0,
        (Kind::Outline, "detail") => is("follow") == 2,
        (Kind::Outline, "hold" | "seed") => is("rough") > 0,
        (Kind::Painterly, "hold" | "seed") => is("marks") > 0,
        (Kind::OldFilm, "size") => is("dust") > 0,
        (Kind::OldScreen, "line") => is("lines") > 0,
        (Kind::Echo, "colour") => is("tint") > 0,
        (Kind::Haze, "from" | "to") => is("type") > 0,
        (Kind::Haze, "size" | "drift" | "change" | "seed") => is("uneven") > 0,
        // The place of the socket is a matter of the group.
        (Kind::Entry, "slot") => false,
        _ => true,
    }
}

/// The rows to show: which of the values [`shown`] lists, and how high.
pub fn rows(node: &Node, groups: &[Arc<Look>], frame: i32) -> Vec<(usize, f32)> {
    let all = shown(node, groups);
    // What a group has on show is there because somebody wanted it.
    let all = all.iter().enumerate().filter(|(_, s)| node.kind == Kind::Group || matters(node, s.key, frame));
    all.map(|(i, s)| match (&s.param.what, s.value) {
        (What::Curves, _) => (i, 150.0),
        (What::Gradient, _) => (i, 58.0),
        (_, Value::Palette(p)) => (i, (p.len() as f32 + 1.0) * ROW),
        _ => (i, ROW),
    })
    .collect()
}

/// One row. Returns the new value if it was changed.
pub fn show(app: &App, ui: &mut Ui, rect: Rect, node: u64, this: &Shown, frame: i32) -> Option<Change> {
    let Shown { label: name, param, value, .. } = *this;
    let builder = egui::UiBuilder::new().id_salt((node, this.key)).max_rect(rect);
    let mut ui = ui.new_child(builder);
    let ui = &mut ui;
    let line = rect.shrink2(vec2(0.0, 1.0)).with_max_x(rect.right() - KEY);
    let mut out = None;
    match value {
        Value::Number(k) => {
            if let Some(v) = number(ui, line, param, name, k.at(frame)) {
                let mut k = k.clone();
                k.set(frame, v);
                out = Some(Value::Number(k));
            }
        }
        Value::Colour(k) => {
            label(ui, line, param, name);
            let at =
                Rect::from_min_max(pos2(line.right() - 62.0, line.top()), pos2(line.right() - 20.0, line.bottom()));
            if let Some(c) = swatch(app, ui, at, 0, k.at(frame).map(to_u8)) {
                let mut k = k.clone();
                k.set(frame, c.map(|c| c as f32 / 255.0));
                out = Some(Value::Colour(k));
            }
        }
        Value::Source(s) => out = source(app, ui, line, param, s).map(Value::Source),
        Value::Pictures(list) => {
            let text = match list.as_slice() {
                [] if matches!(param.what, What::Table) => "Choose a file …".to_owned(),
                [] => "Choose files …".to_owned(),
                [one] => one.name.clone(),
                all => format!("{} pictures", all.len()),
            };
            let names: Vec<&str> = list.iter().take(12).map(|f| f.name.as_str()).collect();
            let r = ui.put(rect.shrink2(vec2(0.0, 1.0)), egui::Button::new(text).truncate());
            if r.on_hover_text(format!("{}\n{}", param.tip, names.join("\n")).trim_end().to_owned()).clicked() {
                return Some(Change::Files);
            }
        }
        Value::Curves(c) => out = curves(ui, rect, c).map(|c| Value::Curves(Box::new(c))),
        Value::Gradient(g) => out = gradient(app, ui, rect, g).map(Value::Gradient),
        Value::Palette(p) => {
            let mut p = p.clone();
            let mut changed = false;
            let mut gone = None;
            for (i, (from, to)) in p.iter_mut().enumerate() {
                let y = rect.top() + i as f32 * ROW + 1.0;
                let mut x = rect.left();
                let mut next = |w: f32| {
                    let r = Rect::from_min_size(pos2(x, y), vec2(w, ROW - 2.0));
                    x += w;
                    r
                };
                if let Some(c) = swatch(app, ui, next(42.0), i * 2, *from) {
                    (*from, changed) = (c, true);
                }
                next(20.0);
                let arrow = next(18.0);
                let (c, p, line) = (arrow.center(), ui.painter(), Stroke::new(1.2, theme::DIM));
                let tip = c + vec2(4.0, 0.0);
                p.line_segment([c - vec2(4.0, 0.0), tip], line);
                p.line_segment([tip - vec2(3.0, 3.0), tip], line);
                p.line_segment([tip - vec2(3.0, -3.0), tip], line);
                if let Some(c) = swatch(app, ui, next(42.0), i * 2 + 1, *to) {
                    (*to, changed) = (c, true);
                }
                next(28.0);
                if small(ui, next(20.0), ("remove", i), Icon::Trash, "Remove this pair") {
                    gone = Some(i);
                }
            }
            if let Some(i) = gone {
                p.remove(i);
                changed = true;
            }
            let last = Rect::from_min_size(pos2(rect.left(), rect.bottom() - ROW + 1.0), vec2(rect.width(), ROW - 2.0));
            let tip = "Adds a pair of colours: the one to look for and the one to put in its place";
            if ui.put(last, egui::Button::new("Add a colour")).on_hover_text(tip).clicked() {
                let c = app.prefs.fg.map(to_u8);
                p.push((c, c));
                changed = true;
            }
            out = changed.then_some(Value::Palette(p));
        }
    }
    if value.is_keyed().is_some() {
        let r = Rect::from_min_max(pos2(rect.right() - KEY, rect.top()), rect.max);
        out = key(ui, r, value, frame).or(out);
    }
    out.map(Change::Set)
}

fn label(ui: &Ui, rect: Rect, param: &Param, name: &str) {
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.text(rect.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(11.5), theme::TEXT);
    if !param.tip.is_empty() {
        ui.interact(rect, ui.scope_id().with("label"), Sense::hover()).on_hover_text(param.tip);
    }
}

fn small(ui: &mut Ui, at: Rect, id: impl std::hash::Hash + std::fmt::Debug, icon: Icon, tip: &str) -> bool {
    let at = Rect::from_center_size(at.center(), vec2(18.0, 18.0));
    let r = ui.interact(at, ui.scope_id().with(id), Sense::click());
    theme::paint_icon_button(ui, icon, at, &r, false);
    r.on_hover_text(tip).clicked()
}

/// A colour to click on, and next to it a dropper. `slot` tells the colours of
/// one value apart.
fn swatch(app: &App, ui: &mut Ui, at: Rect, slot: usize, c: [u8; 3]) -> Option<[u8; 3]> {
    let mut new = c;
    ui.scope_builder(egui::UiBuilder::new().max_rect(at.shrink2(vec2(2.0, 1.0))), |ui| {
        ui.spacing_mut().interact_size = at.shrink2(vec2(2.0, 1.0)).size();
        ui.color_edit_button_srgb(&mut new);
    });
    let id = ui.scope_id().with(("dropper", slot));
    let at = Rect::from_center_size(at.right_center() + vec2(10.0, 0.0), vec2(18.0, 18.0));
    let r = ui.interact(at, id, Sense::click());
    let ctx = ui.ctx().clone();
    theme::paint_icon_button(ui, Icon::Picker, at, &r, dropper::waits(&ctx, id));
    let tip =
        "Takes a colour from the drawing: click here, then on the canvas. With Alt it takes the colour of the brush";
    if r.on_hover_text(crate::keys::in_words(tip)).clicked() {
        if ctx.input(|i| i.modifiers.alt) {
            new = app.prefs.fg.map(to_u8);
        } else {
            dropper::toggle(&ctx, id);
        }
    }
    if let Some(c) = dropper::take(&ctx, id) {
        new = c;
    }
    (new != c).then_some(new)
}

/// Many values explain themselves and have no tip.
fn tipped(r: egui::Response, tip: &str) -> egui::Response {
    if tip.is_empty() {
        r
    } else {
        r.on_hover_text(tip)
    }
}

fn number(ui: &mut Ui, line: Rect, param: &Param, name: &str, now: f32) -> Option<f32> {
    let choose = |ui: &mut Ui, text: String, list: &mut dyn FnMut(&mut Ui)| {
        // Values such as "Type" speak for themselves.
        let text = if name == "Type" { text } else { format!("{name}: {text}") };
        ui.scope_builder(egui::UiBuilder::new().max_rect(line), |ui| {
            ui.spacing_mut().interact_size.y = line.height();
            let list = egui::ComboBox::from_id_salt("choice")
                .width(line.width())
                .height(520.0)
                .selected_text(egui::RichText::new(text).size(11.5))
                .truncate()
                .show_ui(ui, |ui| list(ui));
            tipped(list.response, param.tip);
        });
    };
    let mut new = now;
    match param.what {
        What::Number { min, max, unit, .. } => {
            label(ui, line.with_max_x(line.right() - 74.0), param, name);
            let (speed, decimals) = match unit {
                Unit::Pixels => (if max <= 100.0 { 0.2 } else { 1.0 }, 1),
                Unit::Percent | Unit::Degrees => (0.5, 1),
                Unit::Frames | Unit::Whole => (0.05, 0),
                Unit::None if max > 1000.0 => (0.2, 0),
                Unit::None => ((max - min) as f64 / 500.0, 2),
            };
            let field = egui::DragValue::new(&mut new).range(min..=max).speed(speed);
            let field = field.suffix(unit.suffix()).max_decimals(decimals);
            tipped(ui.put(line.with_min_x(line.right() - 72.0), field), param.tip);
        }
        What::Choice { names, .. } => {
            let at = (now.round() as usize).min(names.len() - 1);
            choose(ui, names[at].to_owned(), &mut |ui| {
                for (i, name) in names.iter().enumerate() {
                    if ui.selectable_label(i == at, *name).clicked() {
                        new = i as f32;
                        ui.close();
                    }
                }
            });
        }
        What::Switch(_) => {
            let mut on = now >= 0.5;
            ui.scope_builder(egui::UiBuilder::new().max_rect(line), |ui| {
                ui.spacing_mut().icon_width = 13.0;
                let text = egui::RichText::new(name).size(11.5);
                if tipped(ui.checkbox(&mut on, text), param.tip).changed() {
                    new = on as u8 as f32;
                }
            });
        }
        What::Blend(_) => {
            let at = BlendMode::ALL.get(now.round() as usize).copied().unwrap_or(BlendMode::Normal);
            choose(ui, at.label().to_owned(), &mut |ui| {
                for (i, group) in BlendMode::GROUPS.iter().enumerate() {
                    if i > 0 {
                        ui.separator();
                    }
                    for b in group.iter() {
                        if ui.selectable_label(*b == at, b.label()).clicked() {
                            new = b.index() as f32;
                            ui.close();
                        }
                    }
                }
            });
        }
        _ => {}
    }
    (new != now).then_some(new)
}

fn source(app: &App, ui: &mut Ui, line: Rect, param: &Param, now: &Source) -> Option<Source> {
    let text = match now {
        Source::Shot => "The whole shot".to_owned(),
        Source::Rest => "Layers without a group".to_owned(),
        // The node with the paper that new looks have.
        Source::Group(0) => "Nothing but the paper".to_owned(),
        Source::Group(id) => app.project.group(*id).map_or("A group that is gone".into(), |g| g.name.clone()),
        Source::Layer(name) => format!("Layer {name}"),
    };
    let mut new = None;
    ui.scope_builder(egui::UiBuilder::new().max_rect(line.with_max_x(line.right() + KEY)), |ui| {
        ui.spacing_mut().interact_size.y = line.height();
        egui::ComboBox::from_id_salt("source")
            .width(line.width() + KEY)
            .height(520.0)
            .selected_text(egui::RichText::new(text).size(11.5))
            .truncate()
            .show_ui(ui, |ui| {
                let mut choose = |ui: &mut Ui, s: Source, text: &str| {
                    if ui.selectable_label(*now == s, text).clicked() {
                        new = Some(s);
                        ui.close();
                    }
                };
                choose(ui, Source::Shot, "The whole shot");
                ui.separator();
                for g in &app.project.groups {
                    choose(ui, Source::Group(g.id), &g.name);
                }
                choose(ui, Source::Rest, "Layers without a group");
                ui.separator();
                ui.weak("A single layer or folder");
                let mut seen = std::collections::HashSet::new();
                for l in app.shot().layers.iter().rev().filter(|l| seen.insert(l.name.clone())) {
                    choose(ui, Source::Layer(l.name.clone()), &format!("  {}", l.name));
                }
            })
            .response
            .on_hover_text(param.tip);
    });
    new.filter(|s| s != now)
}

/// The diamond: hollow without keys, filled on a key.
fn key(ui: &mut Ui, at: Rect, value: &Value, frame: i32) -> Option<Value> {
    let r = ui.interact(at, ui.scope_id().with("key"), Sense::click());
    let (keyed, here) = (value.is_keyed() == Some(true), value.has_key(frame));
    let c = pos2(at.right() - 6.0, at.center().y);
    let line = if keyed { theme::ACCENT } else { theme::DIM.gamma_multiply(if r.hovered() { 1.0 } else { 0.5 }) };
    let fill = if here { theme::ACCENT } else { Color32::TRANSPARENT };
    diamond(ui.painter(), c, 4.0, fill, Stroke::new(1.0, line));
    let tip = match (keyed, here) {
        (_, true) => "Remove this key",
        (true, false) => "Set a key here",
        (false, false) => "Set a key, to change this value over time",
    };
    let r = r.on_hover_text(tip);
    let mut new = value.clone();
    if r.clicked() {
        new.toggle_key(frame);
        return Some(new);
    }
    let mut changed = false;
    r.context_menu(|ui| {
        if let Some(now) = value.ease_at(frame) {
            ui.weak("To the next key");
            if let Some(e) = ease_choices(ui, now.into(), false) {
                new.set_ease(frame, e);
                changed = true;
            }
            ui.separator();
        }
        if ui.button(if here { "Remove this key" } else { "Set a key here" }).clicked() {
            new.toggle_key(frame);
            changed = true;
            ui.close();
        }
        if ui.add_enabled(keyed, egui::Button::new("Remove all keys")).clicked() {
            new.clear_keys(frame);
            changed = true;
            ui.close();
        }
    });
    changed.then_some(new)
}

/// Dragged this far out, a point is taken away.
const OUT: f32 = 18.0;

/// Moves point `i` of a list that is in order from left to right. It stays
/// between its neighbours.
fn between<T>(list: &[T], i: usize, x: f32, at: impl Fn(&T) -> f32) -> f32 {
    let low = i.checked_sub(1).map_or(0.0, |i| at(&list[i]));
    let high = list.get(i + 1).map_or(1.0, &at);
    x.clamp(low, high.max(low))
}

pub fn curves(ui: &mut Ui, rect: Rect, curves: &[Curve; 4]) -> Option<[Curve; 4]> {
    let id = ui.scope_id().with("curves");
    let mut channel: usize = ui.data(|d| d.get_temp(id)).unwrap_or(0);
    let colors = [
        theme::TEXT,
        Color32::from_rgb(240, 90, 80),
        Color32::from_rgb(100, 205, 100),
        Color32::from_rgb(110, 150, 255),
    ];
    let w = rect.width() / 4.0;
    for (i, name) in ["All", "Red", "Green", "Blue"].into_iter().enumerate() {
        let tab = Rect::from_min_size(rect.min + vec2(i as f32 * w, 1.0), vec2(w - 2.0, 18.0));
        let r = ui.interact(tab, id.with(i), Sense::click());
        if r.clicked() {
            channel = i;
            ui.data_mut(|d| d.insert_temp(id, channel));
        }
        let fill = if channel == i { theme::HOVER } else { theme::RAISED };
        ui.painter().rect_filled(tab, 3.0, fill);
        ui.painter().text(tab.center(), Align2::CENTER_CENTER, name, FontId::proportional(10.5), colors[i]);
    }
    let graph = Rect::from_min_max(rect.min + vec2(0.0, 22.0), rect.max - vec2(2.0, 4.0));
    let p = ui.painter().clone();
    p.rect_filled(graph, 2.0, theme::SUNKEN);
    for i in 1..4 {
        let k = i as f32 / 4.0;
        let line = Stroke::new(1.0, theme::PANEL);
        p.vline(graph.left() + k * graph.width(), graph.y_range(), line);
        p.hline(graph.x_range(), graph.top() + k * graph.height(), line);
    }
    let to = |(x, y): (f32, f32)| pos2(graph.left() + x * graph.width(), graph.bottom() - y * graph.height());
    let from = |p: Pos2| ((p.x - graph.left()) / graph.width(), (graph.bottom() - p.y) / graph.height());
    for i in (0..4).filter(|i| *i != channel).chain([channel]) {
        let line = |k: usize| {
            let x = k as f32 / 48.0;
            to((x, curve_at(&curves[i], x).clamp(0.0, 1.0)))
        };
        let plain = curves[i] == [(0.0, 0.0), (1.0, 1.0)];
        if i == channel || !plain {
            let color = if i == channel { colors[i] } else { colors[i].gamma_multiply(0.35) };
            p.add(Shape::line((0..=48).map(line).collect(), Stroke::new(1.3, color)));
        }
    }
    let list = &curves[channel];
    let r = ui.interact(graph.expand(3.0), id.with("graph"), Sense::click_and_drag());
    let near = |q: Pos2| {
        let far = |i: usize| to(list[i]).distance(q);
        (0..list.len()).min_by(|a, b| far(*a).total_cmp(&far(*b))).filter(|i| far(*i) < 8.0)
    };
    for (i, pt) in list.iter().enumerate() {
        let hot = r.hover_pos().and_then(near) == Some(i);
        p.circle(to(*pt), if hot { 4.0 } else { 3.0 }, colors[channel], Stroke::new(1.0, theme::LINE));
    }
    let mut new = curves.clone();
    let line = &mut new[channel];
    let held = id.with("held");
    let pos = r.interact_pointer_pos();
    if ui.input(|i| i.pointer.primary_pressed()) && r.is_pointer_button_down_on() {
        let at = pos?;
        let i = near(at).unwrap_or_else(|| {
            let (x, y) = from(at);
            let i = line.iter().position(|q| q.0 > x).unwrap_or(line.len());
            line.insert(i, (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)));
            i
        });
        ui.data_mut(|d| d.insert_temp(held, i));
    } else if r.dragged_by(PointerButton::Primary) {
        let i: usize = ui.data(|d| d.get_temp(held))?;
        let (at, (x, y)) = (pos?, from(pos?));
        if i < line.len() {
            if !graph.expand(OUT).contains(at) && line.len() > 1 {
                line.remove(i);
                ui.data_mut(|d| d.insert_temp(held, usize::MAX));
            } else {
                line[i] = (between(line, i, x, |p| p.0), y.clamp(0.0, 1.0));
            }
        }
    } else if r.secondary_clicked() && line.len() > 1 {
        line.remove(near(pos?)?);
    }
    (new != *curves).then_some(new)
}

pub fn gradient(app: &App, ui: &mut Ui, rect: Rect, stops: &Gradient) -> Option<Gradient> {
    let id = ui.scope_id().with("gradient");
    let strip = Rect::from_min_size(rect.min + vec2(5.0, 2.0), vec2(rect.width() - 12.0, 16.0));
    let color = |c: [f32; 3]| {
        let c = c.map(to_u8);
        Color32::from_rgb(c[0], c[1], c[2])
    };
    let mut mesh = Mesh::default();
    const N: u32 = 64;
    for i in 0..=N {
        let x = i as f32 / N as f32;
        let c = color(gradient_at(stops, x));
        mesh.colored_vertex(pos2(strip.left() + x * strip.width(), strip.top()), c);
        mesh.colored_vertex(pos2(strip.left() + x * strip.width(), strip.bottom()), c);
        if i > 0 {
            let k = i * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    let p = ui.painter().clone();
    p.add(mesh);
    let at = |i: usize| pos2(strip.left() + stops[i].0 * strip.width(), strip.bottom() + 5.0);
    let mut held: usize = ui.data(|d| d.get_temp(id)).unwrap_or(0).min(stops.len() - 1);
    for (i, s) in stops.iter().enumerate() {
        let line = if i == held { Stroke::new(1.5, theme::ACCENT) } else { Stroke::new(1.0, theme::TEXT) };
        let points = [vec2(0.0, -5.0), vec2(4.5, 1.0), vec2(4.5, 6.0), vec2(-4.5, 6.0), vec2(-4.5, 1.0)];
        p.add(Shape::convex_polygon(points.map(|d| at(i) + d).to_vec(), color(s.1), line));
    }
    let area = Rect::from_min_max(strip.min - vec2(5.0, 0.0), strip.max + vec2(5.0, 13.0));
    let r = ui.interact(area, id.with("strip"), Sense::click_and_drag());
    let mut new = stops.clone();
    let pos = r.interact_pointer_pos();
    let x = |p: Pos2| ((p.x - strip.left()) / strip.width()).clamp(0.0, 1.0);
    let gone = id.with("gone");
    if let (true, Some(p)) = (ui.input(|i| i.pointer.primary_pressed()) && r.is_pointer_button_down_on(), pos) {
        let far = |i: usize| (at(i).x - p.x).abs();
        let near = (0..stops.len()).min_by(|a, b| far(*a).total_cmp(&far(*b))).filter(|i| far(*i) < 7.0);
        held = near.unwrap_or_else(|| {
            let i = new.iter().position(|s| s.0 > x(p)).unwrap_or(new.len());
            new.insert(i, (x(p), gradient_at(stops, x(p))));
            i
        });
        ui.data_mut(|d| d.insert_temp(gone, false));
    } else if let (true, Some(p)) = (r.dragged_by(PointerButton::Primary), pos) {
        if !ui.data(|d| d.get_temp(gone)).unwrap_or(false) {
            if !area.expand(OUT).contains(p) && new.len() > 1 {
                new.remove(held);
                held = 0;
                ui.data_mut(|d| d.insert_temp(gone, true));
            } else {
                new[held].0 = between(&new, held, x(p), |s| s.0);
            }
        }
    }
    ui.data_mut(|d| d.insert_temp(id, held));
    // The chosen step in detail.
    let line = Rect::from_min_max(pos2(rect.left(), rect.top() + 36.0), rect.max);
    let i = held.min(new.len() - 1);
    if let Some(c) = swatch(app, ui, Rect::from_min_size(line.min, vec2(50.0, 20.0)), i, new[i].1.map(to_u8)) {
        new[i].1 = c.map(|c| c as f32 / 255.0);
    }
    let mut percent = new[i].0 * 100.0;
    let field = egui::DragValue::new(&mut percent).range(0.0..=100.0).speed(0.3).suffix(" %").max_decimals(1);
    let place = Rect::from_min_size(pos2(line.right() - 72.0, line.top()), vec2(70.0, 20.0));
    if ui.put(place, field).on_hover_text("Where this colour is").changed() {
        new[i].0 = between(&new, i, percent / 100.0, |s| s.0);
    }
    (new != *stops).then_some(new)
}

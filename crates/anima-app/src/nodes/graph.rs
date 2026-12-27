//! The surface with the nodes and the links between them.

use super::values::{self, Change, ROW};
use super::Menu;
use crate::app::App;
use crate::glide::{closer, Step, View};
use crate::theme::{self, Icon};
use anima_core::comp::{group, Backdrop, Family, Kind, Link, Look, Node};
use egui::emath::TSTransform;
use egui::epaint::CubicBezierShape;
use egui::{
    pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, LayerId, PointerButton, Pos2, Rect, Sense, Shape, Stroke,
    StrokeKind, Ui, Vec2,
};
use std::collections::HashMap;
use std::sync::Arc;

pub const WIDTH: f32 = 196.0;
const HEAD: f32 = 24.0;
/// How far around a socket a link snaps to it.
const SNAP: f32 = 16.0;

/// What a drag does. Places are those of the graph, not of the screen.
#[derive(Clone)]
pub enum Gesture {
    Move {
        start: Pos2,
        nodes: Vec<(u64, [f32; 2])>,
        frames: Vec<(u64, [f32; 4])>,
        /// Goes with the pointer until the next click, without a button held.
        free: bool,
        moved: bool,
    },
    Resize {
        id: u64,
        start: Pos2,
        rect: [f32; 4],
    },
    Box {
        start: Pos2,
        /// Selected before.
        keep: Vec<u64>,
    },
    /// A new link, from an output or backwards from an input.
    Link {
        start: Pos2,
        end: End,
    },
}

/// The end of a link that is there already.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum End {
    From(u64),
    To(u64, usize),
}

/// Where the parts of a node are.
struct Place {
    rect: Rect,
    /// Rows of values: which one, and where.
    values: Vec<(usize, Rect)>,
    /// The number of each socket, and where it is.
    inputs: Vec<(usize, Pos2)>,
    output: Option<Pos2>,
}

impl Place {
    fn socket(&self, input: usize) -> Option<Pos2> {
        self.inputs.iter().find(|s| s.0 == input).map(|s| s.1)
    }
}

fn place(node: &Node, groups: &[Arc<Look>], frame: i32) -> Place {
    let min = pos2(node.pos[0], node.pos[1]);
    let sockets: Vec<usize> = group::sockets(node, groups).iter().map(|s| s.0).collect();
    let gives = node.kind != Kind::Output;
    if node.kind == Kind::Reroute {
        let rect = Rect::from_min_size(min, vec2(22.0, 16.0));
        return Place {
            rect,
            values: Vec::new(),
            inputs: vec![(0, rect.left_center() + vec2(4.0, 0.0))],
            output: Some(rect.right_center() - vec2(4.0, 0.0)),
        };
    }
    let mut y = min.y + HEAD;
    if node.folded {
        // All sockets on the title.
        let n = sockets.len() as f32;
        let rect = Rect::from_min_size(min, vec2(WIDTH * 0.8, HEAD.max(n * 9.0 + 4.0)));
        let at = |i: usize| pos2(rect.left(), rect.center().y + (i as f32 - (n - 1.0) / 2.0) * 9.0);
        return Place {
            rect,
            values: Vec::new(),
            inputs: sockets.into_iter().enumerate().map(|(i, s)| (s, at(i))).collect(),
            output: gives.then_some(rect.right_center()),
        };
    }
    y += 3.0;
    let first = y + ROW / 2.0;
    let lines = sockets.len().max(gives as usize);
    let inputs = sockets.into_iter().enumerate().map(|(i, s)| (s, pos2(min.x, first + i as f32 * ROW))).collect();
    y += lines as f32 * ROW + 2.0;
    let mut rows = Vec::new();
    for (i, h) in values::rows(node, groups, frame) {
        rows.push((i, Rect::from_min_max(pos2(min.x + 10.0, y), pos2(min.x + WIDTH - 6.0, y + h))));
        y += h;
    }
    let rect = Rect::from_min_max(min, pos2(min.x + WIDTH, y + 5.0));
    Place { rect, values: rows, inputs, output: gives.then_some(pos2(rect.right(), first)) }
}

/// The colour of a kind's title.
fn tint(kind: Kind) -> Color32 {
    match kind.spec().family {
        Family::InOut => Color32::from_rgb(92, 52, 54),
        Family::Combine => Color32::from_rgb(82, 76, 44),
        Family::Colour => Color32::from_rgb(88, 66, 36),
        Family::Light => Color32::from_rgb(96, 84, 40),
        Family::Blur => Color32::from_rgb(54, 62, 96),
        Family::Camera => Color32::from_rgb(76, 54, 96),
        Family::Finish => Color32::from_rgb(40, 82, 78),
        Family::Style => Color32::from_rgb(92, 50, 78),
        Family::Time => Color32::from_rgb(38, 74, 98),
        Family::Group => Color32::from_rgb(44, 88, 52),
        Family::Layout => Color32::from_rgb(60, 62, 68),
    }
}

fn curve(a: Pos2, b: Pos2) -> [Pos2; 4] {
    let d = ((b.x - a.x).abs() * 0.5).max(24.0).min(a.distance(b));
    [a, a + vec2(d, 0.0), b - vec2(d, 0.0), b]
}

fn far_from_curve(points: [Pos2; 4], p: Pos2) -> f32 {
    let c = CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, Stroke::NONE);
    let on: Vec<Pos2> = (0..=24).map(|i| c.sample(i as f32 / 24.0)).collect();
    on.windows(2)
        .map(|w| {
            let d = w[1] - w[0];
            let t = ((p - w[0]).dot(d) / d.length_sq().max(1e-6)).clamp(0.0, 1.0);
            (w[0] + d * t).distance(p)
        })
        .fold(f32::MAX, f32::min)
}

/// How close to the middle of `zone` a curve comes, if it runs through it. It
/// may also lie in it altogether.
fn under(points: [Pos2; 4], zone: Rect) -> Option<f32> {
    let c = CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, Stroke::NONE);
    let on = (0..=64).map(|i| c.sample(i as f32 / 64.0)).filter(|p| zone.contains(*p));
    on.map(|p| p.distance(zone.center())).min_by(f32::total_cmp)
}

/// Moves a node and all that follows it to the right, if it would lie on the
/// one before it.
fn make_room(look: &mut Look, before: u64, node: u64) {
    let (Some(a), Some(b)) = (look.node(before), look.node(node)) else { return };
    let wide = if a.kind == Kind::Reroute { 0.0 } else { WIDTH };
    let by = a.pos[0] + wide + 36.0 - b.pos[0];
    if by <= 0.0 {
        return;
    }
    let mut follow = vec![node];
    let mut i = 0;
    while i < follow.len() {
        let next = look.links.iter().filter(|l| l.from == follow[i]).map(|l| l.to);
        let next: Vec<u64> = next.filter(|n| !follow.contains(n)).collect();
        follow.extend(next);
        i += 1;
    }
    look.nodes.iter_mut().filter(|n| follow.contains(&n.id)).for_each(|n| n.pos[0] += by);
}

fn rect_of(b: &Backdrop) -> Rect {
    Rect::from_min_size(pos2(b.rect[0], b.rect[1]), vec2(b.rect[2], b.rect[3]))
}

/// What the graph takes up.
pub fn bounds(look: &Look, groups: &[Arc<Look>], only: &[u64], frame: i32) -> Option<Rect> {
    let of = |id: u64| only.is_empty() || only.contains(&id);
    let nodes = look.nodes.iter().filter(|n| of(n.id)).map(|n| place(n, groups, frame).rect);
    let frames = look.backdrops.iter().filter(|b| of(b.id)).map(rect_of);
    nodes.chain(frames).reduce(|a, b| a.union(b))
}

/// The socket that a link goes to if nobody says which.
pub fn first_socket(node: &Node, groups: &[Arc<Look>]) -> Option<usize> {
    group::sockets(node, groups).first().map(|s| s.0)
}

impl App {
    /// The place in the graph for a point on screen.
    pub fn in_graph(&self, p: Pos2) -> Pos2 {
        let n = &self.nodes;
        n.pan.to_pos2() + (p - n.area.center()) / n.zoom
    }

    /// Selected nodes and frames go with the pointer from now on, also without
    /// a button held down if `free`. New ones are moved in the same step that
    /// made them.
    pub fn grab_nodes(&mut self, start: Pos2, free: bool, new: bool) {
        let Some(look) = self.graph().cloned() else { return };
        let picked = &self.nodes.selected;
        let frames: Vec<&Backdrop> = look.backdrops.iter().filter(|b| picked.contains(&b.id)).collect();
        let frame = self.cursor.frame as i32;
        // What lies in a frame moves with it.
        let inside = |n: &Node| {
            let c = place(n, &self.project.node_groups, frame).rect.center();
            frames.iter().any(|b| rect_of(b).contains(c))
        };
        let nodes: Vec<_> =
            look.nodes.iter().filter(|n| picked.contains(&n.id) || inside(n)).map(|n| (n.id, n.pos)).collect();
        let frames: Vec<_> = frames.into_iter().map(|b| (b.id, b.rect)).collect();
        if !nodes.is_empty() || !frames.is_empty() {
            self.nodes.drag_id += !new as u64;
            self.nodes.gesture = Some(Gesture::Move { start, nodes, frames, free, moved: new });
        }
    }

    fn drag_nodes(&mut self, at: Pos2) {
        let key = self.nodes.key();
        let Some(Gesture::Move { start, nodes, frames, moved, .. }) = &mut self.nodes.gesture else { return };
        let by = at - *start;
        if by.length() * self.nodes.zoom < 3.0 && !*moved {
            return;
        }
        let first = !std::mem::replace(moved, true);
        let (nodes, frames) = (nodes.clone(), frames.clone());
        self.edit_look("Move nodes", key, |l| {
            for (id, pos) in &nodes {
                if let Some(n) = l.node_mut(*id) {
                    n.pos = [(pos[0] + by.x).round(), (pos[1] + by.y).round()];
                }
            }
            for (id, r) in &frames {
                if let Some(b) = l.backdrops.iter_mut().find(|b| b.id == *id) {
                    b.rect = [(r[0] + by.x).round(), (r[1] + by.y).round(), r[2], r[3]];
                }
            }
            if first {
                // Over the others from now on.
                l.nodes.sort_by_key(|n| nodes.iter().any(|m| m.0 == n.id));
            }
        });
    }

    /// The link that a single node would be put into where it is now.
    fn link_under(&self, look: &Look, places: &HashMap<u64, Place>, id: u64) -> Option<Link> {
        let node = look.node(id)?;
        let first = first_socket(node, &self.project.node_groups)?;
        let free = !look.links.iter().any(|l| l.from == id || (l.to == id && l.input == first));
        if !free || node.kind == Kind::Output {
            return None;
        }
        // The link may run through the title or through the sockets below it.
        let rect = places.get(&id)?.rect;
        let zone = rect.with_max_y(rect.bottom().min(rect.top() + 64.0)).expand2(vec2(0.0, 6.0));
        let near = |l: &Link| {
            let (a, b) = (places.get(&l.from)?.output?, places.get(&l.to)?.socket(l.input)?);
            under(curve(a, b), zone)
        };
        let near = look.links.iter().filter_map(|l| Some((near(l)?, *l)));
        near.min_by(|a, b| a.0.total_cmp(&b.0)).map(|(_, l)| l)
    }
}

pub fn show(app: &mut App, ui: &mut Ui, area: Rect) {
    app.nodes.area = area;
    app.nodes.path = app.open_groups();
    let Some(look) = app.graph().cloned() else { return };
    let groups = app.project.node_groups.clone();
    let ctx = ui.ctx().clone();
    let frame = app.cursor.frame as i32;
    if app.nodes.fit != Some(look.id) && area.width() > 50.0 {
        app.nodes.fit = Some(look.id);
        if !std::mem::take(&mut app.nodes.keep) {
            app.nodes.selected.clear();
        }
        app.nodes.rename_look = None;
        app.nodes.gesture = None;
        app.fit_nodes(&[]);
    }
    let ids = |id: &u64| look.node(*id).is_some() || look.backdrops.iter().any(|b| b.id == *id);
    app.nodes.selected.retain(ids);

    let painter = ui.painter_at(area);
    painter.rect_filled(area, 0.0, Color32::from_rgb(24, 25, 28));
    navigate(app, ui, area);

    // Everything on the surface is drawn as it is at a zoom of 1, on a layer
    // that is scaled as a whole.
    let zoom = app.nodes.zoom;
    let t = TSTransform::new(area.center().to_vec2() - app.nodes.pan * zoom, zoom);
    let layer = LayerId::new(ui.layer_id().order, Id::unique("node-graph"));
    ctx.set_sublayer(ui.layer_id(), layer);
    let seen = t.inverse() * area;
    let mut surface = ui.new_child(egui::UiBuilder::new().layer_id(layer).max_rect(seen));
    let ui = &mut surface;
    ui.set_clip_rect(seen);
    ctx.set_transform_layer(layer, t);

    let (pointer, mods) = ui.input(|i| (i.pointer.latest_pos(), i.modifiers));
    let at = pointer.map(|p| t.inverse() * p);
    let free = matches!(app.nodes.gesture, Some(Gesture::Move { free: true, .. }));

    let back = ui.interact(seen, Id::unique("graph-back"), Sense::click_and_drag());
    dots(ui, seen, zoom);
    let places: HashMap<u64, Place> = look.nodes.iter().map(|n| (n.id, place(n, &groups, frame))).collect();

    for b in &look.backdrops {
        backdrop(app, ui, b, free);
    }
    // Links, with those in use on top.
    let into = match &app.nodes.gesture {
        Some(Gesture::Move { nodes, moved: true, .. }) if nodes.len() == 1 => {
            app.link_under(&look, &places, nodes[0].0)
        }
        _ => None,
    };
    let mut over = None;
    for l in &look.links {
        let ends = (places.get(&l.from).and_then(|p| p.output), places.get(&l.to).and_then(|p| p.socket(l.input)));
        let (Some(a), Some(b)) = ends else { continue };
        let points = curve(a, b);
        if back.hovered() && at.is_some_and(|p| far_from_curve(points, p) < 7.0 / zoom.min(1.0)) {
            over = Some(*l);
        }
        let lit = into == Some(*l) || [l.from, l.to].iter().any(|n| app.nodes.selected.contains(n));
        let muted = look.node(l.to).is_some_and(|n| n.muted) || look.node(l.from).is_some_and(|n| n.muted);
        let color = match (lit, over == Some(*l)) {
            (true, _) => theme::ACCENT,
            (_, true) => theme::TEXT,
            _ => theme::DIM.gamma_multiply(if muted { 0.5 } else { 0.9 }),
        };
        wire(ui, points, color);
    }
    if over.is_some() {
        ctx.set_cursor_icon(CursorIcon::PointingHand);
    }

    for n in &look.nodes {
        let p = &places[&n.id];
        if seen.intersects(p.rect.expand(12.0)) {
            node(app, ui, &look, n, p, free);
        }
    }

    background(app, &back, over, at, mods, free);
    if let (Some(g), Some(at)) = (app.nodes.gesture.clone(), at) {
        gesture(app, ui, &look, &places, g, at, into);
    }
    // The widgets know the layer by its scale. What they painted moves to the
    // surface below, where text can be set in the size it has on screen.
    let painted = ctx.graphics_mut(|g| std::mem::take(g.entry(layer)));
    for s in painted.all_entries() {
        let clip = painter.clip_rect().intersect(t * s.clip_rect);
        painter.with_clip_rect(clip).add(scaled(&painter, s.shape.clone(), t));
    }
}

/// Like `Shape::transform`, but with text that stays sharp.
fn scaled(p: &egui::Painter, shape: Shape, t: TSTransform) -> Shape {
    match shape {
        Shape::Vec(v) => Shape::Vec(v.into_iter().map(|s| scaled(p, s, t)).collect()),
        Shape::Text(mut s) => {
            let z = t.scaling;
            let mut job = (*s.galley.job).clone();
            for part in &mut job.sections {
                part.leading_space *= z;
                // In steps, or a slow zoom would fill the memory with letters.
                part.format.font_id.size = (part.format.font_id.size * z * 4.0).round().max(1.0) / 4.0;
                part.format.extra_letter_spacing *= z;
                part.format.line_height = part.format.line_height.map(|h| h * z);
            }
            job.first_row_min_height *= z;
            // What fitted has to fit again.
            let one = s.galley.rows.len() <= 1 && !s.galley.elided;
            job.wrap.max_width = if one { f32::INFINITY } else { job.wrap.max_width * z };
            s.galley = p.layout_job(job);
            s.pos = t * s.pos;
            s.underline.width *= z;
            Shape::Text(s)
        }
        mut other => {
            other.transform(t);
            other
        }
    }
}

fn dots(ui: &Ui, seen: Rect, zoom: f32) {
    let step = if zoom > 0.6 { 24.0 } else { 96.0 };
    if zoom < 0.2 {
        return;
    }
    let (x0, y0) = ((seen.left() / step).floor() as i32, (seen.top() / step).floor() as i32);
    let (x1, y1) = ((seen.right() / step) as i32 + 1, (seen.bottom() / step) as i32 + 1);
    let mut mesh = egui::Mesh::default();
    let size = Vec2::splat(1.3 / zoom.min(1.0));
    for (x, y) in (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| (x, y))) {
        mesh.add_colored_rect(Rect::from_center_size(pos2(x as f32 * step, y as f32 * step), size), theme::RAISED);
    }
    ui.painter().add(mesh);
}

fn wire(ui: &Ui, points: [Pos2; 4], color: Color32) {
    let line = |w: f32, c: Color32| CubicBezierShape::from_points_stroke(points, false, Color32::TRANSPARENT, (w, c));
    ui.painter().add(line(4.5, Color32::from_black_alpha(110)));
    ui.painter().add(line(2.0, color));
}

/// Wheel and touch pad as on the canvas.
fn navigate(app: &mut App, ui: &Ui, area: Rect) {
    let zoom_at = |app: &mut App, at: Pos2, f: f32| {
        let before = app.in_graph(at);
        app.nodes.zoom = (app.nodes.zoom * f).clamp(0.15, 2.0);
        app.nodes.pan += before - app.in_graph(at);
    };
    match app.glide.step(View::Nodes, area) {
        Some(Step::Pan(by)) => app.nodes.pan -= by / app.nodes.zoom,
        Some(Step::Zoom(from, by)) => zoom_at(app, from, closer(by.x + by.y)),
        None => {}
    }
    let Some(at) = ui.input(|i| i.pointer.latest_pos()) else { return };
    if !app.nodes.hovered || !area.contains(at) {
        return;
    }
    let zoom_by = |app: &mut App, f: f32| zoom_at(app, at, f);
    for e in ui.input(|i| i.events.clone()) {
        match e {
            egui::Event::MouseWheel { unit, delta, modifiers, .. } => {
                let fine = unit == egui::MouseWheelUnit::Point;
                if fine && !modifiers.command {
                    app.nodes.pan -= delta / app.nodes.zoom;
                } else if delta.y != 0.0 {
                    let steps = if fine { delta.y / 60.0 } else { delta.y.clamp(-4.0, 4.0) };
                    zoom_by(app, 1.15f32.powf(steps));
                }
            }
            egui::Event::Zoom(f) => zoom_by(app, f),
            _ => {}
        }
    }
}

fn backdrop(app: &mut App, ui: &mut Ui, b: &Backdrop, free: bool) {
    let rect = rect_of(b);
    let color = Color32::from_rgb(b.colour[0], b.colour[1], b.colour[2]);
    let selected = app.nodes.selected.contains(&b.id);
    let p = ui.painter().clone();
    p.rect_filled(rect, 6.0, color.gamma_multiply(0.28));
    let title = rect.with_max_y(rect.top() + 24.0);
    p.rect_filled(title, 6.0, color.gamma_multiply(0.55));
    let line = if selected { Stroke::new(1.5, theme::ACCENT) } else { Stroke::new(1.0, color.gamma_multiply(0.8)) };
    p.rect_stroke(rect, 6.0, line, StrokeKind::Inside);

    let r = ui.interact(title, Id::unique(("frame", b.id)), Sense::click_and_drag());
    let corner = Rect::from_min_max(rect.max - Vec2::splat(16.0), rect.max);
    let c = ui.interact(corner, Id::unique(("frame-size", b.id)), Sense::drag());
    for k in [4.0, 8.0, 12.0] {
        p.line_segment([rect.max - vec2(k, 3.0), rect.max - vec2(3.0, k)], (1.0, theme::DIM));
    }
    if c.hovered() || c.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::ResizeNwSe);
    }
    if c.drag_started() {
        if let Some(start) = c.interact_pointer_pos() {
            app.nodes.drag_id += 1;
            app.nodes.gesture = Some(Gesture::Resize { id: b.id, start, rect: b.rect });
        }
    }
    if !name_field(app, ui, b.id, title.shrink2(vec2(6.0, 3.0)), "Rename frame") {
        let at = title.left_center() + vec2(10.0, 0.0);
        let clip = p.with_clip_rect(title.intersect(p.clip_rect()));
        clip.text(at, Align2::LEFT_CENTER, &b.name, FontId::proportional(13.0), theme::TEXT);
    }
    if r.double_clicked() {
        app.nodes.rename = Some((b.id, b.name.clone(), true));
    }
    pick(app, ui, &r, b.id, free);
    r.context_menu(|ui| {
        if ui.button("Rename").clicked() {
            app.nodes.rename = Some((b.id, b.name.clone(), true));
            ui.close();
        }
        ui.menu_button("Colour", |ui| {
            for (name, c) in theme::TAG_NAMES.iter().zip(theme::TAGS) {
                let r = ui.button(format!("      {}", if *name == "None" { "Grey" } else { name }));
                ui.painter().circle_filled(r.rect.left_center() + vec2(13.0, 0.0), 5.0, c);
                if r.clicked() {
                    let id = b.id;
                    app.edit_look("Frame colour", 0, |l| {
                        if let Some(b) = l.backdrops.iter_mut().find(|b| b.id == id) {
                            b.colour = [c.r(), c.g(), c.b()];
                        }
                    });
                    ui.close();
                }
            }
        });
        if ui.button("Remove the frame, keep the nodes").clicked() {
            app.edit_look("Remove frame", 0, |l| l.remove(&[b.id], false));
            ui.close();
        }
    });
}

/// Selecting and dragging, for nodes and frames alike.
fn pick(app: &mut App, ui: &Ui, r: &egui::Response, id: u64, free: bool) {
    if free {
        return;
    }
    let mods = ui.input(|i| i.modifiers);
    let sel = &mut app.nodes.selected;
    let pressed = ui.input(|i| i.pointer.any_pressed()) && r.is_pointer_button_down_on();
    if pressed && !sel.contains(&id) {
        if !mods.shift {
            sel.clear();
        }
        sel.push(id);
        app.nodes.fresh = true;
    } else if pressed {
        app.nodes.fresh = false;
    }
    if r.clicked() && !app.nodes.fresh {
        // A click on something selected, without moving it.
        if mods.shift {
            app.nodes.selected.retain(|s| *s != id);
        } else {
            app.nodes.selected = vec![id];
        }
    }
    if r.clicked() && mods.command && mods.shift {
        app.view_node(Some(id));
    }
    if r.drag_started_by(PointerButton::Primary) {
        let origin = ui.input(|i| i.pointer.press_origin());
        if let Some(o) = origin {
            let at = app.in_graph(o);
            app.grab_nodes(at, false, false);
        }
    }
}

/// Text field in place of a name. False if this one is not being renamed.
fn name_field(app: &mut App, ui: &mut Ui, id: u64, rect: Rect, label: &str) -> bool {
    let Some((_, text, fresh)) = app.nodes.rename.as_mut().filter(|r| r.0 == id) else { return false };
    let field = egui::TextEdit::singleline(text).font(FontId::proportional(12.0)).margin(vec2(4.0, 1.0));
    let r = ui.put(rect, field);
    if std::mem::take(fresh) {
        r.request_focus();
        theme::select_all(ui.ctx(), r.id, app.nodes.rename.as_ref().map_or(0, |r| r.1.chars().count()));
    } else if r.lost_focus() {
        let (_, text, _) = app.nodes.rename.take().expect("it is there");
        if !ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            let text = text.trim().to_owned();
            // Such a node goes by the name of its group.
            let group = app.graph().and_then(|l| l.node(id)?.group.as_ref().map(|g| g.id));
            if let Some(g) = group.filter(|_| !text.is_empty()) {
                app.edit("Rename node group", |p, _| p.graph_mut(g).into_iter().for_each(|g| g.name = text.clone()));
                return true;
            }
            app.edit_look(label, 0, |l| {
                if let Some(n) = l.node_mut(id) {
                    n.name = text.clone();
                } else if let Some(b) = l.backdrops.iter_mut().find(|b| b.id == id) {
                    b.name = text.clone();
                }
            });
        }
    }
    true
}

fn node(app: &mut App, ui: &mut Ui, look: &Look, n: &Node, place: &Place, free: bool) {
    let rect = place.rect;
    let groups = app.project.node_groups.clone();
    let sockets = group::sockets(n, &groups);
    let selected = app.nodes.selected.contains(&n.id);
    let viewed = app.preview.node == Some(app.nodes.whole_id(n.id));
    let frame = app.cursor.frame as i32;
    let r = ui.interact(rect, Id::unique(("node", n.id)), Sense::click_and_drag());
    let p = ui.painter().clone();
    let bend = n.kind == Kind::Reroute;
    if bend {
        let color = if selected { theme::ACCENT } else { theme::DIM };
        p.line_segment([place.inputs[0].1, rect.right_center()], (2.0, color));
    } else {
        p.rect_filled(rect.translate(vec2(2.0, 3.0)).expand(1.0), 7.0, Color32::from_black_alpha(70));
        p.rect_filled(rect, 6.0, Color32::from_rgb(42, 44, 49));
        let head = rect.with_max_y(rect.top() + HEAD);
        let fill = tint(n.kind).gamma_multiply(if n.muted { 0.5 } else { 1.0 });
        p.rect_filled(if n.folded { rect } else { head }, 6.0, fill);
        if !n.folded {
            p.rect_filled(head.with_min_y(head.bottom() - 6.0), 0.0, fill);
        }
        let line = match (viewed, selected) {
            (true, _) => Stroke::new(2.0, Color32::from_rgb(110, 200, 120)),
            (_, true) => Stroke::new(1.5, theme::ACCENT),
            _ => Stroke::new(1.0, Color32::from_rgb(62, 65, 71)),
        };
        p.rect_stroke(rect, 6.0, line, StrokeKind::Outside);
        title(app, ui, n, head, viewed);
        if n.muted {
            let y = head.center().y;
            p.hline(head.left() + 22.0..=head.right() - 26.0, y, Stroke::new(1.0, theme::TEXT));
        }
    }
    pick(app, ui, &r, n.id, free);
    if r.hovered() && !free {
        ui.ctx().set_cursor_icon(CursorIcon::Default);
    }

    if !bend && !n.folded {
        for ((i, name), (_, at)) in sockets.iter().zip(&place.inputs) {
            let at = *at + vec2(11.0, 0.0);
            let linked = look.input(n.id, *i).is_some();
            let color = if linked { theme::TEXT } else { theme::DIM };
            let text = p.text(at, Align2::LEFT_CENTER, *name, FontId::proportional(11.5), color);
            let r = ui.interact(text.expand2(vec2(4.0, 2.0)), Id::unique(("about", n.id, *i)), Sense::hover());
            explain(r, name, || group::about(n, &groups, *i));
        }
        if let (Some(o), true) = (place.output, sockets.is_empty()) {
            let at = o - vec2(11.0, 0.0);
            p.text(at, Align2::RIGHT_CENTER, "Picture", FontId::proportional(11.5), theme::DIM);
        }
        let all = group::shown(n, &groups);
        for (i, row) in &place.values {
            let this = &all[*i];
            let (id, i, name) = (n.id, *i, this.key.to_owned());
            match values::show(app, ui, *row, id, this, frame) {
                Some(Change::Set(v)) => {
                    let key = 0x4E_0000_0000 + (id.wrapping_mul(97) & 0xFFFF_FFFF) * 64 + i as u64;
                    app.edit_look(this.label, key, |l| {
                        if let Some(n) = l.node_mut(id) {
                            n.set(&name, v);
                        }
                    });
                }
                Some(Change::Files) => app.pick_node_files(id, name, &this.param.what),
                None => {}
            }
            show_dot(app, ui, look, n, this, *row);
        }
    }

    // Sockets last, so that they are above everything else.
    let ends = place.inputs.iter().map(|(i, p)| (End::To(n.id, *i), *p));
    let ends: Vec<_> = ends.chain(place.output.map(|p| (End::From(n.id), p))).collect();
    for (end, at) in ends {
        // Easy to hit, however far out the surface is zoomed.
        let size = if n.folded { 9.0 } else { (17.0 / app.nodes.zoom).clamp(17.0, 25.0) };
        let hit = Rect::from_center_size(at, Vec2::splat(size));
        let s = ui.interact(hit, Id::unique(("socket", n.id, format!("{end:?}"))), Sense::click_and_drag());
        let hot = s.hovered() || s.dragged();
        let color = match end {
            End::To(id, i) if look.input(id, i).is_none() => Color32::from_rgb(120, 110, 60),
            _ => Color32::from_rgb(214, 190, 84),
        };
        p.circle(at, if hot { 6.0 } else { 4.5 }, color, Stroke::new(1.0, theme::LINE));
        match end {
            End::To(_, i) => {
                let name = sockets.iter().find(|s| s.0 == i).map_or("", |s| s.1);
                explain(s.clone(), if name.is_empty() { "Picture" } else { name }, || group::about(n, &groups, i))
            }
            End::From(_) => explain(s.clone(), "What comes out", || n.kind.spec().output.to_owned()),
        }
        if s.drag_started_by(PointerButton::Primary) {
            app.nodes.drag_id += 1;
            let linked = match end {
                End::To(id, i) => look.input(id, i).copied(),
                End::From(_) => None,
            };
            // Pulling at a link that ends here takes it off.
            let end = match linked {
                Some(l) => {
                    app.edit_look("Disconnect", app.nodes.key(), |k| k.links.retain(|o| *o != l));
                    End::From(l.from)
                }
                None => end,
            };
            app.nodes.gesture = Some(Gesture::Link { start: at, end });
        }
    }
    r.context_menu(|ui| super::node_menu(app, ui, n.id));
}

/// The dot at the left of a value. In a node group it says whether the value
/// is on show outside, and on the node for a group whether it was set there.
fn show_dot(app: &mut App, ui: &Ui, look: &Look, n: &Node, this: &group::Shown, row: Rect) {
    let on_group = n.kind == Kind::Group && this.own;
    let in_group = !app.nodes.path.is_empty();
    if !on_group && !in_group {
        return;
    }
    let at = pos2(n.pos[0], row.top() + ROW / 2.0);
    let out = look.is_shown(n.id, this.key);
    let hit = Rect::from_center_size(at, vec2(16.0, 18.0));
    let r = ui.interact(hit, Id::unique(("dot", n.id, this.key)), Sense::click());
    let size = if r.hovered() { 5.0 } else { 3.8 };
    let color = Color32::from_rgb(110, 190, 120);
    let fill = if out || !in_group { color } else { Color32::from_rgb(42, 44, 49) };
    let line = if out || r.hovered() { color } else { theme::DIM };
    ui.painter().circle(at, size, fill, Stroke::new(1.0, line));
    let tip = match (in_group, out) {
        (false, _) => "Set here. A click brings back the value of the group",
        (true, false) => "Puts this value on show on the group, so that each use can set its own",
        (true, true) => "This value is on show on the group. A click takes it off",
    };
    let r = r.on_hover_text(tip);
    let (id, key) = (n.id, this.key.to_owned());
    if on_group {
        r.context_menu(|ui| {
            if ui.button("Back to the value of the group").clicked() {
                app.edit_look("Back to the value of the group", 0, |l| {
                    l.node_mut(id).into_iter().for_each(|n| n.reset(&key));
                });
                ui.close();
            }
        });
    }
    if !r.clicked() {
        return;
    }
    if in_group {
        // “Strength” alone says little if there are two of them.
        let taken = look.dials.iter().any(|d| d.name == this.label) || this.label == "Type";
        let title = group::title(n, &app.project.node_groups);
        let name = if taken { format!("{title}: {}", this.label.to_lowercase()) } else { this.label.to_owned() };
        app.edit_look(if out { "Take a value off the group" } else { "Show a value on the group" }, 0, |l| {
            l.show_value(id, &key, &name);
        });
    } else {
        app.edit_look("Back to the value of the group", 0, |l| {
            l.node_mut(id).into_iter().for_each(|n| n.reset(&key));
        });
    }
}

/// Help for something that is pointed at: what it is called, and what it does.
fn explain(r: egui::Response, name: &str, tip: impl FnOnce() -> String) {
    r.on_hover_ui(|ui| {
        ui.set_max_width(300.0);
        ui.label(egui::RichText::new(name).strong());
        ui.label(tip());
    });
}

fn title(app: &mut App, ui: &mut Ui, n: &Node, head: Rect, viewed: bool) {
    let p = ui.painter().clone();
    let groups = app.project.node_groups.clone();
    let name = group::title(n, &groups);
    let square = |x: f32| Rect::from_center_size(pos2(x, head.center().y), Vec2::splat(18.0));
    let arrow = square(head.left() + 12.0);
    let c = arrow.center();
    let points = if n.folded {
        [vec2(-2.5, -4.5), vec2(3.5, 0.0), vec2(-2.5, 4.5)]
    } else {
        [vec2(-4.5, -2.5), vec2(4.5, -2.5), vec2(0.0, 3.5)]
    };
    let id = n.id;
    let a = ui.interact(arrow, Id::unique(("fold", id)), Sense::click());
    let color = if a.hovered() { Color32::WHITE } else { theme::TEXT };
    p.add(Shape::convex_polygon(points.map(|d| c + d).to_vec(), color, Stroke::NONE));
    if a.on_hover_text("Fold").clicked() {
        app.edit_look("Fold node", 0, |l| l.node_mut(id).into_iter().for_each(|n| n.folded = !n.folded));
    }
    let right = if n.folded { head.left() + WIDTH * 0.8 } else { head.right() };
    let hint = app.nodes.hints.of(app.nodes.whole_id(id)).filter(|_| !n.muted);
    let end = right - if hint.is_some() { 44.0 } else { 26.0 };
    let text = Rect::from_min_max(pos2(head.left() + 23.0, head.top()), pos2(end, head.bottom()));
    if let Some(hint) = hint {
        let at = square(right - 34.0);
        p.circle_filled(at.center(), 6.5, Color32::from_rgb(235, 180, 60));
        p.text(at.center(), Align2::CENTER_CENTER, "!", FontId::proportional(11.5), Color32::from_rgb(40, 30, 10));
        let r = ui.interact(at, Id::unique(("hint", id)), Sense::hover());
        r.on_hover_ui(|ui| {
            ui.set_max_width(300.0);
            ui.label(hint);
        });
    }
    if !name_field(app, ui, id, text.shrink2(vec2(0.0, 3.0)), "Rename node") {
        let r = ui.interact(text, Id::unique(("title", id)), Sense::hover());
        explain(r, n.kind.spec().name, || n.kind.spec().tip.to_owned());
        let clip = p.with_clip_rect(text.intersect(p.clip_rect()));
        let color = if n.muted { theme::DIM } else { Color32::WHITE };
        clip.text(text.left_center(), Align2::LEFT_CENTER, name, FontId::proportional(12.5), color);
        if ui.rect_contains_pointer(text) && ui.input(|i| i.pointer.button_double_clicked(PointerButton::Primary)) {
            app.rename_node(id);
        }
    }
    if n.kind != Kind::Output {
        let at = square(right - 13.0);
        let r = ui.interact(at.expand2(vec2(4.0, 3.0)), Id::unique(("view", id)), Sense::click());
        let color = if viewed { Color32::from_rgb(130, 220, 140) } else { theme::TEXT };
        let faint = if viewed || r.hovered() { 1.0 } else { 0.55 };
        Icon::Eye.paint(&p, at.shrink(1.5), color.gamma_multiply(faint));
        let tip = if viewed { "Back to the finished picture" } else { "Look at the result of this node" };
        if r.on_hover_text(tip).clicked() {
            app.view_node((!viewed).then_some(id));
        }
    }
}

fn background(
    app: &mut App,
    r: &egui::Response,
    over: Option<Link>,
    at: Option<Pos2>,
    mods: egui::Modifiers,
    free: bool,
) {
    let Some(at) = at else { return };
    if free {
        return;
    }
    if r.drag_started_by(PointerButton::Primary) {
        let start = r.ctx.input(|i| i.pointer.press_origin()).map_or(at, |o| app.in_graph(o));
        let keep = if mods.shift { app.nodes.selected.clone() } else { Vec::new() };
        app.nodes.gesture = Some(Gesture::Box { start, keep });
    }
    if r.double_clicked() {
        if let Some(l) = over {
            // A bend to lead the link around something.
            let node = Node::new(Kind::Reroute, [at.x.round() - 11.0, at.y.round() - 8.0]);
            app.edit_look("Add bend", 0, |k| {
                let id = k.add(node);
                k.insert_in(l, id);
            });
            return;
        }
    }
    if r.clicked() && !mods.shift {
        app.nodes.selected.clear();
    }
    if r.secondary_clicked() {
        app.nodes.menu = Some(Menu::new(at, None));
    }
}

fn gesture(
    app: &mut App,
    ui: &mut Ui,
    look: &Look,
    places: &HashMap<u64, Place>,
    g: Gesture,
    at: Pos2,
    into: Option<Link>,
) {
    let down = ui.input(|i| i.pointer.any_down());
    let p = ui.painter().clone();
    match g {
        Gesture::Move { nodes, free, moved, .. } => {
            app.drag_nodes(at);
            ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
            // Without a button held, a click ends it wherever it is.
            let ended = if free { app.glide.hold() } else { (!down).then_some(true) };
            if ended == Some(false) {
                app.stop_moving_nodes(ui.ctx());
            } else if ended.is_some() {
                app.nodes.gesture = None;
                if let (true, Some(l), [(id, _)]) = (moved, into, nodes.as_slice()) {
                    let id = *id;
                    let first = look.node(id).and_then(|n| first_socket(n, &app.project.node_groups)).unwrap_or(0);
                    app.edit_look("Move nodes", app.nodes.key(), |k| {
                        if k.insert_at(l, id, first) {
                            make_room(k, l.from, id);
                            make_room(k, id, l.to);
                        }
                    });
                }
            }
        }
        Gesture::Resize { id, start, rect } => {
            let by = at - start;
            app.edit_look("Resize frame", app.nodes.key(), |l| {
                if let Some(b) = l.backdrops.iter_mut().find(|b| b.id == id) {
                    b.rect[2] = (rect[2] + by.x).round().max(80.0);
                    b.rect[3] = (rect[3] + by.y).round().max(50.0);
                }
            });
            if !down {
                app.nodes.gesture = None;
            }
        }
        Gesture::Box { start, keep } => {
            let r = Rect::from_two_pos(start, at);
            p.rect(r, 0.0, theme::ACCENT.gamma_multiply(0.12), Stroke::new(1.0, theme::ACCENT), StrokeKind::Inside);
            let hit = look.nodes.iter().filter(|n| places[&n.id].rect.intersects(r)).map(|n| n.id);
            let frames = look.backdrops.iter().filter(|b| r.contains_rect(rect_of(b))).map(|b| b.id);
            let mut picked: Vec<u64> = hit.chain(frames).filter(|i| !keep.contains(i)).collect();
            picked.extend(keep);
            app.nodes.selected = picked;
            if !down {
                app.nodes.gesture = None;
            }
        }
        Gesture::Link { start, end } => {
            let target = socket_near(look, places, end, at);
            let to = target.map_or(at, |t| t.1);
            wire(
                ui,
                if matches!(end, End::From(_)) { curve(start_of(places, end, start), to) } else { curve(to, start) },
                theme::ACCENT,
            );
            if let Some((_, at)) = target {
                p.circle_stroke(at, 8.0, Stroke::new(1.5, theme::ACCENT));
            }
            if down {
                return;
            }
            app.nodes.gesture = None;
            match target {
                Some((other, _)) => {
                    let (from, to) = match (end, other) {
                        (End::From(f), End::To(t, i)) | (End::To(t, i), End::From(f)) => (f, (t, i)),
                        _ => return,
                    };
                    let ok = app.edit_look("Connect", app.nodes.key(), |l| l.join(from, to.0, to.1));
                    if ok == Some(false) {
                        app.toast("That would go round in circles");
                    }
                }
                // Out in the open, a link asks what to go to.
                None if at.distance(start) > 30.0 && !places.values().any(|p| p.rect.contains(at)) => {
                    app.nodes.menu = Some(Menu::new(at, Some(end)));
                }
                None => {}
            }
        }
    }
}

/// Where a link begins that was taken off another socket.
fn start_of(places: &HashMap<u64, Place>, end: End, start: Pos2) -> Pos2 {
    match end {
        End::From(id) => places.get(&id).and_then(|p| p.output).unwrap_or(start),
        End::To(..) => start,
    }
}

/// The socket a link would snap to: one close by, or the first free one of
/// the node below the pointer.
fn socket_near(look: &Look, places: &HashMap<u64, Place>, end: End, at: Pos2) -> Option<(End, Pos2)> {
    let own = match end {
        End::From(id) | End::To(id, _) => id,
    };
    let mut found: Vec<(f32, End, Pos2)> = Vec::new();
    for n in look.nodes.iter().filter(|n| n.id != own) {
        let p = &places[&n.id];
        let inside = p.rect.contains(at);
        match end {
            End::From(_) => {
                let free = p.inputs.iter().map(|s| s.0).find(|i| look.input(n.id, *i).is_none());
                for (i, q) in p.inputs.iter().copied() {
                    let far = q.distance(at);
                    if far < SNAP {
                        found.push((far, End::To(n.id, i), q));
                    } else if inside && free == Some(i) {
                        found.push((1000.0, End::To(n.id, i), q));
                    }
                }
            }
            End::To(..) => {
                if let Some(q) = p.output {
                    let far = q.distance(at);
                    if far < SNAP || inside {
                        found.push((far, End::From(n.id), q));
                    }
                }
            }
        }
    }
    found.into_iter().min_by(|a, b| a.0.total_cmp(&b.0)).map(|f| (f.1, f.2))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::comp::Source;

    #[test]
    fn links_snap_to_sockets_and_nodes() {
        let mut l = Look::empty("t");
        let a = l.add(Node::layers(Source::Shot, [0.0, 0.0]));
        let mix = l.add(Node::new(Kind::Mix, [300.0, 0.0]));
        l.connect(a, mix, 0);
        let places: HashMap<u64, Place> = l.nodes.iter().map(|n| (n.id, place(n, &[], 0))).collect();
        let sockets = places[&mix].inputs.clone();
        let near = |at: Pos2| socket_near(&l, &places, End::From(a), at).map(|t| t.0);
        assert_eq!(near(sockets[2].1 + vec2(-5.0, 3.0)), Some(End::To(mix, 2)));
        assert_eq!(near(places[&mix].rect.center_bottom() - vec2(0.0, 5.0)), Some(End::To(mix, 1)), "the first free");
        assert_eq!(near(pos2(250.0, 400.0)), None);
        assert_eq!(socket_near(&l, &places, End::To(mix, 1), pos2(20.0, 20.0)).map(|t| t.0), Some(End::From(a)));
    }

    #[test]
    fn every_kind_has_a_place_for_all_its_parts() {
        // A group with two inputs, of which the first is gone, and one value.
        let mut g = Look::empty("g");
        for slot in [1.0, 4.0] {
            let mut n = Node::new(Kind::Entry, [0.0; 2]);
            n.set_number("slot", slot);
            g.add(n);
        }
        let blur = g.add(Node::new(Kind::Blur, [0.0; 2]));
        g.show_value(blur, "size", "Size");
        let groups = [Arc::new(g)];
        let kinds = anima_core::comp::SPECS.iter().map(|s| Node::new(s.kind, [10.0, 20.0]));
        for mut n in kinds.chain([Node::group(groups[0].id, [10.0, 20.0])]) {
            for folded in [false, true] {
                n.folded = folded;
                let p = place(&n, &groups, 0);
                let name = n.title();
                assert_eq!(p.inputs.len(), group::sockets(&n, &groups).len());
                assert_eq!(p.output.is_some(), n.kind != Kind::Output);
                assert!(p.values.iter().all(|v| p.rect.contains_rect(v.1)), "{name}");
                let sockets = p.inputs.iter().map(|s| s.1).chain(p.output);
                assert!(sockets.into_iter().all(|q| p.rect.expand(0.1).contains(q)), "{name}");
                if n.group.is_some() {
                    assert_eq!(p.inputs.iter().map(|s| s.0).collect::<Vec<_>>(), [1, 4]);
                    assert_eq!((p.values.len(), first_socket(&n, &groups)), (!folded as usize, Some(1)));
                }
            }
        }
    }

    #[test]
    fn a_point_on_a_link_is_on_it() {
        let c = curve(pos2(0.0, 0.0), pos2(200.0, 100.0));
        assert!(far_from_curve(c, pos2(100.0, 50.0)) < 1.0);
        assert!(far_from_curve(c, pos2(100.0, 90.0)) > 15.0);
        // A node over the middle, one over all of it, and one that is elsewhere.
        assert!(under(c, Rect::from_center_size(pos2(100.0, 50.0), vec2(40.0, 20.0))).is_some_and(|d| d < 2.0));
        assert!(under(c, Rect::from_center_size(pos2(120.0, 50.0), vec2(400.0, 300.0))).is_some());
        assert!(under(c, Rect::from_center_size(pos2(100.0, 200.0), vec2(40.0, 20.0))).is_none());
    }
}

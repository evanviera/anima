//! Rows of keys at the top of the timeline: those of the camera, those of the
//! selected layers, and those of the look.

use crate::app::{App, Tool};
use crate::commands::{self, Cmd};
use crate::graph::{beyond_choices, curve_choices, ease_choices};
use crate::theme::{self, Icon};
use crate::timeline::{scrub_to, Drag, Grid};
use anima_core::camera::Camera;
use anima_core::comp::Look;
use anima_core::keyed::Ease;
use anima_core::motion::Motion;
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Id, Painter, Pos2, Rect, Sense, Shape, Stroke, Ui, Vec2};
use std::sync::Arc;

pub const HEIGHT: f32 = 22.0;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Row {
    Camera,
    Motion,
    Look,
}

/// A key being dragged, with all keys as they were before. A key that is
/// passed on the way is not lost then.
#[derive(Clone)]
pub enum Before {
    Camera(Camera),
    /// By layer.
    Motion(Vec<(usize, Motion)>),
    Look(Arc<Look>),
}

/// A key as a diamond.
pub fn diamond(p: &Painter, c: Pos2, r: f32, fill: Color32, line: Stroke) {
    let points = [vec2(0.0, -r), vec2(r, 0.0), vec2(0.0, r), vec2(-r, 0.0)].map(|d| c + d);
    p.add(Shape::convex_polygon(points.to_vec(), fill, line));
}

impl App {
    pub fn key_rows(&self) -> Vec<Row> {
        let look = self.keyed_look().is_some_and(|l| self.nodes.open || !l.key_frames(&[]).is_empty());
        let motion = self.tool == Tool::Motion || !self.motion_keys().is_empty();
        let rows = [(self.camera_in_use(), Row::Camera), (motion, Row::Motion), (look, Row::Look)];
        rows.into_iter().filter(|r| r.0).map(|r| r.1).collect()
    }

    /// The look whose keys are shown, or the node group that is open.
    fn keyed_look(&self) -> Option<&Arc<Look>> {
        let open = if self.nodes.open { self.graph() } else { None };
        open.or(self.project.look_of(self.shot())).or(self.project.look_of_film())
    }

    /// The nodes whose keys the timeline shows. None means all.
    fn keyed_nodes(&self) -> Vec<u64> {
        let picked = if self.nodes.open { self.nodes.selected.clone() } else { Vec::new() };
        let look = self.keyed_look();
        // Without keys in the selection those of the others are of more use.
        let any = !picked.is_empty() && look.is_some_and(|l| !l.key_frames(&picked).is_empty());
        if any {
            picked
        } else {
            Vec::new()
        }
    }

    /// Frames with keys and how it goes on from there.
    fn keys_of(&self, row: Row) -> Vec<(i32, Ease)> {
        match row {
            Row::Camera => {
                let c = &self.shot().camera;
                c.key_frames().into_iter().map(|f| (f, c.ease_at(f).unwrap_or_default())).collect()
            }
            Row::Motion => {
                let keys = self.motion_keys().into_iter();
                keys.map(|f| (f, self.motion_ease(f).unwrap_or_default())).collect()
            }
            Row::Look => {
                let Some(l) = self.keyed_look() else { return Vec::new() };
                let nodes = self.keyed_nodes();
                l.key_frames(&nodes).into_iter().map(|f| (f, l.ease_at(&nodes, f).unwrap_or_default())).collect()
            }
        }
    }

    fn move_key(&mut self, from: i32, before: Before, to: i32, copy: bool) {
        let nodes = self.keyed_nodes();
        self.edit_keyed(if copy { "Copy key" } else { "Move key" }, self.drag_key(), |p, c| {
            match before {
                Before::Camera(mut keys) => {
                    keys.move_key(from, to);
                    p.shot_mut(c.shot).camera = keys;
                }
                Before::Motion(list) => {
                    for (i, mut m) in list {
                        if copy {
                            m.copy_key(from, to);
                        } else {
                            m.move_key(from, to);
                        }
                        p.shot_mut(c.shot).layer_mut(i).motion = m;
                    }
                }
                Before::Look(l) => {
                    if let Some(look) = p.graph_mut(l.id) {
                        *look = Look::clone(&l);
                        look.move_keys(&nodes, from, to);
                    }
                }
            }
            c.frame = to as u32;
        });
    }

    fn edit_look_keys(&mut self, label: &str, f: impl FnOnce(&mut Look, &[u64])) {
        let (nodes, id) = (self.keyed_nodes(), self.keyed_look().map(|l| l.id));
        self.edit(label, |p, _| {
            if let Some(l) = id.and_then(|id| p.graph_mut(id)) {
                f(l, &nodes);
            }
        });
    }
}

/// The keys of all rows, and what the pointer does to them.
pub fn show(app: &mut App, ui: &mut Ui, g: &Grid, rows: &[Row], area: Rect) {
    let p = ui.painter_at(area);
    p.rect_filled(area, 0.0, Color32::from_rgb(24, 25, 28));
    let middle = |f: i32| g.x(f as f32 + 0.5);
    let r = (g.cell() * 0.5).clamp(2.5, 5.5);
    let now = app.cursor.frame as i32;
    for (i, &row) in rows.iter().enumerate() {
        let line = Rect::from_min_size(area.min + vec2(0.0, i as f32 * HEIGHT), vec2(area.width(), HEIGHT));
        let y = line.center().y;
        p.hline(area.x_range(), line.bottom(), Stroke::new(1.0, theme::LINE));
        let keys = app.keys_of(row);
        for w in keys.windows(2) {
            // A gap says that nothing happens until the next key.
            if w[0].1 != Ease::Hold {
                let x = middle(w[0].0) + r..=middle(w[1].0) - r;
                p.hline(x, y, Stroke::new(1.5, theme::ACCENT_DIM));
            }
        }
        if let (Row::Camera | Row::Motion, Some(first), Some(last)) = (row, keys.first(), keys.last()) {
            // It is on its way there as well.
            let line = |a: f32, b: f32| {
                let ends = [pos2(a.max(area.left()), y), pos2(b.min(area.right()), y)];
                if ends[0].x < ends[1].x {
                    p.extend(egui::Shape::dashed_line(&ends, Stroke::new(1.5, theme::ACCENT_DIM), 4.0, 4.0));
                }
            };
            let (before, after) = match row {
                Row::Camera => app.shot().camera.goes_on(),
                _ => app.motion_goes_on(),
            };
            if before {
                line(area.left(), middle(first.0) - r);
            }
            if after {
                line(middle(last.0) + r, area.right());
            }
        }
        for (f, _) in &keys {
            let color = if *f == now { theme::ACCENT } else { theme::TEXT };
            diamond(&p, pos2(middle(*f), y), r, color, Stroke::new(1.0, theme::LINE));
        }
        input(app, ui, g, row, line, &keys);
    }
    let x = g.x(now as f32);
    p.rect_filled(
        Rect::from_x_y_ranges(x..=x + g.cell().max(1.5), area.y_range()),
        0.0,
        theme::ACCENT.gamma_multiply(0.13),
    );
}

fn input(app: &mut App, ui: &mut Ui, g: &Grid, row: Row, line: Rect, keys: &[(i32, Ease)]) {
    let r = ui.interact(line, Id::unique(("keys", row)), Sense::click_and_drag());
    // A key is easy to hit however narrow the frames are.
    let near = |x: f32| {
        let far = |f: i32| (g.x(f as f32 + 0.5) - x).abs();
        let key = keys.iter().map(|k| k.0).min_by(|a, b| far(*a).total_cmp(&far(*b)));
        key.filter(|f| *f >= 0 && far(*f) <= (g.cell() * 0.5).max(6.0))
    };
    if let Some(pos) = r.hover_pos().filter(|p| near(p.x).is_some()) {
        let _ = pos;
        ui.ctx().set_cursor_icon(CursorIcon::Grab);
    }
    if ui.input(|i| i.pointer.any_pressed()) && r.is_pointer_button_down_on() {
        let Some(o) = ui.input(|i| i.pointer.press_origin()) else { return };
        app.stop();
        app.timeline.drag_id += 1;
        let key = near(o.x);
        app.go_to_frame(key.map_or(g.frame(o.x).max(0) as u32, |f| f as u32));
        let before = match row {
            Row::Camera => Some(Before::Camera(app.shot().camera.clone())),
            Row::Motion => {
                let list = app.movers();
                let motion = |i: &usize| (*i, app.shot().layers[*i].motion.clone());
                let before = list.iter().map(motion).collect();
                (!app.refuse_locked(&list)).then_some(Before::Motion(before))
            }
            Row::Look => app.keyed_look().cloned().map(Before::Look),
        };
        app.timeline.drag = Some(match (key, before) {
            (Some(from), Some(before)) => Drag::Key { row, from, before },
            _ => Drag::Scrub,
        });
    }
    let (held, ended) = (r.dragged_by(egui::PointerButton::Primary), r.drag_stopped_by(egui::PointerButton::Primary));
    if held {
        app.timeline.drag_mods = ui.input(|i| i.modifiers);
    }
    if let (true, Some(pos)) = (held || ended, r.interact_pointer_pos()) {
        let to = g.frame(pos.x).clamp(0, 99_999) as u32;
        match app.timeline.drag.clone() {
            Some(Drag::Key { row: taken, from, before }) if taken == row => {
                ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
                if to != app.cursor.frame {
                    let copy = row == Row::Motion && app.timeline.drag_mods.alt;
                    app.move_key(from, before, to as i32, copy);
                    app.timeline.reveal_frame = true;
                }
            }
            Some(Drag::Scrub) => scrub_to(app, to),
            _ => {}
        }
    }
    if r.double_clicked() && row == Row::Camera && !app.is_on(Cmd::CameraKey) {
        app.toggle_camera_key();
    }
    if r.double_clicked() && row == Row::Motion && !app.on_motion_key() {
        app.run(Cmd::MotionKey, ui.ctx());
    }
    r.context_menu(|ui| menu(app, ui, row));
}

/// For the key at the playhead, or the place where there could be one.
fn menu(app: &mut App, ui: &mut Ui, row: Row) {
    let frame = app.cursor.frame as i32;
    let key = app.keys_of(row).into_iter().find(|k| k.0 == frame);
    if let Some((_, ease)) = key {
        ui.weak("To the next key");
        let choices = if row == Row::Look { ease_choices } else { curve_choices };
        if let Some(e) = choices(ui, ease.into(), false) {
            match row {
                Row::Camera => app.edit_shot("Camera easing", |s, _| s.camera.set_ease(frame, e)),
                Row::Motion => app.set_motion_ease(frame, e),
                Row::Look => app.edit_look_keys("Easing", |l, nodes| l.set_ease(nodes, frame, e)),
            }
        }
        ui.separator();
    }
    match (row, key) {
        (Row::Camera, _) => {
            commands::item(app, ui, Cmd::CameraKey);
            commands::item(app, ui, Cmd::PrevCameraKey);
            commands::item(app, ui, Cmd::NextCameraKey);
            if ui.button("Show in the graph").clicked() {
                app.run(Cmd::Use(Tool::Camera), ui.ctx());
                app.graph.open = true;
                ui.close();
            }
            ui.separator();
            if ui.add_enabled(app.shot().camera.is_keyed(), egui::Button::new("Remove all keys")).clicked() {
                app.edit_shot("Remove camera keys", |s, _| s.camera.clear_keys(frame));
                ui.close();
            }
            commands::item(app, ui, Cmd::ResetCamera);
        }
        (Row::Motion, _) => {
            for c in [Cmd::MotionKey, Cmd::PrevMotionKey, Cmd::NextMotionKey] {
                commands::item(app, ui, c);
            }
            ui.separator();
            for c in [Cmd::MotionGraph, Cmd::CopyMotion, Cmd::PasteMotion, Cmd::ClearMotionKeys] {
                commands::item(app, ui, c);
            }
            ui.separator();
            if app.shot().layers[app.lead_mover()].motion.is_keyed() {
                for (after, name) in [(false, "Before the first key"), (true, "After the last key")] {
                    ui.menu_button(name, |ui| {
                        if let Some(b) = beyond_choices(ui, app.motion_beyond(after), false) {
                            app.set_motion_beyond(after, b);
                        }
                    });
                }
                ui.separator();
            }
            commands::item(app, ui, Cmd::BakeMotion);
            ui.weak(crate::keys::in_words("Drag a key to move it. Press Alt on the way to copy it."));
        }
        (Row::Look, Some(_)) => {
            if ui.button("Remove keys").clicked() {
                app.edit_look_keys("Remove keys", |l, nodes| l.remove_keys(nodes, frame));
                ui.close();
            }
        }
        (Row::Look, None) => {
            ui.weak("The diamond beside a value of a node sets a key for it");
        }
    }
}

pub fn headers(app: &mut App, ui: &mut Ui, rows: &[Row], area: Rect) {
    let p = ui.painter_at(area);
    p.rect_filled(area, 0.0, theme::PANEL);
    for (i, &row) in rows.iter().enumerate() {
        let line = Rect::from_min_size(area.min + vec2(0.0, i as f32 * HEIGHT), vec2(area.width(), HEIGHT));
        let r = ui.interact(line, Id::unique(("key-head", row)), Sense::click());
        if r.hovered() {
            p.rect_filled(line, 0.0, Color32::from_rgb(36, 37, 41));
        }
        p.hline(area.x_range(), line.bottom(), Stroke::new(1.0, theme::LINE));
        let (icon, name, on) = match row {
            Row::Camera => (Icon::Camera, "Camera".to_owned(), app.tool == Tool::Camera),
            Row::Motion => (Icon::Motion, format!("Motion of {}", app.movers_name()), app.tool == Tool::Motion),
            Row::Look => {
                let name = app.keyed_look().map_or("", |l| &l.name);
                let some = if app.keyed_nodes().is_empty() { "" } else { " (selected)" };
                (Icon::Nodes, format!("{name}{some}"), app.nodes.open)
            }
        };
        let square = |x: f32| Rect::from_center_size(pos2(x, line.center().y), Vec2::splat(18.0));
        let color = if on { theme::ACCENT } else { theme::TEXT };
        icon.paint(&p, square(line.left() + 17.0).shrink(1.0), color);
        let text = pos2(line.left() + 32.0, line.center().y);
        let room = line.with_max_x(line.right() - if row == Row::Look { 4.0 } else { 46.0 });
        p.with_clip_rect(room.intersect(area)).text(text, Align2::LEFT_CENTER, name, FontId::proportional(12.0), color);
        let cmd = match row {
            Row::Camera => Cmd::Use(Tool::Camera),
            Row::Motion => Cmd::Use(Tool::Motion),
            Row::Look => Cmd::NodeEditor,
        };
        let r = r.on_hover_text(cmd.tip(ui.ctx()));
        let buttons: &[(Cmd, Icon)] = match row {
            Row::Camera => &[(Cmd::LookThrough, Icon::Eye), (Cmd::CameraKey, Icon::Key)],
            Row::Motion => &[(Cmd::MotionGraph, Icon::Graph), (Cmd::MotionKey, Icon::Key)],
            Row::Look => &[],
        };
        let mut taken = false;
        for (i, (cmd, icon)) in buttons.iter().enumerate() {
            let at = square(line.right() - 13.0 - i as f32 * 20.0);
            let b = ui.interact(at, Id::unique(("key-button", *cmd)), Sense::click());
            theme::paint_icon_button(ui, *icon, at, &b, app.is_on(*cmd));
            taken |= b.contains_pointer();
            if b.on_hover_text(cmd.tip(ui.ctx())).clicked() {
                app.run(*cmd, ui.ctx());
            }
        }
        if r.clicked() && !taken {
            app.run(cmd, ui.ctx());
        }
    }
}

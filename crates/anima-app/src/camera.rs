//! The camera tool: the frame is moved on the paper or, looking through the
//! camera, the paper in the frame.

use crate::app::{App, Tool};
use crate::commands::{self, Cmd};
use crate::graph::curve_choices;
use crate::panels::bar_slider;
use crate::record;
use crate::theme::{self, Icon};
use anima_core::camera::Pose;
use anima_core::geom::{Affine, IRect};
use egui::{pos2, vec2, Color32, CursorIcon, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Ui, Vec2};

/// What a drag changes, by where it begins.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Part {
    Move,
    Zoom,
    Turn,
}

/// The camera while it is being dragged. Everything is worked out from where
/// it was when the drag began.
#[derive(Clone, Copy)]
pub struct Grab {
    part: Part,
    start: Pose,
    /// From the screen to the paper, as it was then.
    to_paper: Affine,
    at: (f32, f32),
    /// The paper follows the pointer instead of the frame.
    through: bool,
    /// Degrees turned so far, and the direction of the pointer at that time.
    turned: f32,
    angle: f32,
}

/// How close to a corner the pointer has to be, in points.
const NEAR: f32 = 11.0;
/// How far outside of a corner turning begins to work.
const OUTSIDE: f32 = 60.0;

/// The point of the paper in the middle of the frame.
fn middle(canvas: IRect, pose: &Pose) -> (f32, f32) {
    ((canvas.x0 + canvas.x1) as f32 / 2.0 + pose.x, (canvas.y0 + canvas.y1) as f32 / 2.0 + pose.y)
}

fn part_at(p: Pos2, corners: &[Pos2; 4], inside: bool) -> Part {
    let near = corners.iter().map(|c| c.distance(p)).fold(f32::MAX, f32::min);
    match near {
        d if d < NEAR => Part::Zoom,
        d if d < OUTSIDE && !inside => Part::Turn,
        _ => Part::Move,
    }
}

impl Grab {
    pub fn dragged(&mut self, canvas: IRect, to: Pos2, shift: bool) -> Pose {
        let s = self.start;
        let at = self.to_paper.apply(to.x, to.y);
        let c = middle(canvas, &s);
        let sign = if self.through { -1.0 } else { 1.0 };
        let (a, b) = ((self.at.0 - c.0, self.at.1 - c.1), (at.0 - c.0, at.1 - c.1));
        let mut out = s;
        match self.part {
            Part::Move => {
                let (mut dx, mut dy) = (at.0 - self.at.0, at.1 - self.at.1);
                if shift {
                    if dx.abs() > dy.abs() {
                        dy = 0.0
                    } else {
                        dx = 0.0
                    }
                }
                (out.x, out.y) = ((s.x + sign * dx).round(), (s.y + sign * dy).round());
            }
            Part::Zoom => {
                // How far out the pointer is along the way it was grabbed.
                let k = (a.0 * b.0 + a.1 * b.1) / (a.0 * a.0 + a.1 * a.1).max(1e-6);
                let k = k.max(0.01);
                let zoom = if self.through { s.zoom * k } else { s.zoom / k };
                out.zoom = if (zoom - 1.0).abs() < 0.012 { 1.0 } else { (zoom * 1000.0).round() / 1000.0 };
            }
            Part::Turn => {
                let angle = b.1.atan2(b.0).to_degrees();
                self.turned += (angle - self.angle + 180.0).rem_euclid(360.0) - 180.0;
                self.angle = angle;
                let turn = s.turn + sign * self.turned;
                let nearest = (turn / 15.0).round() * 15.0;
                out.turn = if shift || (turn - nearest).abs() < 0.6 { nearest } else { (turn * 10.0).round() / 10.0 };
            }
        }
        out.sane()
    }
}

impl App {
    /// Where the camera is now.
    pub fn pose(&self) -> Pose {
        self.shot().camera.at(self.cursor.frame as i32)
    }

    /// The camera matters in this shot, or is about to.
    pub fn camera_in_use(&self) -> bool {
        self.tool == Tool::Camera || !self.shot().camera.is_untouched()
    }

    /// Whether the canvas shows what the camera sees and what it does not. In
    /// Paint there is only paper.
    pub fn shows_camera(&self) -> bool {
        !self.painting && self.camera_in_use()
    }

    /// Corners of the frame on screen, clockwise from the top left.
    fn frame_corners(&self, m: &Affine) -> [Pos2; 4] {
        self.pose().corners(self.project.canvas()).map(|(x, y)| {
            let p = m.apply(x, y);
            pos2(p.0, p.1)
        })
    }

    fn camera_part(&self, p: Pos2, m: &Affine) -> Part {
        let canvas = self.project.canvas();
        let inside = m.invert().is_some_and(|back| {
            let at = back.apply(p.x, p.y);
            let f = self.pose().to_frame(canvas, 1.0).apply(at.0, at.1);
            (0.0..=canvas.width() as f32).contains(&f.0) && (0.0..=canvas.height() as f32).contains(&f.1)
        });
        part_at(p, &self.frame_corners(m), inside)
    }

    pub fn grab_camera(&self, p: Pos2, m: &Affine) -> Grab {
        let (start, canvas) = (self.pose(), self.project.canvas());
        let to_paper = m.invert().unwrap_or(Affine::IDENTITY);
        let at = to_paper.apply(p.x, p.y);
        let c = middle(canvas, &start);
        let angle = (at.1 - c.1).atan2(at.0 - c.0).to_degrees();
        let through = self.canvas.look_through;
        Grab { part: self.camera_part(p, m), start, to_paper, at, through, turned: 0.0, angle }
    }

    /// Moves the camera at the current frame. Steps with the same key merge
    /// until the pointer is released.
    pub fn set_pose(&mut self, pose: Pose, key: u64) {
        if pose != self.pose() {
            self.edit_keyed("Move camera", key, |p, c| p.shot_mut(c.shot).camera.set(c.frame as i32, pose.sane()));
        }
    }

    pub fn toggle_camera_key(&mut self) {
        let frame = self.cursor.frame as i32;
        if self.shot().camera.has_key(frame) {
            self.edit_shot("Remove camera key", |s, _| s.camera.remove_key(frame));
        } else {
            let pose = self.pose();
            self.edit_shot("Camera key", |s, _| s.camera.add_key(frame, pose));
        }
    }

    pub fn go_to_camera_key(&mut self, forward: bool) {
        let (c, f) = (&self.shot().camera, self.cursor.frame as i32);
        if let Some(f) = if forward { c.next_key(f) } else { c.prev_key(f) }.filter(|f| *f >= 0) {
            self.go_to_frame(f as u32);
        }
    }

    pub fn reset_camera(&mut self) {
        let frame = self.cursor.frame as i32;
        self.edit_shot("Reset camera", |s, _| s.camera.set(frame, Pose::default()));
    }

    /// The frame, and with the tool in hand its corners and the way it goes.
    pub fn paint_camera(&self, painter: &Painter, m: &Affine) {
        let canvas = self.project.canvas();
        let corners = self.frame_corners(m);
        let line = |w: f32, c: Color32| Shape::closed_line(corners.to_vec(), Stroke::new(w, c));
        painter.add(line(3.0, Color32::from_black_alpha(70)));
        if self.tool != Tool::Camera {
            painter.add(line(1.0, theme::ACCENT.gamma_multiply(0.75)));
            return;
        }
        // The way from key to key.
        let c = &self.shot().camera;
        let on_screen = |pose: &Pose| {
            let (x, y) = middle(canvas, pose);
            let p = m.apply(x, y);
            pos2(p.0, p.1)
        };
        let (keys, end) = (c.key_frames(), self.shot().len() as i32);
        if let (Some(a), Some(b), false) = (keys.first(), keys.last(), self.canvas.look_through) {
            let on = c.goes_on();
            let (from, to) = (if on.0 { 0 } else { *a.max(&0) }, if on.1 { end } else { *b.min(&end) });
            let step = ((to - from) / 400).max(1) as usize;
            let way: Vec<Pos2> = (from..=to).step_by(step).map(|f| on_screen(&c.at(f))).collect();
            if way.windows(2).any(|w| w[0].distance(w[1]) > 0.5) {
                painter.add(Shape::line(way.clone(), Stroke::new(3.0, Color32::from_black_alpha(80))));
                painter.add(Shape::line(way.clone(), Stroke::new(1.0, theme::ACCENT)));
                painter.extend(way.iter().map(|p| Shape::circle_filled(*p, 1.6, theme::ACCENT)));
            }
            for f in keys {
                painter.circle(on_screen(&c.at(f)), 4.0, theme::PANEL, Stroke::new(1.5, theme::ACCENT));
            }
        }
        painter.add(line(1.5, theme::ACCENT));
        for c in corners {
            let r = Rect::from_center_size(c, Vec2::splat(9.0));
            painter.rect(r, 1.5, Color32::WHITE, Stroke::new(1.0, theme::ACCENT_DIM), StrokeKind::Outside);
        }
        let c = on_screen(&self.pose());
        for d in [vec2(7.0, 0.0), vec2(0.0, 7.0)] {
            painter.line_segment([c - d, c + d], (3.0, Color32::from_black_alpha(80)));
            painter.line_segment([c - d, c + d], (1.0, theme::ACCENT));
        }
    }

    pub fn camera_cursor(&self, p: Pos2, m: &Affine) -> CursorIcon {
        match self.camera_part(p, m) {
            Part::Move => CursorIcon::Move,
            Part::Turn => CursorIcon::Alias,
            Part::Zoom => {
                // The arrow that points outwards from the middle.
                let c = self.frame_corners(m);
                let middle = c[0] + (c[2] - c[0]) / 2.0;
                let d = p - middle;
                let a = d.y.atan2(d.x).rem_euclid(std::f32::consts::PI) / (std::f32::consts::PI / 4.0);
                [
                    CursorIcon::ResizeHorizontal,
                    CursorIcon::ResizeNwSe,
                    CursorIcon::ResizeVertical,
                    CursorIcon::ResizeNeSw,
                ][a.round() as usize % 4]
            }
        }
    }
}

pub fn options(app: &mut App, ui: &mut Ui) {
    if record::options(app, ui) {
        return;
    }
    let old = app.pose();
    let mut pose = old;
    let mut zoom = pose.zoom * 100.0;
    let label = |ui: &mut Ui, text: &str| drop(ui.label(egui::RichText::new(text).color(theme::DIM)));
    let size = 58.0;
    let field = |ui: &mut Ui, v: egui::DragValue| ui.add_sized([size, 20.0], v);
    let reach = -Pose::REACH..=Pose::REACH;
    label(ui, "X");
    field(ui, egui::DragValue::new(&mut pose.x).range(reach.clone()).suffix(" px").max_decimals(0));
    label(ui, "Y");
    field(ui, egui::DragValue::new(&mut pose.y).range(reach).suffix(" px").max_decimals(0));
    label(ui, "Zoom");
    let range = Pose::ZOOM.start() * 100.0..=Pose::ZOOM.end() * 100.0;
    if field(ui, egui::DragValue::new(&mut zoom).range(range).speed(0.5).suffix(" %").max_decimals(1)).changed() {
        pose.zoom = zoom / 100.0;
    }
    label(ui, "Turn");
    field(ui, egui::DragValue::new(&mut pose.turn).speed(0.2).suffix("°").max_decimals(1));
    if pose != old {
        app.set_pose(pose, 0xCA_0000_0000);
    }
    ui.add_space(8.0);
    commands::icon(app, ui, Cmd::PrevCameraKey, Icon::Prev, 22.0);
    commands::icon(app, ui, Cmd::CameraKey, Icon::Key, 22.0);
    commands::icon(app, ui, Cmd::NextCameraKey, Icon::Next, 22.0);
    let frame = app.cursor.frame as i32;
    let c = &app.shot().camera;
    let key = if c.has_key(frame) { Some(frame) } else { c.prev_key(frame) };
    if let Some(k) = key {
        let now = c.ease_at(k);
        let mut new = None;
        egui::ComboBox::from_id_salt("ease")
            .width(130.0)
            .selected_text(now.map_or("Different", |e| e.curve_label()))
            .show_ui(ui, |ui| new = curve_choices(ui, now, false))
            .response
            .on_hover_text("How the camera goes from this key to the next. The graph has handles to shape it");
        if let Some(e) = new {
            app.edit_shot("Camera easing", |s, _| s.camera.set_ease(k, e));
        }
        commands::icon(app, ui, Cmd::MotionGraph, Icon::Graph, 22.0);
    } else {
        ui.weak("No keys: the camera stands still");
    }
    ui.add_space(8.0);
    for c in [Cmd::LookThrough, Cmd::ResetCamera] {
        let b = egui::Button::new(if c == Cmd::LookThrough { "Look through" } else { "Reset" }).selected(app.is_on(c));
        if ui.add(b).on_hover_text(c.tip(ui.ctx())).clicked() {
            app.run(c, ui.ctx());
        }
    }
    let shade = &mut app.prefs.passepartout;
    ui.scope(|ui| {
        bar_slider(ui, "Outside", shade, 0.0..=1.0, false, "%");
    })
    .response
    .on_hover_text(crate::canvas::PASSEPARTOUT);
    ui.weak("Drag inside to move, a corner to zoom, just outside a corner to turn.");
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: IRect = IRect::new(0, 0, 1920, 1080);

    fn grab(part: Part, start: Pose, at: (f32, f32), through: bool) -> Grab {
        // One paper pixel is one point on screen.
        let to_paper = if through { start.to_paper(CANVAS, 1.0) } else { Affine::IDENTITY };
        let at = to_paper.apply(at.0, at.1);
        let angle = (at.1 - 540.0 - start.y).atan2(at.0 - 960.0 - start.x).to_degrees();
        Grab { part, start, to_paper, at, through, turned: 0.0, angle }
    }

    #[test]
    fn the_frame_follows_the_pointer() {
        let start = Pose { x: 100.0, ..Pose::default() };
        let mut g = grab(Part::Move, start, (500.0, 500.0), false);
        assert_eq!(g.dragged(CANVAS, pos2(530.0, 480.0), false), Pose { x: 130.0, y: -20.0, ..start });
        assert_eq!(g.dragged(CANVAS, pos2(530.0, 480.0), true), Pose { x: 130.0, ..start });
        // A corner dragged out to twice the distance: half the zoom.
        let mut g = grab(Part::Zoom, Pose::default(), (1920.0, 1080.0), false);
        assert_eq!(g.dragged(CANVAS, pos2(2880.0, 1620.0), false).zoom, 0.5);
        assert_eq!(g.dragged(CANVAS, pos2(1925.0, 1083.0), false).zoom, 1.0, "back to the whole canvas");
        let mut g = grab(Part::Turn, Pose::default(), (1960.0, 540.0), false);
        assert_eq!(g.dragged(CANVAS, pos2(960.0, 1540.0), false).turn, 90.0);
        // On past half a turn.
        g.dragged(CANVAS, pos2(-40.0, 540.0), false);
        assert_eq!(g.dragged(CANVAS, pos2(960.0, -460.0), false).turn, 270.0);
    }

    #[test]
    fn looking_through_the_paper_follows_the_pointer() {
        let start = Pose { x: 40.0, y: 10.0, zoom: 2.0, turn: 30.0 };
        let (from, to) = (pos2(700.0, 400.0), pos2(760.0, 350.0));
        let there = |pose: &Pose, p: (f32, f32)| pose.to_frame(CANVAS, 1.0).apply(p.0, p.1);
        for part in [Part::Move, Part::Turn, Part::Zoom] {
            let mut g = grab(part, start, (from.x, from.y), true);
            let pose = g.dragged(CANVAS, to, false);
            assert_ne!(pose, start);
            let p = there(&pose, g.at);
            if part == Part::Move {
                assert!((p.0 - to.x).abs() < 1.5 && (p.1 - to.y).abs() < 1.5, "{p:?}");
            }
            if part == Part::Turn {
                let angle = |x: f32, y: f32| (y - 540.0).atan2(x - 960.0).to_degrees();
                assert!((angle(p.0, p.1) - angle(to.x, to.y)).abs() < 0.7, "{p:?}");
            }
        }
        let mut g = grab(Part::Zoom, Pose::default(), (1920.0, 1080.0), true);
        assert_eq!(g.dragged(CANVAS, pos2(2880.0, 1620.0), false).zoom, 2.0, "the picture grows");
    }

    #[test]
    fn where_a_drag_begins_says_what_it_does() {
        let c = [pos2(0.0, 0.0), pos2(400.0, 0.0), pos2(400.0, 300.0), pos2(0.0, 300.0)];
        assert_eq!(part_at(pos2(200.0, 100.0), &c, true), Part::Move);
        assert_eq!(part_at(pos2(30.0, 30.0), &c, true), Part::Move);
        assert_eq!(part_at(pos2(404.0, 303.0), &c, false), Part::Zoom);
        assert_eq!(part_at(pos2(420.0, 330.0), &c, false), Part::Turn);
        assert_eq!(part_at(pos2(200.0, 380.0), &c, false), Part::Move);
    }
}

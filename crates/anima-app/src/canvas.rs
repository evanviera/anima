//! The drawing area: view navigation, pen input, painting and overlays.

use crate::app::{App, Prepare, Target, Tool};
use crate::gpu::{CanvasCallback, DrawItem, Job, Op, ViewUniform};
use crate::theme;
use crate::transform_tool::{self, Float, Grab};
use anima_core::color::unpremultiply;
use anima_core::fill::{flood, FillOptions};
use anima_core::geom::Affine;
use anima_core::render::{self, Step};
use anima_core::{BlendMode, IRect, Image, InputSample, Mask, Stroke, StrokeMode, StrokeParams};
use egui::{pos2, vec2, Color32, CursorIcon, Key, PointerButton, Pos2, Rect, Shape, Vec2};
use std::sync::Arc;

#[derive(Clone, Copy, Debug)]
pub struct View {
    /// Canvas point in the middle of the widget.
    pub center: (f32, f32),
    /// Physical screen pixels per canvas pixel.
    pub zoom: f32,
    /// Radians, clockwise on screen.
    pub rot: f32,
    pub flip: bool,
}

const ZOOMS: [f32; 19] = [
    0.03125, 0.0625, 0.125, 0.1667, 0.25, 0.3333, 0.5, 0.6667, 0.75, 1.0, 1.5, 2.0, 3.0, 4.0, 6.0, 8.0, 12.0, 24.0,
    48.0,
];

impl View {
    /// Canvas pixels to screen points.
    pub fn to_screen(&self, rect: Rect, ppp: f32) -> Affine {
        let z = self.zoom / ppp;
        let c = rect.center();
        let mut m = Affine::translate(-self.center.0, -self.center.1)
            .then(&Affine::rotate(self.rot))
            .then(&Affine::scale(if self.flip { -z } else { z }, z))
            .then(&Affine::translate(c.x, c.y));
        if self.rot == 0.0 {
            // Whole pixels stay sharp at 100 %.
            m.e = (m.e * ppp).round() / ppp;
            m.f = (m.f * ppp).round() / ppp;
        }
        m
    }
}

/// A freehand stroke in progress.
struct Painting {
    stroke: Stroke,
    target: Target,
    image: Arc<Image>,
    label: &'static str,
    changed: bool,
    last: (f32, f32),
}

/// A straight line that follows the pointer until it is released.
struct Ruled {
    from: (f32, f32),
    to: (f32, f32),
    target: Target,
    image: Arc<Image>,
    params: StrokeParams,
}

#[derive(Clone, Copy, PartialEq)]
enum Combine {
    Replace,
    Add,
    Subtract,
}

enum Gesture {
    None,
    Paint(Box<Painting>),
    Ruled(Box<Ruled>),
    Pan,
    Zoom { start: Pos2, zoom: f32 },
    Rotate { start: f32, rot: f32 },
    Pick,
    Rect { from: (f32, f32), to: (f32, f32), how: Combine },
    Lasso { points: Vec<(f32, f32)>, how: Combine },
    Transform(Grab),
}

pub struct Canvas {
    pub view: View,
    /// Fit the picture into the window at the next opportunity.
    pub fit: bool,
    pub float: Option<Float>,
    /// Show the brush size in the middle of the canvas until then.
    pub show_brush_until: f64,
    gesture: Gesture,
    rect: Rect,
    pointer: Option<Pos2>,
    retired: Vec<u64>,
    /// End of the last stroke, where Shift + click continues.
    last_point: Option<(f32, f32)>,
    strokes: u64,
    prev_time: f64,
}

impl Default for Canvas {
    fn default() -> Self {
        Canvas {
            view: View { center: (0.0, 0.0), zoom: 1.0, rot: 0.0, flip: false },
            fit: true,
            float: None,
            show_brush_until: 0.0,
            gesture: Gesture::None,
            rect: Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
            pointer: None,
            retired: Vec::new(),
            last_point: None,
            strokes: 0,
            prev_time: 0.0,
        }
    }
}

impl Canvas {
    /// A gesture is in progress; commands have to wait.
    pub fn busy(&self) -> bool {
        !matches!(self.gesture, Gesture::None)
    }

    /// There is a transform or paste that has not been applied yet.
    pub fn touched(&self) -> bool {
        self.float.as_ref().is_some_and(|f| f.touched)
    }

    pub fn zoom_to(&mut self, zoom: f32) {
        self.view.zoom = zoom.clamp(ZOOMS[0], ZOOMS[ZOOMS.len() - 1]);
    }

    /// Next or previous step of the usual zoom percentages.
    pub fn zoom_step(&mut self, dir: i32) {
        let z = self.view.zoom;
        let next = if dir > 0 {
            ZOOMS.iter().find(|s| **s > z * 1.01)
        } else {
            ZOOMS.iter().rev().find(|s| **s < z * 0.99)
        };
        if let Some(z) = next {
            self.zoom_to(*z);
        }
    }

    /// Zooms while keeping the canvas point under `at` where it is.
    fn zoom_at(&mut self, at: Pos2, factor: f32, ppp: f32) {
        let before = self.to_canvas(at, ppp);
        self.zoom_to(self.view.zoom * factor);
        let after = self.to_canvas(at, ppp);
        self.view.center.0 += before.0 - after.0;
        self.view.center.1 += before.1 - after.1;
    }

    fn rotate_to(&mut self, rot: f32) {
        use std::f32::consts::{PI, TAU};
        let rot = (rot + PI).rem_euclid(TAU) - PI;
        // Snap to upright.
        self.view.rot = if rot.abs() < 0.035 { 0.0 } else { rot };
    }

    fn pan_by(&mut self, delta: Vec2, ppp: f32) {
        let m = Affine { e: 0.0, f: 0.0, ..self.view.to_screen(self.rect, ppp) };
        if let Some(inv) = m.invert() {
            let d = inv.apply(delta.x, delta.y);
            self.view.center.0 -= d.0;
            self.view.center.1 -= d.1;
        }
    }

    fn to_canvas(&self, p: Pos2, ppp: f32) -> (f32, f32) {
        self.view.to_screen(self.rect, ppp).invert().map_or((0.0, 0.0), |m| m.apply(p.x, p.y))
    }

    /// The drawing to show instead of the stored one.
    fn live(&self) -> Option<(usize, &Arc<Image>)> {
        match &self.gesture {
            Gesture::Paint(p) => Some((p.target.layer, &p.image)),
            Gesture::Ruled(r) => Some((r.target.layer, &r.image)),
            _ => self.float.as_ref().filter(|f| f.touched).map(|f| (f.target.layer, &f.composed)),
        }
    }
}

/// Edges between the selected and unselected pixels of a mask, as long as
/// possible.
pub fn outline(m: &Mask) -> Vec<[(i32, i32); 2]> {
    let r = m.bounds();
    let on = |x: i32, y: i32| m.get(x, y) >= 128;
    let mut out = Vec::new();
    for y in r.y0..=r.y1 {
        let mut start = None;
        for x in r.x0..=r.x1 {
            let edge = x < r.x1 && on(x, y - 1) != on(x, y);
            match (edge, start) {
                (true, None) => start = Some(x),
                (false, Some(s)) => {
                    out.push([(s, y), (x, y)]);
                    start = None;
                }
                _ => {}
            }
        }
    }
    for x in r.x0..=r.x1 {
        let mut start = None;
        for y in r.y0..=r.y1 {
            let edge = y < r.y1 && on(x - 1, y) != on(x, y);
            match (edge, start) {
                (true, None) => start = Some(y),
                (false, Some(s)) => {
                    out.push([(x, s), (x, y)]);
                    start = None;
                }
                _ => {}
            }
        }
    }
    out
}

/// One pointer event with the state of the pen at that moment.
struct Move {
    pos: Pos2,
    sample: InputSample,
    eraser: bool,
}

#[derive(Clone, Copy, Default)]
struct Keys {
    shift: bool,
    alt: bool,
    ctrl: bool,
    space: bool,
    rotate: bool,
}

impl App {
    fn stroke_params(&mut self, erase: bool) -> StrokeParams {
        self.canvas.strokes += 1;
        let l = self.layer();
        let mode = match self.mode {
            _ if erase => StrokeMode::Erase,
            StrokeMode::Color | StrokeMode::Behind if l.alpha_lock => StrokeMode::Recolor,
            m => m,
        };
        StrokeParams {
            color: self.prefs.fg,
            background: self.prefs.bg,
            mode,
            clip: self.project.canvas(),
            selection: self.selection.as_ref().map(|s| s.mask.clone()),
            seed: self.canvas.strokes,
        }
    }

    /// The target drawing, or a message for the user.
    fn paint_target(&mut self, erase: bool) -> Option<Target> {
        match self.target() {
            Ok(_) if erase && self.layer().alpha_lock => {
                self.toast("Transparency is locked on this layer, so nothing can be erased");
                None
            }
            Ok(t) if erase && t.prepare == Prepare::NewDrawing => None,
            Ok(t) => Some(t),
            Err(e) => {
                self.toast(e);
                None
            }
        }
    }

    fn begin_stroke(&mut self, m: &Move, erase: bool, keys: Keys) {
        let Some(target) = self.paint_target(erase) else { return };
        let params = self.stroke_params(erase);
        let at = (m.sample.x, m.sample.y);
        if self.tool == Tool::Line && !erase {
            let image = target.image.clone();
            self.canvas.gesture = Gesture::Ruled(Box::new(Ruled { from: at, to: at, target, image, params }));
            self.redraw_ruled();
            return;
        }
        let brush = if erase && self.tool != Tool::Eraser && m.eraser { &self.eraser } else { self.active_brush() };
        let mut stroke = Stroke::new(brush, params, target.image.clone());
        if let (true, Some(from)) = (keys.shift, self.canvas.last_point) {
            let s = InputSample { x: from.0, y: from.1, ..m.sample };
            stroke.push(InputSample { time: m.sample.time - 0.1, ..s });
        }
        stroke.push(m.sample);
        let label = if erase { "Erase" } else { "Brush stroke" };
        if !erase {
            self.remember_color();
        }
        let image = target.image.clone();
        self.canvas.gesture =
            Gesture::Paint(Box::new(Painting { stroke, target, image, label, changed: false, last: at }));
    }

    fn remember_color(&mut self) {
        self.prefs.add_color(self.prefs.fg.map(anima_core::color::to_u8));
    }

    /// Draws the whole line again from where it started.
    fn redraw_ruled(&mut self) {
        let brush = self.brush.clone();
        let Gesture::Ruled(r) = &mut self.canvas.gesture else { return };
        let old: Vec<u64> = r.image.tiles().map(|(_, t)| t.id()).collect();
        let kept: std::collections::HashSet<u64> = r.target.image.tiles().map(|(_, t)| t.id()).collect();
        self.canvas.retired.extend(old.into_iter().filter(|t| !kept.contains(t)));
        let mut stroke = Stroke::new(&brush, r.params.clone(), r.target.image.clone());
        let sample =
            |p: (f32, f32), time| InputSample { x: p.0, y: p.1, pressure: 1.0, time, ..InputSample::default() };
        stroke.push(sample(r.from, 0.0));
        stroke.push(sample(r.to, 0.1));
        stroke.finish();
        let mut image = (*r.target.image).clone();
        stroke.render(&mut image);
        r.image = Arc::new(image);
    }

    fn fill_at(&mut self, x: f32, y: f32) {
        let Some(target) = self.paint_target(false) else { return };
        let canvas = self.project.canvas();
        let (x, y) = (x.floor() as i32, y.floor() as i32);
        if !canvas.contains(x, y) {
            return;
        }
        let f = self.prefs.fill.clone();
        let px = if f.all_layers {
            render::compose(&self.project, self.shot(), self.cursor.frame, false)
        } else {
            target.image.read_rect(canvas)
        };
        let o = FillOptions {
            tolerance: f.tolerance,
            expand: f.expand,
            close_gaps: f.close_gaps,
            contiguous: f.contiguous,
        };
        let Some(mask) = flood(&px, canvas.width() as usize, canvas.height() as usize, x, y, &o) else { return };
        let mode = if self.layer().alpha_lock {
            StrokeMode::Recolor
        } else if f.behind {
            StrokeMode::Behind
        } else {
            StrokeMode::Color
        };
        let (rgb, sel) = (self.prefs.fg, self.selection.as_ref().map(|s| s.mask.clone()));
        let mut image = (*target.image).clone();
        image.update_tiles(mask.bounds(), |key, px| {
            let r = anima_core::image::tile_rect(key);
            let w = r.width();
            for (i, p) in px.iter_mut().enumerate() {
                let (x, y) = (r.x0 + i as i32 % w, r.y0 + i as i32 / w);
                let mut a = mask.get(x, y) as f32 / 255.0;
                if let Some(s) = &sel {
                    a *= s.get(x, y) as f32 / 255.0;
                }
                if a > 0.0 {
                    *p = mode.apply(*p, rgb, a);
                }
            }
        });
        self.remember_color();
        self.commit_drawing("Fill", &target, image);
    }

    fn pick_color(&mut self, x: f32, y: f32) {
        let (x, y) = (x.floor() as i32, y.floor() as i32);
        if !self.project.canvas().contains(x, y) {
            return;
        }
        let steps = render::steps(&self.shot().layers, self.cursor.frame, None);
        let p = unpremultiply(render::sample(&steps, x, y, self.project.background));
        if p[3] > 0 {
            self.set_color([p[0], p[1], p[2]].map(|c| c as f32 / 255.0));
        }
    }

    fn combine_selection(&mut self, new: Mask, how: Combine) {
        let old = match (&self.selection, how) {
            (Some(s), Combine::Add | Combine::Subtract) => Some(s.mask.clone()),
            _ => None,
        };
        let mut out = Mask::new(self.project.canvas());
        let r = out.rect;
        let w = r.width().max(1) as usize;
        for (y, row) in out.data.chunks_exact_mut(w).enumerate() {
            let y = r.y0 + y as i32;
            for (x, d) in row.iter_mut().enumerate() {
                let x = r.x0 + x as i32;
                let n = new.get(x, y);
                let o = old.as_ref().map_or(0, |o| o.get(x, y));
                *d = match how {
                    Combine::Replace => n,
                    Combine::Add => n.max(o),
                    Combine::Subtract => o.min(255 - n),
                };
            }
        }
        self.set_selection(Some(out));
    }

    fn press(&mut self, m: &Move, button: PointerButton, keys: Keys) {
        let at = (m.sample.x, m.sample.y);
        if button == PointerButton::Middle || keys.space || (self.tool == Tool::Hand && !keys.rotate) {
            self.canvas.gesture = if keys.ctrl {
                Gesture::Zoom { start: m.pos, zoom: self.canvas.view.zoom }
            } else {
                Gesture::Pan
            };
            return;
        }
        if keys.rotate {
            let a = (m.pos - self.canvas.rect.center()).angle();
            self.canvas.gesture = Gesture::Rotate { start: a, rot: self.canvas.view.rot };
            return;
        }
        self.stop();
        let picks = self.tool.paints() || self.tool == Tool::Fill;
        if button == PointerButton::Primary && (self.tool == Tool::Picker || (keys.alt && picks)) {
            self.canvas.gesture = Gesture::Pick;
            self.pick_color(at.0, at.1);
            return;
        }
        let how = match (keys.shift, keys.alt) {
            (true, _) => Combine::Add,
            (_, true) => Combine::Subtract,
            _ => Combine::Replace,
        };
        // As in TVPaint, the right button erases with the current brush.
        let erase = self.tool == Tool::Eraser || button == PointerButton::Secondary || m.eraser;
        match self.tool {
            Tool::Brush | Tool::Eraser | Tool::Line => self.begin_stroke(m, erase, keys),
            _ if button != PointerButton::Primary => {}
            Tool::Fill => self.fill_at(at.0, at.1),
            Tool::Rect => self.canvas.gesture = Gesture::Rect { from: at, to: at, how },
            Tool::Lasso => self.canvas.gesture = Gesture::Lasso { points: vec![at], how },
            Tool::Transform => {
                if self.canvas.float.is_none() {
                    match self.target() {
                        Err(e) => self.toast(e),
                        Ok(_) => self.toast("There is nothing here to move"),
                    }
                }
                let ppp = self.files.ctx.pixels_per_point();
                let view = self.canvas.view.to_screen(self.canvas.rect, ppp);
                if let Some(f) = &self.canvas.float {
                    self.canvas.gesture = Gesture::Transform(f.grab(m.pos, at, &view));
                }
            }
            Tool::Picker | Tool::Hand => {}
        }
    }

    fn drag(&mut self, m: &Move, keys: Keys, ppp: f32) {
        let at = (m.sample.x, m.sample.y);
        let prev = self.canvas.pointer.unwrap_or(m.pos);
        let center = self.canvas.rect.center();
        match &mut self.canvas.gesture {
            Gesture::None => {}
            Gesture::Paint(p) => {
                p.stroke.push(m.sample);
                p.last = at;
            }
            Gesture::Ruled(r) => {
                let mut to = at;
                if keys.shift {
                    // Steps of 15 degrees.
                    let (dx, dy) = (at.0 - r.from.0, at.1 - r.from.1);
                    let step = std::f32::consts::PI / 12.0;
                    let a = (dy.atan2(dx) / step).round() * step;
                    let len = dx.hypot(dy);
                    to = (r.from.0 + a.cos() * len, r.from.1 + a.sin() * len);
                }
                r.to = to;
            }
            Gesture::Pan => self.canvas.pan_by(m.pos - prev, ppp),
            Gesture::Zoom { start, zoom } => {
                let (start, want) = (*start, *zoom * ((m.pos.x - start.x) * 0.008).exp());
                let factor = want / self.canvas.view.zoom;
                self.canvas.zoom_at(start, factor, ppp);
            }
            Gesture::Rotate { start, rot } => {
                let turned = (m.pos - center).angle() - *start;
                let rot = *rot + if self.canvas.view.flip { -turned } else { turned };
                self.canvas.rotate_to(rot);
            }
            Gesture::Pick => self.pick_color(at.0, at.1),
            Gesture::Rect { to, .. } => *to = at,
            Gesture::Lasso { points, .. } => {
                if points.last().is_none_or(|l| (l.0 - at.0).hypot(l.1 - at.1) > 0.7) {
                    points.push(at);
                }
            }
            Gesture::Transform(grab) => {
                if let Some(f) = &mut self.canvas.float {
                    f.drag(grab, m.pos, at, keys.shift, keys.alt);
                }
            }
        }
    }

    fn release(&mut self) {
        let canvas = self.project.canvas();
        match std::mem::replace(&mut self.canvas.gesture, Gesture::None) {
            Gesture::Paint(mut p) => {
                p.stroke.finish();
                let image = Arc::make_mut(&mut p.image);
                p.changed |= p.stroke.render(image).is_some();
                self.canvas.retired.extend(p.stroke.take_retired());
                self.canvas.last_point = Some(p.last);
                if p.changed {
                    let image = Arc::try_unwrap(p.image).unwrap_or_else(|a| (*a).clone());
                    self.commit_drawing(p.label, &p.target, image);
                }
            }
            Gesture::Ruled(r) => {
                self.canvas.last_point = Some(r.to);
                self.remember_color();
                self.commit_drawing("Line", &r.target, (*r.image).clone());
            }
            Gesture::Rect { from, to, how } => {
                let r = IRect::new(
                    from.0.min(to.0).round() as i32,
                    from.1.min(to.1).round() as i32,
                    from.0.max(to.0).round() as i32,
                    from.1.max(to.1).round() as i32,
                );
                if r.width() < 2 && r.height() < 2 && how == Combine::Replace {
                    self.selection = None;
                } else {
                    self.combine_selection(Mask::full(r.intersect(&canvas)), how);
                }
            }
            Gesture::Lasso { points, how } => {
                if points.len() < 3 && how == Combine::Replace {
                    self.selection = None;
                } else {
                    self.combine_selection(Mask::polygon(canvas, &points), how);
                }
            }
            _ => {}
        }
    }

    /// Collects this frame's pointer events, paired with pen reports.
    fn pointer_events(&mut self, ui: &egui::Ui) -> Vec<(Move, Option<(PointerButton, bool)>)> {
        let (pens, current) = crate::tablet::take();
        let use_pen = self.prefs.pen_pressure;
        let ppp = ui.ctx().pixels_per_point();
        ui.input(|i| {
            let list: Vec<(Pos2, Option<(PointerButton, bool)>)> = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::PointerMoved(p) => Some((*p, None)),
                    egui::Event::PointerButton { pos, button, pressed, .. } => Some((*pos, Some((*button, *pressed)))),
                    _ => None,
                })
                .collect();
            let n = list.len();
            let from = self.canvas.prev_time.max(i.time - 0.1);
            self.canvas.prev_time = i.time;
            let span = i.time - from;
            list.into_iter()
                .enumerate()
                .map(|(k, (pos, button))| {
                    let pen = if pens.is_empty() {
                        current
                    } else {
                        current.map(|_| pens[((k + 1) * pens.len()).div_ceil(n) - 1])
                    };
                    let (x, y) = self.canvas.to_canvas(pos, ppp);
                    let time = from + span * (k + 1) as f64 / n as f64;
                    let mut sample = InputSample { x, y, pressure: 1.0, time, ..Default::default() };
                    if let Some(p) = pen.filter(|_| use_pen) {
                        sample.pressure = p.pressure;
                        sample.tilt = p.tilt;
                        sample.rotation = p.rotation;
                        sample.pen = true;
                    }
                    (Move { pos, sample, eraser: pen.is_some_and(|p| p.eraser) }, button)
                })
                .collect()
        })
    }

    fn navigate(&mut self, ui: &egui::Ui, hovered: bool) {
        let ppp = ui.ctx().pixels_per_point();
        if let Some(t) = ui.ctx().multi_touch().filter(|t| t.num_touches >= 2) {
            // Two fingers move the paper; whatever the first one began is void.
            if matches!(self.canvas.gesture, Gesture::Paint(_)) {
                self.canvas.gesture = Gesture::None;
            }
            self.canvas.pan_by(t.translation_delta, ppp);
            self.canvas.zoom_at(t.center_pos, t.zoom_delta, ppp);
            let rot = self.canvas.view.rot + t.rotation_delta;
            self.canvas.view.rot = rot;
            return;
        }
        if !hovered {
            return;
        }
        let events = ui.input(|i| i.events.clone());
        let at = ui.input(|i| i.pointer.hover_pos()).unwrap_or(self.canvas.rect.center());
        for e in events {
            match e {
                egui::Event::MouseWheel { unit, delta, modifiers, .. } => {
                    let fine = unit == egui::MouseWheelUnit::Point;
                    if fine && !modifiers.command {
                        self.canvas.pan_by(delta, ppp);
                    } else if delta.y != 0.0 {
                        let steps = if fine { delta.y / 60.0 } else { delta.y.clamp(-4.0, 4.0) };
                        self.canvas.zoom_at(at, 1.2f32.powf(steps), ppp);
                    }
                }
                egui::Event::Zoom(f) => self.canvas.zoom_at(at, f, ppp),
                egui::Event::Rotate(a) => self.canvas.view.rot += a,
                _ => {}
            }
        }
    }
}

/// Neighbouring drawings of the layers on the light table, furthest first.
fn ghosts(app: &App, idx: usize) -> Vec<Op> {
    let o = &app.prefs.onion;
    let l = &app.shot().layers[idx];
    let frame = app.cursor.frame;
    let n = l.instances.len();
    let (before, after) = match l.locate(frame) {
        Some((i, _)) => (i, i + 1),
        None if frame < l.start => (0, 0),
        None => (n, n),
    };
    let current = l.resolve(frame).map(|i| l.instances[i].image.rev());
    let mut out = Vec::new();
    let mut add = |i: usize, k: u32, of: u32, color: [u8; 3]| {
        let image = &l.instances[i].image;
        if image.is_blank() || Some(image.rev()) == current {
            return;
        }
        let c = color.map(|c| c as f32 / 255.0);
        out.push(Op::Draw(DrawItem {
            image: image.clone(),
            opacity: o.opacity * l.opacity * (1.0 - k as f32 / of as f32 * 0.8),
            blend: BlendMode::Normal,
            atop: false,
            tint: [c[0], c[1], c[2], if o.tint { 0.85 } else { 0.0 }],
        }));
    };
    for k in (0..o.prev.max(o.next)).rev() {
        if k < o.prev && before > k as usize {
            add(before - 1 - k as usize, k, o.prev, o.prev_color);
        }
        if k < o.next && after + (k as usize) < n {
            add(after + k as usize, k, o.next, o.next_color);
        }
    }
    out
}

fn job(app: &mut App) -> Job {
    let p = &app.project;
    let shot = app.shot();
    let live = app.canvas.live();
    let steps = render::steps(&shot.layers, app.cursor.frame, live);
    let mut ops: Vec<Op> = Vec::with_capacity(steps.len());
    let light = app.prefs.onion.on && app.player.is_none();
    let mut lit: Vec<usize> = (0..shot.layers.len())
        .filter(|i| light && (*i == app.cursor.layer || shot.layers[*i].light_table))
        .filter(|i| !shot.layers[*i].folder && shot.shown(*i))
        .collect();
    for s in &steps {
        if let Step::Draw { layer, .. } = s {
            if let Some(at) = lit.iter().position(|l| l == layer) {
                ops.extend(ghosts(app, lit.remove(at)));
            }
        }
        ops.push(Op::from(s));
    }
    // Layers with nothing at this frame still show their neighbours.
    for l in lit {
        ops.extend(ghosts(app, l));
    }
    let paper = p.background.map_or([0.0; 4], |c| {
        let c = c.map(|c| c as f32 / 255.0);
        [c[0], c[1], c[2], 1.0]
    });
    let (width, height) = (p.width, p.height);
    let prefetch = if app.canvas.busy() { Vec::new() } else { app.upcoming() };
    Job { width, height, paper, ops, prefetch, retired: std::mem::take(&mut app.canvas.retired) }
}

pub fn show(app: &mut App, ui: &mut egui::Ui) -> Rect {
    let ctx = ui.ctx().clone();
    let ppp = ctx.pixels_per_point();
    let rect = ui.available_rect_before_wrap();
    let rect = Rect::from_min_max(
        pos2((rect.min.x * ppp).round() / ppp, (rect.min.y * ppp).round() / ppp),
        pos2((rect.max.x * ppp).round() / ppp, (rect.max.y * ppp).round() / ppp),
    );
    let response = ui.allocate_rect(rect, egui::Sense::click_and_drag());
    let old = std::mem::replace(&mut app.canvas.rect, rect);
    if app.canvas.fit && rect.width() > 50.0 {
        app.canvas.fit = false;
        let (w, h) = (app.project.width as f32, app.project.height as f32);
        let room = rect.size() * ppp - Vec2::splat(48.0 * ppp);
        app.canvas.view = View { center: (w / 2.0, h / 2.0), rot: 0.0, zoom: 1.0, flip: app.canvas.view.flip };
        app.canvas.zoom_to((room.x / w).min(room.y / h));
    } else if old != rect && !app.canvas.busy() {
        // Panels appearing or being resized should not move the picture.
        app.canvas.pan_by(old.center() - rect.center(), ppp);
    }

    let popup = egui::Popup::is_any_open(&ctx);
    let blocked = app.dialog.is_some() || popup;
    app.navigate(ui, response.contains_pointer() && !blocked);
    app.refresh_float();

    // ---- Pointer ----
    let typing = ctx.egui_wants_keyboard_input();
    let keys = ctx.input(|i| Keys {
        shift: i.modifiers.shift,
        alt: i.modifiers.alt,
        ctrl: i.modifiers.command,
        space: i.key_down(Key::Space) && !typing,
        rotate: i.key_down(Key::R) && !i.modifiers.shift && !typing,
    });
    if ctx.input(|i| i.key_pressed(Key::Escape)) && app.canvas.busy() {
        app.canvas.gesture = Gesture::None;
    }
    let layer = ui.layer_id();
    let events = app.pointer_events(ui);
    for (m, button) in &events {
        match button {
            Some((b, true)) => {
                let on_canvas = rect.contains(m.pos) && ctx.layer_id_at(m.pos).is_none_or(|l| l == layer);
                if on_canvas && !blocked && !app.canvas.busy() {
                    ctx.memory_mut(|mem| {
                        if let Some(id) = mem.focused() {
                            mem.surrender_focus(id);
                        }
                    });
                    app.press(m, *b, keys);
                }
            }
            Some((_, false)) => {
                app.drag(m, keys, ppp);
                app.release();
            }
            None => app.drag(m, keys, ppp),
        }
        app.canvas.pointer = Some(m.pos);
    }
    if app.canvas.busy() && !ctx.input(|i| i.pointer.any_down()) {
        app.release(); // the release happened elsewhere, e.g. in a dialog
    }
    let now = ctx.input(|i| i.time);
    if let Gesture::Paint(p) = &mut app.canvas.gesture {
        p.stroke.tick(now);
        let image = Arc::make_mut(&mut p.image);
        p.changed |= p.stroke.render(image).is_some();
        app.canvas.retired.extend(p.stroke.take_retired());
        ctx.request_repaint();
    }
    if matches!(app.canvas.gesture, Gesture::Ruled(_)) && !events.is_empty() {
        app.redraw_ruled();
    }

    // ---- Picture ----
    let m = app.canvas.view.to_screen(rect, ppp);
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 0.0, theme::CANVAS);
    let (sx, sy) = (2.0 / rect.width(), -2.0 / rect.height());
    let (ox, oy) = (-1.0 - rect.min.x * sx, 1.0 - rect.min.y * sy);
    let view = ViewUniform {
        row0: [m.a * sx, m.c * sx, m.e * sx + ox, 0.0],
        row1: [m.b * sy, m.d * sy, m.f * sy + oy, 0.0],
        size: [app.project.width as f32, app.project.height as f32],
        zoom: app.canvas.view.zoom,
        linear: 0.0,
    };
    let job = job(app);
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, CanvasCallback { job, view }));
    overlays(app, ui, &painter, &m, &response, keys);
    status(app, ui, rect);
    rect
}

fn overlays(app: &App, ui: &egui::Ui, painter: &egui::Painter, m: &Affine, response: &egui::Response, keys: Keys) {
    let at = |x: f32, y: f32| {
        let p = m.apply(x, y);
        pos2(p.0, p.1)
    };
    let (w, h) = (app.project.width as f32, app.project.height as f32);
    let edge = vec![at(0.0, 0.0), at(w, 0.0), at(w, h), at(0.0, h)];
    painter.add(Shape::closed_line(edge, egui::Stroke::new(1.0, Color32::from_black_alpha(110))));

    // Selection: white with black dashes, visible on anything.
    let dashed = |a: Pos2, b: Pos2, i: usize| {
        if a.distance(b) > 9.0 {
            painter.line_segment([a, b], (1.0, Color32::WHITE));
            painter.extend(Shape::dashed_line(&[a, b], (1.0, Color32::BLACK), 4.0, 4.0));
        } else {
            painter.line_segment([a, b], (1.0, if i / 3 % 2 == 0 { Color32::BLACK } else { Color32::WHITE }));
        }
    };
    if let Some(s) = app.selection.as_ref().filter(|_| !app.canvas.touched()) {
        for (i, [a, b]) in s.outline.iter().enumerate() {
            dashed(at(a.0 as f32, a.1 as f32), at(b.0 as f32, b.1 as f32), i);
        }
    }
    match &app.canvas.gesture {
        Gesture::Rect { from, to, .. } => {
            let c = [at(from.0, from.1), at(to.0, from.1), at(to.0, to.1), at(from.0, to.1)];
            (0..4).for_each(|i| dashed(c[i], c[(i + 1) % 4], 0));
        }
        Gesture::Lasso { points, .. } => {
            let line: Vec<Pos2> = points.iter().map(|p| at(p.0, p.1)).collect();
            painter.add(Shape::line(line.clone(), egui::Stroke::new(2.0, Color32::from_black_alpha(160))));
            painter.add(Shape::line(line, egui::Stroke::new(1.0, Color32::WHITE)));
        }
        _ => {}
    }
    if let Some(f) = app.canvas.float.as_ref().filter(|_| app.tool == Tool::Transform) {
        transform_tool::paint(f, painter, m);
    }

    // Brush outline and mouse cursor.
    let hovered = response.contains_pointer() || app.canvas.busy();
    let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|_| hovered);
    let now = ui.input(|i| i.time);
    let sizing = now < app.canvas.show_brush_until;
    if sizing {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(app.canvas.show_brush_until - now + 0.01));
    }
    let panning = keys.space || app.tool == Tool::Hand || matches!(app.canvas.gesture, Gesture::Pan);
    let picking = app.tool == Tool::Picker || (keys.alt && (app.tool.paints() || app.tool == Tool::Fill));
    let shape = &app.active_brush().shape;
    let k = (m.det().abs()).sqrt();
    let radius = shape.size * k * 0.5;
    let show_brush = app.tool.paints() && !panning && !picking && !keys.rotate;
    if let Some(c) = pointer.filter(|_| show_brush).or(sizing.then(|| response.rect.center())) {
        let ring: Vec<Pos2> = (0..48)
            .map(|i| {
                let t = i as f32 / 48.0 * std::f32::consts::TAU;
                let (x, y) = (t.cos() * radius, t.sin() * radius * shape.roundness.max(0.05));
                let (s, cos) = (-shape.angle.to_radians() + app.canvas.view.rot).sin_cos();
                let p = vec2(x * cos - y * s, x * s + y * cos);
                c + if app.canvas.view.flip { vec2(-p.x, p.y) } else { p }
            })
            .collect();
        if radius > 2.0 {
            painter.add(Shape::closed_line(ring.clone(), egui::Stroke::new(2.0, Color32::from_black_alpha(90))));
            painter.add(Shape::closed_line(ring, egui::Stroke::new(1.0, Color32::from_white_alpha(210))));
        }
    }
    if pointer.is_some() && response.contains_pointer() {
        let icon = match app.tool {
            _ if panning && app.canvas.busy() => CursorIcon::Grabbing,
            _ if panning => CursorIcon::Grab,
            _ if keys.rotate => CursorIcon::AllScroll,
            Tool::Transform => {
                let p = pointer.unwrap();
                app.canvas.float.as_ref().map_or(CursorIcon::Default, |f| f.cursor(p, m))
            }
            _ if show_brush && radius > 5.0 => CursorIcon::None,
            _ => CursorIcon::Crosshair,
        };
        if icon == CursorIcon::None {
            // A dot in the middle of the ring.
            painter.circle_filled(pointer.unwrap(), 1.0, Color32::from_white_alpha(220));
        }
        ui.ctx().set_cursor_icon(icon);
    }
}

fn status(app: &mut App, ui: &mut egui::Ui, rect: Rect) {
    let v = app.canvas.view;
    let mut parts = vec![format!("{:.0}%", v.zoom * 100.0)];
    if v.rot != 0.0 {
        parts.push(format!("{:.0}°", v.rot.to_degrees()));
    }
    if v.flip {
        parts.push("Flipped".into());
    }
    if let Some(p) = &app.player {
        parts.push(format!("{:.1} fps", p.shown_fps));
    } else {
        parts.push(format!("{} × {}", app.project.width, app.project.height));
    }
    let painter = ui.painter_at(rect);
    let text = parts.join("   ");
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.0), theme::DIM);
    let r = Rect::from_min_size(rect.left_bottom() + vec2(10.0, -28.0), galley.size() + vec2(14.0, 6.0));
    painter.rect_filled(r, 4.0, theme::PANEL.gamma_multiply(0.85));
    painter.galley(r.min + vec2(7.0, 3.0), galley, theme::DIM);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outline_of_a_rectangle_has_four_edges() {
        let mut m = Mask::new(IRect::from_size(20, 20));
        for y in 3..9 {
            for x in 5..11 {
                m.data[y * 20 + x] = 255;
            }
        }
        let mut o = outline(&m);
        o.sort();
        assert_eq!(o, [[(5, 3), (5, 9)], [(5, 3), (11, 3)], [(5, 9), (11, 9)], [(11, 3), (11, 9)]]);
    }

    #[test]
    fn zooming_keeps_the_point_under_the_cursor() {
        let mut c = Canvas { rect: Rect::from_min_size(pos2(40.0, 20.0), vec2(800.0, 600.0)), ..Default::default() };
        c.view = View { center: (300.0, 200.0), zoom: 0.7, rot: 0.6, flip: true };
        let p = pos2(200.0, 420.0);
        let a = c.to_canvas(p, 1.5);
        c.zoom_at(p, 3.0, 1.5);
        let b = c.to_canvas(p, 1.5);
        assert!((a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01, "{a:?} {b:?}");
        c.pan_by(vec2(10.0, -5.0), 1.5);
        let d = c.to_canvas(p + vec2(10.0, -5.0), 1.5);
        assert!((a.0 - d.0).abs() < 0.01 && (a.1 - d.1).abs() < 0.01, "{a:?} {d:?}");
    }
}

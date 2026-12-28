//! Draw and hold: the pen stays still at the end of a stroke, and what was
//! drawn becomes the clean shape that was meant. While the pen is still down,
//! dragging goes back and forth between the two, and with Alt it turns the
//! shape. It can be changed afterwards until something else is done.

use crate::app::{App, Target, Tool};
use crate::keys::in_words;
use crate::repeat::Action;
use crate::theme;
use anima_core::brush::{steadied, Path};
use anima_core::clean::{Between, Kind, Rough, Shape};
use anima_core::geom::Affine;
use anima_core::guide::Guide;
use anima_core::history::Cursor;
use anima_core::{Image, InputSample, Project, StrokeMode};
use egui::{pos2, vec2, Align2, Color32, FontId, Painter, Pos2, Rect, Stroke, Ui};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

type Point = (f32, f32);

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HoldPrefs {
    pub on: bool,
    /// Seconds the pen has to stay where it is.
    pub delay: f32,
}

impl Default for HoldPrefs {
    fn default() -> Self {
        HoldPrefs { on: true, delay: 0.6 }
    }
}

pub fn settings(p: &mut HoldPrefs, ui: &mut Ui) {
    ui.checkbox(&mut p.on, "Holding still makes a clean shape")
        .on_hover_text("Keep the pen down at the end of a rough line, circle or box, and it becomes a clean one");
    ui.add_enabled_ui(p.on, |ui| {
        ui.horizontal(|ui| {
            ui.label("After");
            ui.add(egui::Slider::new(&mut p.delay, 0.2..=1.5).suffix(" s").max_decimals(1));
        });
    });
}

/// What a drag changes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Grip {
    /// Between the stroke as it was drawn and the clean shape.
    Clean,
    Turn,
    Size,
    Point(usize),
    All,
}

/// The keys that matter to a drag.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct With {
    /// Shift
    pub even: bool,
    pub alt: bool,
}

/// How far the pen goes before the shape gives way, and from there to the
/// stroke as it was drawn, in points.
const REST: f32 = 8.0;
const WAY: f32 = 140.0;

/// A stroke that has become a shape.
#[derive(Clone)]
pub struct Held {
    pub target: Target,
    /// The drawing with the shape on it.
    pub image: Arc<Image>,
    pub tool: Tool,
    pub erase: bool,
    pub seed: u64,
    /// The stroke as it was drawn, on the paper.
    samples: Vec<InputSample>,
    /// The same as the smoothing of the brush left it.
    steady: Vec<InputSample>,
    rough: Arc<Rough>,
    between: Arc<Between>,
    /// From the paper to the layer.
    to_layer: Affine,
    /// The shape that `between` leads to, before anything was done to it.
    own: Shape,
    /// How it was turned and sized since.
    placed: Affine,
    /// How much of it is the clean shape: 0 is as it was drawn.
    clean: f32,
    /// As it was made, and as it is shown: evened out, or along a guide.
    base: Shape,
    pub shape: Shape,
    grip: Grip,
    /// Where the pen took hold, and how the shape was then.
    from: Point,
    start: (Shape, Affine),
    /// Where the pen is, and with which keys.
    now: (Point, With),
    /// The stroke as it was, for those who did not want a shape.
    path: Option<Path>,
    /// Its points can be moved.
    editing: bool,
    /// How it was before it was taken hold of again.
    was: Option<Box<Shaped>>,
}

impl Held {
    /// None if there is hardly anything. `smoothing` is that of the brush.
    pub fn new(
        target: Target,
        (tool, erase): (Tool, bool),
        samples: Vec<InputSample>,
        smoothing: f32,
        to_layer: Affine,
    ) -> Option<Held> {
        let points: Vec<Point> = samples.iter().map(|s| (s.x, s.y)).collect();
        let rough = Rough::new(&points)?;
        let (shape, image) = (rough.best(), target.image.clone());
        let from = *points.last()?;
        let steady = steadied(&samples, smoothing);
        Some(Held {
            target,
            image,
            tool,
            erase,
            seed: 0,
            between: Arc::new(Between::new(&steady, &shape)),
            samples,
            steady,
            rough: Arc::new(rough),
            to_layer,
            own: shape.clone(),
            placed: Affine::IDENTITY,
            clean: 1.0,
            base: shape.clone(),
            start: (shape.clone(), Affine::IDENTITY),
            shape,
            grip: Grip::Clean,
            from,
            now: (from, With::default()),
            path: None,
            editing: false,
            was: None,
        })
    }

    pub fn drawn_as(&mut self, path: Path) {
        self.path = Some(path);
    }

    /// Goes along a guide if it nearly does so already.
    pub fn settle_along(&mut self, g: &Guide) {
        self.become_shape(self.own.along(g));
    }

    /// Something else that the stroke could have been, where it is now.
    fn become_shape(&mut self, own: Shape) {
        self.between = Arc::new(Between::new(&self.steady, &own));
        self.base = own.moved(&self.placed);
        self.shape = self.base.clone();
        self.own = own;
    }

    /// Takes hold of it once more.
    fn grab(&mut self, grip: Grip, from: Point) {
        self.base = self.shape.clone();
        self.take(grip, from);
        self.now = (from, With::default());
    }

    fn take(&mut self, grip: Grip, from: Point) {
        (self.grip, self.from, self.start) = (grip, from, (self.base.clone(), self.placed));
    }

    /// The pen has come to another place, or a key was pressed. `scale` is from
    /// the paper to points. False if that changes nothing.
    pub fn drag(&mut self, to: Point, with: With, scale: f32, guide: Option<&Guide>) -> bool {
        if (to, with) == self.now {
            return false;
        }
        let points = matches!(self.grip, Grip::Point(_) | Grip::All);
        let grip = match (with.alt, with.even) {
            _ if points => self.grip,
            (true, true) => Grip::Size,
            (true, false) => Grip::Turn,
            _ => Grip::Clean,
        };
        if grip != self.grip {
            // It goes on from how it is, wherever the pen is by now.
            let at = self.now.0;
            let from = if grip == Grip::Clean { self.rope(at, scale) } else { at };
            self.take(grip, from);
        }
        self.now = (to, with);
        let d = (to.0 - self.from.0, to.1 - self.from.1);
        let (start, placed) = &self.start;
        match self.grip {
            Grip::Clean => self.pull(to, scale),
            Grip::Turn | Grip::Size => {
                let m = match self.grip {
                    Grip::Turn => start.turning(self.from, to),
                    _ => start.sizing(self.from, to),
                };
                (self.base, self.placed) = (start.moved(&m), placed.then(&m));
            }
            Grip::Point(i) => {
                let p = start.points[i];
                self.base = start.with_point(i, (p.0 + d.0, p.1 + d.1));
            }
            Grip::All => self.base = start.moved(&Affine::translate(d.0, d.1)),
        }
        self.shape = match guide {
            _ if with.even && !with.alt => self.base.even(),
            Some(g) if self.grip != Grip::All => self.base.along(g),
            _ => self.base.clone(),
        };
        true
    }

    /// Dragging away leads back to the stroke as it was drawn, whichever way.
    /// Turning around always works at once: the place it is measured from comes
    /// along like something on a rope.
    fn pull(&mut self, to: Point, scale: f32) {
        let d = (to.0 - self.from.0, to.1 - self.from.1);
        let far = d.0.hypot(d.1) * scale;
        if far > REST + WAY {
            let k = 1.0 - (REST + WAY) / far;
            self.from = (self.from.0 + d.0 * k, self.from.1 + d.1 * k);
        }
        let clean = 1.0 - ((far - REST) / WAY).clamp(0.0, 1.0);
        // Both ends are easy to stay at.
        self.clean = ((clean - 0.03) / 0.94).clamp(0.0, 1.0);
    }

    /// From where a pen at this place would have pulled it to how it is.
    fn rope(&self, at: Point, scale: f32) -> Point {
        let far = if self.clean < 1.0 { REST + WAY * (1.0 - (self.clean * 0.94 + 0.03)) } else { 0.0 };
        let c = self.shape.center();
        let d = (c.0 - at.0, c.1 - at.1);
        let long = d.0.hypot(d.1).max(1e-3);
        let far = far / scale.max(1e-6);
        (at.0 + d.0 / long * far, at.1 + d.1 / long * far)
    }

    /// It is the stroke as it was drawn, and nothing was done to it.
    fn is_drawn(&self) -> bool {
        self.path.is_some() && self.clean <= 0.0 && self.placed == Affine::IDENTITY && self.shape == self.own
    }

    /// The pen for how it is now, on the paper.
    fn pen(&self) -> Vec<InputSample> {
        if self.clean >= 1.0 {
            return self.shape.samples(&self.samples);
        }
        self.between.samples(&self.shape, self.clean, &self.placed)
    }

    pub fn action(&self) -> Action {
        if let Some(path) = self.path.as_ref().filter(|_| self.is_drawn()) {
            return Action::Stroke { path: path.clone(), tool: self.tool, erase: self.erase };
        }
        let list = self.pen().into_iter().map(|s| {
            let (x, y) = self.to_layer.apply(s.x, s.y);
            InputSample { x, y, ..s }
        });
        Action::Stroke { path: Path::exact(list), tool: self.tool, erase: self.erase }
    }

    /// Where the stroke ends, on the layer.
    pub fn end(&self) -> Option<Point> {
        let s = self.pen().last().copied()?;
        Some(self.to_layer.apply(s.x, s.y))
    }
}

/// How strokes look at the moment. With other settings a shape would not stay
/// the same.
#[derive(Clone, PartialEq)]
struct Paint(Tool, [f32; 3], [f32; 4], (StrokeMode, bool), String);

/// The last shape, for as long as nothing else was done.
#[derive(Clone)]
pub struct Shaped {
    held: Held,
    /// What there was right after it.
    project: Arc<Project>,
    cursor: Cursor,
    paint: Paint,
}

/// How close to a point of the shape the pointer has to be, in points.
const NEAR: f32 = 13.0;

impl App {
    fn paint_now(&self) -> Paint {
        let b = self.active_brush();
        let (how, mode) = ([b.shape.size, b.opacity, b.flow, b.shape.angle], (self.mode, self.prefs.blend_all));
        Paint(self.tool, self.prefs.fg, how, mode, b.name.clone())
    }

    /// Forgets the last shape as soon as something else has been done.
    pub fn check_shape(&mut self) {
        let paint = self.paint_now();
        let same = |s: &Shaped| Arc::ptr_eq(&s.project, &self.project) && s.cursor == self.cursor && s.paint == paint;
        if !self.canvas.shaped.as_ref().is_some_and(same) {
            self.canvas.shaped = None;
        }
    }

    /// Takes the last shape off the drawing without a word.
    fn lift_shape(&mut self) -> Option<Held> {
        self.check_shape();
        let s = self.canvas.shaped.take()?;
        self.history.undo(&mut self.project, &mut self.cursor)?;
        Some(Held { was: Some(Box::new(s.clone())), ..s.held })
    }

    /// Somebody took hold of a shape and thought better of it.
    pub fn put_shape_back(&mut self, held: Held) {
        if let Some(was) = held.was {
            self.history.redo(&mut self.project, &mut self.cursor);
            self.canvas.shaped = Some(*was);
        }
    }

    /// Puts a shape on the drawing, as one step to undo.
    pub fn commit_shape(&mut self, mut held: Held) {
        let action = held.action();
        let (label, work) = self.work(&action, held.seed);
        if let Some(image) = work(held.target.spot(), &held.target.image) {
            self.commit_drawing(label, &held.target, image);
        }
        if let Some(end) = held.end() {
            self.canvas.last_point = Some(end);
        }
        self.last_action = Some(Arc::new(action));
        (held.image, held.was) = (held.target.image.clone(), None);
        let (project, cursor, paint) = (self.project.clone(), self.cursor, self.paint_now());
        self.canvas.shaped = Some(Shaped { held, project, cursor, paint });
    }

    /// The point of the shape under the pointer, while they can be moved.
    fn grip_at(&self, p: Pos2, m: &Affine) -> Option<Grip> {
        let held = self.canvas.shaped.as_ref().map(|s| &s.held).filter(|h| h.editing)?;
        let near = grips(&held.shape, m).into_iter().filter(|(_, at)| at.distance(p) < NEAR);
        near.min_by(|a, b| a.1.distance(p).total_cmp(&b.1.distance(p))).map(|g| g.0)
    }

    pub fn over_shape(&self, p: Pos2, m: &Affine) -> bool {
        !self.canvas.busy() && self.grip_at(p, m).is_some()
    }

    /// One of the points under the pointer, while they can be moved.
    pub fn grab_shape(&mut self, p: Pos2, paper: Point, m: &Affine) -> Option<Held> {
        self.check_shape();
        let grip = self.grip_at(p, m)?;
        let mut held = self.lift_shape()?;
        held.grab(grip, paper);
        Some(held)
    }

    /// The bar with what the last shape could be as well.
    pub fn shape_bar(&mut self, ctx: &egui::Context) {
        self.check_shape();
        if self.canvas.busy() || self.player.is_some() {
            return;
        }
        let Some(s) = &self.canvas.shaped else { return };
        let (h, mut kind) = (&s.held, None);
        let now = (!h.is_drawn()).then_some(h.shape.kind);
        let (kinds, mut editing, drawn) = (h.rough.kinds(), h.editing, h.path.is_some());
        let (before, mut clean) = (h.clean, h.clean * 100.0);
        let area = egui::Area::new(egui::Id::unique("shape-bar"))
            .order(egui::Order::Middle)
            .pivot(Align2::CENTER_TOP)
            .fixed_pos(self.canvas.rect.center_top() + vec2(0.0, 12.0));
        area.show(ctx, |ui| {
            egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(8, 5)).show(ui, |ui| {
                ui.horizontal(|ui| {
                    for k in kinds {
                        if ui.selectable_label(now == Some(k), k.label()).clicked() && now != Some(k) {
                            kind = Some(Some(k));
                        }
                    }
                    ui.separator();
                    ui.label(egui::RichText::new("Clean").color(theme::DIM));
                    ui.spacing_mut().slider_width = 90.0;
                    ui.add(egui::Slider::new(&mut clean, 0.0..=100.0).suffix(" %").max_decimals(0))
                        .on_hover_text("From the stroke as you drew it to the clean shape");
                    ui.separator();
                    let b = egui::Button::selectable(now.is_none(), "As drawn");
                    let tip = "The stroke as it was, before it became a shape";
                    if drawn && ui.add(b).on_hover_text(tip).clicked() && now.is_some() {
                        kind = Some(None);
                    }
                    let b = egui::Button::selectable(editing && now.is_some(), "Edit points");
                    let tip = "Shows the points of the shape, for you to move";
                    if ui.add_enabled(now.is_some(), b).on_hover_text(tip).clicked() {
                        editing = !editing;
                    }
                });
            });
        });
        if let Some(s) = &mut self.canvas.shaped {
            s.held.editing = editing;
        }
        if let Some(k) = kind {
            self.reshape(k);
        } else if clean / 100.0 != before {
            if let Some(held) = self.lift_shape() {
                self.commit_shape(Held { clean: clean / 100.0, ..held });
            }
        }
    }

    /// Makes something else of the last shape. None: the stroke as it was.
    fn reshape(&mut self, kind: Option<Kind>) {
        let guide = self.snapping(self.tool, false);
        let Some(mut held) = self.lift_shape() else { return };
        match kind {
            Some(k) => {
                if let Some(new) = held.rough.shape(k) {
                    held.become_shape(guide.map_or(new.clone(), |g| new.along(&g)));
                }
                if held.clean <= 0.0 {
                    held.clean = 1.0;
                }
            }
            None => {
                held.placed = Affine::IDENTITY;
                held.become_shape(held.own.clone());
                held.clean = 0.0;
            }
        }
        self.commit_shape(held);
    }

    /// Leaves the points of the last shape. False if there are none to be seen.
    pub fn leave_shape(&mut self) -> bool {
        self.canvas.shaped.take().is_some_and(|s| s.held.editing)
    }

    pub fn paint_shape(&self, painter: &Painter, m: &Affine) {
        let shown = |h: &&Held| h.editing && !h.is_drawn() && !self.canvas.busy() && self.player.is_none();
        if let Some(h) = self.canvas.shaped.as_ref().map(|s| &s.held).filter(shown) {
            paint_grips(painter, &h.shape, m);
        }
    }
}

/// While the pen holds it: what it has become, how much of it is still as it
/// was drawn, and its points if those are moved.
pub fn paint_held(painter: &Painter, h: &Held, m: &Affine, rect: Rect) {
    let points = matches!(h.grip, Grip::Point(_) | Grip::All);
    if points {
        paint_grips(painter, &h.shape, m);
    }
    let layout = |text: &str, size, color| painter.layout_no_wrap(text.to_owned(), FontId::proportional(size), color);
    let name = layout(h.shape.kind.label(), 13.0, theme::TEXT);
    let hint = match h.grip {
        _ if points => "Shift makes it even",
        Grip::Turn => "Turning.  With Shift as well: bigger or smaller",
        Grip::Size => "Bigger or smaller.  Without Shift: turning",
        _ => "Drag: back to your own line    Alt: turn    Alt+Shift: size    Shift: even",
    };
    let hint = layout(&in_words(hint), 11.5, theme::DIM);
    let percent = layout(&format!("{:.0} % clean", h.clean * 100.0), 11.5, theme::TEXT);
    const BAR: f32 = 110.0;
    let first = name.size().x + if points { 0.0 } else { 12.0 + BAR + 8.0 + percent.size().x };
    let size = vec2(first.max(hint.size().x) + 24.0, 46.0);
    let r = Rect::from_center_size(rect.center_top() + vec2(0.0, 36.0), size);
    painter.rect_filled(r, 6.0, theme::PANEL.gamma_multiply(0.94));
    let left = pos2(r.center().x - first / 2.0, r.top() + 15.0);
    let bar = left.x + name.size().x + 12.0;
    painter.galley(left - vec2(0.0, name.size().y / 2.0), name, theme::TEXT);
    if !points {
        let track = Rect::from_min_size(pos2(bar, left.y - 3.0), vec2(BAR, 6.0));
        painter.rect_filled(track, 3.0, theme::RAISED);
        painter.rect_filled(track.with_max_x(track.left() + BAR * h.clean), 3.0, theme::ACCENT);
        painter.circle_filled(pos2(track.left() + BAR * h.clean, left.y), 6.0, Color32::WHITE);
        painter.galley(pos2(track.right() + 8.0, left.y - percent.size().y / 2.0), percent, theme::TEXT);
    }
    let at = pos2(r.center().x - hint.size().x / 2.0, r.bottom() - 7.0 - hint.size().y);
    painter.galley(at, hint, theme::DIM);
}

/// The places to take hold of a shape, and the middle to move all of it.
fn grips(s: &Shape, m: &Affine) -> Vec<(Grip, Pos2)> {
    let at = |p: Point| {
        let p = m.apply(p.0, p.1);
        pos2(p.0, p.1)
    };
    let mut out: Vec<_> = s.points.iter().enumerate().map(|(i, p)| (Grip::Point(i), at(*p))).collect();
    if !matches!(s.kind, Kind::Ellipse | Kind::Circle) {
        let n = s.points.len() as f32;
        let c = s.points.iter().fold((0.0, 0.0), |a, p| (a.0 + p.0 / n, a.1 + p.1 / n));
        out.push((Grip::All, at(c)));
    }
    out
}

fn paint_grips(painter: &Painter, s: &Shape, m: &Affine) {
    let all = grips(s, m);
    let points: Vec<Pos2> = all.iter().filter(|g| g.0 != Grip::All).map(|g| g.1).collect();
    let thin = Stroke::new(1.0, theme::ACCENT);
    match s.kind {
        // The handles of the curve.
        Kind::Curve => {
            painter.line_segment([points[0], points[1]], thin);
            painter.line_segment([points[3], points[2]], thin);
        }
        Kind::Ellipse | Kind::Circle => {
            points[1..].iter().for_each(|p| _ = painter.line_segment([points[0], *p], thin))
        }
        _ => {}
    }
    for (grip, at) in all {
        let middle = grip == Grip::All || (grip == Grip::Point(0) && matches!(s.kind, Kind::Ellipse | Kind::Circle));
        painter.circle_filled(at, 7.0, Color32::from_black_alpha(90));
        painter.circle_filled(at, 5.5, if middle { theme::ACCENT } else { Color32::WHITE });
        painter.circle_stroke(at, 5.5, Stroke::new(1.5, theme::ACCENT_DIM));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Prepare;

    fn drawn(points: &[Point]) -> Held {
        let image = Arc::new(Image::new());
        let target = Target { layer: 0, frame: 0, prepare: Prepare::Nothing, image };
        let sample =
            |(i, p): (usize, &Point)| InputSample { x: p.0, y: p.1, time: i as f64 * 0.01, ..Default::default() };
        let samples = points.iter().enumerate().map(sample).collect();
        Held::new(target, (Tool::Brush, false), samples, 0.0, Affine::translate(10.0, 0.0)).unwrap()
    }

    fn ellipse() -> Held {
        let c = |i: i32| (i as f32 / 60.0 * std::f32::consts::TAU).sin_cos();
        let way: Vec<Point> = (0..=60).map(c).map(|(s, c)| (300.0 + 150.0 * c, 300.0 + 80.0 * s)).collect();
        drawn(&way)
    }

    const ALT: With = With { even: false, alt: true };
    const BOTH: With = With { even: true, alt: true };
    const EVEN: With = With { even: true, alt: false };

    #[test]
    fn dragging_goes_back_to_the_stroke() {
        let mut h = ellipse();
        h.drawn_as(Path::line([(0.0, 0.0), (1.0, 1.0)]));
        let (from, shape, plain) = (h.from, h.shape.clone(), With::default());
        assert!(h.drag((from.0 + 3.0, from.1), plain, 1.0, None) && h.clean == 1.0, "a hand trembles");
        assert!(!h.drag((from.0 + 3.0, from.1), plain, 1.0, None), "nothing new");
        h.drag((from.0, from.1 - REST - WAY / 2.0), plain, 1.0, None);
        assert!((h.clean - 0.5).abs() < 0.01 && h.shape == shape, "it stays where it is");
        h.drag((from.0, from.1 - 500.0), plain, 1.0, None);
        assert!(h.clean == 0.0 && h.is_drawn());
        h.drag((from.0, from.1 - 500.0 + WAY / 2.0), plain, 1.0, None);
        assert!((h.clean - 0.5).abs() < 0.01, "the other way at once: {}", h.clean);
        // On a small picture the hand goes just as far.
        let mut h = ellipse();
        h.drag((from.0, from.1 - (REST + WAY / 2.0) * 4.0), plain, 0.25, None);
        assert!((h.clean - 0.5).abs() < 0.01);
    }

    #[test]
    fn alt_turns_and_sizes_it() {
        let mut h = ellipse();
        let (from, plain) = (h.from, With::default());
        let axis = |h: &Held| {
            let (c, a) = (h.shape.points[0], h.shape.points[1]);
            ((a.1 - c.1).atan2(a.0 - c.0).to_degrees().rem_euclid(180.0), (a.0 - c.0).hypot(a.1 - c.1))
        };
        h.drag((from.0, from.1 - REST - WAY / 2.0), plain, 1.0, None);
        let half = h.clean;
        h.drag((from.0, from.1 - REST - WAY / 2.0), ALT, 1.0, None);
        assert!(axis(&h).0 < 1.0 || axis(&h).0 > 179.0, "no jump");
        // The pen goes to the other side of a quarter turn.
        let at = h.now.0;
        let d = (at.0 - 300.0, at.1 - 300.0);
        h.drag((300.0 - d.1, 300.0 + d.0), ALT, 1.0, None);
        assert!((axis(&h).0 - 90.0).abs() < 1.0 && (axis(&h).1 - 150.0).abs() < 2.0, "{:?}", axis(&h));
        assert_eq!(h.clean, half, "as rough as it was");
        h.drag((300.0 - d.1, 300.0 + d.0), BOTH, 1.0, None);
        h.drag((300.0 - 2.0 * d.1, 300.0 + 2.0 * d.0), BOTH, 1.0, None);
        assert!((axis(&h).0 - 90.0).abs() < 1.0 && (axis(&h).1 - 300.0).abs() < 4.0, "{:?}", axis(&h));
        // Letting go of the keys goes on from here.
        h.drag((300.0 - 2.0 * d.1, 300.0 + 2.0 * d.0 + 0.5), plain, 1.0, None);
        assert!((h.clean - half).abs() < 0.02 && h.shape.kind == Kind::Ellipse);
        assert!(!h.is_drawn());
    }

    #[test]
    fn a_held_line_can_be_level() {
        let way: Vec<Point> = (0..60).map(|i| (100.0 + 5.0 * i as f32, 100.0 + (i % 3) as f32)).collect();
        let mut h = drawn(&way);
        assert_eq!(h.shape.kind, Kind::Line);
        let (from, start) = (h.from, h.shape.points[0]);
        h.drag((from.0, from.1 + 80.0), ALT, 1.0, None);
        assert_eq!(h.shape.points[0], start, "it stays where it began");
        assert!(h.shape.points[1].1 > from.1 + 60.0);
        h.drag((from.0, from.1 + 12.0), ALT, 1.0, None);
        h.drag((from.0, from.1 + 12.0), EVEN, 1.0, None);
        assert!((h.shape.points[1].1 - start.1).abs() < 0.01, "level with Shift");
        let end = h.end().unwrap();
        assert!((end.0 - h.shape.points[1].0 - 10.0).abs() < 0.1, "on the layer");
    }

    #[test]
    fn its_points_can_be_moved_afterwards() {
        let mut h = ellipse();
        assert_eq!(h.shape.kind, Kind::Ellipse);
        let view = Affine::IDENTITY;
        assert_eq!(grips(&h.shape, &view).len(), 3);
        h.grab(Grip::Point(0), (300.0, 300.0));
        h.drag((320.0, 290.0), With::default(), 1.0, None);
        let m = h.shape.points[0];
        assert!((m.0 - 320.0).abs() < 3.0 && (m.1 - 290.0).abs() < 3.0, "{m:?}");
    }
}

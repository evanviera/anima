//! Draw and hold: the pen stays still at the end of a stroke, and what was
//! drawn becomes the clean shape that was meant. It can be slid while the pen
//! is still down, and changed afterwards until something else is done.

use crate::app::{App, Target, Tool};
use crate::repeat::Action;
use crate::theme;
use anima_core::brush::Path;
use anima_core::clean::{Kind, Rough, Shape};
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
    /// The whole shape follows the pen: longer, bigger, turned.
    Slide,
    Point(usize),
    All,
}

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
    rough: Arc<Rough>,
    /// From the paper to the layer.
    to_layer: Affine,
    /// Before the drag, and now.
    base: Shape,
    pub shape: Shape,
    from: Point,
    grip: Grip,
    /// The stroke as it was, for those who did not want a shape.
    path: Option<Path>,
    /// It is shown as it was drawn.
    drawn: bool,
    /// Its points can be moved.
    editing: bool,
    /// How it was before it was taken hold of again.
    was: Option<Box<Shaped>>,
}

impl Held {
    /// None if there is hardly anything.
    pub fn new(target: Target, tool: Tool, erase: bool, samples: Vec<InputSample>, to_layer: Affine) -> Option<Held> {
        let points: Vec<Point> = samples.iter().map(|s| (s.x, s.y)).collect();
        let rough = Rough::new(&points)?;
        let (shape, image) = (rough.best(), target.image.clone());
        let from = *points.last()?;
        let base = shape.clone();
        let (rough, seed, grip) = (Arc::new(rough), 0, Grip::Slide);
        let (path, drawn, editing, was) = (None, false, false, None);
        Some(Held {
            target,
            image,
            tool,
            erase,
            seed,
            samples,
            rough,
            to_layer,
            base,
            shape,
            from,
            grip,
            path,
            drawn,
            editing,
            was,
        })
    }

    pub fn drawn_as(&mut self, path: Path) {
        self.path = Some(path);
    }

    /// Goes along a guide if it nearly does so already.
    pub fn settle_along(&mut self, g: &Guide) {
        self.shape = self.shape.along(g);
        self.base = self.shape.clone();
    }

    /// Takes hold of it once more.
    fn grab(&mut self, grip: Grip, from: Point) {
        (self.base, self.grip, self.from, self.drawn) = (self.shape.clone(), grip, from, false);
    }

    /// The pen has come to another place.
    pub fn drag(&mut self, to: Point, even: bool, guide: Option<&Guide>) {
        let d = (to.0 - self.from.0, to.1 - self.from.1);
        let new = match self.grip {
            Grip::Slide => self.base.slid(self.from, to),
            Grip::Point(i) => {
                let p = self.base.points[i];
                self.base.with_point(i, (p.0 + d.0, p.1 + d.1))
            }
            Grip::All => {
                let points = self.base.points.iter().map(|p| (p.0 + d.0, p.1 + d.1)).collect();
                Shape::new(self.base.kind, points)
            }
        };
        self.shape = match guide {
            _ if even => new.even(),
            Some(g) if self.grip != Grip::All => new.along(g),
            _ => new,
        };
    }

    pub fn action(&self) -> Action {
        if let Some(path) = self.path.as_ref().filter(|_| self.drawn) {
            return Action::Stroke { path: path.clone(), tool: self.tool, erase: self.erase };
        }
        let list = self.shape.samples(&self.samples).into_iter().map(|s| {
            let (x, y) = self.to_layer.apply(s.x, s.y);
            InputSample { x, y, ..s }
        });
        Action::Stroke { path: Path::exact(list), tool: self.tool, erase: self.erase }
    }

    /// Where the stroke ends, on the layer.
    pub fn end(&self) -> Option<Point> {
        let p = self.shape.outline(4.0).last().copied()?;
        Some(self.to_layer.apply(p.0, p.1))
    }
}

/// How strokes look at the moment. With other settings a shape would not stay
/// the same.
#[derive(Clone, PartialEq)]
struct Paint(Tool, [f32; 3], [f32; 4], StrokeMode, String);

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
        Paint(self.tool, self.prefs.fg, [b.shape.size, b.opacity, b.flow, b.shape.angle], self.mode, b.name.clone())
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
        let now = (!h.drawn).then_some(h.shape.kind);
        let (kinds, mut editing, drawn) = (h.rough.kinds(), h.editing, h.path.is_some());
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
        }
    }

    /// Makes something else of the last shape. None: the stroke as it was.
    fn reshape(&mut self, kind: Option<Kind>) {
        let guide = self.snapping(self.tool, false);
        let Some(mut held) = self.lift_shape() else { return };
        held.drawn = kind.is_none();
        if let Some(new) = kind.and_then(|k| held.rough.shape(k)) {
            held.shape = guide.map_or(new.clone(), |g| new.along(&g));
        }
        self.commit_shape(held);
    }

    /// Leaves the points of the last shape. False if there are none to be seen.
    pub fn leave_shape(&mut self) -> bool {
        self.canvas.shaped.take().is_some_and(|s| s.held.editing)
    }

    pub fn paint_shape(&self, painter: &Painter, m: &Affine) {
        let shown = |h: &&Held| h.editing && !h.drawn && !self.canvas.busy() && self.player.is_none();
        if let Some(h) = self.canvas.shaped.as_ref().map(|s| &s.held).filter(shown) {
            paint_grips(painter, &h.shape, m);
        }
    }
}

/// While the pen holds it: what it has become, and its points if those are
/// moved.
pub fn paint_held(painter: &Painter, h: &Held, m: &Affine, rect: Rect) {
    if h.grip != Grip::Slide {
        paint_grips(painter, &h.shape, m);
    }
    let text = format!("{}      Shift makes it even", h.shape.kind.label());
    let g = painter.layout_no_wrap(text, FontId::proportional(13.0), theme::TEXT);
    let r = Rect::from_center_size(rect.center_top() + vec2(0.0, 28.0), g.size() + vec2(24.0, 14.0));
    painter.rect_filled(r, 6.0, theme::PANEL.gamma_multiply(0.94));
    painter.galley(r.min + vec2(12.0, 7.0), g, theme::TEXT);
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
        Held::new(target, Tool::Brush, false, samples, Affine::translate(10.0, 0.0)).unwrap()
    }

    #[test]
    fn a_held_line_follows_the_pen() {
        let way: Vec<Point> = (0..60).map(|i| (100.0 + 5.0 * i as f32, 100.0 + (i % 3) as f32)).collect();
        let mut h = drawn(&way);
        assert_eq!(h.shape.kind, Kind::Line);
        let (from, start) = (h.from, h.shape.points[0]);
        h.drag((from.0, from.1 + 80.0), false, None);
        assert_eq!(h.shape.points[0], start, "it stays where it began");
        assert!((h.shape.points[1].1 - from.1 - 80.0).abs() < 4.0);
        h.drag((from.0, from.1 + 12.0), true, None);
        assert!((h.shape.points[1].1 - start.1).abs() < 0.01, "level with Shift");
        let end = h.end().unwrap();
        assert!((end.0 - h.shape.points[1].0 - 10.0).abs() < 0.1, "on the layer");
    }

    #[test]
    fn its_points_can_be_moved_afterwards() {
        let c = |i: i32| (i as f32 / 60.0 * std::f32::consts::TAU).sin_cos();
        let way: Vec<Point> = (0..=60).map(c).map(|(s, c)| (300.0 + 150.0 * c, 300.0 + 80.0 * s)).collect();
        let mut h = drawn(&way);
        assert_eq!(h.shape.kind, Kind::Ellipse);
        let view = Affine::IDENTITY;
        assert_eq!(grips(&h.shape, &view).len(), 3);
        h.grab(Grip::Point(0), (300.0, 300.0));
        h.drag((320.0, 290.0), false, None);
        let m = h.shape.points[0];
        assert!((m.0 - 320.0).abs() < 3.0 && (m.1 - 290.0).abs() < 3.0, "{m:?}");
    }
}

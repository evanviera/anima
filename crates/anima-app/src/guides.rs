//! Perspective guides: the tool to set them up, how they look, and what
//! drawing along them means. The geometry is in `anima_core::guide`.
//!
//! Vanishing points are mostly far outside of what one sees. So everything can
//! be done from where one draws: a corner is put on a corner of the drawing,
//! and its arms are pulled along the edges that begin there.

use crate::app::{App, Form, Tool};
use crate::commands::{self, Cmd};
use crate::keys::in_words;
use crate::panels::bar_slider;
use crate::theme::{self, Icon};
use anima_core::geom::Affine;
use anima_core::guide::{clipped, Axis, Guide, Kind};
use egui::{pos2, vec2, Align2, Color32, CursorIcon, FontId, Painter, Pos2, Rect, Shape, Stroke, Ui, Vec2};
use serde::{Deserialize, Serialize};

type Point = (f32, f32);

/// How they are used. What they are is a part of each shot.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct GuidePrefs {
    pub show: bool,
    /// Lines go along them.
    pub snap: bool,
    /// How well they can be seen.
    pub strength: f32,
    /// The side of a box that shapes are drawn on. None: flat on the paper.
    pub plane: Option<usize>,
    /// What a new one is like.
    pub kind: Kind,
}

impl Default for GuidePrefs {
    fn default() -> Self {
        GuidePrefs { show: true, snap: true, strength: 0.5, plane: None, kind: Kind::Two }
    }
}

/// Lines traced along the edges of a drawing, to find out its perspective.
pub struct Trace {
    lines: Vec<[Point; 2]>,
    now: Option<[Point; 2]>,
    before: Guide,
}

/// Steps of one drag are one step to undo.
const DRAG: u64 = 0x6D_0000_0001;
const FIELD: u64 = 0x6D_0000_0002;
/// How close to a handle the pointer has to be, in points.
const NEAR: f32 = 12.0;
/// How long the arms of the corner are.
const ARM: f32 = 84.0;

const HORIZON: Color32 = Color32::from_rgb(32, 164, 190);

/// Every direction has its colour, as in 3D programs.
fn color(kind: Kind, axis: usize) -> Color32 {
    const RED: Color32 = Color32::from_rgb(226, 84, 66);
    const BLUE: Color32 = Color32::from_rgb(62, 122, 232);
    const GREEN: Color32 = Color32::from_rgb(56, 162, 92);
    match (kind, axis) {
        (Kind::Square, 1) => GREEN,
        _ => [RED, BLUE, GREEN][axis.min(2)],
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Part {
    /// A vanishing point.
    Point(usize),
    Horizon,
    /// The left or the right end of the horizon.
    Tilt(bool),
    Corner,
    /// One of the directions at the corner.
    Arm(usize),
}

/// Something to take hold of.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Handle {
    part: Part,
    at: Pos2,
    /// It stands for something out of view, which is over there.
    away: Option<Vec2>,
}

/// The guide while it is dragged. Everything is worked out from how it was when
/// the drag began.
#[derive(Clone, Copy)]
pub struct Grab {
    /// None while an edge is traced.
    part: Option<Part>,
    start: Guide,
    /// Where the pointer was, on the paper.
    from: Point,
    /// What was taken hold of, on the paper.
    held: Point,
    /// Things that are far away move faster than the pointer.
    gain: f32,
    /// The point of the horizon it turns around.
    around: Point,
}

fn add(a: Point, b: Point) -> Point {
    (a.0 + b.0, a.1 + b.1)
}

fn on_screen(m: &Affine, p: Point) -> Pos2 {
    let p = m.apply(p.0, p.1);
    pos2(p.0, p.1)
}

fn on_paper(m: &Affine, p: Pos2) -> Point {
    m.invert().map_or((0.0, 0.0), |b| b.apply(p.x, p.y))
}

/// Where the way from the middle of a rectangle leaves it.
fn at_edge(r: Rect, d: Vec2) -> Pos2 {
    let t = |d: f32, half: f32| if d.abs() < 1e-6 { f32::MAX } else { half / d.abs() };
    r.center() + d * t(d.x, r.width() / 2.0).min(t(d.y, r.height() / 2.0))
}

/// The two ends of the horizon in a rectangle on the screen, from left to right.
fn horizon(g: &Guide, m: &Affine, view: Rect) -> Option<[Pos2; 2]> {
    let (a, b) = (on_screen(m, g.eye), on_screen(m, add(g.eye, g.level())));
    let d = (b - a).normalized() * 1.0e5;
    let (p, q) = (a - d, a + d);
    let area = [view.left(), view.top(), view.right(), view.bottom()];
    let (p, q) = clipped((p.x, p.y), (q.x, q.y), area)?;
    let (p, q) = (pos2(p.0, p.1), pos2(q.0, q.1));
    Some(if p.x <= q.x { [p, q] } else { [q, p] })
}

/// Which way an arm of the corner goes on the paper, and how far it is to the
/// vanishing point.
fn arm(a: &Axis, corner: Point) -> Option<(Point, f32)> {
    let w = a.at(corner)?;
    match a {
        Axis::Point(p) => Some((w, (p.0 - corner.0).hypot(p.1 - corner.1))),
        // Upwards, or else to the right.
        Axis::Way(_) if w.1 > 1e-3 || (w.1.abs() <= 1e-3 && w.0 < 0.0) => Some(((-w.0, -w.1), f32::MAX)),
        Axis::Way(_) => Some((w, f32::MAX)),
    }
}

/// Whether pulling at an arm changes anything.
fn has_arm(kind: Kind, axis: usize) -> bool {
    kind.points() == 0 || axis < kind.points()
}

/// Everything there is to take hold of, the most important things first.
/// `view` is what one sees of the canvas.
fn handles(g: &Guide, m: &Affine, view: Rect) -> Vec<Handle> {
    let mut out = Vec::new();
    let rim = view.shrink(16.0);
    let far = |part: Part, p: Pos2| {
        let d = (p - rim.center()).normalized();
        Handle { part, at: at_edge(rim, d), away: Some(d) }
    };
    for (i, p) in g.points().into_iter().enumerate() {
        let (part, s) = (Part::Point(i), on_screen(m, p));
        out.push(if rim.contains(s) { Handle { part, at: s, away: None } } else { far(part, s) });
    }
    let corner = on_screen(m, g.corner);
    if rim.contains(corner) {
        for (i, a) in g.axes().iter().enumerate().filter(|a| has_arm(g.kind, a.0)) {
            let Some((w, length)) = arm(a, g.corner) else { continue };
            let tip = on_screen(m, add(g.corner, w)) - corner;
            let length = (length * tip.length() * 0.7).min(ARM);
            out.push(Handle { part: Part::Arm(i), at: corner + tip.normalized() * length, away: None });
        }
        out.push(Handle { part: Part::Corner, at: corner, away: None });
    }
    if g.has_horizon() {
        match horizon(g, m, rim) {
            Some([a, b]) => {
                let d = (b - a).normalized() * ((b - a).length() * 0.25).min(38.0);
                out.push(Handle { part: Part::Tilt(false), at: a + d, away: None });
                out.push(Handle { part: Part::Tilt(true), at: b - d, away: None });
            }
            None => {
                // Straight up or down from the middle.
                let (a, l) = (on_screen(m, g.eye), on_screen(m, add(g.eye, g.level())));
                let l = (l - a).normalized();
                let c = rim.center();
                out.push(far(Part::Horizon, a + l * (c - a).dot(l)));
            }
        }
    }
    out
}

fn part_at(g: &Guide, m: &Affine, view: Rect, p: Pos2) -> Option<Handle> {
    let all = handles(g, m, view);
    let near = all.iter().filter(|h| h.at.distance(p) < NEAR);
    // Of those that are close to each other the first ones count, unless
    // another one is hit right in the middle.
    if let Some(h) = near.clone().find(|h| h.at.distance(p) < NEAR / 2.0).or(near.clone().next()) {
        return Some(*h);
    }
    let [a, b] = horizon(g, m, view)?;
    let d = (b - a).normalized();
    let on = a + d * (p - a).dot(d);
    (g.has_horizon() && on.distance(p) < 7.0).then_some(Handle { part: Part::Horizon, at: on, away: None })
}

impl Grab {
    /// The guide with the pointer at another place.
    fn dragged(&self, to: Point, shift: bool, alt: bool) -> Guide {
        let mut g = self.start;
        let d = ((to.0 - self.from.0) * self.gain, (to.1 - self.from.1) * self.gain);
        let at = add(self.held, d);
        match self.part {
            None => {}
            Some(Part::Point(i)) if alt && i < 2 && g.kind.points() >= 2 => g.turn_scene(i, at),
            Some(Part::Point(i)) => g.set_point(i, at, shift),
            Some(Part::Horizon) => g.set_horizon(at),
            Some(Part::Tilt(right)) => {
                let (c, sign) = (self.around, if right { 1.0 } else { -1.0 });
                g.set_tilt((sign * (at.1 - c.1)).atan2(sign * (at.0 - c.0)), c);
            }
            Some(Part::Corner) => g.corner = at,
            Some(Part::Arm(i)) => {
                g.aim(i, g.corner, at);
                if alt && i < 2 && g.kind.points() >= 2 {
                    let p = g.points()[i];
                    g = self.start;
                    g.turn_scene(i, p);
                }
            }
        }
        g.sane()
    }
}

/// What to trace next.
fn next_edge(kind: Kind, n: usize) -> &'static str {
    match (kind, n) {
        (_, 0) => "Trace an edge of your drawing that runs into the distance.",
        (_, 1) => "Now another edge that runs the same way in the real place, like the other side of a road.",
        (_, 2) => "Now an edge that runs the other way.",
        (_, 3) => "And another one like that.",
        (_, 4) => "Now an upright edge.",
        _ => "And another upright one.",
    }
}

impl App {
    /// The guide of this shot, if it is to be seen.
    pub fn guide(&self) -> Option<&Guide> {
        self.shot().guide.as_ref().filter(|_| self.prefs.guides.show || self.tool == Tool::Guide)
    }

    /// The guide that a tool draws along. `free` is the key that lets go of it.
    pub fn snapping(&self, tool: Tool, free: bool) -> Option<Guide> {
        let on = self.prefs.guides.show && self.prefs.guides.snap && !free;
        let along = matches!(tool, Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::Line);
        self.shot().guide.filter(|_| on && along)
    }

    /// The guide and the side of a box that shapes are drawn on.
    pub fn plane(&self) -> Option<(Guide, usize)> {
        let g = self.shot().guide.filter(|_| self.prefs.guides.show)?;
        let plane = self.prefs.guides.plane.filter(|p| *p < g.kind.planes().len())?;
        Some((g, plane))
    }

    fn set_guide(&mut self, label: &str, key: u64, g: Option<Guide>) {
        if self.shot().guide != g {
            self.edit_keyed(label, key, |p, c| p.shot_mut(c.shot).guide = g);
        }
    }

    /// Gives this shot a guide of another kind.
    pub fn guide_kind(&mut self, kind: Option<Kind>) {
        self.trace = None;
        let canvas = self.project.canvas();
        let new = kind.map(|kind| {
            self.prefs.guides.kind = kind;
            self.shot().guide.map_or_else(|| Guide::new(kind, canvas), |g| Guide { kind, ..g })
        });
        self.prefs.guides.show |= new.is_some();
        self.set_guide(if new.is_some() { "Perspective guide" } else { "Remove guide" }, 0, new);
    }

    /// Someone took the tool: there is something to work with at once.
    pub fn begin_guide(&mut self) {
        self.prefs.guides.show = true;
        if self.shot().guide.is_none() {
            self.guide_kind(Some(self.prefs.guides.kind));
        }
    }

    pub fn guide_command(&mut self, cmd: Cmd) {
        match cmd {
            Cmd::ShowGuide => {
                self.prefs.guides.show = !self.prefs.guides.show;
                if self.prefs.guides.show && self.shot().guide.is_none() {
                    let tool = Cmd::Use(Tool::Guide).key_or_name(&self.files.ctx);
                    self.toast(format!("This shot has no guide yet. {tool} makes one."));
                }
            }
            Cmd::SnapGuide => {
                self.prefs.guides.snap = !self.prefs.guides.snap;
                self.toast(if self.prefs.guides.snap { "Lines go along the guide" } else { "Lines go anywhere" });
            }
            Cmd::MatchGuide => {
                self.commit_float();
                self.tool = Tool::Guide;
                self.begin_guide();
                self.start_trace();
            }
            Cmd::RemoveGuide => self.guide_kind(None),
            _ => {}
        }
    }

    fn start_trace(&mut self) {
        let Some(mut before) = self.shot().guide else { return };
        if !before.has_horizon() {
            before.kind = Kind::Two;
        }
        self.trace = Some(Trace { lines: Vec::new(), now: None, before });
    }

    /// Takes hold of what is under the pointer. Anywhere else the corner comes
    /// there.
    pub fn grab_guide(&mut self, screen: Pos2, m: &Affine) -> Option<Grab> {
        let from = on_paper(m, screen);
        if self.shot().guide.is_none() {
            self.begin_guide();
            // Its corner comes to the pointer.
            let g = self.shot().guide?;
            self.set_guide("Perspective guide", 0, Some(Guide { corner: from, ..g }));
        }
        let start = self.shot().guide?;
        let view = self.canvas.rect;
        let gone = Grab { part: None, start, from, held: from, gain: 1.0, around: start.eye };
        if let Some(t) = &mut self.trace {
            t.now = Some([from; 2]);
            return Some(gone);
        }
        let Some(h) = part_at(&start, m, view, screen) else {
            let g = Guide { corner: from, ..start }.sane();
            self.set_guide("Move guide", DRAG, Some(g));
            return Some(Grab { part: Some(Part::Corner), start: g, ..gone });
        };
        let held = match h.part {
            Part::Point(i) => start.points()[i],
            Part::Corner => start.corner,
            Part::Horizon if h.away.is_some() => {
                // The place of the horizon that is nearest to what one sees.
                let (c, l) = (on_paper(m, view.center()), start.level());
                let t = (c.0 - start.eye.0) * l.0 + (c.1 - start.eye.1) * l.1;
                add(start.eye, (l.0 * t, l.1 * t))
            }
            _ => on_paper(m, h.at),
        };
        let gain = match h.away {
            Some(_) => {
                let c = view.center();
                (on_screen(m, held).distance(c) / h.at.distance(c).max(1.0)).clamp(1.0, 400.0)
            }
            None => 1.0,
        };
        let around = horizon(&start, m, view).map_or(start.eye, |[a, b]| on_paper(m, a + (b - a) / 2.0));
        Some(Grab { part: Some(h.part), held, gain, around, ..gone })
    }

    pub fn drag_guide(&mut self, grab: &Grab, to: Point, shift: bool, alt: bool) {
        match (&mut self.trace, grab.part) {
            (Some(t), None) => t.now = t.now.map(|l| [l[0], to]),
            (_, Some(_)) => self.set_guide("Move guide", DRAG, Some(grab.dragged(to, shift, alt))),
            _ => {}
        }
    }

    pub fn release_guide(&mut self) {
        let zoom = self.canvas.view.zoom;
        let c = self.project.canvas();
        let middle = ((c.x0 + c.x1) as f32 / 2.0, (c.y0 + c.y1) as f32 / 2.0);
        let Some(t) = &mut self.trace else { return };
        let Some([a, b]) = t.now.take() else { return };
        if (a.0 - b.0).hypot(a.1 - b.1) * zoom < 12.0 {
            return;
        }
        t.lines.push([a, b]);
        if !t.lines.len().is_multiple_of(2) {
            return;
        }
        let mut g = t.before.traced(&t.lines, middle);
        // It shows right where one is looking.
        g.corner = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
        if t.lines.len() >= 2 * t.before.kind.points() {
            self.trace = None;
        }
        self.set_guide("Match the drawing", 0, Some(g));
    }

    /// The lines of the guide, for any tool.
    pub fn paint_guide(&self, painter: &Painter, m: &Affine) {
        let Some(g) = self.guide() else { return };
        let (view, tool) = (self.canvas.rect, self.tool == Tool::Guide);
        let canvas = self.project.canvas();
        // What one sees of the paper. While drawing only the canvas counts.
        let corners = [view.left_top(), view.right_top(), view.right_bottom(), view.left_bottom()];
        let seen = corners.map(|p| on_paper(m, p));
        let low = seen.iter().fold((f32::MAX, f32::MAX), |a, p| (a.0.min(p.0), a.1.min(p.1)));
        let high = seen.iter().fold((f32::MIN, f32::MIN), |a, p| (a.0.max(p.0), a.1.max(p.1)));
        let stage = if self.camera_in_use() { self.project.stage(self.shot()) } else { canvas };
        let area = match tool {
            true => [low.0, low.1, high.0, high.1],
            false => [
                low.0.max(stage.x0 as f32),
                low.1.max(stage.y0 as f32),
                high.0.min(stage.x1 as f32),
                high.1.min(stage.y1 as f32),
            ],
        };
        if area[0] >= area[2] || area[1] >= area[3] {
            return;
        }
        let middle = ((canvas.x0 + canvas.x1) as f32 / 2.0, (canvas.y0 + canvas.y1) as f32 / 2.0);
        let scale = m.det().abs().sqrt();
        let strength = self.prefs.guides.strength.clamp(0.0, 1.0);
        // So that all of it is there at half the way.
        let alpha = |strong: bool| (strength * if strong { 1.3 } else { 0.62 }).min(1.0);
        for l in g.lines(area, middle, scale) {
            let c = color(g.kind, l.axis).gamma_multiply(alpha(l.strong));
            painter.line_segment([on_screen(m, l.from), on_screen(m, l.to)], (1.0, c));
        }
        if g.has_horizon() {
            let d = g.level();
            let far = ((area[2] - area[0]).hypot(area[3] - area[1]) + 1.0) * 2.0;
            let mid = ((area[0] + area[2]) / 2.0, (area[1] + area[3]) / 2.0);
            let t = (mid.0 - g.eye.0) * d.0 + (mid.1 - g.eye.1) * d.1;
            let ends = [t - far, t + far].map(|t| add(g.eye, (d.0 * t, d.1 * t)));
            if let Some((a, b)) = clipped(ends[0], ends[1], area) {
                let c = HORIZON.gamma_multiply(if tool { 1.0 } else { (strength * 1.8).min(1.0) });
                painter.line_segment([on_screen(m, a), on_screen(m, b)], (if tool { 2.0 } else { 1.5 }, c));
            }
        }
    }

    /// Where lines from the pen can go, before one is drawn.
    pub fn paint_ways(&self, painter: &Painter, m: &Affine, at: Pos2, around: f32) {
        let Some(g) = self.snapping(self.tool, false) else { return };
        let from = on_paper(m, at);
        for (i, a) in g.axes().iter().enumerate() {
            let Some(w) = a.at(from) else { continue };
            let d = (on_screen(m, add(from, w)) - at).normalized();
            for d in [d, -d] {
                let near = around.clamp(10.0, 60.0) + 4.0;
                for (from, to, a) in [(0.0, 14.0, 0.8), (14.0, 28.0, 0.35)] {
                    let c = color(g.kind, i).gamma_multiply(a);
                    painter.line_segment([at + d * (near + from), at + d * (near + to)], (1.5, c));
                }
            }
        }
    }

    /// The one line that is being drawn along.
    pub fn paint_way(&self, painter: &Painter, m: &Affine, g: &Guide, axis: usize, from: Point) {
        let Some(a) = g.axes().get(axis).copied() else { return };
        let Some(w) = a.at(from) else { return };
        let s = on_screen(m, from);
        let d = (on_screen(m, add(from, w)) - s).normalized() * 4000.0;
        let c = color(g.kind, axis).gamma_multiply(0.7);
        painter.line_segment([s - d, s + d], (1.0, c));
        if let Axis::Point(p) = a {
            painter.circle_stroke(on_screen(m, p), 5.0, (1.5, c));
        }
    }

    /// What one takes hold of, with the tool in hand.
    pub fn paint_guide_handles(&self, painter: &Painter, m: &Affine, pointer: Option<Pos2>) {
        let view = self.canvas.rect;
        if let Some(t) = &self.trace {
            for (i, l) in t.lines.iter().chain(&t.now).enumerate() {
                let c = color(Kind::Three, i / 2);
                let (a, b) = (on_screen(m, l[0]), on_screen(m, l[1]));
                painter.line_segment([a, b], (5.0, Color32::from_black_alpha(90)));
                painter.line_segment([a, b], (2.5, c));
                painter.circle_filled(a, 3.5, c);
                painter.circle_filled(b, 3.5, c);
            }
            let text = next_edge(t.before.kind, t.lines.len());
            let g = painter.layout_no_wrap(text.into(), FontId::proportional(13.0), theme::TEXT);
            let r = Rect::from_center_size(view.center_top() + vec2(0.0, 30.0), g.size() + vec2(24.0, 14.0));
            painter.rect_filled(r, 6.0, theme::PANEL.gamma_multiply(0.94));
            painter.galley(r.min + vec2(12.0, 7.0), g, theme::TEXT);
            return;
        }
        let Some(g) = &self.shot().guide else { return };
        let all = handles(g, m, view);
        let hot = pointer.and_then(|p| part_at(g, m, view, p)).map(|h| h.part);
        let shade = Color32::from_black_alpha(90);
        let corner = on_screen(m, g.corner);
        // Where the edges of the box go on to.
        for (i, a) in g.axes().iter().enumerate() {
            if let Some((w, length)) = arm(a, g.corner).filter(|_| view.contains(corner)) {
                let tip = on_screen(m, add(g.corner, w)) - corner;
                let d = tip.normalized();
                let all = (length * tip.length()).min(4000.0);
                let c = color(g.kind, i);
                painter.line_segment([corner, corner + d * all], (1.0, c));
                let own = d * (length * tip.length() * 0.7).min(ARM);
                painter.line_segment([corner, corner + own], (5.0, shade));
                painter.line_segment([corner, corner + own], (2.5, c));
            }
        }
        let dot = |at: Pos2, r: f32, c: Color32, on: bool| {
            let r = if on { r + 1.5 } else { r };
            painter.circle_filled(at, r + 2.5, shade);
            painter.circle_filled(at, r + 1.5, Color32::WHITE);
            painter.circle_filled(at, r, c);
        };
        for h in all.iter().rev() {
            let on = hot == Some(h.part);
            match (h.part, h.away) {
                (Part::Point(i), None) => dot(h.at, 6.0, color(g.kind, i), on),
                (Part::Point(_) | Part::Horizon, Some(d)) => {
                    let c = if let Part::Point(i) = h.part { color(g.kind, i) } else { HORIZON };
                    let side = vec2(-d.y, d.x);
                    let k = if on { 1.25 } else { 1.0 };
                    let tip = |k: f32| {
                        vec![
                            h.at + d * 11.0 * k,
                            h.at - d * 5.0 * k + side * 9.0 * k,
                            h.at - d * 5.0 * k - side * 9.0 * k,
                        ]
                    };
                    painter.add(Shape::convex_polygon(tip(k * 1.35), shade, Stroke::NONE));
                    painter.add(Shape::convex_polygon(tip(k), c, Stroke::new(1.5, Color32::WHITE)));
                }
                (Part::Arm(i), _) => dot(h.at, 5.0, color(g.kind, i), on),
                (Part::Corner, _) => dot(h.at, 5.5, theme::PANEL, on),
                (Part::Tilt(_), _) => dot(h.at, 4.0, HORIZON, on),
                _ => {}
            }
        }
        if let Some([a, _]) = horizon(g, m, view.shrink(16.0)).filter(|_| g.has_horizon()) {
            let at = a + vec2(52.0, if a.y < view.top() + 40.0 { 12.0 } else { -12.0 });
            painter.text(at, Align2::LEFT_CENTER, "Horizon", FontId::proportional(11.0), HORIZON);
        }
        if hot == Some(Part::Horizon) {
            if let Some([a, b]) = horizon(g, m, view) {
                painter.line_segment([a, b], (3.0, HORIZON));
            }
        }
    }

    pub fn guide_cursor(&self, p: Pos2, m: &Affine) -> CursorIcon {
        let Some(g) = self.shot().guide.as_ref().filter(|_| self.trace.is_none()) else { return CursorIcon::Crosshair };
        match part_at(g, m, self.canvas.rect, p).map(|h| h.part) {
            Some(Part::Horizon) => CursorIcon::ResizeVertical,
            Some(Part::Tilt(_)) => CursorIcon::Alias,
            Some(_) if self.canvas.busy() => CursorIcon::Grabbing,
            Some(_) => CursorIcon::Grab,
            None => CursorIcon::Crosshair,
        }
    }

    /// Gives other shots the guide of this one.
    fn share_guide(&mut self, shots: Vec<usize>) {
        let g = self.shot().guide;
        let n = shots.iter().filter(|i| self.project.shots[**i].guide != g).count();
        if n == 0 {
            return self.toast("They have this guide already");
        }
        self.edit("Use guide in other shots", |p, _| {
            for i in shots {
                if p.shots[i].guide != g {
                    p.shot_mut(i).guide = g;
                }
            }
        });
        self.toast(format!("Put this guide in {n} more {}", if n == 1 { "shot" } else { "shots" }));
    }
}

/// The options of the tool.
pub fn options(app: &mut App, ui: &mut Ui) {
    let now = app.shot().guide;
    if app.trace.is_some() {
        ui.label(egui::RichText::new("Match the drawing").strong());
        ui.add_space(4.0);
        let n = app.trace.as_ref().map_or(0, |t| t.lines.len());
        for (points, name) in [(1, "1 point"), (2, "2 points"), (3, "3 points")] {
            let Some(t) = &mut app.trace else { return };
            let kind = [Kind::One, Kind::Two, Kind::Three][points - 1];
            if ui.add_enabled(n <= 2 * points, egui::Button::selectable(t.before.kind == kind, name)).clicked() {
                t.before.kind = kind;
            }
        }
        ui.add_space(6.0);
        if ui.add_enabled(n > 0, egui::Button::new("Undo line")).clicked() {
            if let Some(t) = &mut app.trace {
                t.lines.pop();
            }
        }
        if ui.button(if n >= 2 { "Done" } else { "Cancel" }).on_hover_text("Esc").clicked() {
            app.trace = None;
        }
        ui.weak("Two edges that are parallel in the real place give each vanishing point.");
        return;
    }
    if ui.selectable_label(now.is_none(), "None").on_hover_text("This shot has no guide").clicked() {
        app.guide_kind(None);
    }
    for kind in Kind::ALL {
        if ui.selectable_label(now.is_some_and(|g| g.kind == kind), kind.label()).clicked() {
            app.guide_kind(Some(kind));
        }
    }
    let Some(g) = now else {
        ui.weak("Choose a kind, or click where a corner is.");
        return;
    };
    ui.add_space(4.0);
    let b =
        ui.button("Match the drawing").on_hover_text("Trace a few edges of what is drawn, and the guide fits to it");
    if b.clicked() {
        app.run(Cmd::MatchGuide, ui.ctx());
    }
    ui.add_space(4.0);
    toggles(app, ui);
    bar_slider(ui, "Strength", &mut app.prefs.guides.strength, 0.05..=1.0, false, "%");
    ui.label(egui::RichText::new("Spacing").color(theme::DIM));
    let mut spacing = g.spacing;
    let field = egui::DragValue::new(&mut spacing).range(4.0..=4000.0).speed(1.0).suffix(" px").max_decimals(0);
    if ui.add(field).on_hover_text("Between two lines, in the middle of the picture").changed() {
        app.set_guide("Spacing of the guide", FIELD, Some(Guide { spacing, ..g }.sane()));
    }
    ui.menu_button("More", |ui| more(app, ui, &g));
    let text = match g.kind.points() {
        0 => "Pull an arm to turn it. Click where a line should go through.",
        1 => "Put the corner on your drawing and pull its arm along an edge. Drag the horizon up or down.",
        _ => "Put the corner on a corner of your drawing and pull its arms along the edges. Alt turns the scene.",
    };
    ui.add(egui::Label::new(egui::RichText::new(in_words(text)).weak()).truncate());
}

fn more(app: &mut App, ui: &mut Ui, g: &Guide) {
    let (here, n) = (app.cursor.shot, app.project.shots.len());
    let picked = app.picked_shots();
    if ui.add_enabled(picked.len() > 1, egui::Button::new("Use in the selected shots")).clicked() {
        app.share_guide(picked);
        ui.close();
    }
    if ui.add_enabled(n > 1, egui::Button::new("Use in all shots")).clicked() {
        app.share_guide((0..n).collect());
        ui.close();
    }
    let other = app.project.shots[..here].iter().rev().find_map(|s| s.guide);
    if ui.add_enabled(other.is_some(), egui::Button::new("Take the one of the shot before")).clicked() {
        app.set_guide("Perspective guide", 0, other);
        ui.close();
    }
    ui.separator();
    if ui.add_enabled(g.tilt != 0.0, egui::Button::new("Level the horizon")).clicked() {
        let mut g = *g;
        g.set_tilt(0.0, g.corner);
        app.set_guide("Level the horizon", 0, Some(g));
        ui.close();
    }
    if ui.button("Start over").clicked() {
        let new = Guide::new(g.kind, app.project.canvas());
        app.set_guide("Perspective guide", 0, Some(new));
        ui.close();
    }
}

/// Whether the guide is seen, and whether lines go along it.
fn toggles(app: &mut App, ui: &mut Ui) {
    commands::icon(app, ui, Cmd::ShowGuide, Icon::Guide, 22.0);
    commands::icon(app, ui, Cmd::SnapGuide, Icon::Magnet, 22.0);
}

/// The same in the options of tools that draw, for shots with a guide.
pub fn drawing_options(app: &mut App, ui: &mut Ui) {
    let Some(g) = app.shot().guide else { return };
    ui.add_space(4.0);
    if app.tool != Tool::Shape {
        return toggles(app, ui);
    }
    commands::icon(app, ui, Cmd::ShowGuide, Icon::Guide, 22.0);
    if !app.prefs.guides.show || app.shape.0 == Form::Free {
        return;
    }
    let planes = g.kind.planes();
    let now = app.prefs.guides.plane.filter(|p| *p < planes.len());
    egui::ComboBox::from_id_salt("plane")
        .width(92.0)
        .selected_text(now.map_or("On the paper", |p| planes[p].0))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut app.prefs.guides.plane, None, "On the paper");
            for (i, (name, _)) in planes.iter().enumerate() {
                ui.selectable_value(&mut app.prefs.guides.plane, Some(i), *name);
            }
        })
        .response
        .on_hover_text("Which side of a box rectangles and ellipses are drawn on");
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::IRect;

    const VIEW: Rect = Rect { min: pos2(100.0, 50.0), max: pos2(1060.0, 590.0) };

    /// The canvas of 1920 × 1080 fills the view.
    fn look() -> Affine {
        Affine::scale(0.5, 0.5).then(&Affine::translate(100.0, 50.0))
    }

    fn guide(kind: Kind) -> Guide {
        Guide::new(kind, IRect::from_size(1920, 1080))
    }

    fn grab(g: &Guide, at: Pos2) -> Grab {
        let m = look();
        let h = part_at(g, &m, VIEW, at).unwrap();
        let held = match h.part {
            Part::Point(i) => g.points()[i],
            _ => on_paper(&m, h.at),
        };
        Grab { part: Some(h.part), start: *g, from: on_paper(&m, at), held, gain: 1.0, around: g.eye }
    }

    #[test]
    fn everything_can_be_reached_from_any_view() {
        for kind in Kind::ALL {
            let g = guide(kind);
            for zoom in [0.1, 0.5, 3.0] {
                for shift in [(0.0, 0.0), (-3000.0, 900.0), (2000.0, -5000.0)] {
                    let m = Affine::scale(zoom, zoom).then(&Affine::translate(shift.0, shift.1));
                    let all = handles(&g, &m, VIEW);
                    assert!(all.iter().all(|h| VIEW.contains(h.at)), "{kind:?} {zoom} {shift:?}");
                    let n = |f: fn(Part) -> bool| all.iter().filter(|h| f(h.part)).count();
                    assert_eq!(n(|p| matches!(p, Part::Point(_))), kind.points());
                    if g.has_horizon() {
                        assert!(n(|p| matches!(p, Part::Tilt(_) | Part::Horizon)) > 0);
                    }
                }
            }
        }
    }

    #[test]
    fn arms_follow_the_edges_of_a_drawing() {
        let (g, m) = (guide(Kind::Two), look());
        let tip = handles(&g, &m, VIEW).into_iter().find(|h| h.part == Part::Arm(0)).unwrap().at;
        let height = g.eye.1;
        let to = on_paper(&m, tip + vec2(0.0, 20.0));
        let new = grab(&g, tip).dragged(to, false, false);
        let p = new.points()[0];
        assert_eq!(new.eye.1, height, "the horizon stays");
        assert_ne!(p, g.points()[0]);
        assert_eq!(new.points()[1], g.points()[1]);
        // The edge goes through the pointer.
        let w = new.axes()[0].at(g.corner).unwrap();
        let d = (to.0 - g.corner.0, to.1 - g.corner.1);
        assert!((w.0 * d.1 - w.1 * d.0).abs() < 0.1);
        let turned = grab(&g, tip).dragged(to, false, true);
        assert_ne!(turned.points()[1], g.points()[1], "with Alt the other one goes along");
    }

    #[test]
    fn the_horizon_moves_up_and_down() {
        let (g, m) = (guide(Kind::Two), look());
        let y = on_screen(&m, g.eye).y;
        let at = pos2(700.0, y + 3.0);
        assert_eq!(part_at(&g, &m, VIEW, at).unwrap().part, Part::Horizon);
        let new = grab(&g, at).dragged(on_paper(&m, at + vec2(90.0, -50.0)), false, false);
        assert!((new.eye.1 - (g.eye.1 - 100.0)).abs() < 0.01);
        assert!(new.points().iter().zip(g.points()).all(|(a, b)| (a.0 - b.0).abs() < 0.01), "only up");
        assert!(part_at(&g, &m, VIEW, pos2(700.0, y + 60.0)).is_none(), "anywhere else is for the corner");
        assert!(part_at(&guide(Kind::Isometric), &m, VIEW, at).is_none());
    }

    #[test]
    fn points_out_of_view_are_at_the_edge() {
        let (g, m) = (guide(Kind::Two), look());
        let all = handles(&g, &m, VIEW);
        let left = all.iter().find(|h| h.part == Part::Point(0)).unwrap();
        assert!(left.away.is_some_and(|d| d.x < 0.0) && left.at.x < VIEW.left() + 20.0);
        let near = Guide { two: [-400.0, 400.0], ..g };
        assert!(handles(&near, &m, VIEW).iter().filter(|h| matches!(h.part, Part::Point(_))).all(|h| h.away.is_none()));
    }
}

//! The drawing area: view navigation, pen input, painting and overlays.

use crate::app::{App, Form, Target, Tool};
use crate::camera;
use crate::commands::Cmd;
use crate::glide::closer;
use crate::gpu::{self, CanvasCallback, DrawItem, Job, Op, ViewUniform};
use crate::gradients::Pulling;
use crate::guides;
use crate::held::{self, Held, Shaped, With};
use crate::keys::{Go, Keymap};
use crate::motion_tool;
use crate::nodes::{dropper, handles};
use crate::paper::room_for;
use crate::push_tool::{Pushed, Pushing};
use crate::record::Subject;
use crate::repeat::{stroke_label, Action};
use crate::select::Finding;
use crate::theme::{self, Icon};
use crate::transform_tool::{Float, Grab, Hold, Way};
use anima_core::brush::Path;
use anima_core::camera::Pose;
use anima_core::color::unpremultiply;
use anima_core::geom::Affine;
use anima_core::guide::{Guide, Point};
use anima_core::history::Cursor;
use anima_core::render::{self, Step};
use anima_core::{motion, BlendMode, IRect, Image, InputSample, Mask, Project, Shot, Stroke, StrokeParams, TILE};
use egui::{pos2, vec2, Color32, CursorIcon, Key, PointerButton, Pos2, Rect, Shape, Vec2};
use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

#[derive(Clone, Copy, Debug)]
pub struct View {
    /// Canvas point in the middle of the widget. Looking through the camera, a
    /// point in its frame.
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
pub struct Painting {
    stroke: Stroke,
    params: StrokeParams,
    target: Target,
    image: Arc<Image>,
    /// Whose brush it is painted with.
    tool: Tool,
    erase: bool,
    changed: bool,
    last: (f32, f32),
    /// From the paper to the layer.
    to_layer: Affine,
    /// All of it on the paper, for the clean shape it may become.
    samples: Vec<InputSample>,
    /// It goes along a guide.
    along: Option<Along>,
    /// Where the pen rests, and since when.
    rest: (Pos2, f64),
}

/// A stroke along one of the directions of a guide. Which one shows as soon as
/// the pen has gone a little way.
struct Along {
    guide: Guide,
    axis: Option<usize>,
    /// The direction is not looked for any more.
    settled: bool,
    /// Where the hand went when that was so.
    heading: Option<Point>,
    /// Where it was when its direction was last looked at.
    mark: Point,
}

impl Along {
    fn new(guide: Guide, from: Point) -> Along {
        Along { guide, axis: None, settled: false, heading: None, mark: from }
    }

    /// Whether the hand has turned off the line: it draws a circle or scribbles,
    /// and wants no straight line. An unsteady hand, one that goes back over its
    /// line and a flick at the end do not count. `scale` is from the paper to
    /// points.
    fn left(&mut self, from: Point, to: Point, scale: f32) -> bool {
        let (Some(axis), true) = (self.axis, self.settled) else { return false };
        let (dx, dy) = (to.0 - self.mark.0, to.1 - self.mark.1);
        let step = dx.hypot(dy);
        if step * scale < STEP {
            return false;
        }
        self.mark = to;
        let now = (dx / step, dy / step);
        let first = *self.heading.get_or_insert_with(|| {
            let (x, y) = (to.0 - from.0, to.1 - from.1);
            let long = x.hypot(y).max(1e-3);
            (x / long, y / long)
        });
        let on = self.guide.along(axis, from, to);
        let aside = (to.0 - on.0).hypot(to.1 - on.1) * scale;
        // More than 50 degrees.
        aside > ASIDE && first.0 * now.0 + first.1 * now.1 < 0.64
    }
}

/// How far the pen goes before a direction is chosen, and until it stays, in
/// points.
const CHOOSE: f32 = 6.0;
const SETTLE: f32 = 36.0;
/// How often the direction of the hand is looked at, and how far off its line
/// it has to be to leave it, in points.
const STEP: f32 = 12.0;
const ASIDE: f32 = 14.0;
/// A hand that holds still moves less than this, in points.
const STILL: f32 = 3.5;
/// Strokes shorter than this never become shapes, in points.
const SHORT: f32 = 24.0;

/// How wide or high a stroke is.
fn extent(samples: &[InputSample]) -> f32 {
    let all = |f: fn(&InputSample) -> f32| {
        let (a, b) = samples.iter().map(f).fold((f32::MAX, f32::MIN), |r, v| (r.0.min(v), r.1.max(v)));
        b - a
    };
    all(|s| s.x).max(all(|s| s.y))
}

/// A straight line or a shape that follows the pointer until it is released.
pub struct Ruled {
    /// None for a line.
    shape: Option<(Form, bool)>,
    from: (f32, f32),
    to: (f32, f32),
    /// `from` is the middle and not a corner.
    centered: bool,
    /// The way of the pointer, for freehand shapes.
    points: Vec<(f32, f32)>,
    erase: bool,
    seed: u64,
    target: Target,
    image: Arc<Image>,
    /// Lines go along it.
    along: Option<Guide>,
    /// Shapes lie on this side of a box.
    plane: Option<(Guide, usize)>,
    /// `from` and the pointer on the paper, and the way from there to the layer.
    paper: [(f32, f32); 2],
    to_layer: Affine,
}

/// A rectangle or an ellipse on one side of a box, on the paper. None if it
/// cannot be there.
fn on_plane(
    form: Form,
    (guide, plane): (Guide, usize),
    [a, b]: [(f32, f32); 2],
    centered: bool,
) -> Option<Vec<(f32, f32)>> {
    let a = if centered { guide.rect(plane, a, b)?.at(-1.0, -1.0)? } else { a };
    let side = guide.rect(plane, a, b)?;
    let far = side.corners.iter().any(|p| p.0.abs().max(p.1.abs()) > 1.0e5);
    match form {
        _ if far => None,
        Form::Rect => Some(side.corners.to_vec()),
        Form::Ellipse => Some(side.circle()),
        Form::Free => None,
    }
}

impl Ruled {
    fn action(&self) -> Option<Action> {
        let Some((form, filled)) = self.shape else {
            let path = Path::line([self.from, self.to]);
            return Some(Action::Stroke { path, tool: Tool::Line, erase: self.erase });
        };
        let (b, d) = (self.to, (self.to.0 - self.from.0, self.to.1 - self.from.1));
        if let Some(plane) = self.plane.filter(|_| form != Form::Free) {
            let points = on_plane(form, plane, self.paper, self.centered)?;
            let points = points.into_iter().map(|p| self.to_layer.apply(p.0, p.1)).collect();
            return Some(Action::Shape { points, filled, erase: self.erase });
        }
        let a = if self.centered { (self.from.0 - d.0, self.from.1 - d.1) } else { self.from };
        let points = match form {
            Form::Free => self.points.clone(),
            Form::Rect => {
                let (a, b) = ((a.0.round(), a.1.round()), (b.0.round(), b.1.round()));
                vec![a, (b.0, a.1), b, (a.0, b.1)]
            }
            Form::Ellipse => {
                let (cx, cy) = ((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0);
                let (rx, ry) = ((b.0 - a.0) / 2.0, (b.1 - a.1) / 2.0);
                let n = (rx.abs().max(ry.abs()) as usize).clamp(24, 720);
                let at = |i: usize| (i as f32 / n as f32 * std::f32::consts::TAU).sin_cos();
                (0..n).map(at).map(|(sin, cos)| (cx + rx * cos, cy + ry * sin)).collect()
            }
        };
        let flat = form != Form::Free && (d.0.abs() < 1.0 || d.1.abs() < 1.0);
        (points.len() > 2 && !flat).then_some(Action::Shape { points, filled, erase: self.erase })
    }
}

/// What a new selection does to the one that is there.
#[derive(Clone, Copy, PartialEq)]
pub enum Combine {
    Replace,
    Add,
    Subtract,
}

pub enum Gesture {
    None,
    Paint(Box<Painting>),
    Ruled(Box<Ruled>),
    Pan,
    Zoom {
        start: Pos2,
        zoom: f32,
    },
    Rotate {
        start: f32,
        rot: f32,
    },
    /// Changes the brush: where it began, and the size then.
    Size {
        start: Pos2,
        size: f32,
    },
    /// The colour from before.
    Pick([f32; 3]),
    Rect {
        from: (f32, f32),
        to: (f32, f32),
        how: Combine,
    },
    Lasso {
        points: Vec<(f32, f32)>,
        how: Combine,
    },
    /// An area of one colour, for the fill or the wand.
    Find(Box<Finding>),
    Transform(Box<Hold>),
    Camera(camera::Grab),
    Motion(Box<motion_tool::Grab>),
    /// A point of a node.
    Point(handles::Grab),
    /// A drawing on the light table, by its id.
    Peg(u64, Grab),
    /// A stroke that has become a clean shape.
    Held(Box<Held>),
    Push(Box<Pushing>),
    Gradient(Box<Pulling>),
    Guide(guides::Grab),
}

/// The frames that are played, as far as they are known.
#[derive(Default)]
pub struct Reel {
    pub kept: Arc<Mutex<gpu::Kept>>,
    /// Counts up when all frames look different, or playback starts.
    session: u64,
    /// What the keys were made for: project, view, rectangle.
    made_for: Option<(Arc<Project>, [f32; 9])>,
    keys: HashMap<(usize, u32), u64>,
}

pub struct Canvas {
    pub view: View,
    /// Fit the picture into the window at the next opportunity.
    pub fit: bool,
    /// Brings this part of the paper into view next time.
    pub fit_to: Option<IRect>,
    pub float: Option<Float>,
    /// The view stays with the frame of the camera instead of the paper.
    pub look_through: bool,
    /// How the paper is shown while looking through the camera, and the other
    /// way round.
    other_view: Option<View>,
    /// To be shown as soon as the panels are in place.
    pub next_view: Option<View>,
    /// From the paper to what `view` shows.
    through: Affine,
    /// Layers are shown where they were drawn, whatever their motion says.
    pub at_home: bool,
    /// The current layer, with its shot, and where it lies.
    pub lies: ((u64, u64), Option<Affine>),
    /// The part of the paper that is on the graphics card, and what it was
    /// measured for: shot and size of the canvas.
    area: (IRect, Option<(u64, IRect)>),
    /// Show the brush size in the middle of the canvas until then.
    pub show_brush_until: f64,
    pub gesture: Gesture,
    pub rect: Rect,
    pointer: Option<Pos2>,
    retired: Vec<u64>,
    /// End of the last stroke, where Shift + click continues.
    pub last_point: Option<(f32, f32)>,
    strokes: u64,
    prev_time: f64,
    /// The last clean shape, as long as it can still be changed.
    pub shaped: Option<Shaped>,
    pub pushed: Option<Pushed>,
    /// How far the paint of drawings goes.
    pub extents: RefCell<HashMap<u64, IRect>>,
}

impl Default for Canvas {
    fn default() -> Self {
        Canvas {
            view: View { center: (0.0, 0.0), zoom: 1.0, rot: 0.0, flip: false },
            fit: true,
            fit_to: None,
            float: None,
            look_through: false,
            other_view: None,
            next_view: None,
            through: Affine::IDENTITY,
            at_home: false,
            lies: ((0, 0), None),
            area: (IRect::new(0, 0, 0, 0), None),
            show_brush_until: 0.0,
            gesture: Gesture::None,
            rect: Rect::from_min_size(Pos2::ZERO, vec2(100.0, 100.0)),
            pointer: None,
            retired: Vec::new(),
            last_point: None,
            strokes: 0,
            prev_time: 0.0,
            shaped: None,
            pushed: None,
            extents: RefCell::default(),
        }
    }
}

impl Canvas {
    /// A gesture is in progress; commands have to wait.
    pub fn busy(&self) -> bool {
        !matches!(self.gesture, Gesture::None)
    }

    /// The graphics card can forget these tiles.
    pub fn retire(&mut self, tiles: Vec<u64>) {
        self.retired.extend(tiles);
    }

    /// The same for all tiles of a drawing that are not in another one.
    pub fn retire_image(&mut self, old: &Image, kept: &Image) {
        let kept: std::collections::HashSet<u64> = kept.tiles().map(|(_, t)| t.id()).collect();
        self.retired.extend(old.tiles().map(|(_, t)| t.id()).filter(|t| !kept.contains(t)));
    }

    /// Every stroke of a brush with random variations looks different.
    pub fn next_seed(&mut self) -> u64 {
        self.strokes += 1;
        self.strokes
    }

    /// Something is being changed that the finished picture has to wait for.
    pub fn holds_picture(&self) -> bool {
        !matches!(self.gesture, Gesture::None | Gesture::Point(_))
    }

    /// What is on screen differs from what is stored.
    pub fn is_live(&self) -> bool {
        !self.live().is_empty()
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
        let next =
            if dir > 0 { ZOOMS.iter().find(|s| **s > z * 1.01) } else { ZOOMS.iter().rev().find(|s| **s < z * 0.99) };
        if let Some(z) = next {
            self.zoom_to(*z);
        }
    }

    /// From the paper to the view through the camera or back. Each has its own
    /// place and zoom.
    pub fn switch_view(&mut self) {
        self.look_through = !self.look_through;
        match self.other_view.replace(self.view) {
            Some(v) => self.view = View { flip: self.view.flip, ..v },
            None => self.fit = true,
        }
    }

    /// Back to the view through the camera, after a while of painting. It is
    /// as it was, once the panels are.
    pub fn look_through_again(&mut self) {
        self.switch_view();
        self.next_view = Some(self.view);
        self.other_view = None;
    }

    /// Zooms while keeping the canvas point under `at` where it is.
    fn zoom_at(&mut self, at: Pos2, factor: f32, ppp: f32) {
        let place = |c: &Canvas| c.view.to_screen(c.rect, ppp).invert().map_or((0.0, 0.0), |m| m.apply(at.x, at.y));
        let before = place(self);
        self.zoom_to(self.view.zoom * factor);
        let after = place(self);
        self.view.center.0 += before.0 - after.0;
        self.view.center.1 += before.1 - after.1;
    }

    fn rotate_to(&mut self, rot: f32) {
        use std::f32::consts::{PI, TAU};
        let rot = (rot + PI).rem_euclid(TAU) - PI;
        // Snap to upright.
        self.view.rot = if rot.abs() < 0.035 { 0.0 } else { rot };
    }

    /// Turns the paper on screen, clockwise.
    pub fn turn(&mut self, degrees: f32) {
        let by = degrees.to_radians();
        self.rotate_to(self.view.rot + if self.view.flip { -by } else { by });
    }

    /// Whether all of the paper is in view, so that a larger window can make it
    /// larger. Through the camera, that is its frame.
    pub fn shows_all(&self, paper: IRect, ppp: f32) -> bool {
        let m = if self.look_through { self.view.to_screen(self.rect, ppp) } else { self.matrix(ppp) };
        let r = self.rect.expand(1.0);
        let corners = [(paper.x0, paper.y0), (paper.x1, paper.y0), (paper.x1, paper.y1), (paper.x0, paper.y1)];
        let inside = |(x, y): (i32, i32)| {
            let p = m.apply(x as f32, y as f32);
            r.contains(pos2(p.0, p.1))
        };
        self.view.rot == 0.0 && corners.into_iter().all(inside)
    }

    fn pan_by(&mut self, delta: Vec2, ppp: f32) {
        let m = Affine { e: 0.0, f: 0.0, ..self.view.to_screen(self.rect, ppp) };
        if let Some(inv) = m.invert() {
            let d = inv.apply(delta.x, delta.y);
            self.view.center.0 -= d.0;
            self.view.center.1 -= d.1;
        }
    }

    /// From the paper to the screen.
    fn matrix(&self, ppp: f32) -> Affine {
        if self.through == Affine::IDENTITY {
            return self.view.to_screen(self.rect, ppp);
        }
        self.through.then(&self.view.to_screen(self.rect, ppp))
    }

    fn to_canvas(&self, p: Pos2, ppp: f32) -> (f32, f32) {
        self.matrix(ppp).invert().map_or((0.0, 0.0), |m| m.apply(p.x, p.y))
    }

    /// From the paper to the current layer.
    fn to_layer(&self) -> Affine {
        self.lies.1.and_then(|m| m.invert()).unwrap_or(Affine::IDENTITY)
    }

    /// From the current layer to the screen.
    fn layer_matrix(&self, ppp: f32) -> Affine {
        let m = self.matrix(ppp);
        self.lies.1.map_or(m, |l| l.then(&m))
    }

    /// The drawings to show instead of the stored ones, and their layers.
    fn live(&self) -> Vec<(usize, &Arc<Image>)> {
        match &self.gesture {
            Gesture::Paint(p) => vec![(p.target.layer, &p.image)],
            Gesture::Ruled(r) => vec![(r.target.layer, &r.image)],
            Gesture::Held(h) => vec![(h.target.layer, &h.image)],
            Gesture::Push(p) => p.live(),
            Gesture::Gradient(p) => vec![(p.target.layer, &p.image)],
            Gesture::Find(f) if f.live().is_some() => f.live().into_iter().collect(),
            _ => self.float.as_ref().filter(|f| f.touched).map_or(Vec::new(), |f| f.live()),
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
    /// On the paper.
    paper: (f32, f32),
    /// On the current layer.
    sample: InputSample,
    eraser: bool,
}

/// A button that goes down (true) or up, and the keys held at that moment.
type Press = (PointerButton, bool, egui::Modifiers);

#[derive(Clone, Copy, Default)]
struct Keys {
    shift: bool,
    alt: bool,
    ctrl: bool,
    /// Keys that are held down for this.
    pan: bool,
    zoom: bool,
    rotate: bool,
    size: bool,
}

impl Keys {
    /// With what a drag does while these modifiers are held.
    fn going(self, go: Go) -> Keys {
        let keys = Keys { shift: false, alt: false, ctrl: false, ..self };
        match go {
            Go::Own => self,
            Go::Pan => Keys { pan: true, ..keys },
            Go::Zoom => Keys { zoom: true, ..keys },
            Go::Rotate => Keys { rotate: true, ..keys },
            Go::Size => Keys { size: true, ..keys },
        }
    }
}

impl App {
    fn begin_stroke(&mut self, m: &Move, erase: bool, keys: Keys) {
        let Some(target) = self.paint_target(erase) else { return };
        let tool = if m.eraser { Tool::Eraser } else { self.tool };
        let seed = self.canvas.next_seed();
        let mut params = self.stroke_params(tool, erase, seed);
        if erase && self.erases_rough(tool) {
            params.only = Some(Arc::new(self.prefs.rough.lines_of(&target.image)));
        }
        let mut stroke = Stroke::new(self.brush_of(tool), params.clone(), target.image.clone());
        let to_layer = self.canvas.to_layer();
        let mut along = self.snapping(tool, keys.ctrl).map(|guide| Along::new(guide, m.paper));
        let mut samples = Vec::new();
        if let (true, Some(from)) = (keys.shift, self.canvas.last_point) {
            let s = InputSample { x: from.0, y: from.1, time: m.sample.time - 0.1, ..m.sample };
            stroke.push(s);
            along = None;
            if let Some(p) = to_layer.invert().map(|back| back.apply(s.x, s.y)) {
                samples.push(InputSample { x: p.0, y: p.1, ..s });
            }
        }
        samples.push(InputSample { x: m.paper.0, y: m.paper.1, ..m.sample });
        stroke.push(m.sample);
        if !erase && tool != Tool::Smudge {
            self.remember_color();
        }
        let (image, last, rest) = (target.image.clone(), (m.sample.x, m.sample.y), (m.pos, m.sample.time));
        self.canvas.gesture = Gesture::Paint(Box::new(Painting {
            stroke,
            params,
            target,
            image,
            tool,
            erase,
            changed: false,
            last,
            to_layer,
            samples,
            along,
            rest,
        }));
    }

    /// The pen goes on with a stroke.
    fn go_on(&mut self, m: &Move, ppp: f32) {
        let scale = self.canvas.matrix(ppp).det().abs().sqrt();
        let Gesture::Paint(p) = &mut self.canvas.gesture else { return };
        if m.pos.distance(p.rest.0) > STILL {
            p.rest = (m.pos, m.sample.time);
        }
        let new = InputSample { x: m.paper.0, y: m.paper.1, ..m.sample };
        p.samples.push(new);
        let Some(a) = &mut p.along else {
            p.stroke.push(m.sample);
            p.last = (m.sample.x, m.sample.y);
            return;
        };
        let from = (p.samples[0].x, p.samples[0].y);
        let far = (new.x - from.0).hypot(new.y - from.1) * scale;
        let old = a.axis;
        if !a.settled && far > CHOOSE {
            a.axis = a.guide.nearest(from, m.paper);
            a.settled = far > SETTLE;
        }
        if a.left(from, m.paper, scale) {
            // As it was drawn, from the beginning.
            let to_layer = p.to_layer;
            p.along = None;
            let put = |s: &InputSample| {
                let (x, y) = to_layer.apply(s.x, s.y);
                InputSample { x, y, ..*s }
            };
            let all = p.samples.iter().map(put).collect();
            p.last = (m.sample.x, m.sample.y);
            return self.draw_again(all);
        }
        // The pen is still where it began.
        let Some(axis) = a.axis else { return };
        let (guide, to_layer) = (a.guide, p.to_layer);
        let put = move |s: &InputSample| {
            let on = guide.along(axis, from, (s.x, s.y));
            let (x, y) = to_layer.apply(on.0, on.1);
            InputSample { x, y, ..*s }
        };
        let last = put(&new);
        p.last = (last.x, last.y);
        if old == Some(axis) {
            p.stroke.push(last);
            return;
        }
        // It turns out to go another way: from the beginning.
        let all = p.samples.iter().map(put).collect();
        self.draw_again(all);
    }

    /// Something else in place of the stroke that is being drawn.
    fn draw_again(&mut self, all: Vec<InputSample>) {
        let Gesture::Paint(p) = &self.canvas.gesture else { return };
        let (tool, params, base) = (p.tool, p.params.clone(), p.target.image.clone());
        let mut stroke = Stroke::new(self.brush_of(tool), params, base.clone());
        all.into_iter().for_each(|s| stroke.push(s));
        let Gesture::Paint(p) = &mut self.canvas.gesture else { return };
        let mut old = std::mem::replace(&mut p.stroke, stroke);
        let image = std::mem::replace(&mut p.image, base.clone());
        self.canvas.retire(old.take_retired());
        self.canvas.retire_image(&image, &base);
    }

    /// The pen rests at the end of a stroke: it becomes a clean shape.
    fn hold_still(&mut self, now: f64, scale: f32, free: bool) {
        let hold = &self.prefs.hold;
        let Gesture::Paint(p) = &self.canvas.gesture else { return };
        // An airbrush is held still to spray.
        let brush = self.brush_of(p.tool);
        let shapes = hold.on && matches!(p.tool, Tool::Brush | Tool::Pencil | Tool::Eraser) && !brush.airbrush;
        let smoothing = brush.smoothing;
        let Gesture::Paint(p) = &mut self.canvas.gesture else { return };
        if !shapes || now - p.rest.1 < hold.delay as f64 || extent(&p.samples) * scale < SHORT {
            return;
        }
        // Not again until it has moved.
        p.rest.1 = f64::MAX;
        let mut samples = std::mem::take(&mut p.samples);
        if let Some((a, axis)) = p.along.as_ref().and_then(|a| Some((a, a.axis?))) {
            let from = (samples[0].x, samples[0].y);
            for s in &mut samples {
                (s.x, s.y) = a.guide.along(axis, from, (s.x, s.y));
            }
            // A line that goes back over itself is still a line.
            let far = |s: &InputSample| (s.x - from.0).hypot(s.y - from.1);
            let end = (0..samples.len()).max_by(|a, b| far(&samples[*a]).total_cmp(&far(&samples[*b])));
            samples.truncate(end.map_or(0, |i| i + 1));
        }
        let (target, tool, how, seed) = (p.target.clone(), p.tool, (p.tool, p.erase), p.params.seed);
        let Some(mut held) = Held::new(target, how, samples, smoothing, p.to_layer) else { return };
        held.seed = seed;
        held.drawn_as(p.stroke.take_path());
        let (image, gone) = (p.image.clone(), p.stroke.take_retired());
        if let Some(g) = self.snapping(tool, free) {
            held.settle_along(&g);
        }
        self.canvas.retire(gone);
        self.canvas.retire_image(&image, &held.target.image);
        self.canvas.gesture = Gesture::Held(Box::new(held));
        self.redraw_held();
    }

    fn redraw_held(&mut self) {
        let Gesture::Held(h) = &self.canvas.gesture else { return };
        let image = self.work(&h.action(), h.seed).1(h.target.spot(), &h.target.image);
        let Gesture::Held(h) = &mut self.canvas.gesture else { return };
        let new = image.map_or_else(|| h.target.image.clone(), Arc::new);
        let (old, kept) = (std::mem::replace(&mut h.image, new), h.target.image.clone());
        self.canvas.retire_image(&old, &kept);
    }

    fn redraw_gradient_gesture(&mut self) {
        let Gesture::Gradient(p) = &self.canvas.gesture else { return };
        let new = self.redraw_gradient(p);
        let Gesture::Gradient(p) = &mut self.canvas.gesture else { return };
        let (old, kept) = (std::mem::replace(&mut p.image, new), p.target.image.clone());
        self.canvas.retire_image(&old, &kept);
    }

    fn begin_ruled(&mut self, m: &Move, erase: bool, free: bool) {
        let at = (m.sample.x, m.sample.y);
        let Some(target) = self.paint_target(erase) else { return };
        let (image, seed) = (target.image.clone(), self.canvas.next_seed());
        let shape = (self.tool == Tool::Shape).then_some(self.shape);
        let (from, to, points) = (at, at, vec![at]);
        let (along, plane) = match shape {
            None => (self.snapping(Tool::Line, free), None),
            Some(_) => (None, self.plane()),
        };
        let (paper, to_layer) = ([m.paper; 2], self.canvas.to_layer());
        self.canvas.gesture = Gesture::Ruled(Box::new(Ruled {
            shape,
            from,
            to,
            centered: false,
            points,
            erase,
            seed,
            target,
            image,
            along,
            plane,
            paper,
            to_layer,
        }));
        self.redraw_ruled();
    }

    pub fn remember_color(&mut self) {
        self.prefs.add_color(self.prefs.fg.map(anima_core::color::to_u8));
    }

    /// Draws the whole line or shape again.
    fn redraw_ruled(&mut self) {
        let Gesture::Ruled(r) = &self.canvas.gesture else { return };
        let image = r.action().and_then(|a| self.work(&a, r.seed).1(r.target.spot(), &r.target.image));
        let Gesture::Ruled(r) = &mut self.canvas.gesture else { return };
        let new = image.map_or_else(|| r.target.image.clone(), Arc::new);
        let (old, kept) = (std::mem::replace(&mut r.image, new), r.target.image.clone());
        self.canvas.retire_image(&old, &kept);
    }

    /// The colour of the drawing at a point, if there is any.
    fn color_at(&self, x: f32, y: f32) -> Option<[u8; 3]> {
        let (x, y) = (x.floor() as i32, y.floor() as i32);
        // The paper has no end while the camera can move over it.
        let paper = self.project.background.filter(|_| self.shows_camera() || self.paper().contains(x, y));
        let steps = render::steps(&self.staged(), self.cursor.frame, &[], &|i| self.colored(i));
        let p = unpremultiply(render::sample(&steps, x, y, paper));
        (p[3] > 0).then_some([p[0], p[1], p[2]])
    }

    fn pick_color(&mut self, x: f32, y: f32) {
        if let Some(c) = self.color_at(x, y) {
            self.set_color(c.map(|c| c as f32 / 255.0));
        }
    }

    /// The topmost layer with paint under the pointer.
    pub fn layer_under_pointer(&self) -> Option<usize> {
        let p = self.canvas.pointer.filter(|p| self.canvas.rect.contains(*p))?;
        let (x, y) = self.canvas.to_canvas(p, self.files.ctx.pixels_per_point());
        let steps = render::steps(&self.staged(), self.cursor.frame, &[], &|i| self.colored(i));
        // Lines are thin, so look around a little before going deeper.
        render::layer_at(&steps, x, y, 2)
    }

    pub fn combine_selection(&mut self, new: Mask, how: Combine) {
        let old = match (&self.selection, how) {
            (Some(s), Combine::Add | Combine::Subtract) => Some(s.mask.clone()),
            _ => None,
        };
        let mut out = Mask::new(old.as_ref().map_or(new.rect, |o| new.rect.union(&o.rect)));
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
        if self.flip.is_some() {
            return;
        }
        let hand = button == PointerButton::Middle || (self.tool == Tool::Hand && !keys.rotate);
        if hand || keys.pan || keys.zoom {
            let zoom = keys.zoom || (hand && keys.ctrl);
            self.canvas.gesture =
                if zoom { Gesture::Zoom { start: m.pos, zoom: self.canvas.view.zoom } } else { Gesture::Pan };
            return;
        }
        if keys.rotate {
            let a = (m.pos - self.canvas.rect.center()).angle();
            self.canvas.gesture = Gesture::Rotate { start: a, rot: self.canvas.view.rot };
            return;
        }
        if keys.size {
            self.canvas.gesture = Gesture::Size { start: m.pos, size: self.active_brush().shape.size };
            return;
        }
        if dropper::waiting(&self.files.ctx) {
            // The other button is a way out.
            match button {
                PointerButton::Primary => dropper::give(&self.files.ctx, self.color_at(m.paper.0, m.paper.1)),
                _ => dropper::stop(&self.files.ctx),
            }
            return;
        }
        if self.adjust_press(m.paper) {
            return;
        }
        let matrix = self.canvas.matrix(self.files.ctx.pixels_per_point());
        if let Some(grab) = self.grab_node_point(m.pos, &matrix).filter(|_| button == PointerButton::Primary) {
            self.canvas.gesture = Gesture::Point(grab);
            return;
        }
        self.stop();
        if button == PointerButton::Primary && (self.tool == Tool::Picker || (keys.alt && picks(self.tool))) {
            self.canvas.gesture = Gesture::Pick(self.prefs.fg);
            self.pick_color(m.paper.0, m.paper.1);
            return;
        }
        let how = match (keys.shift, keys.alt) {
            (true, _) => Combine::Add,
            (_, true) => Combine::Subtract,
            _ => Combine::Replace,
        };
        // As in TVPaint, the right button erases with the current brush.
        let right = button == PointerButton::Secondary && self.tool != Tool::Smudge;
        let erase = self.tool == Tool::Eraser || right || m.eraser;
        let matrix = self.canvas.matrix(self.files.ctx.pixels_per_point());
        if button == PointerButton::Primary {
            // The points of the last shape are on top of everything.
            if let Some(held) = self.grab_shape(m.pos, m.paper, &matrix) {
                self.canvas.gesture = Gesture::Held(Box::new(held));
                return self.redraw_held();
            }
        }
        match self.tool {
            Tool::Line if !m.eraser => self.begin_ruled(m, erase, keys.ctrl),
            Tool::Shape => self.begin_ruled(m, erase, keys.ctrl),
            Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::Smudge | Tool::Line => self.begin_stroke(m, erase, keys),
            Tool::Fill | Tool::Wand => {
                if self.tool == Tool::Wand && button != PointerButton::Primary {
                    return;
                }
                if let Some(f) = self.begin_finding(at.0, at.1, m.pos, erase, how) {
                    self.canvas.gesture = Gesture::Find(Box::new(f));
                }
            }
            Tool::Gradient => {
                let view = self.canvas.layer_matrix(self.files.ctx.pixels_per_point());
                if let Some(p) = self.begin_gradient(m.pos, at, &view, erase) {
                    self.canvas.gesture = Gesture::Gradient(Box::new(p));
                    self.redraw_gradient_gesture();
                }
            }
            Tool::Camera if button == PointerButton::Primary => {
                let grab = self.grab_camera(m.pos, &matrix);
                if !self.record.armed || self.begin_recording(Subject::Camera, m.paper) {
                    self.canvas.gesture = Gesture::Camera(grab);
                }
            }
            Tool::Motion if button == PointerButton::Primary => {
                let recorded = self.record.armed;
                if let Some(grab) = self.grab_motion(m.pos, m.paper, &matrix, keys.ctrl && !recorded) {
                    let layers = App::grabbed(&grab);
                    if !recorded || self.begin_recording(Subject::Layers(layers), m.paper) {
                        self.canvas.gesture = Gesture::Motion(Box::new(grab));
                    }
                }
            }
            _ if button != PointerButton::Primary => {}
            Tool::Push => {
                if let Some(p) = self.begin_push(at) {
                    self.canvas.gesture = Gesture::Push(Box::new(p));
                }
            }
            Tool::Guide => {
                if let Some(g) = self.grab_guide(m.pos, &matrix) {
                    self.canvas.gesture = Gesture::Guide(g);
                }
            }
            Tool::Rect => self.canvas.gesture = Gesture::Rect { from: at, to: at, how },
            Tool::Lasso => self.canvas.gesture = Gesture::Lasso { points: vec![at], how },
            Tool::Transform => {
                if self.canvas.float.is_none() {
                    match self.target() {
                        Err(e) if !self.layer().folder => self.toast(e),
                        _ => self.toast("There is nothing here to move"),
                    }
                }
                let view = self.canvas.layer_matrix(self.files.ctx.pixels_per_point());
                let corner = self.canvas.float.as_ref().is_some_and(|f| f.has_end_at(m.pos, &view));
                if keys.ctrl && corner && self.transform_way == Way::Free {
                    self.set_transform_way(Way::Distort);
                }
                if let Some(f) = &self.canvas.float {
                    let hold = f.grab(m.pos, at, &view, self.transform_way);
                    self.canvas.gesture = Gesture::Transform(Box::new(hold));
                }
            }
            Tool::Pegs => {
                (self.prefs.onion.on, self.pegs.on) = (true, true);
                let view = self.canvas.layer_matrix(self.files.ctx.pixels_per_point());
                match self.grab_peg(m.pos, at, &view) {
                    Some((id, grab)) => self.canvas.gesture = Gesture::Peg(id, grab),
                    None => self.toast("There are no other drawings on the light table here"),
                }
            }
            Tool::Picker | Tool::Hand | Tool::Camera | Tool::Motion => {}
        }
    }

    fn drag(&mut self, m: &Move, keys: Keys, ppp: f32) {
        let at = (m.sample.x, m.sample.y);
        let prev = self.canvas.pointer.unwrap_or(m.pos);
        let center = self.canvas.rect.center();
        let guide = self.snapping(self.tool, keys.ctrl);
        let scale = self.canvas.matrix(ppp).det().abs().sqrt();
        match &mut self.canvas.gesture {
            Gesture::None => {}
            Gesture::Paint(_) => self.go_on(m, ppp),
            Gesture::Held(h) => _ = h.drag(m.paper, With { even: keys.shift, alt: keys.alt }, scale, guide.as_ref()),
            Gesture::Push(p) => p.push_to(&self.pusher, &m.sample),
            Gesture::Gradient(p) => p.pull(at, keys.shift),
            Gesture::Guide(g) => {
                let g = *g;
                self.drag_guide(&g, m.paper, keys.shift, keys.alt);
            }
            Gesture::Ruled(r) => {
                let mut to = at;
                r.paper[1] = m.paper;
                if let Some((form, _)) = r.shape {
                    if keys.shift && form != Form::Free {
                        // A square or a circle.
                        let (dx, dy) = (at.0 - r.from.0, at.1 - r.from.1);
                        let size = dx.abs().max(dy.abs());
                        to = (r.from.0 + size.copysign(dx), r.from.1 + size.copysign(dy));
                    }
                    r.centered = keys.alt;
                    if r.points.last().is_none_or(|l| (l.0 - at.0).hypot(l.1 - at.1) > 0.7) {
                        r.points.push(at);
                    }
                } else if keys.shift {
                    // Steps of 15 degrees.
                    let (dx, dy) = (at.0 - r.from.0, at.1 - r.from.1);
                    let step = std::f32::consts::PI / 12.0;
                    let a = (dy.atan2(dx) / step).round() * step;
                    let len = dx.hypot(dy);
                    to = (r.from.0 + a.cos() * len, r.from.1 + a.sin() * len);
                } else if let Some(g) = &r.along {
                    let on = g.snap(r.paper[0], m.paper);
                    to = r.to_layer.apply(on.0, on.1);
                }
                r.to = to;
            }
            Gesture::Pan => self.canvas.pan_by(m.pos - prev, ppp),
            Gesture::Zoom { start, zoom } => {
                let (start, want) = (*start, *zoom * closer((m.pos.x - start.x) - (m.pos.y - start.y)));
                let factor = want / self.canvas.view.zoom;
                self.canvas.zoom_at(start, factor, ppp);
            }
            Gesture::Rotate { start, rot } => {
                let turned = (m.pos - center).angle() - *start;
                let rot = *rot + if self.canvas.view.flip { -turned } else { turned };
                self.canvas.rotate_to(rot);
            }
            Gesture::Size { start, size } => {
                let size = (*size * ((m.pos.x - start.x) * 0.01).exp()).clamp(1.0, 1000.0);
                let size = if size < 10.0 { (size * 10.0).round() / 10.0 } else { size.round() };
                self.active_brush_mut().set_size(size);
            }
            Gesture::Pick(_) => self.pick_color(m.paper.0, m.paper.1),
            Gesture::Rect { to, .. } => *to = at,
            Gesture::Lasso { points, .. } => {
                if points.last().is_none_or(|l| (l.0 - at.0).hypot(l.1 - at.1) > 0.7) {
                    points.push(at);
                }
            }
            Gesture::Find(_) => {
                let Gesture::Find(mut f) = std::mem::replace(&mut self.canvas.gesture, Gesture::None) else { return };
                self.slide_finding(&mut f, m.pos);
                self.canvas.gesture = Gesture::Find(f);
            }
            Gesture::Transform(grab) => {
                if let Some(f) = &mut self.canvas.float {
                    f.drag(grab, at, keys.shift, keys.alt);
                }
            }
            Gesture::Camera(grab) => {
                let pose = grab.dragged(self.project.canvas(), m.pos, keys.shift);
                if self.recording() {
                    self.record_camera(pose, m.sample.time, m.paper);
                } else {
                    self.set_pose(pose, 0xCA_0000_0001);
                }
            }
            Gesture::Motion(grab) => {
                let mut grab = grab.clone();
                if self.recording() {
                    let poses = self.follow_motion(&mut grab, m.paper, keys.shift, keys.alt);
                    self.record_layers(&poses, m.sample.time, m.paper);
                } else {
                    let matrix = self.canvas.matrix(ppp);
                    self.drag_motion(&mut grab, m.paper, &matrix, keys.shift, keys.alt);
                }
                self.canvas.gesture = Gesture::Motion(grab);
            }
            Gesture::Point(grab) => {
                let (grab, matrix) = (*grab, self.canvas.matrix(ppp));
                self.drag_node_point(&grab, m.pos, &matrix);
            }
            Gesture::Peg(id, grab) => {
                let (id, grab) = (*id, *grab);
                self.drag_peg(id, &grab, at, keys.shift, keys.alt);
            }
        }
    }

    fn release(&mut self) {
        let sheet = self.project.sheet();
        match std::mem::replace(&mut self.canvas.gesture, Gesture::None) {
            Gesture::Paint(mut p) => {
                p.stroke.finish();
                let image = Arc::make_mut(&mut p.image);
                p.changed |= p.stroke.render(image).is_some();
                self.canvas.retired.extend(p.stroke.take_retired());
                self.canvas.last_point = Some(p.last);
                if p.changed {
                    let image = Arc::try_unwrap(p.image).unwrap_or_else(|a| (*a).clone());
                    self.commit_drawing(stroke_label(p.stroke.mode()), &p.target, image);
                }
                let path = p.stroke.take_path();
                self.last_action = Some(Arc::new(Action::Stroke { path, tool: p.tool, erase: p.erase }));
            }
            Gesture::Ruled(r) => {
                let Some(action) = r.action() else { return };
                if r.shape.is_none() {
                    self.canvas.last_point = Some(r.to);
                }
                if !r.erase {
                    self.remember_color();
                }
                // Pointer events of this very frame may not be drawn yet.
                let (label, work) = self.work(&action, r.seed);
                if let Some(image) = work(r.target.spot(), &r.target.image) {
                    self.commit_drawing(label, &r.target, image);
                }
                self.last_action = Some(Arc::new(action));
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
                    self.combine_selection(Mask::full(r.intersect(&sheet)), how);
                }
            }
            Gesture::Lasso { points, how } => {
                if points.len() < 3 && how == Combine::Replace {
                    self.selection = None;
                } else {
                    self.combine_selection(Mask::polygon(sheet, &points), how);
                }
            }
            Gesture::Motion(_) => {
                self.release_motion();
                self.finish_take();
            }
            Gesture::Camera(_) => self.finish_take(),
            Gesture::Held(h) => {
                let (old, kept) = (h.image.clone(), h.target.image.clone());
                self.canvas.retire_image(&old, &kept);
                self.commit_shape(*h);
            }
            Gesture::Push(p) => self.end_push(*p),
            Gesture::Find(f) => self.finish_finding(*f),
            Gesture::Gradient(p) => {
                let (old, kept) = (p.image.clone(), p.target.image.clone());
                self.canvas.retire_image(&old, &kept);
                let view = self.canvas.layer_matrix(self.files.ctx.pixels_per_point());
                self.end_gradient(*p, view.det().abs().sqrt());
            }
            Gesture::Guide(_) => self.release_guide(),
            _ => {}
        }
    }

    /// Nothing comes of what was begun.
    fn give_up(&mut self) {
        let gesture = std::mem::replace(&mut self.canvas.gesture, Gesture::None);
        match gesture {
            Gesture::Held(h) => self.put_shape_back(*h),
            Gesture::Gradient(p) => self.put_gradient_back(*p),
            Gesture::Find(f) => self.undo_finding(*f),
            _ => {}
        }
        self.release_motion();
        self.cancel_recording();
    }

    /// Collects this frame's pointer events, paired with pen reports.
    fn pointer_events(&mut self, ui: &egui::Ui) -> Vec<(Move, Option<Press>)> {
        let (pens, current) = crate::tablet::take();
        let use_pen = self.prefs.pen_pressure;
        let ppp = ui.ctx().pixels_per_point();
        let to_layer = self.canvas.lies.1.and_then(|m| m.invert());
        ui.input(|i| {
            let list: Vec<(Pos2, Option<Press>)> = i
                .events
                .iter()
                .filter_map(|e| match e {
                    egui::Event::PointerMoved(p) => Some((*p, None)),
                    egui::Event::PointerButton { pos, button, pressed, modifiers } => {
                        Some((*pos, Some((*button, *pressed, *modifiers))))
                    }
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
                    let paper = self.canvas.to_canvas(pos, ppp);
                    let (x, y) = to_layer.map_or(paper, |m| m.apply(paper.0, paper.1));
                    let time = from + span * (k + 1) as f64 / n as f64;
                    let mut sample = InputSample { x, y, pressure: 1.0, time, ..Default::default() };
                    if let Some(p) = pen.filter(|_| use_pen) {
                        sample.pressure = p.pressure;
                        sample.tilt = p.tilt;
                        sample.rotation = p.rotation;
                        sample.pen = true;
                    }
                    (Move { pos, paper, sample, eraser: pen.is_some_and(|p| p.eraser) }, button)
                })
                .collect()
        })
    }

    fn navigate(&mut self, ui: &egui::Ui, hovered: bool) {
        let ppp = ui.ctx().pixels_per_point();
        if let Some(t) = ui.ctx().multi_touch().filter(|t| t.num_touches >= 2) {
            // Two fingers move the paper; whatever the first one began is void.
            if matches!(self.canvas.gesture, Gesture::Paint(_) | Gesture::Push(_)) {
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
                    let sizes = modifiers.shift || (self.prefs.keys.hand.wheel_resizes && !modifiers.command);
                    if !fine && sizes {
                        // Some systems turn the wheel sideways with Shift.
                        let up = delta.x + delta.y > 0.0;
                        self.run(if up { Cmd::Bigger } else { Cmd::Smaller }, ui.ctx());
                    } else if fine && !modifiers.command {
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

/// Tools that pick a colour while Alt is held.
fn picks(tool: Tool) -> bool {
    (tool.paints() && tool != Tool::Smudge) || matches!(tool, Tool::Fill | Tool::Gradient | Tool::Shape)
}

/// Neighbouring drawings of a layer on the light table, furthest first.
fn ghosts(app: &App, idx: usize) -> Vec<Op> {
    let o = &app.prefs.onion;
    let l = &app.shot().layers[idx];
    let fade =
        if app.canvas.at_home { 1.0 } else { motion::of(&app.shot().layers, idx).opacity(app.cursor.frame as i32) };
    let draw = |image, step: i32, opacity| {
        let c = if step < 0 { o.prev_color } else { o.next_color }.map(|c| c as f32 / 255.0);
        let tint = [c[0], c[1], c[2], if o.table.tint { 0.85 } else { 0.0 }];
        vec![Op::Draw(DrawItem { image, opacity, blend: BlendMode::Normal, atop: false, tint })]
    };
    let ghost = |(i, step, strength): (usize, i32, f32)| {
        let image = app.seen(idx, &l.instances[i].image, None);
        lying(app.pegs.place(&l.instances[i]), draw(image, step, strength * l.opacity * fade))
    };
    // Those of other shots are the furthest.
    let mut out: Vec<Op> = Vec::new();
    for b in app.beyond_cuts(idx).into_iter().rev() {
        out.extend(lying(b.place, draw(b.image.clone(), b.step, b.opacity)));
    }
    out.extend(app.neighbours(idx).into_iter().rev().flat_map(ghost));
    out
}

/// Puts something where a layer lies.
fn lying(place: Option<Affine>, mut ops: Vec<Op>) -> Vec<Op> {
    if place.is_some() && !ops.is_empty() {
        ops.insert(0, Op::Push { copy: false, place });
        ops.push(Op::Pop { opacity: 1.0, blend: BlendMode::Normal, atop: false });
    }
    ops
}

fn job(app: &mut App, overlaid: bool) -> Job {
    let p = &app.project;
    let shot = app.shot();
    let live = app.canvas.live();
    let steps = render::steps(&app.staged(), app.cursor.frame, &live, &|i| app.colored(i));
    let mut ops: Vec<Op> = Vec::with_capacity(steps.len());
    let still = app.player.is_none() && app.flip.is_none();
    let light = app.light_table_on() && still && !overlaid;
    let mut front: Vec<Op> = Vec::new();
    let mut lit: Vec<usize> = (0..shot.layers.len())
        .filter(|i| light && (*i == app.cursor.layer || shot.layers[*i].light_table))
        .filter(|i| !shot.layers[*i].folder && shot.layers[*i].coloring.is_none() && shot.shown(*i))
        .collect();
    if app.prefs.onion.table.in_front {
        lit.drain(..).for_each(|l| front.extend(lying(app.place_of(l), ghosts(app, l))));
    }
    for s in &steps {
        if let Step::Draw { layer, .. } = s {
            if let Some(at) = lit.iter().position(|l| l == layer) {
                let new = ghosts(app, lit.remove(at));
                match ops.last() {
                    // The layer is alone on a sheet of its own, which may be
                    // blended in some way. They go under it.
                    Some(Op::Push { copy: false, place: Some(m) }) => {
                        let (at, place) = (ops.len() - 1, Some(*m));
                        ops.splice(at..at, lying(place, new));
                    }
                    _ => ops.extend(new),
                }
            }
        }
        let mut op = Op::from(s);
        if let (Step::Draw { layer, .. }, Op::Draw(d), false) = (s, &mut op, overlaid) {
            let l = &shot.layers[*layer];
            let passing = live.iter().any(|(i, _)| i == layer);
            let stored = l.resolve(app.cursor.frame).filter(|_| passing).map(|i| &l.instances[i].image);
            d.image = app.seen(*layer, &d.image, stored);
        }
        if let (Step::Draw { layer, .. }, Op::Draw(d)) = (s, &op) {
            if let Some((rest, lifted, place)) = app.canvas.float.as_ref().and_then(|f| f.loose_on(*layer)) {
                let part = |image| {
                    let image = if overlaid { Arc::clone(image) } else { app.seen(*layer, image, None) };
                    Op::Draw(DrawItem { image, opacity: 1.0, blend: BlendMode::Normal, atop: false, tint: [0.0; 4] })
                };
                ops.extend([Op::Push { copy: false, place: None }, part(rest)]);
                ops.extend(lying(Some(place), vec![part(lifted)]));
                ops.push(Op::Pop { opacity: d.opacity, blend: d.blend, atop: d.atop });
                continue;
            }
        }
        ops.push(op);
    }
    // Layers with nothing at this frame still show their neighbours.
    for l in lit {
        ops.extend(lying(app.place_of(l), ghosts(app, l)));
    }
    ops.append(&mut front);
    // The marks of a colour layer, a little darker than what they turn into.
    let (current, l) = (app.cursor.layer, app.layer());
    if l.coloring.is_some() && still && !overlaid && shot.shown(current) {
        let stored = l.resolve(app.cursor.frame).map(|i| &l.instances[i].image);
        let live = live.iter().find(|(i, _)| *i == current).map(|(_, image)| *image);
        if let Some(image) = live.or(stored).filter(|i| !i.is_blank()) {
            let (image, blend) = (app.seen(current, image, None), BlendMode::Normal);
            let tint = [0.0, 0.0, 0.0, 0.3];
            let marks = Op::Draw(DrawItem { image, opacity: 0.9, blend, atop: false, tint });
            ops.extend(lying(app.place_of(current), vec![marks]));
        }
    }
    let paper = p.background.map_or([0.0; 4], |c| {
        let c = c.map(|c| c as f32 / 255.0);
        [c[0], c[1], c[2], 1.0]
    });
    let whole = app.paper();
    let area = grown(p, shot, whole, &app.canvas.area, &ops);
    let sheet = if app.shows_camera() { p.sheet() } else { whole };
    let id = (shot.id, p.canvas());
    app.canvas.area = (area, Some(id));
    let retired = std::mem::take(&mut app.canvas.retired);
    Job { area, sheet, paper, ops, prefetch: Vec::new(), retired, before: None }
}

/// The part of the paper that has to be on the graphics card: `whole` and
/// all paint around it. While a shot is worked on it never gets smaller, as
/// every change means making the picture anew.
fn grown(p: &Project, shot: &Shot, whole: IRect, old: &(IRect, Option<(u64, IRect)>), ops: &[Op]) -> IRect {
    /// Grows by this much at once.
    const STEP: i32 = 512;
    let canvas = p.canvas();
    // Tiles stick out a little on the right and at the bottom.
    let tiles = |v: i32| (v + TILE - 1) / TILE * TILE;
    let base = IRect::new(0, 0, tiles(canvas.x1), tiles(canvas.y1));
    // What moves can get anywhere. It counts as far as the camera sees, and a
    // little more.
    let view = canvas.union(&p.stage(shot)).inflate(canvas.width() / 4).union(&whole);
    let mut paint = whole.union(&canvas).union(&gpu::needed(ops, view));
    if old.1 == Some((shot.id, canvas)) {
        paint = paint.union(&old.0);
    } else {
        let shown = (0..shot.layers.len()).filter(|i| shot.shown(*i)).flat_map(|i| &shot.layers[i].instances);
        paint = shown.fold(paint, |r, i| r.union(&i.image.tile_bounds()));
    }
    let out = |by: i32| (by.max(0) + STEP - 1) / STEP * STEP;
    let more = [-paint.x0, -paint.y0, paint.x1 - base.x1, paint.y1 - base.y1].map(out);
    let all = IRect::new(-more[0], -more[1], base.x1 + more[2], base.y1 + more[3]);
    room_for(all, whole, p.sheet())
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
    let (paper, pose) = (app.project.canvas(), app.pose());
    if app.canvas.look_through && !app.shows_camera() {
        app.canvas.switch_view();
    }
    app.canvas.through = if app.canvas.look_through { pose.to_frame(paper, 1.0) } else { Affine::IDENTITY };
    if (app.canvas.fit || app.canvas.fit_to.is_some()) && rect.width() > 50.0 {
        app.canvas.fit = false;
        // The canvas, and the frame if it is somewhere else.
        let frame = pose.to_paper(paper, 1.0).map_rect(&paper);
        let all = if app.canvas.look_through { paper } else { app.paper().union(&frame) };
        let part = app.canvas.fit_to.take().map(|r| app.canvas.through.map_rect(&r));
        let all = part.filter(|r| !r.is_empty()).unwrap_or(all);
        let (w, h) = (all.width() as f32, all.height() as f32);
        let center = (all.x0 as f32 + w / 2.0, all.y0 as f32 + h / 2.0);
        let room = rect.size() * ppp - Vec2::splat(48.0 * ppp);
        app.canvas.view = View { center, rot: 0.0, zoom: 1.0, flip: app.canvas.view.flip };
        app.canvas.zoom_to((room.x / w).min(room.y / h));
    } else if let Some(v) = app.canvas.next_view.take() {
        app.canvas.view = v;
    } else if old != rect && !app.canvas.busy() {
        // Panels appearing or being resized should not move the picture.
        app.canvas.pan_by(old.center() - rect.center(), ppp);
    }

    let popup = egui::Popup::is_any_open(&ctx);
    let blocked = app.dialog.is_some() || popup;
    app.navigate(ui, response.contains_pointer() && !blocked);
    app.follow_layer();
    app.refresh_float();

    // ---- Pointer ----
    let typing = ctx.egui_wants_keyboard_input();
    let map = Keymap::get(&ctx);
    let held = ctx.input(|i| Keys {
        shift: i.modifiers.shift,
        alt: i.modifiers.alt,
        ctrl: i.modifiers.command,
        pan: !typing && map.held(i, Cmd::Pan),
        zoom: !typing && map.held(i, Cmd::Zoom),
        rotate: !typing && map.held(i, Cmd::Rotate),
        size: !typing && map.held(i, Cmd::Size),
    });
    // Not in the middle of something, where they mean other things.
    let (hand, busy) = (app.prefs.keys.hand, app.canvas.busy());
    let going = |k: Keys, m: egui::Modifiers| if busy { k } else { k.going(hand.on_canvas(m)) };
    let keys = going(held, ctx.input(|i| i.modifiers));
    if ctx.input(|i| i.key_pressed(Key::Escape)) {
        dropper::stop(&ctx);
    }
    if ctx.input(|i| i.key_pressed(Key::Escape)) && app.canvas.busy() {
        app.give_up();
    }
    if app.recorded_all() {
        app.release();
    }
    let buttons = corner_buttons(app, ui, rect);
    let layer = ui.layer_id();
    let events = app.pointer_events(ui);
    for (k, (m, button)) in events.iter().enumerate() {
        // Within a slow frame a key can go up right after the button did.
        let then = events[k..].iter().find_map(|e| e.1.map(|b| b.2));
        let keys = match then {
            Some(m) => going(Keys { shift: m.shift, alt: m.alt, ctrl: m.command, ..held }, m),
            None => keys,
        };
        match button {
            Some((b, true, _)) => {
                let on_canvas = rect.contains(m.pos)
                    && !buttons.contains(m.pos)
                    && ctx.layer_id_at(m.pos).is_none_or(|l| l == layer);
                if on_canvas && !blocked && !app.canvas.busy() {
                    ctx.memory_mut(|mem| {
                        if let Some(id) = mem.focused() {
                            mem.surrender_focus(id);
                        }
                    });
                    app.press(m, *b, keys);
                }
            }
            Some((_, false, _)) => {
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
    app.hold_still(now, app.canvas.matrix(ppp).det().abs().sqrt(), keys.ctrl);
    // A key can make a difference while the pen rests.
    let at = app.canvas.pointer.map(|p| app.canvas.to_canvas(p, ppp));
    let (guide, scale) = (app.snapping(app.tool, keys.ctrl), app.canvas.matrix(ppp).det().abs().sqrt());
    let turned = match (&mut app.canvas.gesture, at) {
        (Gesture::Held(h), Some(at)) if events.is_empty() => {
            h.drag(at, With { even: keys.shift, alt: keys.alt }, scale, guide.as_ref())
        }
        _ => false,
    };
    if !events.is_empty() || turned {
        app.redraw_ruled();
        app.redraw_held();
        app.redraw_gradient_gesture();
    }
    if let Gesture::Push(p) = &mut app.canvas.gesture {
        let gone = p.render();
        app.canvas.retire(gone);
    }
    app.show_recording();

    if let Some(f) = &mut app.canvas.float {
        let layers = &app.project.shots[app.cursor.shot].layers;
        if !ctx.input(|i| i.pointer.any_down()) || f.is_bent() || f.is_on(|l| layers[l].coloring.is_some()) {
            let old = f.settle();
            app.canvas.retire(old);
        }
    }

    // ---- Picture ----
    // The camera may have been moved just now.
    let pose = app.pose();
    if app.canvas.look_through {
        app.canvas.through = pose.to_frame(paper, 1.0);
    }
    app.follow_layer();
    let m = app.canvas.matrix(ppp);
    let painter = ui.painter_at(rect);
    // Nothing is left of what is around the paper either.
    let dark = if app.shows_camera() { app.passepartout() } else { 0.0 };
    painter.rect_filled(rect, 0.0, theme::CANVAS.lerp_to_gamma(Color32::BLACK, dark));
    // Screen pixels per pixel of the paper, and of the frame.
    let zoom = m.det().abs().sqrt() * ppp;
    let overlay = app.overlay(&ctx, zoom / pose.zoom);
    let mut job = job(app, overlay.is_some());
    job.before = overlay.as_ref().and_then(|o| o.before);
    let framed = overlay.as_ref().map_or(pose, |o| o.pose);
    let view = view_uniform(app, rect, &m, zoom, &framed, &job, overlay.as_ref().map(|o| &*o.picture));
    let finished = overlay.map(|o| o.picture);
    let shown = finished.is_some();
    let (film, missing) = if shown { (None, true) } else { film(app, rect, ppp, &job, &view) };
    if missing && !app.canvas.busy() {
        job.prefetch = app.upcoming();
    }
    painter.add(egui_wgpu::Callback::new_paint_callback(rect, CanvasCallback { job, film, view, finished }));
    overlays(app, ui, &painter, &m, &response, keys);
    status(app, ui, rect, shown);
    paint_corner_buttons(app, ui, rect);
    rect
}

/// While frames are played they are kept, and what comes next is made ahead of
/// time. Also says whether something is missing.
fn film(app: &mut App, rect: Rect, ppp: f32, job: &Job, view: &ViewUniform) -> (Option<gpu::Film>, bool) {
    /// So many frames ahead count.
    const AHEAD: usize = 480;
    /// So many are looked at each time.
    const LOOKS: usize = 6;
    if (app.player.is_none() && app.flip.is_none()) || app.recording() {
        app.reel.made_for = None;
        return (None, true);
    }
    let size = ((rect.width() * ppp).round() as u32, (rect.height() * ppp).round() as u32);
    let v = app.canvas.view;
    let turned = [v.flip, app.canvas.look_through].map(|b| b as u8 as f32);
    let now = [v.center.0, v.center.1, v.zoom, v.rot, turned[0], turned[1], rect.min.x, size.0 as f32, size.1 as f32];
    let reel = &mut app.reel;
    if !reel.made_for.as_ref().is_some_and(|(p, v)| Arc::ptr_eq(p, &app.project) && *v == now) {
        reel.session += 1;
        reel.made_for = Some((app.project.clone(), now));
        reel.keys.clear();
    }
    reel.keys.insert((app.cursor.shot, app.cursor.frame), job.key(view, size));
    let mut film = gpu::Film { session: reel.session, origin: (rect.min.x * ppp, rect.min.y * ppp), size, later: None };
    let time = app.files.ctx.input(|i| i.time);
    let (full, cost) = {
        let kept = reel.kept.lock().unwrap_or_else(PoisonError::into_inner);
        (kept.full, kept.cost as f64)
    };
    let Some(player) = &app.player else { return (Some(film), true) };
    let in_time = player.left(&app.project, time) > cost * 1.3;
    let mut looks = 0;
    let mut missing = full;
    let (cursor, through, area) = (app.cursor, app.canvas.through, app.canvas.area);
    let ahead: Vec<(usize, u32)> = player.ahead(&app.project, time, AHEAD).collect();
    for next in ahead {
        let kept = app.reel.kept.clone();
        let has = |key: u64| kept.lock().unwrap_or_else(PoisonError::into_inner).has(key);
        if app.reel.keys.get(&next).is_some_and(|k| has(*k)) {
            continue;
        }
        missing = true;
        if full || !in_time || looks == LOOKS {
            break;
        }
        looks += 1;
        app.cursor = Cursor { shot: next.0, layer: 0, frame: next.1 };
        let pose = app.pose();
        if app.canvas.look_through {
            app.canvas.through = pose.to_frame(app.project.canvas(), 1.0);
        }
        let m = app.canvas.matrix(ppp);
        let zoom = m.det().abs().sqrt() * ppp;
        let new = self::job(app, false);
        let view = view_uniform(app, rect, &m, zoom, &pose, &new, None);
        let key = new.key(&view, size);
        app.reel.keys.insert(next, key);
        if !has(key) {
            film.later = Some((new, view));
            break;
        }
    }
    if app.cursor.shot != cursor.shot {
        app.canvas.area = area;
    }
    (app.cursor, app.canvas.through) = (cursor, through);
    (Some(film), missing)
}

/// All that the shader has to know. `zoom` is in screen pixels per pixel of
/// the paper.
fn view_uniform(
    app: &App,
    rect: Rect,
    m: &Affine,
    zoom: f32,
    pose: &Pose,
    job: &Job,
    finished: Option<&gpu::Finished>,
) -> ViewUniform {
    let (sx, sy) = (2.0 / rect.width(), -2.0 / rect.height());
    let (ox, oy) = (-1.0 - rect.min.x * sx, 1.0 - rect.min.y * sy);
    let rows = |m: &Affine, last: f32| ([m.a, m.c, m.e, last], [m.b, m.d, m.f, 0.0]);
    let canvas = app.project.canvas();
    let (w, h) = (canvas.width() as f32, canvas.height() as f32);
    // Without a camera to look at the paper has an end.
    let endless = app.shows_camera();
    let paper = job.sheet;
    let (pw, ph) = (paper.width().max(1) as f32, paper.height().max(1) as f32);
    let (frame0, frame1) = if endless {
        rows(&pose.to_frame(canvas, 1.0).then(&Affine::scale(1.0 / w, 1.0 / h)), 0.0)
    } else {
        rows(&Affine::translate(-paper.x0 as f32, -paper.y0 as f32).then(&Affine::scale(1.0 / pw, 1.0 / ph)), 1.0)
    };
    let (paper0, paper1) = rows(&Affine::scale(w, h).then(&pose.to_paper(canvas, 1.0)), 0.0);
    let frame_zoom = zoom / pose.zoom;
    let size = finished.map_or([w, h], |f| [f.width as f32, f.height as f32]);
    let final_zoom = frame_zoom * w / size[0];
    let [r, g, b, _] = theme::CANVAS.to_normalized_gamma_f32();
    // While painting, what is moved past the edge makes the paper larger as soon
    // as it is there.
    let around = match endless {
        true => [0.0, 0.0, 0.0, app.passepartout()],
        false => [r, g, b, if app.painting { 0.0 } else { 0.55 }],
    };
    ViewUniform {
        row0: [m.a * sx, m.c * sx, m.e * sx + ox, 0.0],
        row1: [m.b * sy, m.d * sy, m.f * sy + oy, 0.0],
        frame0,
        frame1,
        paper0,
        paper1,
        quad: gpu::corners(if endless { job.sheet } else { job.area }),
        area: gpu::corners(job.area),
        inner: gpu::corners(if endless { job.area } else { paper }),
        paper: job.paper,
        around,
        zoom,
        frame_size: if endless { [w * frame_zoom, h * frame_zoom] } else { [pw * zoom, ph * zoom] },
        final_size: size,
        // In full size its pixels are as crisp as those of the canvas.
        final_zoom: if size[0] == w { -final_zoom } else { final_zoom },
        ..Default::default()
    }
}

/// Where the buttons in the corner of the canvas are, and the slider beside
/// them.
fn corner_rects(app: &App, rect: Rect) -> [Rect; 3] {
    let at =
        |right: f32, wide: f32| Rect::from_min_size(rect.right_bottom() - vec2(right + wide, 40.0), vec2(wide, 30.0));
    let none = Rect::NOTHING;
    let camera = app.shows_camera();
    [
        if app.final_is_plain() { none } else { at(10.0, 30.0) },
        if camera { at(44.0, 30.0) } else { none },
        if camera && rect.width() > 420.0 { at(78.0, SHADE) } else { none },
    ]
}

/// How wide the slider for the passepartout is.
const SHADE: f32 = 132.0;

/// The passepartout for a place on its slider. The ends are easy to hit.
fn shade_at(slider: Rect, x: f32) -> f32 {
    let v = (x - slider.left() - 6.0) / (slider.width() - 12.0);
    (v * 100.0).round().clamp(0.0, 100.0) / 100.0
}

impl App {
    /// How dark it is outside of the frame of the camera: 1 is black.
    pub fn passepartout(&self) -> f32 {
        self.prefs.passepartout.clamp(0.0, 1.0)
    }
}

/// Buttons over the canvas: the finished picture as long as it is held, and
/// the view through the camera. Returns where the canvas does not listen.
fn corner_buttons(app: &mut App, ui: &mut egui::Ui, rect: Rect) -> Rect {
    let [peek, look, shade] = corner_rects(app, rect);
    app.preview.button = false;
    if peek.is_positive() {
        let r = ui.interact(peek, egui::Id::unique("peek"), egui::Sense::click_and_drag());
        app.preview.button = r.is_pointer_button_down_on();
        r.on_hover_text(Cmd::Peek.tip(ui.ctx()));
    }
    if look.is_positive() {
        let r = ui.interact(look, egui::Id::unique("look-through"), egui::Sense::click());
        if r.on_hover_text(Cmd::LookThrough.tip(ui.ctx())).clicked() {
            app.run(Cmd::LookThrough, ui.ctx());
        }
    }
    if shade.is_positive() {
        let r = ui.interact(shade, egui::Id::unique("passepartout"), egui::Sense::click_and_drag());
        if let Some(p) = r.interact_pointer_pos().filter(|_| r.is_pointer_button_down_on() || r.clicked()) {
            app.prefs.passepartout = shade_at(shade, p.x);
        }
        if r.double_clicked() {
            app.prefs.passepartout = crate::prefs::PASSEPARTOUT;
        }
        r.on_hover_cursor(egui::CursorIcon::ResizeHorizontal).on_hover_text(PASSEPARTOUT);
    }
    [peek, look, shade].into_iter().filter(|r| r.is_positive()).fold(Rect::NOTHING, |all, r| all.union(r))
}

pub const PASSEPARTOUT: &str = "How dark it is outside of the camera's frame. All the way up it is black, and nothing \
                                out there can be seen. Double-click for the usual.";

fn paint_corner_buttons(app: &App, ui: &egui::Ui, rect: Rect) {
    let [peek, look, shade] = corner_rects(app, rect);
    let p = ui.painter_at(rect);
    if shade.is_positive() {
        let v = app.passepartout();
        p.rect_filled(shade, 5.0, theme::PANEL.gamma_multiply(0.92));
        let track = shade.shrink(3.0);
        let full = track.with_max_x(track.left() + track.width() * v);
        p.rect_filled(full, 3.0, theme::ACCENT_DIM);
        if ui.rect_contains_pointer(shade) {
            p.rect_stroke(shade, 5.0, egui::Stroke::new(1.0, theme::ACCENT), egui::StrokeKind::Inside);
        }
        // A frame with the dark around it.
        let icon = Rect::from_center_size(track.left_center() + vec2(14.0, 0.0), vec2(18.0, 14.0));
        p.rect_filled(icon, 2.0, Color32::from_gray(170).lerp_to_gamma(Color32::BLACK, v));
        p.rect_filled(icon.shrink(4.0), 0.0, Color32::from_gray(230));
        let font = egui::FontId::proportional(11.5);
        p.text(icon.right_center() + vec2(6.0, 0.0), egui::Align2::LEFT_CENTER, "Outside", font.clone(), theme::TEXT);
        let text = format!("{:.0} %", v * 100.0);
        p.text(track.right_center() - vec2(5.0, 0.0), egui::Align2::RIGHT_CENTER, text, font, theme::TEXT);
    }
    for (r, icon, on) in [(peek, Icon::Final, app.final_on()), (look, Icon::Camera, app.canvas.look_through)] {
        if r.is_positive() {
            let hovered = ui.rect_contains_pointer(r);
            let fill = if on {
                theme::ACCENT_DIM
            } else if hovered {
                theme::HOVER
            } else {
                theme::PANEL
            };
            p.rect_filled(r, 5.0, fill.gamma_multiply(0.92));
            icon.paint(&p, r.shrink(5.0), if on { theme::ACCENT } else { theme::TEXT });
        }
    }
}

fn overlays(app: &App, ui: &egui::Ui, painter: &egui::Painter, paper: &Affine, response: &egui::Response, keys: Keys) {
    let e = app.paper();
    // On a large background it is good to know what will be seen.
    if app.camera_in_use() || e != app.project.canvas() {
        app.paint_camera(painter, paper);
    }
    let edge = [(e.x0, e.y0), (e.x1, e.y0), (e.x1, e.y1), (e.x0, e.y1)];
    let edge = edge.map(|(x, y)| paper.apply(x as f32, y as f32));
    let edge = edge.map(|p| pos2(p.0, p.1)).to_vec();
    painter.add(Shape::closed_line(
        edge,
        egui::Stroke::new(1.0, Color32::from_black_alpha(if app.shows_camera() { 60 } else { 110 })),
    ));

    let hovered = response.contains_pointer() || app.canvas.busy();
    let pointer = ui.input(|i| i.pointer.latest_pos()).filter(|_| hovered);
    let still = app.player.is_none() && app.flip.is_none();
    if still {
        app.paint_guide(painter, paper);
    }

    // Everything else lies on the current layer.
    let m = &app.canvas.layer_matrix(ui.ctx().pixels_per_point());
    let at = |x: f32, y: f32| {
        let p = m.apply(x, y);
        pos2(p.0, p.1)
    };
    // Selection: white with black dashes, visible on anything.
    let dashed = |a: Pos2, b: Pos2, i: usize| {
        if a.distance(b) > 9.0 {
            painter.line_segment([a, b], (1.0, Color32::WHITE));
            painter.extend(Shape::dashed_line(&[a, b], (1.0, Color32::BLACK), 4.0, 4.0));
        } else {
            painter
                .line_segment([a, b], (1.0, if (i / 3).is_multiple_of(2) { Color32::BLACK } else { Color32::WHITE }));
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
        f.paint(painter, m, app.transform_way);
    }
    if app.tool == Tool::Motion && app.player.is_none() && !app.canvas.at_home {
        app.paint_motion(painter, paper);
    }
    let peg = app.pegged().filter(|_| app.tool == Tool::Pegs && app.light_table_on() && app.player.is_none());
    if let Some((_, rig)) = &peg {
        rig.paint(painter, m);
    }

    app.paint_node_points(painter, paper);
    if let Some((x, y)) = app.adjust_point() {
        let p = paper.apply(x, y);
        theme::handle(painter, pos2(p.0, p.1));
    }
    if app.tool == Tool::Guide && still {
        app.paint_guide_handles(painter, paper, pointer);
    }
    app.paint_shape(painter, paper);
    app.paint_gradient(
        painter,
        m,
        match &app.canvas.gesture {
            Gesture::Gradient(p) => Some(p),
            _ => None,
        },
    );
    app.paint_recording(painter, paper);
    app.paint_finding(painter, pointer);
    match &app.canvas.gesture {
        Gesture::Paint(p) => {
            if let Some((a, axis)) = p.along.as_ref().and_then(|a| Some((a, a.axis?))) {
                app.paint_way(painter, paper, &a.guide, axis, (p.samples[0].x, p.samples[0].y));
            }
        }
        Gesture::Ruled(r) => {
            if let Some((g, axis)) = r.along.as_ref().and_then(|g| Some((g, g.nearest(r.paper[0], r.paper[1])?))) {
                app.paint_way(painter, paper, g, axis, r.paper[0]);
            }
        }
        Gesture::Held(h) => held::paint_held(painter, h, paper, app.canvas.rect),
        _ => {}
    }

    // Brush outline and mouse cursor.
    let now = ui.input(|i| i.time);
    let sizing = now < app.canvas.show_brush_until;
    if sizing {
        ui.ctx().request_repaint_after(std::time::Duration::from_secs_f64(app.canvas.show_brush_until - now + 0.01));
    }
    let panning = keys.pan || keys.zoom || app.tool == Tool::Hand || matches!(app.canvas.gesture, Gesture::Pan);
    let taking = dropper::waiting(ui.ctx());
    let picking = taking || app.tool == Tool::Picker || (keys.alt && picks(app.tool));
    let shape = &app.active_brush().shape;
    let k = (m.det().abs()).sqrt();
    let radius = shape.size * k * 0.5;
    let sized = match &app.canvas.gesture {
        Gesture::Size { start, .. } => Some(*start),
        _ => None,
    };
    let on_point = matches!(app.canvas.gesture, Gesture::Point(_))
        || !app.canvas.busy() && pointer.is_some_and(|p| app.over_node_point(p, paper));
    let sizes = app.tool.paints() || app.tool == Tool::Push || keys.size;
    let show_brush = sizes && !panning && !picking && !keys.rotate && !on_point;
    if let Some(c) = sized.or(pointer.filter(|_| show_brush)).or(sizing.then(|| response.rect.center())) {
        let ring: Vec<Pos2> = (0..48)
            .map(|i| {
                let t = i as f32 / 48.0 * std::f32::consts::TAU;
                // On the paper, and from there to the screen.
                let r = shape.size * 0.5;
                let (x, y) = (t.cos() * r, t.sin() * r * shape.roundness.max(0.05));
                let (s, cos) = (-shape.angle.to_radians()).sin_cos();
                let (x, y) = (x * cos - y * s, x * s + y * cos);
                c + vec2(m.a * x + m.c * y, m.b * x + m.d * y)
            })
            .collect();
        if radius > 2.0 {
            painter.add(Shape::closed_line(ring.clone(), egui::Stroke::new(2.0, Color32::from_black_alpha(90))));
            painter.add(Shape::closed_line(ring, egui::Stroke::new(1.0, Color32::from_white_alpha(210))));
        }
    }
    if let Some(p) = pointer.filter(|_| show_brush && still && !app.canvas.busy() && !keys.ctrl) {
        app.paint_ways(painter, paper, p, radius);
    }
    if let Some(p) = pointer.filter(|_| response.contains_pointer()) {
        let icon = match app.tool {
            _ if panning && app.canvas.busy() => CursorIcon::Grabbing,
            _ if panning => CursorIcon::Grab,
            _ if keys.rotate => CursorIcon::AllScroll,
            _ if sized.is_some() || keys.size => CursorIcon::ResizeHorizontal,
            _ if taking => CursorIcon::Crosshair,
            _ if on_point => CursorIcon::Move,
            Tool::Transform => {
                app.canvas.float.as_ref().map_or(CursorIcon::Default, |f| f.cursor(p, m, app.transform_way))
            }
            Tool::Camera => app.camera_cursor(p, paper),
            Tool::Motion => app.motion_cursor(p, paper, keys.ctrl),
            Tool::Pegs => peg.map_or(CursorIcon::Grab, |(_, rig)| rig.cursor(p, m)),
            Tool::Guide => app.guide_cursor(p, paper),
            _ if app.over_shape(p, paper) || app.over_gradient(p, m) => CursorIcon::Grab,
            _ if show_brush && radius > 5.0 => CursorIcon::None,
            _ => CursorIcon::Crosshair,
        };
        if icon == CursorIcon::None {
            // A dot in the middle of the ring.
            painter.circle_filled(p, 1.0, Color32::from_white_alpha(220));
        }
        ui.ctx().set_cursor_icon(icon);
        let old = match app.canvas.gesture {
            Gesture::Pick(old) => Some(old),
            _ if picking && !panning && !app.canvas.busy() => Some(app.prefs.fg),
            _ => None,
        };
        let (x, y) = app.canvas.to_canvas(p, ui.ctx().pixels_per_point());
        if let Some((old, new)) = old.and_then(|old| Some((old, app.color_at(x, y)?))) {
            theme::color_ring(painter, p, new, old);
        }
    }
}

fn status(app: &mut App, ui: &mut egui::Ui, rect: Rect, finished: bool) {
    let v = app.canvas.view;
    let mut parts = vec![format!("{:.0}%", v.zoom * 100.0)];
    if v.rot != 0.0 {
        parts.push(format!("{:.0}°", v.rot.to_degrees()));
    }
    if v.flip {
        parts.push("Flipped".into());
    }
    if app.canvas.look_through {
        parts.push("Through the camera".into());
    }
    if app.canvas.at_home {
        parts.push("Layers without motion".into());
    }
    if app.lines.on() {
        parts.push("Without rough lines".into());
    }
    if app.pegs.on && app.pegs.any_moved() && app.light_table_on() {
        parts.push("Shifted light table".into());
    }
    if let Some(p) = &app.player {
        parts.push(p.shown_fps().map_or("Playing".into(), |f| format!("{f:.1} fps")));
    } else {
        let paper = app.paper();
        parts.push(format!("{} × {}", paper.width(), paper.height()));
    }
    let painter = ui.painter_at(rect);
    let text = parts.join("   ");
    let galley = painter.layout_no_wrap(text, egui::FontId::proportional(11.0), theme::DIM);
    let r = Rect::from_min_size(rect.left_bottom() + vec2(10.0, -28.0), galley.size() + vec2(14.0, 6.0));
    painter.rect_filled(r, 4.0, theme::PANEL.gamma_multiply(0.85));
    painter.galley(r.min + vec2(7.0, 3.0), galley, theme::DIM);
    if app.final_on() {
        // Nobody should wonder why the colours are different, or why nothing
        // happens yet.
        let one = app.viewed_node().map(|n| format!("Only up to “{n}”"));
        let text = match (finished, app.preview.working) {
            _ if one.is_some() => one.as_deref().unwrap_or_default(),
            (true, false) => "Final picture",
            (true, true) => "Final picture, still working on it …",
            _ => "Working on the final picture …",
        };
        let galley = painter.layout_no_wrap(text.into(), egui::FontId::proportional(11.0), Color32::BLACK);
        let r = Rect::from_min_size(r.right_top() + vec2(6.0, 0.0), galley.size() + vec2(14.0, 6.0));
        painter.rect_filled(r, 4.0, if finished { theme::ACCENT } else { theme::ACCENT.gamma_multiply(0.6) });
        painter.galley(r.min + vec2(7.0, 3.0), galley, Color32::BLACK);
    }
}

#[cfg(test)]
mod shade_tests {
    use super::*;

    #[test]
    fn the_passepartout_goes_all_the_way_to_black() {
        let slider = Rect::from_min_size(pos2(100.0, 10.0), vec2(SHADE, 30.0));
        assert_eq!([slider.left(), slider.center().x, slider.right()].map(|x| shade_at(slider, x)), [0.0, 0.5, 1.0]);
        assert_eq!((shade_at(slider, 90.0), shade_at(slider, slider.right() - 5.0)), (0.0, 1.0));
        assert_eq!(theme::CANVAS.lerp_to_gamma(Color32::BLACK, 1.0), Color32::BLACK);
    }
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
    fn strokes_that_turn_leave_the_guide() {
        use anima_core::guide::Kind;
        // Whether the hand leaves the line somewhere on its way.
        let left = |way: &[Point]| {
            let guide = Guide::new(Kind::Two, IRect::from_size(1920, 1080));
            let mut a = Along::new(guide, way[0]);
            way.iter().any(|p| {
                if !a.settled {
                    a.axis = guide.nearest(way[0], *p);
                    a.settled = (p.0 - way[0].0).hypot(p.1 - way[0].1) > SETTLE;
                }
                a.left(way[0], *p, 1.0)
            })
        };
        let circle = |r: f32| -> Vec<Point> {
            (0..=90)
                .map(|i| (i as f32 * 4.0).to_radians().sin_cos())
                .map(|(s, c)| (900.0 + r * c, 500.0 + r * s))
                .collect()
        };
        assert!(left(&circle(40.0)) && left(&circle(300.0)));
        // Shading: to and fro, and a little further each time.
        let shade = |i: i32| (500.0 + 90.0 * (i % 20 - 10).abs() as f32 / 10.0, 300.0 + i as f32);
        assert!(left(&(0..200).map(shade).collect::<Vec<_>>()));
        // An unsteady line, also one that goes quite another way than the guide.
        for slope in [-0.7, -0.2, 0.1, 0.8] {
            let line = |i: i32| (300.0 + 5.0 * i as f32, 600.0 + slope * 5.0 * i as f32 + 2.0 * (i as f32 * 0.9).sin());
            assert!(!left(&(0..160).map(line).collect::<Vec<_>>()), "{slope}");
        }
        // There and back again.
        let back = |i: i32| (900.0, 200.0 + 4.0 * (i % 100 - 50).abs() as f32);
        assert!(!left(&(0..200).map(back).collect::<Vec<_>>()));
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

//! Changes to the pixels of drawings that can be done again on another one:
//! strokes, shapes, fills, transforms and clearing.

use crate::adjust::Retouch;
use crate::app::{App, Target, Tool};
use crate::prefs;
use crate::select::fill_mode;
use crate::timing::plural;
use anima_core::between::Seen;
use anima_core::brush::Path;
use anima_core::color::to_u8;
use anima_core::fill::{flood_in, FillOptions};
use anima_core::geom::Affine;
use anima_core::gradient::Gradient;
use anima_core::image::TILE;
use anima_core::push::{seen_from, Push, Shove};
use anima_core::recolor::Recolor;
use anima_core::regions::{self, Areas, Request};
use anima_core::render::Step;
use anima_core::transform::{paste, Bend, Change};
use anima_core::{motion, paint, render, Brush, IRect, Image, Mask, Project, Stroke, StrokeMode, StrokeParams};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

/// Repeating uses the brush and colour of the moment, so an action only holds
/// where things happened.
pub enum Action {
    /// `tool` is one of those that have a brush.
    Stroke {
        path: Path,
        tool: Tool,
        erase: bool,
    },
    /// A closed outline.
    Shape {
        points: Vec<(f32, f32)>,
        filled: bool,
        erase: bool,
    },
    /// All that this outline goes around, in the way of the lasso fill.
    Lasso {
        points: Vec<(f32, f32)>,
        erase: bool,
    },
    Fill {
        x: i32,
        y: i32,
        erase: bool,
    },
    Gradient {
        from: (f32, f32),
        to: (f32, f32),
        erase: bool,
        inside: Option<Inside>,
    },
    Transform {
        matrix: Affine,
        bend: Option<Bend>,
        mask: Option<Arc<Mask>>,
    },
    /// One colour all over, or all over the selection.
    FillAll {
        back: bool,
    },
    Clear,
    /// Takes the rough lines away.
    ClearRough,
    /// Gives colours other ones.
    Recolor(Arc<Recolor>),
    /// An adjustment or a filter.
    Retouch(Arc<Retouch>),
    /// Pushes paint along, on the layer that was the current one.
    Push(Vec<Shove>),
}

/// The area that a gradient stays in: the one around this pixel.
#[derive(Clone)]
pub struct Inside {
    x: i32,
    y: i32,
    /// What it was on the drawing where it was looked for last. Pulling at the
    /// gradient does not change it.
    known: Arc<Mutex<Option<(u64, Arc<Mask>)>>>,
}

impl Inside {
    pub fn new(x: i32, y: i32) -> Inside {
        Inside { x, y, known: Default::default() }
    }

    fn on(&self, image: &Image, find: impl FnOnce(i32, i32) -> Option<Mask>) -> Option<Arc<Mask>> {
        let mut known = self.known.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((_, mask)) = known.as_ref().filter(|k| k.0 == image.rev()) {
            return Some(mask.clone());
        }
        let mask = Arc::new(find(self.x, self.y)?);
        *known = Some((image.rev(), mask.clone()));
        Some(mask)
    }
}

/// Where a drawing is seen: layer and frame.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Spot(pub usize, pub u32);

/// Turns the drawing at a spot into another one. None leaves it alone.
pub type Work = Box<dyn Fn(Spot, &Arc<Image>) -> Option<Image> + Sync + Send>;

/// More points on long edges, so that the brush does not round the corners.
fn outline(points: &[(f32, f32)]) -> Path {
    let mut out = Vec::new();
    let next = points.iter().cycle().skip(1);
    for (a, b) in points.iter().zip(next) {
        let n = ((b.0 - a.0).hypot(b.1 - a.1) / 2.0).ceil().max(1.0);
        out.extend((0..n as usize).map(|i| i as f32 / n).map(|t| (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)));
    }
    out.extend(points.first());
    Path::line(out)
}

/// All that can be seen at a frame. Layers in `live` have another drawing, and
/// `back` is the way to a layer that has been moved.
fn all_seen(
    p: &Project,
    shot: usize,
    frame: u32,
    at_home: bool,
    live: &[(usize, &Arc<Image>)],
    back: Option<&Affine>,
) -> Vec<Step> {
    let shot = &p.shots[shot];
    let layers = if at_home { motion::at_home(&shot.layers) } else { shot.layers.clone() };
    let colored = |i| regions::colored(&shot.layers, i, frame, p.stage(shot));
    let steps = render::steps(&layers, frame, live, &colored);
    match back {
        Some(back) => render::seen_from(&steps, back),
        None => steps,
    }
}

/// Where a blend looks for its colours.
pub struct Sight {
    project: Arc<Project>,
    shot: usize,
    at_home: bool,
    /// Not only on the drawing that it paints on.
    all_layers: bool,
}

impl Sight {
    /// What there is for a drawing at a spot, before anything is painted.
    pub fn on(&self, at: Spot, image: &Arc<Image>) -> Seen {
        let layers = &self.project.shots[self.shot].layers;
        let place = motion::place(layers, at.0, at.1).filter(|_| !self.at_home);
        let back = place.map(|m| m.invert());
        if !self.all_layers || back == Some(None) {
            return Seen::drawing(image);
        }
        let back = back.flatten();
        Seen::new(all_seen(&self.project, self.shot, at.1, self.at_home, &[(at.0, image)], back.as_ref()))
    }
}

/// Finds areas on a layer and paints them.
pub struct Fill {
    pub project: Arc<Project>,
    pub shot: usize,
    pub layer: usize,
    pub options: prefs::Fill,
    pub params: StrokeParams,
    /// Layers count as if they did not move.
    pub at_home: bool,
    /// Areas that nothing else ends do so with this.
    pub ends: IRect,
}

impl Fill {
    /// The way back to the layer from what is seen, if it was moved, and
    /// `all` as it lies there.
    fn stage(&self, frame: u32, all: IRect) -> Option<(Option<Affine>, IRect)> {
        let shot = &self.project.shots[self.shot];
        let place = motion::place(&shot.layers, self.layer, frame).filter(|_| !self.at_home);
        let back = match place {
            Some(m) => Some(m.invert()?),
            None => None,
        };
        let stage = back.unwrap_or(Affine::IDENTITY).map_rect(&all);
        Some((back, stage.intersect(&self.project.sheet())))
    }

    /// The area around a pixel.
    pub fn find(&self, frame: u32, image: &Image, x: i32, y: i32) -> Option<Mask> {
        let (p, f) = (&self.project, &self.options);
        let (back, stage) = self.stage(frame, self.ends)?;
        let steps = all_seen(p, self.shot, frame, self.at_home, &[], back.as_ref());
        let mut area = stage;
        if !stage.contains(x, y) {
            // Out there the paint around it is the only border.
            area = area.union(&render::painted(&steps));
            area = area.union(&IRect::new(x, y, x + 1, y + 1).inflate(TILE)).intersect(&p.sheet());
        }
        let read = |r| if f.all_layers { render::flatten(&steps, r, None) } else { image.read_rect(r) };
        let o = FillOptions {
            tolerance: f.tolerance,
            expand: f.expand,
            close_gaps: f.close_gaps,
            contiguous: f.contiguous,
        };
        flood_in(area, x, y, &o, read)
    }

    fn run(&self, frame: u32, image: &Arc<Image>, x: i32, y: i32) -> Option<Image> {
        let shot = &self.project.shots[self.shot];
        if let Some(c) = &shot.layers[self.layer].coloring {
            // On a colour layer this gives the area another mark.
            let (_, stage) = self.stage(frame, self.project.stage(shot))?;
            let lines = Request::new(&shot.layers, self.layer, frame, stage)
                .map_or_else(|| regions::lines_at(&shot.layers, self.layer, frame), |r| r.lines);
            let color = (self.params.mode != StrokeMode::Erase).then(|| self.params.color.map(to_u8));
            return Areas::new(&lines, c.gaps, c.threshold, stage).give(image, x, y, color);
        }
        Some(paint::through(image, &self.find(frame, image, x, y)?, &self.params))
    }

    /// Paints a gradient over all there is, or on one area of it.
    fn blend(&self, frame: u32, image: &Arc<Image>, g: &Gradient, inside: Option<&Inside>) -> Option<Image> {
        if let Some(i) = inside {
            let mask = i.on(image, |x, y| self.find(frame, image, x, y))?;
            return g.paint(image, mask.rect, Some(&mask), &self.params);
        }
        let (_, stage) = self.stage(frame, self.ends)?;
        // Not less than what is there, and all of a glow that reaches out.
        let mut area = stage.union(&image.tile_bounds());
        if !g.ramp.is_opaque() {
            area = area.union(&g.reach());
        }
        g.paint(image, area, None, &self.params)
    }
}

impl App {
    /// Whether what a tool paints can go from one colour of the picture to
    /// another one. Shapes and gradients have colours of their own, and on
    /// colour layers each area has just one.
    pub fn can_blend(&self, tool: Tool) -> bool {
        let paints = matches!(tool, Tool::Brush | Tool::Pencil | Tool::Line | Tool::LassoFill);
        paints && self.layer().coloring.is_none()
    }

    /// The mode for a tool. It is the same one for all of them, but not all of
    /// them can do everything.
    pub fn mode_of(&self, tool: Tool) -> StrokeMode {
        match self.mode {
            StrokeMode::Blend if !self.can_blend(tool) => StrokeMode::Color,
            m => m,
        }
    }

    /// Where paint in this mode takes its colours from, if it does.
    pub fn sight(&self, mode: StrokeMode) -> Option<Sight> {
        let (project, at_home, all_layers) = (self.project.clone(), self.canvas.at_home, self.prefs.blend_all);
        (mode == StrokeMode::Blend).then(|| Sight { project, shot: self.cursor.shot, at_home, all_layers })
    }

    /// Colour, mode and limits for painting on the current layer.
    pub fn stroke_params(&self, tool: Tool, erase: bool, seed: u64) -> StrokeParams {
        let l = self.layer();
        let hard = match tool {
            Tool::Pencil => true,
            Tool::Eraser => self.prefs.hard.eraser || self.tool == Tool::Pencil,
            Tool::Line | Tool::Shape => self.prefs.hard.shapes,
            Tool::LassoFill => self.prefs.lasso.hard,
            _ => false,
        };
        let mode = match self.mode_of(tool) {
            _ if erase => StrokeMode::Erase,
            _ if tool == Tool::Smudge => StrokeMode::Smudge,
            StrokeMode::Color | StrokeMode::Behind if l.alpha_lock => StrokeMode::Recolor,
            m => m,
        };
        StrokeParams {
            color: self.prefs.fg,
            background: self.prefs.bg,
            mode,
            clip: self.room(),
            selection: self.selection.as_ref().map(|s| s.mask.clone()),
            lock_alpha: l.alpha_lock,
            only: None,
            hard,
            seen: None,
            seed,
        }
    }

    pub fn brush_of(&self, tool: Tool) -> &Brush {
        match tool {
            Tool::Pencil => &self.pencil,
            Tool::Eraser => &self.eraser,
            Tool::Smudge => &self.smudge,
            Tool::Push => &self.pusher,
            _ => &self.brush,
        }
    }

    /// The drawing to paint on, or a message for the user.
    pub fn paint_target(&mut self, erase: bool) -> Option<Target> {
        let erase = erase || self.mode == StrokeMode::Erase;
        match self.target() {
            Ok(_) if erase && self.layer().alpha_lock => {
                self.toast("Transparency is locked on this layer, so nothing can be erased");
                None
            }
            Ok(t) if erase && t.prepare == crate::app::Prepare::NewDrawing && t.image.is_blank() => None,
            Ok(t) => Some(t),
            Err(e) => {
                self.toast(e);
                None
            }
        }
    }

    /// `seed` decides about everything that is random in a brush.
    pub fn work(&self, action: &Action, seed: u64) -> (&'static str, Work) {
        let sheet = self.project.sheet();
        match action {
            Action::Stroke { path, tool, erase } => {
                let params = self.stroke_params(*tool, *erase, seed);
                let label = if *tool == Tool::Line { "Line" } else { stroke_label(params.mode) };
                let (path, brush) = (path.clone(), self.brush_of(*tool).clone());
                if *erase && self.erases_rough(*tool) {
                    let rough = self.prefs.rough.clone();
                    let only = move |i: &Image| Some(Arc::new(rough.lines_of(i)));
                    let erase = move |_, i: &Arc<Image>| {
                        Stroke::replay(&path, &brush, StrokeParams { only: only(i), ..params.clone() }, i)
                    };
                    return (label, Box::new(erase));
                }
                let sight = self.sight(params.mode);
                let paint = move |at, i: &Arc<Image>| {
                    let seen = sight.as_ref().map(|s| s.on(at, i));
                    Stroke::replay(&path, &brush, StrokeParams { seen, ..params.clone() }, i)
                };
                (label, Box::new(paint))
            }
            Action::Shape { points, filled, erase } => {
                let params = self.stroke_params(Tool::Shape, *erase, seed);
                if *filled {
                    let mask = Mask::polygon(sheet, points);
                    return ("Shape", Box::new(move |_, i| Some(paint::through(i, &mask, &params))));
                }
                let (path, brush) = (outline(points), Brush { smoothing: 0.0, ..self.brush.clone() });
                ("Shape", Box::new(move |_, i| Stroke::replay(&path, &brush, params.clone(), i)))
            }
            Action::Lasso { points, erase } => ("Lasso fill", self.lasso_work(points, *erase, seed)),
            Action::Gradient { from, to, erase, inside } => {
                let params = self.stroke_params(Tool::Gradient, *erase, seed);
                // It goes on in one piece, whatever the fill tool does.
                let options = prefs::Fill { contiguous: true, ..self.prefs.fill.clone() };
                let fill = Fill::new(self, options, params);
                let (g, inside) = (self.prefs.gradient.between(*from, *to), inside.clone());
                ("Gradient", Box::new(move |at, i| fill.blend(at.1, i, &g, inside.as_ref())))
            }
            Action::Fill { x, y, erase } => {
                let mut params = self.stroke_params(Tool::Brush, *erase, seed);
                if !erase {
                    params.mode = fill_mode(self.prefs.fill.behind, self.layer().alpha_lock);
                }
                let fill = Fill::new(self, self.prefs.fill.clone(), params);
                let (x, y) = (*x, *y);
                ("Fill", Box::new(move |at, i| fill.run(at.1, i, x, y)))
            }
            Action::Transform { matrix, bend, mask } => {
                let masks = self.masks(self.selection.is_none().then(|| mask.clone()).flatten());
                let current = self.cursor.layer;
                let ways: Vec<_> =
                    (0..self.shot().layers.len()).map(|i| self.change_on(matrix, bend, current, i)).collect();
                let go = move |at: Spot, i: &Arc<Image>| {
                    Some(transform_drawing(i, masks.on(at.0).as_deref(), &ways[at.0], sheet))
                };
                ("Transform", Box::new(go))
            }
            Action::FillAll { back } => {
                let mut params = self.stroke_params(Tool::Brush, false, seed);
                let lock = self.layer().alpha_lock;
                params.mode = if lock { StrokeMode::Recolor } else { StrokeMode::Color };
                params.color = if *back { self.prefs.bg } else { self.prefs.fg };
                let all = Mask::full(self.selectable());
                ("Fill", Box::new(move |_, i| Some(paint::through(i, &all, &params))))
            }
            Action::Clear => {
                let masks = self.masks(None);
                let cut = move |at: Spot, i: &Arc<Image>| Some(masks.on(at.0).map_or_else(Image::new, |m| m.cut(i).1));
                ("Clear", Box::new(cut))
            }
            Action::ClearRough => {
                let masks = self.masks(None);
                let rough = self.prefs.rough.clone();
                ("Clear rough lines", Box::new(move |at, i| rough.lines_of(i).image(i, masks.on(at.0).as_deref())))
            }
            Action::Recolor(how) => {
                let masks = self.masks(None);
                let how = how.clone();
                ("Replace colours", Box::new(move |at, i| how.image(i, masks.on(at.0).as_deref())))
            }
            Action::Retouch(how) => how.work(self),
            Action::Push(list) => {
                let (masks, current) = (self.masks(None), self.cursor.layer);
                let there = |i| self.between(current, i).map_or_else(|| list.clone(), |m| seen_from(list, &m));
                let lists: Vec<_> = (0..self.shot().layers.len()).map(there).collect();
                let go = move |at: Spot, i: &Arc<Image>| {
                    let mut p = Push::default();
                    lists[at.0].iter().for_each(|s| p.shove(s));
                    p.apply(i, sheet, masks.on(at.0).as_deref())
                };
                ("Push", Box::new(go))
            }
        }
    }

    /// Does something to the current drawing and remembers it.
    pub fn act(&mut self, action: Action, target: &Target) {
        let seed = self.canvas.next_seed();
        let (label, work) = self.work(&action, seed);
        if let Some(image) = work(target.spot(), &target.image) {
            self.commit_drawing(label, target, image);
        }
        self.last_action = Some(Arc::new(action));
    }

    /// Does the last thing again, on the current drawing or on all selected
    /// ones at once.
    pub fn repeat(&mut self) {
        if self.canvas.touched() {
            return self.commit_float();
        }
        // The ends of a gradient are still there: it is done now.
        if self.gradient.last.take().is_some() {
            return;
        }
        let Some(action) = self.last_action.clone() else {
            return self.toast("Nothing to repeat yet. Draw something first.");
        };
        // Paint stays on the current layer. What is done to drawings that are
        // there already goes for all selected layers.
        let paints = matches!(
            *action,
            Action::Stroke { .. }
                | Action::Shape { .. }
                | Action::Lasso { .. }
                | Action::Fill { .. }
                | Action::FillAll { .. }
                | Action::Gradient { .. }
        );
        if self.timeline.range.is_none() && (paints || !self.several()) {
            let Some(target) = self.paint_target(false) else { return };
            let seed = self.canvas.next_seed();
            let (label, work) = self.work(&action, seed);
            match work(target.spot(), &target.image) {
                Some(image) => self.commit_drawing(label, &target, image),
                None => self.toast("That changes nothing here"),
            }
            return;
        }
        let layers = match paints {
            true if !self.unlocked() => return,
            true => vec![self.cursor.layer],
            false => self.paintable(),
        };
        let seed = self.canvas.next_seed();
        let (label, work) = self.work(&action, seed);
        let mut list = Vec::new();
        for i in layers {
            list.extend(self.seen_on(i).into_iter().flatten().map(|d| (i, d)));
        }
        let n = list.len();
        let by_frame = paints || matches!(&*action, Action::Retouch(r) if r.by_frame());
        match self.change_drawings(label, list, by_frame, work) {
            0 => self.toast("That changes nothing here"),
            _ => self.toast(format!("{label} on {}", plural(n, "drawing"))),
        }
    }

    /// Does something to a list of drawings (layer, drawing) at once and tells
    /// how many of them changed. Copies of one drawing stay copies, unless the
    /// result depends on the frame.
    pub fn change_drawings(&mut self, label: &str, list: Vec<(usize, usize)>, by_frame: bool, work: Work) -> usize {
        let layers = &self.shot().layers;
        // The selection can lie differently on each layer.
        let apart = list.iter().any(|(i, _)| self.between(self.cursor.layer, *i).is_some());
        let mut different: HashMap<(u64, Spot), (Spot, Arc<Image>)> = HashMap::new();
        let mut keys = Vec::new();
        for (i, d) in list {
            let (frame, image) = (layers[i].head(d), &layers[i].instances[d].image);
            let key = (image.rev(), Spot(if apart { i } else { 0 }, if by_frame { frame } else { 0 }));
            different.entry(key).or_insert_with(|| (Spot(i, frame), image.clone()));
            keys.push((i, d, key));
        }
        let done: HashMap<_, Arc<Image>> =
            different.par_iter().filter_map(|(k, (at, i))| Some((*k, Arc::new(work(*at, i)?)))).collect();
        keys.retain(|k| done.contains_key(&k.2));
        if keys.is_empty() {
            return 0;
        }
        let keep = self.timeline.range.clone();
        self.edit_shot(label, |s, _| {
            for (i, d, key) in &keys {
                s.layer_mut(*i).instances[*d].image = done[key].clone();
            }
        });
        self.timeline.range = keep;
        keys.len()
    }
}

pub fn stroke_label(mode: StrokeMode) -> &'static str {
    match mode {
        StrokeMode::Erase => "Erase",
        StrokeMode::Smudge => "Smudge",
        StrokeMode::Blend => "Blend",
        _ => "Brush stroke",
    }
}

/// Moves a whole drawing, or the part of it inside `mask`.
pub fn transform_drawing(image: &Arc<Image>, mask: Option<&Mask>, how: &Change, clip: IRect) -> Image {
    match mask {
        Some(mask) => {
            let (lifted, rest) = mask.cut(image);
            paste(&rest, &how.apply(&lifted, clip))
        }
        None => how.apply(image, clip),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use anima_core::brush::Shape;

    #[test]
    fn outlined_shapes_have_sharp_corners() {
        let clip = IRect::from_size(100, 100);
        let brush = Brush { smoothing: 0.0, ..Brush::new("b", "", Shape::round(4.0, 1.0, 0.1)) };
        let square = [(20.0, 20.0), (80.0, 20.0), (80.0, 80.0), (20.0, 80.0)];
        let blank = Arc::new(Image::new());
        let i = Stroke::replay(&outline(&square), &brush, StrokeParams::new([0.0; 3], clip), &blank).unwrap();
        for (x, y) in [(20, 20), (79, 20), (79, 79), (20, 79), (50, 20), (20, 50)] {
            assert_eq!(i.get(x, y)[3], 255, "{x} {y}");
        }
        assert_eq!(i.get(50, 50)[3], 0);
    }
    #[test]
    fn a_blend_sees_what_the_user_sees() {
        use anima_core::doc::{Instance, Layer};
        use anima_core::motion::Pose;
        let solid = |c: [f32; 3], r: IRect| {
            let mask = Mask::full(r);
            Arc::new(paint::through(&Image::new(), &mask, &StrokeParams::new(c, IRect::from_size(200, 100))))
        };
        let layer = |name: &str, drawings: Vec<Arc<Image>>| {
            Layer::with_instances(name, 0, drawings.into_iter().map(|i| Instance::new(i, 1)).collect())
        };
        let (left, right) = (IRect::new(0, 0, 100, 100), IRect::new(100, 0, 200, 100));
        // Another colour in the second frame, and a layer on top that has been
        // moved to the right.
        let low = layer("low", vec![solid([1.0, 0.0, 0.0], left), solid([0.0, 1.0, 0.0], left)]);
        let mut top = layer("top", vec![solid([0.0, 0.0, 1.0], left), solid([0.0, 0.0, 1.0], left)]);
        top.motion.set_pose(0, &Pose { x: 100.0, ..Pose::default() });
        let mut p = Project::new("p", 200, 100, 24.0);
        p.shot_mut(0).layers = vec![Arc::new(low), Arc::new(top)];
        let project = Arc::new(p);
        let drawing = |at: Spot| project.shots[0].layers[at.0].instances[at.1 as usize].image.clone();
        let look = |at: Spot, x: f32, all_layers: bool, at_home: bool| {
            let sight = Sight { project: project.clone(), shot: 0, at_home, all_layers };
            sight.on(at, &drawing(at)).at((x, 50.0), 3.0)
        };
        let (red, green, blue, none) = ([1.0, 0.0, 0.0, 1.0], [0.0, 1.0, 0.0, 1.0], [0.0, 0.0, 1.0, 1.0], [0.0; 4]);
        let (low, top) = (Spot(0, 0), Spot(1, 0));
        assert_eq!((look(low, 50.0, true, false), look(low, 150.0, true, false)), (red, blue));
        assert_eq!((look(low, 50.0, false, false), look(low, 150.0, false, false)), (red, none));
        assert_eq!(look(Spot(0, 1), 50.0, true, false), green, "each frame has its own colours");
        // On the moved layer the same places are elsewhere.
        assert_eq!((look(top, -50.0, true, false), look(top, 50.0, true, false)), (red, blue));
        assert_eq!((look(top, 50.0, true, true), look(top, 150.0, true, true)), (blue, none), "nothing is moved");
        // What is being painted on counts, not what the project still has.
        let sight = Sight { project: project.clone(), shot: 0, at_home: false, all_layers: true };
        let new = solid([1.0, 1.0, 1.0], right);
        assert_eq!(sight.on(low, &new).at((50.0, 50.0), 3.0), none);
    }
}

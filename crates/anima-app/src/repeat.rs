//! Changes to the pixels of drawings that can be done again on another one:
//! strokes, shapes, fills, transforms and clearing.

use crate::app::{App, Target, Tool};
use crate::prefs;
use crate::timing::plural;
use anima_core::brush::Path;
use anima_core::color::to_u8;
use anima_core::fill::{flood, FillOptions};
use anima_core::geom::Affine;
use anima_core::image::{tile_rect, TILE};
use anima_core::recolor::Recolor;
use anima_core::regions::{self, Areas, Request};
use anima_core::render::Step;
use anima_core::transform::{paste, transform};
use anima_core::{render, Brush, IRect, Image, Mask, Project, Stroke, StrokeMode, StrokeParams};
use rayon::prelude::*;
use std::collections::HashMap;
use std::sync::Arc;

/// Repeating uses the brush and colour of the moment, so an action only holds
/// where things happened.
pub enum Action {
    /// `tool` is the brush, the eraser or the smudge tool.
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
    Fill {
        x: i32,
        y: i32,
        erase: bool,
    },
    Transform {
        matrix: Affine,
        mask: Option<Arc<Mask>>,
    },
    Clear,
    /// Takes the rough lines away.
    ClearRough,
    /// Gives colours other ones.
    Recolor(Arc<Recolor>),
}

/// Turns a drawing at a frame into another one. None leaves it alone.
pub type Work = Box<dyn Fn(u32, &Arc<Image>) -> Option<Image> + Sync + Send>;

/// Paints one colour through a mask.
fn paint_mask(image: &Image, mask: &Mask, p: &StrokeParams) -> Image {
    let mut out = image.clone();
    let mode = if p.mode == StrokeMode::Smudge { StrokeMode::Color } else { p.mode };
    out.update_tiles(mask.bounds().intersect(&p.clip), |key, px| {
        let r = tile_rect(key);
        let w = r.width();
        for (i, d) in px.iter_mut().enumerate() {
            let (x, y) = (r.x0 + i as i32 % w, r.y0 + i as i32 / w);
            let mut a = mask.get(x, y) as f32 / 255.0;
            if let Some(s) = &p.selection {
                a *= s.get(x, y) as f32 / 255.0;
            }
            if a > 0.0 {
                *d = mode.apply(*d, p.color, a);
            }
        }
    });
    out
}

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

struct Fill {
    project: Arc<Project>,
    shot: usize,
    layer: usize,
    options: prefs::Fill,
    params: StrokeParams,
}

impl Fill {
    fn run(&self, frame: u32, image: &Arc<Image>, x: i32, y: i32) -> Option<Image> {
        let (p, f) = (&self.project, &self.options);
        let shot = &p.shots[self.shot];
        let stage = p.stage(shot);
        if let Some(c) = &shot.layers[self.layer].coloring {
            // On a colour layer this gives the area another mark.
            let lines = Request::new(&shot.layers, self.layer, frame, stage)
                .map_or_else(|| regions::lines_at(&shot.layers, self.layer, frame), |r| r.lines);
            let color = (self.params.mode != StrokeMode::Erase).then(|| self.params.color.map(to_u8));
            return Areas::new(&lines, c.gaps, c.threshold, stage).give(image, x, y, color);
        }
        let steps = render::steps(&shot.layers, frame, &[], &|i| regions::colored(&shot.layers, i, frame, stage));
        let mut area = stage;
        if !stage.contains(x, y) {
            // Out there the paint around it is the only border.
            let paint = |s: &Step| match s {
                Step::Draw { image, .. } => image.tile_bounds(),
                _ => IRect::new(0, 0, 0, 0),
            };
            area = steps.iter().map(paint).fold(area, |a, b| a.union(&b));
            area = area.union(&IRect::new(x, y, x + 1, y + 1).inflate(TILE)).intersect(&p.sheet());
        }
        let px = if f.all_layers { render::flatten(&steps, area, None) } else { image.read_rect(area) };
        let o = FillOptions {
            tolerance: f.tolerance,
            expand: f.expand,
            close_gaps: f.close_gaps,
            contiguous: f.contiguous,
        };
        let mut mask = flood(&px, area.width() as usize, area.height() as usize, x - area.x0, y - area.y0, &o)?;
        mask.rect = mask.rect.translate(area.x0, area.y0);
        Some(paint_mask(image, &mask, &self.params))
    }
}

impl App {
    /// Colour, mode and limits for painting on the current layer.
    pub fn stroke_params(&self, tool: Tool, erase: bool, seed: u64) -> StrokeParams {
        let l = self.layer();
        let mode = match self.mode {
            _ if erase => StrokeMode::Erase,
            _ if tool == Tool::Smudge => StrokeMode::Smudge,
            StrokeMode::Color | StrokeMode::Behind if l.alpha_lock => StrokeMode::Recolor,
            m => m,
        };
        StrokeParams {
            color: self.prefs.fg,
            background: self.prefs.bg,
            mode,
            clip: self.project.sheet(),
            selection: self.selection.as_ref().map(|s| s.mask.clone()),
            lock_alpha: l.alpha_lock,
            only: None,
            seed,
        }
    }

    pub fn brush_of(&self, tool: Tool) -> &Brush {
        match tool {
            Tool::Eraser => &self.eraser,
            Tool::Smudge => &self.smudge,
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
                (label, Box::new(move |_, i| Stroke::replay(&path, &brush, params.clone(), i)))
            }
            Action::Shape { points, filled, erase } => {
                let params = self.stroke_params(Tool::Brush, *erase, seed);
                if *filled {
                    let mask = Mask::polygon(sheet, points);
                    return ("Shape", Box::new(move |_, i| Some(paint_mask(i, &mask, &params))));
                }
                let (path, brush) = (outline(points), Brush { smoothing: 0.0, ..self.brush.clone() });
                ("Shape", Box::new(move |_, i| Stroke::replay(&path, &brush, params.clone(), i)))
            }
            Action::Fill { x, y, erase } => {
                let mut params = self.stroke_params(Tool::Brush, *erase, seed);
                if !erase {
                    params.mode = match self.prefs.fill.behind {
                        _ if self.layer().alpha_lock => StrokeMode::Recolor,
                        true => StrokeMode::Behind,
                        false => StrokeMode::Color,
                    };
                }
                let (shot, layer) = (self.cursor.shot, self.cursor.layer);
                let options = self.prefs.fill.clone();
                let fill = Fill { project: self.project.clone(), shot, layer, options, params };
                let (x, y) = (*x, *y);
                ("Fill", Box::new(move |frame, i| fill.run(frame, i, x, y)))
            }
            Action::Transform { matrix, mask } => {
                let mask = self.selection.as_ref().map(|s| s.mask.clone()).or(mask.clone());
                let m = *matrix;
                ("Transform", Box::new(move |_, i| Some(transform_drawing(i, mask.as_deref(), &m, sheet))))
            }
            Action::Clear => {
                let mask = self.selection.as_ref().map(|s| s.mask.clone());
                let cut = move |_, i: &Arc<Image>| Some(mask.as_ref().map_or_else(Image::new, |m| m.cut(i).1));
                ("Clear", Box::new(cut))
            }
            Action::ClearRough => {
                let mask = self.selection.as_ref().map(|s| s.mask.clone());
                let rough = self.prefs.rough.clone();
                ("Clear rough lines", Box::new(move |_, i| rough.lines_of(i).image(i, mask.as_deref())))
            }
            Action::Recolor(how) => {
                let mask = self.selection.as_ref().map(|s| s.mask.clone());
                let how = how.clone();
                ("Replace colours", Box::new(move |_, i| how.image(i, mask.as_deref())))
            }
        }
    }

    /// Does something to the current drawing and remembers it.
    pub fn act(&mut self, action: Action, target: &Target) {
        let seed = self.canvas.next_seed();
        let (label, work) = self.work(&action, seed);
        if let Some(image) = work(target.frame, &target.image) {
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
        let Some(action) = self.last_action.clone() else {
            return self.toast("Nothing to repeat yet. Draw something first.");
        };
        // Paint stays on the current layer. What is done to drawings that are
        // there already goes for all selected layers.
        let paints = matches!(*action, Action::Stroke { .. } | Action::Shape { .. } | Action::Fill { .. });
        if self.timeline.range.is_none() && (paints || !self.several()) {
            let Some(target) = self.paint_target(false) else { return };
            let seed = self.canvas.next_seed();
            let (label, work) = self.work(&action, seed);
            match work(target.frame, &target.image) {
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
        match self.change_drawings(label, list, paints, work) {
            0 => self.toast("That changes nothing here"),
            _ => self.toast(format!("{label} on {}", plural(n, "drawing"))),
        }
    }

    /// Does something to a list of drawings (layer, drawing) at once and tells
    /// how many of them changed. Copies of one drawing stay copies, unless the
    /// result depends on the frame.
    pub fn change_drawings(&mut self, label: &str, list: Vec<(usize, usize)>, by_frame: bool, work: Work) -> usize {
        let layers = &self.shot().layers;
        let mut different: HashMap<(u64, u32), (u32, Arc<Image>)> = HashMap::new();
        let mut keys = Vec::new();
        for (i, d) in list {
            let (frame, image) = (layers[i].head(d), &layers[i].instances[d].image);
            let key = (image.rev(), if by_frame { frame } else { 0 });
            different.entry(key).or_insert_with(|| (frame, image.clone()));
            keys.push((i, d, key));
        }
        let done: HashMap<_, Arc<Image>> =
            different.par_iter().filter_map(|(k, (frame, i))| Some((*k, Arc::new(work(*frame, i)?)))).collect();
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
        _ => "Brush stroke",
    }
}

/// Moves a whole drawing, or the part of it inside `mask`.
pub fn transform_drawing(image: &Arc<Image>, mask: Option<&Mask>, m: &Affine, clip: IRect) -> Image {
    match mask {
        Some(mask) => {
            let (lifted, rest) = mask.cut(image);
            paste(&rest, &transform(&lifted, m, clip))
        }
        None => transform(image, m, clip),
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
}

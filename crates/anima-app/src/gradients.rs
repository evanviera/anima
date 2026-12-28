//! The gradient tool. A gradient goes from where the pen is put down to where
//! it is lifted. Its ends and everything about it can be changed afterwards,
//! until something else is done.

use crate::app::{App, Target, Tool};
use crate::commands::Cmd;
use crate::keys::in_words;
use crate::repeat::{Action, Inside};
use crate::theme::{self, Icon};
use crate::{guides, panels, picker};
use anima_core::color::{hsv_to_rgb, rgb_to_hsv_near, to_u8};
use anima_core::geom::Affine;
use anima_core::gradient::{Gradient, Hue, Ramp, Stop, Style};
use anima_core::history::Cursor;
use anima_core::{Image, Project, StrokeMode};
use egui::{pos2, vec2, Color32, Mesh, Painter, Pos2, Rect, Sense, Shape, Stroke, TextureHandle, Ui, Vec2};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

type Point = (f32, f32);

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GradientPrefs {
    pub style: Style,
    pub ramp: Ramp,
    pub reverse: bool,
    pub opacity: f32,
    pub dither: bool,
    /// Only the area where it begins, as filling would find it.
    pub inside: bool,
    /// Made by the user, with their names.
    pub saved: Vec<(String, Ramp)>,
}

impl Default for GradientPrefs {
    fn default() -> Self {
        GradientPrefs {
            style: Style::Linear,
            ramp: Ramp::default(),
            reverse: false,
            opacity: 1.0,
            dither: true,
            inside: false,
            saved: Vec::new(),
        }
    }
}

impl GradientPrefs {
    pub fn between(&self, from: Point, to: Point) -> Gradient {
        let (style, ramp) = (self.style, self.ramp.clone());
        Gradient { style, from, to, ramp, reverse: self.reverse, opacity: self.opacity, dither: self.dither }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum End {
    From,
    To,
}

/// A gradient while the pen pulls at it. All places are on the layer.
#[derive(Clone)]
pub struct Pulling {
    pub target: Target,
    /// The drawing with the gradient on it.
    pub image: Arc<Image>,
    /// For which ends that is.
    drawn: Option<(Point, Point)>,
    from: Point,
    to: Point,
    erase: bool,
    inside: Option<Inside>,
    end: End,
    /// How it was before it was taken hold of again.
    was: Option<Box<Placed>>,
}

impl Pulling {
    fn action(&self) -> Action {
        Action::Gradient { from: self.from, to: self.to, erase: self.erase, inside: self.inside.clone() }
    }

    /// With `even` it turns in steps.
    pub fn pull(&mut self, at: Point, even: bool) {
        let other = if self.end == End::To { self.from } else { self.to };
        let mut at = at;
        if even {
            let (dx, dy) = (at.0 - other.0, at.1 - other.1);
            let step = std::f32::consts::PI / 12.0;
            let (sin, cos) = ((dy.atan2(dx) / step).round() * step).sin_cos();
            let long = dx.hypot(dy);
            at = (other.0 + cos * long, other.1 + sin * long);
        }
        match self.end {
            End::From => self.from = at,
            End::To => self.to = at,
        }
    }

    fn len(&self) -> f32 {
        (self.to.0 - self.from.0).hypot(self.to.1 - self.from.1)
    }
}

/// What a gradient looks like. A change goes for the last one, too.
#[derive(Clone, PartialEq)]
struct Look(GradientPrefs, StrokeMode);

/// The last gradient, for as long as nothing else was done.
#[derive(Clone)]
pub struct Placed {
    pulling: Pulling,
    /// What there was right after it.
    project: Arc<Project>,
    cursor: Cursor,
    colors: [[f32; 3]; 2],
    look: Look,
}

/// The tool between two gradients.
#[derive(Default)]
pub struct State {
    pub last: Option<Placed>,
    /// The window with the colours.
    open: bool,
    /// The stop that is looked at there.
    stop: usize,
    /// It was pulled off the strip.
    gone: bool,
    hsv: [f32; 3],
    name: String,
}

/// How close to an end the pointer has to be, in points.
const NEAR: f32 = 13.0;
/// Shorter ones were a click, in points.
const SHORT: f32 = 4.0;

impl App {
    fn gradient_look(&self) -> Look {
        // Saving one changes nothing about how they look.
        Look(GradientPrefs { saved: Vec::new(), ..self.prefs.gradient.clone() }, self.mode)
    }

    /// Forgets the last gradient as soon as something else has been done, and
    /// gives it the look that was chosen since.
    pub fn check_gradient(&mut self) {
        let Some(g) = &self.gradient.last else { return };
        let colors = [self.prefs.fg, self.prefs.bg];
        let same = Arc::ptr_eq(&g.project, &self.project) && g.cursor == self.cursor && g.colors == colors;
        if !same || self.tool != Tool::Gradient || self.film.on {
            self.gradient.last = None;
        } else if g.look != self.gradient_look() && !self.canvas.busy() {
            if let Some(p) = self.lift_gradient() {
                self.commit_gradient(p);
            }
        }
    }

    /// Takes the last gradient off the drawing without a word.
    fn lift_gradient(&mut self) -> Option<Pulling> {
        let last = self.gradient.last.take()?;
        self.history.undo(&mut self.project, &mut self.cursor)?;
        Some(Pulling { was: Some(Box::new(last.clone())), ..last.pulling })
    }

    /// Somebody took hold of it and thought better of it.
    pub fn put_gradient_back(&mut self, p: Pulling) {
        if let Some(was) = p.was {
            self.history.redo(&mut self.project, &mut self.cursor);
            self.gradient.last = Some(*was);
        }
    }

    /// Puts a gradient on the drawing, as one step to undo.
    pub fn commit_gradient(&mut self, mut p: Pulling) {
        // Nearly always it has been painted just like this for the screen.
        if let Some(old) = self.redraw_pulled(&mut p) {
            self.canvas.retire_image(&old, &p.target.image);
        }
        // Even if nothing changes it is one step, so that it can be lifted again.
        self.commit_drawing("Gradient", &p.target, (*p.image).clone());
        self.last_action = Some(Arc::new(p.action()));
        (p.image, p.drawn, p.was) = (p.target.image.clone(), None, None);
        self.gradient.last = Some(Placed {
            pulling: p,
            project: self.project.clone(),
            cursor: self.cursor,
            colors: [self.prefs.fg, self.prefs.bg],
            look: self.gradient_look(),
        });
    }

    /// The pen is lifted. `scale` is from the layer to points.
    pub fn end_gradient(&mut self, p: Pulling, scale: f32) {
        if p.len() * scale >= SHORT {
            if !p.erase {
                self.prefs.add_color(self.prefs.fg.map(to_u8));
            }
            self.commit_gradient(p);
        } else {
            self.canvas.retire_image(&p.image, &p.target.image);
            if p.was.is_some() {
                self.put_gradient_back(p);
            }
        }
    }

    /// The end of the last gradient under the pointer. `m` is from the layer to
    /// the screen.
    fn end_at(&self, p: Pos2, m: &Affine) -> Option<End> {
        let g = &self.gradient.last.as_ref()?.pulling;
        let far = |at: Point| on(m, at).distance(p);
        let near = [(End::To, far(g.to)), (End::From, far(g.from))].into_iter().filter(|e| e.1 < NEAR);
        near.min_by(|a, b| a.1.total_cmp(&b.1)).map(|e| e.0)
    }

    pub fn over_gradient(&self, p: Pos2, m: &Affine) -> bool {
        !self.canvas.busy() && self.end_at(p, m).is_some()
    }

    /// Takes hold of an end of the last gradient, or begins another one.
    pub fn begin_gradient(&mut self, p: Pos2, at: Point, m: &Affine, erase: bool) -> Option<Pulling> {
        self.check_gradient();
        if let Some(end) = self.end_at(p, m).filter(|_| !erase) {
            return Some(Pulling { end, ..self.lift_gradient()? });
        }
        self.gradient.last = None;
        if self.layer().coloring.is_some() {
            self.toast("Colour layers have even colours. Put the gradient on a layer of its own.");
            return None;
        }
        let target = self.paint_target(erase)?;
        let inside = self.prefs.gradient.inside.then(|| Inside::new(at.0.floor() as i32, at.1.floor() as i32));
        let image = target.image.clone();
        Some(Pulling { target, image, drawn: None, from: at, to: at, erase, inside, end: End::To, was: None })
    }

    /// Paints it again after the pen has moved. Returns what it was before.
    pub fn redraw_pulled(&self, p: &mut Pulling) -> Option<Arc<Image>> {
        let ends = Some((p.from, p.to));
        if p.drawn == ends {
            return None;
        }
        p.drawn = ends;
        let new = self.redraw_gradient(p);
        Some(std::mem::replace(&mut p.image, new))
    }

    fn redraw_gradient(&self, p: &Pulling) -> Arc<Image> {
        self.work(&p.action(), 0).1(p.target.spot(), &p.target.image).map_or_else(|| p.target.image.clone(), Arc::new)
    }

    /// The line of the gradient, with the colours at its ends.
    pub fn paint_gradient(&self, painter: &Painter, m: &Affine, now: Option<&Pulling>) {
        let last = || self.gradient.last.as_ref().map(|g| &g.pulling).filter(|_| !self.canvas.busy());
        let Some(g) = now.or_else(last).filter(|_| self.player.is_none()) else { return };
        let (a, b) = (on(m, g.from), on(m, g.to));
        painter.line_segment([a, b], Stroke::new(3.0, Color32::from_black_alpha(110)));
        painter.line_segment([a, b], Stroke::new(1.5, Color32::WHITE));
        let (ramp, reverse) = (&self.prefs.gradient.ramp, self.prefs.gradient.reverse);
        for (t, p) in [(0.0, a), (1.0, b)] {
            let [r, g, b, _] = ramp.at(if reverse { 1.0 - t } else { t }, self.prefs.fg, self.prefs.bg);
            painter.circle_filled(p, 8.5, Color32::from_black_alpha(110));
            painter.circle_filled(p, 7.5, Color32::WHITE);
            painter.circle_filled(p, 5.5, rgb([r, g, b]));
        }
    }

    /// The window with the colours of the gradient.
    pub fn gradient_window(&mut self, ctx: &egui::Context) {
        if !self.gradient.open || self.tool != Tool::Gradient || self.film.on {
            return;
        }
        let mut open = true;
        let at = self.canvas.rect.min + vec2(24.0, 24.0);
        let window = egui::Window::new("Gradient").id(egui::Id::unique("gradient")).open(&mut open).default_pos(at);
        window.collapsible(false).resizable(false).default_width(300.0).show(ctx, |ui| {
            ui.set_width(300.0);
            presets(self, ui);
            ui.add_space(6.0);
            strip(self, ui);
            ui.add_space(4.0);
            stop(self, ui);
            ui.separator();
            let g = &mut self.prefs.gradient;
            ui.horizontal(|ui| {
                ui.checkbox(&mut g.ramp.smooth, "Smooth colours")
                    .on_hover_text("Colours mix the way the eye sees them, without getting grey in between");
                ui.checkbox(&mut g.dither, "Dither").on_hover_text("Fine grain instead of visible steps");
            });
        });
        self.gradient.open = open;
    }
}

fn on(m: &Affine, p: Point) -> Pos2 {
    let p = m.apply(p.0, p.1);
    pos2(p.0, p.1)
}

fn rgb(c: [f32; 3]) -> Color32 {
    let c = c.map(to_u8);
    Color32::from_rgb(c[0], c[1], c[2])
}

/// Shows a ramp, on squares where one can see through it.
fn paint_ramp(p: &Painter, r: Rect, ramp: &Ramp, [front, back]: [[f32; 3]; 2], reverse: bool) {
    let p = p.with_clip_rect(r.intersect(p.clip_rect()));
    p.rect_filled(r, 0.0, Color32::from_gray(205));
    if !ramp.is_opaque() {
        let side = (r.height() / 3.0).max(3.0);
        for i in 0..(r.width() / side).ceil() as i32 {
            for j in (i % 2..(r.height() / side).ceil() as i32).step_by(2) {
                let at = r.min + vec2(i as f32, j as f32) * side;
                p.rect_filled(Rect::from_min_size(at, Vec2::splat(side)), 0.0, Color32::from_gray(150));
            }
        }
    }
    let n = (r.width() / 3.0).clamp(16.0, 128.0) as u32;
    let mut mesh = Mesh::default();
    for i in 0..=n {
        let t = i as f32 / n as f32;
        let c = ramp.at(if reverse { 1.0 - t } else { t }, front, back).map(to_u8);
        let c = Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]);
        let x = r.left() + t * r.width();
        mesh.colored_vertex(pos2(x, r.top()), c);
        mesh.colored_vertex(pos2(x, r.bottom()), c);
        if i > 0 {
            let k = i * 2;
            mesh.add_triangle(k - 2, k - 1, k);
            mesh.add_triangle(k - 1, k, k + 1);
        }
    }
    p.add(mesh);
}

/// Little pictures of the styles.
fn icons(ctx: &egui::Context) -> Arc<Vec<TextureHandle>> {
    let id = egui::Id::unique("gradient-icons");
    if let Some(known) = ctx.data(|d| d.get_temp::<Arc<Vec<TextureHandle>>>(id)) {
        return known;
    }
    const N: usize = 40;
    let picture = |style: Style| {
        let n = N as f32;
        let (from, to) = match style {
            Style::Linear => ((2.0, n / 2.0), (n - 2.0, n / 2.0)),
            Style::Angle => ((n / 2.0, n / 2.0), (n, n / 2.0)),
            _ => ((n / 2.0, n / 2.0), (n - 2.0, n / 2.0)),
        };
        let ramp = Ramp { smooth: false, ..Ramp::default() };
        let g = Gradient { style, from, to, ramp, reverse: true, opacity: 1.0, dither: false };
        let area = anima_core::IRect::from_size(N as u32, N as u32);
        let mut p = anima_core::StrokeParams::new([0.12; 3], area);
        p.background = [0.95; 3];
        let image = g.paint(&Image::new(), area, None, &p).unwrap_or_default();
        let px = image.read_rect(area).into_iter().map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect();
        ctx.load_texture(style.label(), egui::ColorImage::new([N, N], px), egui::TextureOptions::LINEAR)
    };
    let all = Arc::new(Style::ALL.map(picture).to_vec());
    ctx.data_mut(|d| d.insert_temp(id, all.clone()));
    all
}

/// The options of the tool.
pub fn options(app: &mut App, ui: &mut Ui) {
    let colors = [app.prefs.fg, app.prefs.bg];
    let (r, b) = ui.allocate_exact_size(vec2(110.0, 20.0), Sense::click());
    paint_ramp(ui.painter(), r, &app.prefs.gradient.ramp, colors, app.prefs.gradient.reverse);
    let edge = if b.hovered() || app.gradient.open { theme::ACCENT } else { theme::RAISED };
    ui.painter().rect_stroke(r, 3.0, Stroke::new(1.5, edge), egui::StrokeKind::Outside);
    if b.on_hover_text("Change the colours, or choose another gradient").clicked() {
        app.gradient.open = !app.gradient.open;
    }
    ui.add_space(6.0);
    let pictures = icons(ui.ctx());
    ui.spacing_mut().item_spacing.x = 4.0;
    for (style, picture) in Style::ALL.into_iter().zip(pictures.iter()) {
        let (r, b) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
        ui.painter().image(picture.id(), r.shrink(2.0), theme::uv(), Color32::WHITE);
        let on = app.prefs.gradient.style == style;
        let line = match on {
            true => Stroke::new(2.0, theme::ACCENT),
            false => Stroke::new(1.0, if b.hovered() { theme::TEXT } else { theme::RAISED }),
        };
        ui.painter().rect_stroke(r.shrink(1.0), 3.0, line, egui::StrokeKind::Middle);
        if b.on_hover_text(style.label()).clicked() {
            app.prefs.gradient.style = style;
        }
    }
    ui.spacing_mut().item_spacing.x = 8.0;
    ui.add_space(6.0);
    let g = &mut app.prefs.gradient;
    ui.checkbox(&mut g.reverse, "Reverse");
    panels::bar_slider(ui, "Opacity", &mut g.opacity, 0.01..=1.0, false, "%");
    ui.checkbox(&mut g.inside, "Only this area")
        .on_hover_text("Stays inside the lines around the place where you begin, as the fill tool would");
    panels::mode_menu(app, ui);
    guides::drawing_options(app, ui);
    let key = Cmd::Cancel.key_or_name(ui.ctx());
    ui.weak(match &app.gradient.last {
        Some(_) => format!("Drag its ends, or change anything here. {key} when it is done."),
        None => in_words("Drag from one end to the other. Shift: steps of 15°. The right button fades out."),
    });
}

fn presets(app: &mut App, ui: &mut Ui) {
    let colors = [app.prefs.fg, app.prefs.bg];
    let own = app.prefs.gradient.saved.clone();
    let count = own.len();
    let all = own.into_iter().chain(Ramp::presets().into_iter().map(|(n, r)| (n.to_owned(), r)));
    let (mut chosen, mut gone) = (None, None);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = Vec2::splat(5.0);
        for (i, (name, ramp)) in all.enumerate() {
            let (r, b) = ui.allocate_exact_size(vec2(44.0, 22.0), Sense::click());
            paint_ramp(ui.painter(), r, &ramp, colors, false);
            let on = ramp == app.prefs.gradient.ramp;
            let line =
                Stroke::new(if on { 2.0 } else { 1.0 }, if on || b.hovered() { theme::ACCENT } else { theme::RAISED });
            ui.painter().rect_stroke(r, 2.0, line, egui::StrokeKind::Outside);
            let b = b.on_hover_text(name);
            if b.clicked() {
                chosen = Some(ramp);
            }
            if i < count {
                b.context_menu(|ui| {
                    if ui.button("Remove").clicked() {
                        gone = Some(i);
                        ui.close();
                    }
                });
            }
        }
    });
    if let Some(ramp) = chosen {
        (app.prefs.gradient.ramp, app.gradient.stop) = (ramp, 0);
    }
    if let Some(i) = gone {
        app.prefs.gradient.saved.remove(i);
    }
    ui.add_space(2.0);
    ui.horizontal(|ui| {
        let field = egui::TextEdit::singleline(&mut app.gradient.name).hint_text("Name").desired_width(180.0);
        ui.add(field);
        if ui.button("Save this one").clicked() {
            let name = app.gradient.name.trim();
            let name = if name.is_empty() { "My gradient" } else { name }.to_owned();
            let ramp = app.prefs.gradient.ramp.clone();
            app.prefs.gradient.saved.push((name, ramp));
            app.gradient.name.clear();
        }
    });
}

/// How far below the strip a stop comes off.
const OFF: f32 = 26.0;

/// The ramp with its stops, and the middles between them.
fn strip(app: &mut App, ui: &mut Ui) {
    let colors = [app.prefs.fg, app.prefs.bg];
    let (all, r) = ui.allocate_exact_size(vec2(ui.available_width(), 48.0), Sense::click_and_drag());
    let bar = Rect::from_min_max(all.min + vec2(8.0, 10.0), pos2(all.right() - 8.0, all.top() + 32.0));
    let (ramp, state) = (&mut app.prefs.gradient.ramp, &mut app.gradient);
    let id = ui.scope_id().with("middle");
    let x = |t: f32| bar.left() + t * bar.width();
    let t = |p: Pos2| ((p.x - bar.left()) / bar.width()).clamp(0.0, 1.0);
    let middle = |r: &Ramp, i: usize| r.stops[i].at + (r.stops[i + 1].at - r.stops[i].at) * r.stops[i].mid;
    let pos = r.interact_pointer_pos();
    if let (true, Some(p)) = (ui.input(|i| i.pointer.primary_pressed()) && r.is_pointer_button_down_on(), pos) {
        state.gone = false;
        let far = |at: f32| (x(at) - p.x).abs();
        // The middles are above the strip.
        let above = p.y < bar.top() + 2.0;
        let n = ramp.stops.len();
        let mid = (0..n - 1).filter(|_| above).find(|i| far(middle(ramp, *i)) < 7.0);
        ui.data_mut(|d| d.insert_temp::<Option<usize>>(id, mid));
        if mid.is_none() {
            let near = (0..n).min_by(|a, b| far(ramp.stops[*a].at).total_cmp(&far(ramp.stops[*b].at)));
            let near = near.filter(|i| far(ramp.stops[*i].at) < 7.0);
            state.stop = near.unwrap_or_else(|| ramp.insert(t(p), colors[0], colors[1]));
        }
    } else if let (true, Some(p)) = (r.dragged_by(egui::PointerButton::Primary) && !state.gone, pos) {
        match ui.data(|d| d.get_temp::<Option<usize>>(id)).flatten() {
            Some(i) if i + 1 < ramp.stops.len() => {
                let (a, b) = (ramp.stops[i].at, ramp.stops[i + 1].at);
                ramp.stops[i].mid = ((t(p) - a) / (b - a).max(1e-3)).clamp(0.05, 0.95);
            }
            _ if p.y > all.bottom() + OFF && ramp.stops.len() > 1 => {
                ramp.stops.remove(state.stop.min(ramp.stops.len() - 1));
                (state.stop, state.gone) = (0, true);
            }
            _ => ramp.place(state.stop.min(ramp.stops.len() - 1), t(p)),
        }
    }
    state.stop = state.stop.min(ramp.stops.len() - 1);
    paint_ramp(ui.painter(), bar, ramp, colors, false);
    let p = ui.painter();
    p.rect_stroke(bar, 2.0, Stroke::new(1.0, theme::RAISED), egui::StrokeKind::Outside);
    for i in 0..ramp.stops.len() - 1 {
        if ramp.stops[i + 1].at - ramp.stops[i].at < 0.04 {
            continue;
        }
        let c = pos2(x(middle(ramp, i)), bar.top() - 5.0);
        let points = [vec2(0.0, -4.0), vec2(4.0, 0.0), vec2(0.0, 4.0), vec2(-4.0, 0.0)].map(|d| c + d).to_vec();
        p.add(Shape::convex_polygon(points, theme::DIM, Stroke::NONE));
    }
    for (i, s) in ramp.stops.iter().enumerate() {
        let held = i == state.stop;
        let line = if held { Stroke::new(2.0, theme::ACCENT) } else { Stroke::new(1.0, theme::TEXT) };
        let points = [vec2(0.0, 0.0), vec2(6.0, 6.0), vec2(6.0, 14.0), vec2(-6.0, 14.0), vec2(-6.0, 6.0)];
        let c = match s.color {
            Hue::Own(c) => c,
            Hue::Front => colors[0],
            Hue::Back => colors[1],
        };
        let at = pos2(x(s.at), bar.bottom() + 1.0);
        p.add(Shape::convex_polygon(points.map(|d| at + d).to_vec(), rgb(c), line));
    }
    r.on_hover_text("Click to add a colour, drag to move it, and pull it down to take it away");
}

/// The chosen stop in detail.
fn stop(app: &mut App, ui: &mut Ui) {
    let colors = [app.prefs.fg, app.prefs.bg];
    let i = app.gradient.stop.min(app.prefs.gradient.ramp.stops.len() - 1);
    let s = app.prefs.gradient.ramp.stops[i];
    let mut new = s;
    let now = match s.color {
        Hue::Front => colors[0],
        Hue::Back => colors[1],
        Hue::Own(c) => c,
    };
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Colour").color(theme::DIM));
        if ui.selectable_label(s.color == Hue::Front, "Foreground").clicked() {
            new.color = Hue::Front;
        }
        if ui.selectable_label(s.color == Hue::Back, "Background").clicked() {
            new.color = Hue::Back;
        }
        if ui.selectable_label(matches!(s.color, Hue::Own(_)), "Its own").clicked() {
            new.color = Hue::Own(now);
        }
        let only = app.prefs.gradient.ramp.stops.len() == 1;
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.add_enabled_ui(!only, |ui| {
                if theme::icon_button(ui, Icon::Trash, 20.0, false, "Take this colour away").clicked() {
                    app.prefs.gradient.ramp.stops.remove(i);
                    app.gradient.stop = i.saturating_sub(1);
                }
            });
        });
    });
    if app.prefs.gradient.ramp.stops.get(i) != Some(&s) {
        return;
    }
    if let Hue::Own(c) = s.color {
        app.gradient.hsv = rgb_to_hsv_near(c, app.gradient.hsv);
        ui.scope(|ui| {
            // Square ones are as wide as they are high.
            ui.set_max_height(330.0);
            if picker::show(&mut app.prefs.picker, &mut app.gradient.hsv, ui) {
                new.color = Hue::Own(hsv_to_rgb(app.gradient.hsv));
            }
        });
    }
    ui.horizontal(|ui| {
        ui.spacing_mut().slider_width = 80.0;
        panels::bar_slider(ui, "Opacity", &mut new.opacity, 0.0..=1.0, false, "%");
        ui.label(egui::RichText::new("Place").color(theme::DIM));
        let mut at = new.at * 100.0;
        if ui.add(egui::DragValue::new(&mut at).range(0.0..=100.0).speed(0.3).suffix(" %").max_decimals(1)).changed() {
            new.at = at / 100.0;
        }
    });
    if new != s {
        let ramp = &mut app.prefs.gradient.ramp;
        ramp.stops[i] = Stop { at: s.at, ..new };
        ramp.place(i, new.at);
    }
}

//! The lasso fill: everything that the pen goes around is filled while it
//! moves. The colour can vary over the area, in the way that a texture says.

use crate::app::{App, Target, Tool};
use crate::canvas::Gesture;
use crate::keys::in_words;
use crate::repeat::{Action, Spot, Work};
use crate::{panels, theme};
use anima_core::between::{Across, Ends, Seen};
use anima_core::brush::{steadied, InputSample, Pattern};
use anima_core::color::rgb_to_hsv;
use anima_core::varied::{Texture, Variation, Varied};
use anima_core::{IRect, Image, Mask, StrokeMode, StrokeParams};
use egui::{Color32, Sense, Stroke, TextureHandle, Ui, Vec2};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

type Point = (f32, f32);

#[derive(Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LassoPrefs {
    pub how: Variation,
    /// The name of a pattern in the library, for the texture that has one.
    pub pattern: String,
    /// The texture is another one for each area and each drawing. Otherwise it
    /// stays where it is on the canvas.
    pub moves: bool,
    pub opacity: f32,
    pub smoothing: f32,
    pub hard: bool,
}

impl Default for LassoPrefs {
    fn default() -> Self {
        LassoPrefs {
            how: Variation::default(),
            pattern: String::new(),
            moves: true,
            opacity: 1.0,
            smoothing: 0.3,
            hard: false,
        }
    }
}

impl LassoPrefs {
    /// The opacity. Hard edges have none that is see-through.
    fn covers(&self) -> f32 {
        if self.hard {
            1.0
        } else {
            self.opacity
        }
    }
}

/// An area while the pen goes around it. All places are on the layer.
pub struct Sweep {
    pub target: Target,
    /// The drawing with the area on it.
    pub image: Arc<Image>,
    pen: Vec<InputSample>,
    erase: bool,
    colors: Arc<Varied>,
    /// What there was before, if the colours come from there.
    seen: Option<Seen>,
    params: StrokeParams,
    opacity: f32,
    /// For how many places of the pen `image` is.
    drawn: usize,
}

impl Sweep {
    pub fn go_on(&mut self, to: InputSample) {
        if self.pen.last().is_none_or(|l| (l.x - to.x).hypot(l.y - to.y) > 0.7) {
            self.pen.push(to);
        }
    }

    fn outline(&self, smoothing: f32) -> Vec<Point> {
        steadied(&self.pen, smoothing).iter().map(|s| (s.x, s.y)).collect()
    }
}

/// The size of the spots where a blend looks for its two colours.
const SPOT: f32 = 4.0;

/// From the colour where an outline begins to the one where it ends.
fn across(seen: &Seen, outline: &[Point]) -> Option<Across> {
    let (from, to) = (*outline.first()?, *outline.last()?);
    Some(Across { from, to, ends: Ends(seen.at(from, SPOT), seen.at(to, SPOT)) })
}

/// Every drawing gets a texture of its own.
fn on_drawing(seed: u64, frame: u32) -> u64 {
    seed ^ (frame as u64 + 1) << 32
}

impl App {
    fn lasso_pattern(&self) -> Option<Arc<Pattern>> {
        let l = &self.prefs.lasso;
        if l.how.texture != Texture::Pattern {
            return None;
        }
        let all = self.library.patterns();
        all.iter().find(|p| p.name == l.pattern).or(all.first()).cloned()
    }

    /// Colour layers have even colours, and what is erased has none.
    fn lasso_variation(&self, mode: StrokeMode) -> Variation {
        let plain = mode == StrokeMode::Erase || self.layer().coloring.is_some();
        let how = &self.prefs.lasso.how;
        Variation { texture: if plain { Texture::Plain } else { how.texture }, ..how.clone() }
    }

    /// Fills an area on any drawing.
    pub fn lasso_work(&self, points: &[Point], erase: bool, seed: u64) -> Work {
        let params = self.stroke_params(Tool::LassoFill, erase, seed);
        let mask = Mask::enclosed(self.project.sheet(), points);
        let (how, pattern) = (self.lasso_variation(params.mode), self.lasso_pattern());
        let (moves, opacity) = (self.prefs.lasso.moves, self.prefs.lasso.covers());
        let (sight, outline) = (self.sight(params.mode), points.to_vec());
        Box::new(move |at: Spot, i| {
            let seed = if moves { on_drawing(seed, at.1) } else { 0 };
            let colors = Varied::new(&how, &params, seed, pattern.clone());
            Some(match &sight {
                Some(s) => colors.paint_across(i, &mask, opacity, &params, &across(&s.on(at, i), &outline)?),
                None => colors.paint(i, &mask, opacity, &params),
            })
        })
    }

    pub fn begin_sweep(&mut self, from: InputSample, erase: bool) -> Option<Sweep> {
        let target = self.paint_target(erase)?;
        let seed = self.canvas.next_seed();
        let params = self.stroke_params(Tool::LassoFill, erase, seed);
        let seed = if self.prefs.lasso.moves { on_drawing(seed, target.frame) } else { 0 };
        let colors = Varied::new(&self.lasso_variation(params.mode), &params, seed, self.lasso_pattern());
        Some(Sweep {
            seen: self.sight(params.mode).map(|s| s.on(target.spot(), &target.image)),
            image: target.image.clone(),
            target,
            pen: vec![from],
            erase,
            colors: Arc::new(colors),
            params,
            opacity: self.prefs.lasso.covers(),
            drawn: 0,
        })
    }

    /// Fills the area as far as the pen has come.
    pub fn redraw_sweep(&mut self) {
        let (sheet, smoothing) = (self.project.sheet(), self.prefs.lasso.smoothing);
        let Gesture::Sweep(s) = &mut self.canvas.gesture else { return };
        let gone = fill(s, sheet, smoothing);
        self.canvas.retire(gone);
    }

    /// The pen is lifted.
    pub fn end_sweep(&mut self, mut s: Sweep) {
        let (sheet, smoothing) = (self.project.sheet(), self.prefs.lasso.smoothing);
        // Its last steps may not be drawn yet.
        let gone = fill(&mut s, sheet, smoothing);
        self.canvas.retire(gone);
        if Arc::ptr_eq(&s.image, &s.target.image) {
            return;
        }
        if s.seen.is_some() && s.image.same_pixels(&s.target.image) {
            self.canvas.retire_image(&s.image, &s.target.image);
            return self.nothing_to_blend();
        }
        if !s.erase {
            self.remember_color();
        }
        self.commit_drawing("Lasso fill", &s.target, (*s.image).clone());
        self.last_action = Some(Arc::new(Action::Lasso { points: s.outline(smoothing), erase: s.erase }));
    }
}

/// Draws the area again if the pen has moved. Returns the tiles that are not
/// shown any more.
fn fill(s: &mut Sweep, sheet: IRect, smoothing: f32) -> Vec<u64> {
    if s.drawn == s.pen.len() {
        return Vec::new();
    }
    s.drawn = s.pen.len();
    let outline = s.outline(smoothing);
    let mask = Mask::enclosed(sheet, &outline);
    let base = &s.target.image;
    let new = match s.seen.as_ref().map(|seen| across(seen, &outline)) {
        // A click fills nothing.
        _ if mask.is_empty() => base.clone(),
        Some(Some(a)) => Arc::new(s.colors.paint_across(base, &mask, s.opacity, &s.params, &a)),
        _ => Arc::new(s.colors.paint(base, &mask, s.opacity, &s.params)),
    };
    let old = std::mem::replace(&mut s.image, new);
    // Those in the middle of the area go on as they are.
    let kept = |key, id| [&s.image, &s.target.image].iter().any(|i| i.tile(key).is_some_and(|t| t.id() == id));
    old.tiles().filter(|(key, t)| !kept(*key, t.id())).map(|(_, t)| t.id()).collect()
}

/// Little pictures of the textures.
fn pictures(ctx: &egui::Context) -> Arc<Vec<TextureHandle>> {
    let id = egui::Id::unique("lasso-textures");
    if let Some(known) = ctx.data(|d| d.get_temp::<Arc<Vec<TextureHandle>>>(id)) {
        return known;
    }
    const N: u32 = 44;
    let area = IRect::from_size(N, N);
    let picture = |texture: Texture| {
        let size = match texture {
            Texture::Grain => 150.0,
            Texture::Strokes => 34.0,
            Texture::Pattern => 11.0,
            _ => 30.0,
        };
        let more = Variation { texture, hue: 0.22, saturation: 0.3, brightness: 0.35, size, ..Default::default() };
        // Squares stand for all patterns.
        let squares = Pattern { id: String::new(), name: String::new(), w: 2, h: 2, data: vec![255, 0, 0, 255] };
        let p = StrokeParams::new([0.85, 0.5, 0.25], area);
        let px = Varied::new(&more, &p, 4, Some(Arc::new(squares))).swatch(area);
        let px = px.into_iter().map(|p| Color32::from_rgb(p[0], p[1], p[2])).collect();
        let image = egui::ColorImage::new([N as usize; 2], px);
        ctx.load_texture(texture.label(), image, egui::TextureOptions::LINEAR)
    };
    let all = Arc::new(Texture::ALL.map(picture).to_vec());
    ctx.data_mut(|d| d.insert_temp(id, all.clone()));
    all
}

fn explained(t: Texture) -> &'static str {
    match t {
        Texture::Plain => "Plain: just the colour",
        Texture::Even => "Even: each area has one colour, a little different from the last one",
        Texture::Clouds => "Clouds: soft patches",
        Texture::Wash => "Wash: pools with edges, like watercolour",
        Texture::Strokes => "Strokes: dabs of a flat brush",
        Texture::Streaks => "Streaks: long fine lines, like a dry brush",
        Texture::Facets => "Facets: shards with straight edges",
        Texture::Grain => "Grain: fine speckles",
        Texture::Pattern => "Pattern: one from your brushes, also from imported ones",
    }
}

/// The options of the tool.
pub fn options(app: &mut App, ui: &mut Ui) {
    if app.layer().coloring.is_none() {
        let pictures = pictures(ui.ctx());
        ui.spacing_mut().item_spacing.x = 4.0;
        for (texture, picture) in Texture::ALL.into_iter().zip(pictures.iter()) {
            let (r, b) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::click());
            ui.painter().image(picture.id(), r.shrink(2.0), theme::uv(), Color32::WHITE);
            let line = match app.prefs.lasso.how.texture == texture {
                true => Stroke::new(2.0, theme::ACCENT),
                false => Stroke::new(1.0, if b.hovered() { theme::TEXT } else { theme::RAISED }),
            };
            ui.painter().rect_stroke(r.shrink(1.0), 3.0, line, egui::StrokeKind::Middle);
            if b.on_hover_text(explained(texture)).clicked() {
                app.prefs.lasso.how.texture = texture;
            }
        }
        ui.spacing_mut().item_spacing.x = 8.0;
        ui.add_space(6.0);
        let texture = app.prefs.lasso.how.texture;
        if texture.has_size() {
            panels::bar_slider(ui, "Size", &mut app.prefs.lasso.how.size, 10.0..=2000.0, true, " px");
        }
        if texture != Texture::Plain {
            let config =
                egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
            let button = egui::containers::menu::MenuButton::new("Colour jitter").config(config);
            button.ui(ui, |ui| jitter(app, ui));
            ui.add_space(6.0);
        }
    }
    let l = &mut app.prefs.lasso;
    if !l.hard {
        panels::bar_slider(ui, "Opacity", &mut l.opacity, 0.01..=1.0, false, "%");
    }
    panels::bar_slider(ui, "Smoothing", &mut l.smoothing, 0.0..=1.0, false, "%");
    ui.checkbox(&mut l.hard, "Hard edges").on_hover_text("As with the pencil: pixels change completely or not at all");
    panels::mode_menu(app, ui);
    // Only as a whole.
    if ui.available_width() > 290.0 {
        ui.weak(in_words("Draw around an area. The right button cuts it out."));
    }
}

/// How much the colour changes, and where.
fn jitter(app: &mut App, ui: &mut Ui) {
    let texture = app.prefs.lasso.how.texture;
    let patterns = if texture == Texture::Pattern { app.library.patterns() } else { Vec::new() };
    let now = app.lasso_pattern().map(|p| p.name.clone()).unwrap_or_default();
    let l = &mut app.prefs.lasso;
    let percent = |ui: &mut Ui, label: &str, v: &mut f32| {
        ui.label(label);
        let mut shown = *v * 100.0;
        if ui.add(egui::Slider::new(&mut shown, 0.0..=100.0).suffix("%").max_decimals(0)).changed() {
            *v = shown / 100.0;
        }
        ui.end_row();
    };
    egui::Grid::new("jitter").num_columns(2).spacing([8.0, 5.0]).show(ui, |ui| {
        ui.spacing_mut().slider_width = 110.0;
        percent(ui, "Hue", &mut l.how.hue);
        percent(ui, "Saturation", &mut l.how.saturation);
        percent(ui, "Brightness", &mut l.how.brightness);
        percent(ui, "Background colour", &mut l.how.background);
        if texture == Texture::Pattern {
            ui.label("Pattern");
            egui::ComboBox::from_id_salt("lasso pattern").width(150.0).selected_text(&now).truncate().show_ui(
                ui,
                |ui| {
                    for p in &patterns {
                        if ui.selectable_label(p.name == now, &p.name).clicked() {
                            l.pattern = p.name.clone();
                        }
                    }
                },
            );
            ui.end_row();
        }
        if texture.has_direction() {
            ui.label("Direction");
            ui.horizontal(|ui| {
                ui.add(egui::DragValue::new(&mut l.how.angle).range(-180.0..=180.0).suffix("°").max_decimals(0));
                ui.checkbox(&mut l.how.turned, "Any").on_hover_text("Each area has a direction of its own");
            });
            ui.end_row();
        }
    });
    ui.checkbox(&mut l.moves, "New for each area and drawing").on_hover_text(
        "On: the texture lives from drawing to drawing.\nOff: it stays in place on the canvas, and areas next to each other fit together",
    );
    if rgb_to_hsv(app.prefs.fg)[1] == 0.0 {
        ui.weak("Your colour is a grey: it has no hue or saturation to change.");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::Prepare;

    fn sweep(texture: Texture, image: &Arc<Image>, sheet: IRect) -> Sweep {
        let params = StrokeParams::new([0.8, 0.3, 0.2], sheet);
        let how = Variation { texture, ..Default::default() };
        Sweep {
            target: Target { layer: 0, frame: 0, prepare: Prepare::Nothing, image: image.clone() },
            image: image.clone(),
            pen: Vec::new(),
            erase: false,
            colors: Arc::new(Varied::new(&how, &params, 1, None)),
            seen: None,
            params,
            opacity: 1.0,
            drawn: 0,
        }
    }

    #[test]
    fn it_fills_while_the_pen_moves() {
        let sheet = IRect::from_size(900, 900);
        let blank = Arc::new(Image::new());
        let mut s = sweep(Texture::Strokes, &blank, sheet);
        let mut gone = Vec::new();
        for i in 0..=90 {
            let (sin, cos) = (i as f32 / 90.0 * std::f32::consts::TAU).sin_cos();
            s.go_on(InputSample { x: 450.0 + 400.0 * cos, y: 450.0 + 400.0 * sin, ..Default::default() });
            gone.extend(fill(&mut s, sheet, 0.3));
            if i == 1 {
                assert!(Arc::ptr_eq(&s.image, &blank), "a click or a line has no area");
            }
            if i == 45 {
                assert_eq!((s.image.get(450, 600)[3], s.image.get(450, 300)[3]), (255, 0), "half of it is there");
            }
        }
        assert_eq!(s.image.get(450, 300)[3], 255);
        // What is still shown was not given up.
        assert!(!gone.is_empty());
        assert!(s.image.tiles().all(|(_, t)| !gone.contains(&t.id())));
        // Holding still changes nothing.
        let now = s.image.clone();
        assert!(fill(&mut s, sheet, 0.3).is_empty() && Arc::ptr_eq(&now, &s.image));
        // Done in one go it is the same.
        let whole = Mask::enclosed(sheet, &s.outline(0.3));
        assert!(s.colors.paint(&blank, &whole, 1.0, &s.params).same_pixels(&s.image));
    }

    #[test]
    fn each_drawing_has_its_own_texture() {
        let all: std::collections::HashSet<u64> = (0..500).map(|frame| on_drawing(7, frame)).collect();
        assert_eq!(all.len(), 500);
    }
    #[test]
    fn it_blends_from_where_it_began_to_where_the_pen_is() {
        let sheet = IRect::from_size(400, 400);
        let bar = |i: &Image, r: IRect, c: [f32; 3]| {
            anima_core::paint::through(i, &Mask::full(r), &StrokeParams::new(c, sheet))
        };
        let base = bar(&Image::new(), IRect::new(0, 0, 60, 400), [1.0, 0.0, 0.0]);
        let base = Arc::new(bar(&base, IRect::new(340, 0, 400, 400), [0.0, 0.0, 1.0]));
        let mut s = sweep(Texture::Plain, &base, sheet);
        s.seen = Some(Seen::drawing(&base));
        // Up and over to the other side.
        for (x, y) in [(30.0, 380.0), (30.0, 20.0), (200.0, 20.0), (370.0, 20.0), (370.0, 200.0), (370.0, 380.0)] {
            s.go_on(InputSample { x, y, ..Default::default() });
            fill(&mut s, sheet, 0.0);
        }
        assert_eq!((s.image.get(31, 370), s.image.get(368, 300)), ([254, 0, 1, 255], [1, 0, 254, 255]));
        let middle = s.image.get(200, 200);
        assert!((126..=129).contains(&middle[0]) && (126..=129).contains(&middle[2]) && middle[3] == 255, "{middle:?}");
        // Done later it is the same.
        let outline = s.outline(0.0);
        let a = across(&Seen::drawing(&base), &outline).unwrap();
        let again = s.colors.paint_across(&base, &Mask::enclosed(sheet, &outline), 1.0, &s.params, &a);
        assert!(again.same_pixels(&s.image));
    }
}

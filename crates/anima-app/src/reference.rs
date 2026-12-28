//! Pictures to look at while painting: a panel in the dock that shows one at a
//! time, from which colours can be picked. They are not part of the project.

use crate::app::{App, Clip};
use crate::files::{Pick, PickKind};
use crate::nodes::dropper;
use crate::theme;
use anima_core::export::read_picture;
use egui::{
    pos2, vec2, Color32, ColorImage, CursorIcon, Id, PointerButton, Pos2, Rect, Sense, TextureHandle, Ui, Vec2,
};
use std::path::PathBuf;
use std::sync::Arc;

/// Larger pictures are made smaller, as graphics cards have limits.
const LARGEST: usize = 4096;

struct Picture {
    /// None if it was pasted.
    path: Option<PathBuf>,
    image: Arc<ColorImage>,
    texture: Option<TextureHandle>,
    view: View,
}

/// Which part of it is seen.
#[derive(Clone, Copy, PartialEq, Debug)]
struct View {
    /// 1 shows all of it.
    zoom: f32,
    /// What is in the middle, from 0 to 1.
    middle: Vec2,
}

impl View {
    const WHOLE: View = View { zoom: 1.0, middle: Vec2::splat(0.5) };

    /// How large all of the picture is on screen.
    fn size(&self, picture: Vec2, room: Vec2) -> Vec2 {
        picture * (room / picture).min_elem() * self.zoom
    }

    fn place(&self, picture: Vec2, room: Rect) -> Rect {
        let size = self.size(picture, room.size());
        Rect::from_min_size(room.center() - self.middle * size, size)
    }

    /// There is no use in looking past the edges.
    fn kept(mut self, picture: Vec2, room: Vec2) -> View {
        self.zoom = self.zoom.clamp(1.0, 60.0);
        let half = room / self.size(picture, room) * 0.5;
        let keep = |v: f32, half: f32| if half >= 0.5 { 0.5 } else { v.clamp(half, 1.0 - half) };
        self.middle = vec2(keep(self.middle.x, half.x), keep(self.middle.y, half.y));
        self
    }

    fn moved(mut self, by: Vec2, picture: Vec2, room: Rect) -> View {
        self.middle -= by / self.size(picture, room.size());
        self.kept(picture, room.size())
    }

    /// Closer by a factor. What is at the point stays there.
    fn closer(mut self, by: f32, at: Pos2, picture: Vec2, room: Rect) -> View {
        let off = at - room.center();
        let before = off / self.size(picture, room.size());
        self.zoom = (self.zoom * by).clamp(1.0, 60.0);
        self.middle += before - off / self.size(picture, room.size());
        self.kept(picture, room.size())
    }
}

#[derive(Default)]
pub struct References {
    list: Vec<Picture>,
    shown: usize,
    /// The ones from last time were asked for.
    asked: bool,
    /// The colour from before the pointer went down.
    from: Option<[f32; 3]>,
    /// Where the panel is, for what gets dropped on it.
    pub rect: Option<Rect>,
}

impl References {
    pub fn is_empty(&self) -> bool {
        self.list.is_empty()
    }
}

impl App {
    pub fn pick_reference(&mut self) {
        self.pick(Pick {
            title: "Open pictures to look at".into(),
            kind: PickKind::OpenMany,
            filters: vec![("Pictures", crate::files::PICTURES.to_vec())],
            then: Box::new(|app, paths| app.open_references(paths, true)),
        });
    }

    /// Reads them in the background. Those that cannot be read are only worth
    /// a message if they were asked for just now.
    pub fn open_references(&mut self, paths: Vec<PathBuf>, new: bool) {
        self.references.asked = true;
        self.files.background(move || {
            let read = |p: PathBuf| {
                let pic = read_picture(&p, LARGEST as u32).map(|(w, h, px)| {
                    let px = px.iter().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect();
                    ColorImage::new([w, h], px)
                });
                (p, pic)
            };
            let all: Vec<_> = paths.into_iter().map(read).collect();
            Box::new(move |app: &mut App| {
                for (path, pic) in all {
                    match pic {
                        Ok(image) => app.add_reference(Some(path), image, new),
                        Err(e) if new => app.error(format!("Could not open {e}")),
                        Err(_) => {}
                    }
                }
                app.note_references();
            })
        });
    }

    fn add_reference(&mut self, path: Option<PathBuf>, image: ColorImage, show: bool) {
        let r = &mut self.references;
        // The same one again is only shown.
        let known = r.list.iter().position(|p| p.path.is_some() && p.path == path);
        let at = known.unwrap_or_else(|| {
            r.list.push(Picture { path, image: Arc::new(image), texture: None, view: View::WHOLE });
            r.list.len() - 1
        });
        if show {
            r.shown = at;
        }
    }

    /// Remembers which ones there are.
    fn note_references(&mut self) {
        self.prefs.dock.pictures = self.references.list.iter().filter_map(|p| p.path.clone()).collect();
    }

    /// What is on the clipboard becomes one of them.
    pub fn paste_reference(&mut self) {
        let image = match &self.clip {
            Some(Clip::Pixels(i)) => i.clone(),
            Some(Clip::Drawings(rows)) => match rows.iter().find_map(|r| r.list.first()) {
                Some(d) => d.image.clone(),
                None => return,
            },
            None => return self.toast("There is no picture to paste"),
        };
        let r = image.content_bounds();
        if r.is_empty() {
            return self.toast("There is no picture to paste");
        }
        let px = image.read_rect(r);
        let px = px.iter().map(|p| Color32::from_rgba_premultiplied(p[0], p[1], p[2], p[3])).collect();
        self.add_reference(None, ColorImage::new([r.width() as usize, r.height() as usize], px), true);
    }

    pub fn whole_reference(&mut self) {
        let r = &mut self.references;
        if let Some(p) = r.list.get_mut(r.shown) {
            p.view = View::WHOLE;
        }
    }

    pub fn remove_reference(&mut self) {
        let r = &mut self.references;
        if r.shown < r.list.len() {
            r.list.remove(r.shown);
            r.shown = r.shown.min(r.list.len().saturating_sub(1));
            self.note_references();
        }
    }
}

pub fn show(app: &mut App, ui: &mut Ui) {
    let room = ui.max_rect();
    app.references.rect = Some(room);
    if !app.references.asked && !app.prefs.dock.pictures.is_empty() {
        let paths = app.prefs.dock.pictures.clone();
        app.open_references(paths, false);
    }
    app.references.asked = true;
    if app.references.is_empty() {
        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 7)).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                if ui.button("Open picture…").clicked() {
                    app.pick_reference();
                }
                if ui.button("Paste").clicked() {
                    app.ask_to_paste(crate::drawings::PasteTo::Reference, ui.ctx());
                }
            });
            ui.add_space(4.0);
            ui.weak("A picture to look at while you paint. Click on it to pick its colours.");
        });
        return;
    }
    let shown = app.references.shown;
    let count = app.references.list.len();
    let Some(p) = app.references.list.get_mut(shown) else { return };
    let size = p.image.resolution();
    let whole = vec2(size[0] as f32, size[1] as f32);
    let image = p.image.clone();
    let texture = p.texture.get_or_insert_with(|| {
        // Pixels can be told apart from close by.
        let options = egui::TextureOptions { magnification: egui::TextureFilter::Nearest, ..Default::default() };
        ui.ctx().load_texture("reference", image.clone(), options.with_mipmap_mode(Some(egui::TextureFilter::Linear)))
    });
    let r = ui.interact(room, Id::unique("reference"), Sense::click_and_drag());
    let pointer = ui.input(|i| i.pointer.latest_pos());
    p.view = p.view.kept(whole, room.size());
    if r.dragged_by(PointerButton::Middle) || r.dragged_by(PointerButton::Secondary) {
        p.view = p.view.moved(r.drag_delta(), whole, room);
    }
    if let Some(at) = pointer.filter(|_| r.contains_pointer()) {
        for e in ui.input(|i| i.events.clone()) {
            // As on the canvas.
            match e {
                egui::Event::MouseWheel { unit, delta, modifiers, .. } => {
                    let fine = unit == egui::MouseWheelUnit::Point;
                    if fine && !modifiers.command {
                        p.view = p.view.moved(delta, whole, room);
                    } else {
                        let steps = if fine { delta.y / 60.0 } else { delta.y.clamp(-4.0, 4.0) };
                        p.view = p.view.closer(1.2f32.powf(steps), at, whole, room);
                    }
                }
                egui::Event::Zoom(f) => p.view = p.view.closer(f, at, whole, room),
                _ => {}
            }
        }
    }
    let place = p.view.place(whole, room);
    let painter = ui.painter_at(room);
    painter.rect_filled(room, 0.0, theme::SUNKEN);
    painter.image(texture.id(), place, theme::uv(), Color32::WHITE);

    let under = pointer.and_then(|at| {
        let on = (at - place.min) / place.size() * whole;
        let (x, y) = (on.x.floor(), on.y.floor());
        let inside = x >= 0.0 && y >= 0.0 && x < whole.x && y < whole.y && room.contains(at);
        let c = inside.then(|| image.pixels()[y as usize * size[0] + x as usize])?;
        let [r, g, b, a] = c.to_srgba_unmultiplied();
        (a > 0).then_some([r, g, b])
    });
    let old = app.prefs.fg;
    let down = r.is_pointer_button_down_on() && ui.input(|i| i.pointer.primary_down());
    if down {
        if let Some(c) = under {
            if dropper::waiting(ui.ctx()) {
                dropper::give(ui.ctx(), Some(c));
            } else {
                app.references.from.get_or_insert(old);
                app.set_color(c.map(|c| c as f32 / 255.0));
            }
        }
    } else {
        app.references.from = None;
    }
    if let (Some(at), Some(c)) = (pointer.filter(|_| r.contains_pointer() || down), under) {
        if !r.dragged_by(PointerButton::Middle) && !r.dragged_by(PointerButton::Secondary) {
            ui.ctx().set_cursor_icon(CursorIcon::Crosshair);
            // Above everything, as the panel is narrow.
            let top = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, Id::unique("reference ring")));
            theme::color_ring(&top, at, c, app.references.from.unwrap_or(old));
        }
    }
    r.context_menu(|ui| menu(app, ui));
    if count > 1 {
        // Which one of them.
        let bar = Rect::from_min_size(pos2(room.left() + 6.0, room.bottom() - 26.0), vec2(74.0, 20.0));
        let p = ui.painter_at(room);
        p.rect_filled(bar, 4.0, theme::PANEL);
        let text = format!("{} / {count}", shown + 1);
        p.text(bar.center(), egui::Align2::CENTER_CENTER, text, egui::FontId::proportional(11.0), theme::TEXT);
        for (icon, at, by) in [(theme::Icon::Prev, bar.left(), count - 1), (theme::Icon::Next, bar.right() - 20.0, 1)] {
            let at = Rect::from_min_size(pos2(at, bar.top()), vec2(20.0, 20.0));
            let b = ui.interact(at, Id::unique(("reference", by)), Sense::click());
            theme::paint_icon_button(ui, icon, at, &b, false);
            if b.clicked() {
                app.references.shown = (shown + by) % count;
            }
        }
    }
}

fn menu(app: &mut App, ui: &mut Ui) {
    if ui.button("Open pictures…").clicked() {
        ui.close();
        app.pick_reference();
    }
    if ui.button("Paste picture").clicked() {
        ui.close();
        app.ask_to_paste(crate::drawings::PasteTo::Reference, ui.ctx());
    }
    ui.separator();
    if ui.button("Show all of it").clicked() {
        ui.close();
        app.whole_reference();
    }
    if ui.button("Take it away").clicked() {
        ui.close();
        app.remove_reference();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_place_under_the_pointer_stays() {
        let room = Rect::from_min_size(pos2(100.0, 50.0), vec2(200.0, 100.0));
        let picture = vec2(400.0, 400.0);
        assert_eq!(View::WHOLE.place(picture, room), Rect::from_min_size(pos2(150.0, 50.0), vec2(100.0, 100.0)));
        let at = pos2(210.0, 90.0);
        let on = |v: View| (at - v.place(picture, room).min) / v.place(picture, room).size();
        let close = View::WHOLE.closer(6.0, at, picture, room);
        assert!((on(close) - on(View::WHOLE)).length() < 1e-4, "{close:?}");
        // Not past the edge, and back out it is all there again.
        let far = close.moved(vec2(5000.0, 0.0), picture, room);
        assert!((far.place(picture, room).left() - room.left()).abs() < 1e-3);
        assert_eq!(far.closer(0.01, at, picture, room), View::WHOLE);
    }
}

//! Paint mode: the shot's own layers on a large canvas, without a timeline.
//! The colours, the brushes and the layers are docked at the right edge. Each
//! of these panels opens and closes at its title, and all of them can be put
//! away, which leaves only a strip with their buttons.

use crate::app::{App, Mode, Tool};
use crate::commands::Cmd;
use crate::keys::Keymap;
use crate::theme::{self, Icon};
use crate::{panels, reference, timeline};
use anima_core::{Layer, Shot};
use egui::{pos2, vec2, Align2, CursorIcon, FontId, Id, Rect, Sense, Stroke, Ui, UiBuilder};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Panel {
    Colour,
    Reference,
    Brushes,
    Layers,
}

impl Panel {
    const ALL: [(Panel, &'static str, Icon); 4] = [
        (Panel::Colour, "Colour", Icon::Palette),
        (Panel::Reference, "Reference", Icon::Picture),
        (Panel::Brushes, "Brushes", Icon::Brush),
        (Panel::Layers, "Layers", Icon::Layers),
    ];
    /// Those that share the room below the colours.
    const SHARE: [Panel; 3] = [Panel::Reference, Panel::Brushes, Panel::Layers];
}

/// What of it is open.
#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DockPrefs {
    /// Off while all of it is put away.
    pub on: bool,
    pub colour: bool,
    pub reference: bool,
    pub brushes: bool,
    pub layers: bool,
    /// How much of the room below the colours each of the others gets, beyond
    /// the least it needs.
    share: [f32; 3],
    /// The pictures of the reference panel.
    pub pictures: Vec<PathBuf>,
}

impl Default for DockPrefs {
    fn default() -> Self {
        let share = [0.6, 0.35, 0.65];
        DockPrefs { on: true, colour: true, reference: false, brushes: true, layers: true, share, pictures: Vec::new() }
    }
}

impl DockPrefs {
    pub fn is_open(&self, p: Panel) -> bool {
        match p {
            Panel::Colour => self.colour,
            Panel::Reference => self.reference,
            Panel::Brushes => self.brushes,
            Panel::Layers => self.layers,
        }
    }

    /// How high the open ones are if they share this much.
    fn heights(&self, room: f32) -> [f32; 3] {
        let open = Panel::SHARE.map(|p| self.is_open(p));
        let n = open.iter().filter(|o| **o).count().max(1) as f32;
        let extra = room - n * LEAST;
        let all: f32 = (0..3).filter(|i| open[*i]).map(|i| self.share[i]).sum();
        std::array::from_fn(|i| match open[i] {
            false => 0.0,
            true if extra <= 0.0 => room / n,
            true if all <= 0.0 => LEAST + extra / n,
            true => LEAST + extra * self.share[i] / all,
        })
    }

    /// Moves the edge between two of them, which had these heights.
    fn drag(&mut self, above: usize, below: usize, high: [f32; 3], by: f32) {
        let by = by.clamp((LEAST - high[above]).min(0.0), (high[below] - LEAST).max(0.0));
        for (i, new) in [(above, high[above] + by), (below, high[below] - by)] {
            self.share[i] = (new - LEAST).max(0.0);
        }
        // The third one keeps what it has.
        let other = 3 - above - below;
        if high[other] > 0.0 {
            self.share[other] = (high[other] - LEAST).max(0.0);
        }
    }

    fn open(&mut self, p: Panel, on: bool) {
        *match p {
            Panel::Colour => &mut self.colour,
            Panel::Reference => &mut self.reference,
            Panel::Brushes => &mut self.brushes,
            Panel::Layers => &mut self.layers,
        } = on;
    }
}

#[derive(Default)]
pub struct Dock {
    /// Folders that are closed here. In the timeline they may well be closed
    /// all the time, as a background of many layers is only one thing there.
    folded: HashSet<u64>,
    /// How far the layers are scrolled.
    pub scroll: f32,
    /// What of the view does not count here, for when one goes back.
    before: Option<Before>,
}

struct Before {
    final_kept: bool,
    at_home: bool,
    look_through: bool,
}

impl App {
    /// The mode one is in.
    pub fn now(&self) -> Mode {
        match (self.film.on, self.painting) {
            (true, _) => Mode::Edit,
            (_, true) => Mode::Paint,
            _ => Mode::Animate,
        }
    }

    pub fn go(&mut self, to: Mode) {
        if to == self.now() {
            return;
        }
        let paint = to == Mode::Paint;
        if to != Mode::Edit && paint != self.painting {
            self.turn_to_painting(paint);
        }
        self.set_editing(to == Mode::Edit);
        Keymap::get(&self.files.ctx).set_mode(to);
    }

    fn turn_to_painting(&mut self, on: bool) {
        self.commit_float();
        self.stop();
        self.close_adjust();
        self.selecting.open = None;
        self.timeline.range = None;
        self.timeline.drag = None;
        self.record.armed = false;
        self.trace = None;
        self.lines = Default::default();
        // Whoever saw all of the paper sees all of it here as well, however
        // large it is.
        let whole = self.canvas.shows_all(self.paper(), self.files.ctx.pixels_per_point());
        let look_through = on && self.canvas.look_through;
        if look_through {
            self.canvas.switch_view();
        }
        self.canvas.fit |= whole;
        if !on {
            // Far from the frame there may be nothing to see.
            let (frame, at) = (self.project.canvas(), self.canvas.view.center);
            let near = frame.union(&self.pose().to_paper(frame, 1.0).map_rect(&frame));
            self.canvas.fit |= !near.contains(at.0 as i32, at.1 as i32);
        }
        self.painting = on;
        if on {
            let final_kept = std::mem::take(&mut self.preview.kept);
            let at_home = std::mem::take(&mut self.canvas.at_home);
            self.dock.before = Some(Before { final_kept, at_home, look_through });
            if !Mode::Paint.has(self.tool) {
                self.tool = Tool::Brush;
            }
        } else {
            if let Some(b) = self.dock.before.take() {
                (self.preview.kept, self.canvas.at_home) = (b.final_kept, b.at_home);
                if b.look_through && self.camera_in_use() {
                    self.canvas.fit = false;
                    self.canvas.look_through_again();
                }
            }
            if !Mode::Animate.has(self.tool) {
                self.tool = Tool::Brush;
            }
            // The layer may be out of sight there.
            if let Some(folder) = closed_around(self.shot(), self.cursor.layer) {
                self.only_layer(folder);
            }
        }
        self.timeline.reveal_layer = true;
    }

    /// There are no other drawings to be seen while painting.
    pub fn light_table_on(&self) -> bool {
        self.prefs.onion.on && !self.painting
    }

    /// Whether what is in a folder has rows of its own.
    pub fn is_folder_open(&self, l: &Layer) -> bool {
        if self.painting {
            !self.dock.folded.contains(&l.id)
        } else {
            l.open
        }
    }

    pub fn fold(&mut self, idx: usize) {
        if !self.painting {
            return self.tweak_layer(idx, |l| l.open = !l.open);
        }
        let id = self.shot().layers[idx].id;
        if !self.dock.folded.remove(&id) {
            self.dock.folded.insert(id);
        }
    }

    pub fn toggle_panel(&mut self, p: Panel) {
        let d = &mut self.prefs.dock;
        let open = !(d.on && d.is_open(p));
        d.open(p, open);
        d.on |= open;
    }
}

/// The outermost closed folder that a layer is in.
fn closed_around(s: &Shot, idx: usize) -> Option<usize> {
    std::iter::successors(s.parent(idx), |i| s.parent(*i)).filter(|i| !s.layers[*i].open).last()
}

/// How high the title of a panel is.
const TITLE: f32 = 26.0;
/// No open panel gets smaller than this.
const LEAST: f32 = 120.0;

pub fn show(app: &mut App, ui: &mut Ui) {
    if !app.prefs.dock.on {
        return strip(app, ui);
    }
    let frame = egui::Frame::NONE.fill(theme::PANEL);
    egui::Panel::right("dock").resizable(true).default_size(276.0).size_range(230.0..=460.0).frame(frame).show(
        ui,
        |ui| {
            let area = ui.available_rect_before_wrap();
            ui.allocate_rect(area, Sense::hover());
            let d = app.prefs.dock.clone();
            let titles = TITLE * Panel::ALL.len() as f32;
            let below = Panel::SHARE.iter().filter(|p| d.is_open(**p)).count() as f32;
            let mut y = area.top();
            title(app, ui, Panel::Colour, row(area, &mut y, TITLE));
            if d.colour {
                let room = (area.height() - titles - below * LEAST).max(LEAST);
                // As high as they turned out to be last time.
                let known = Id::unique("dock-colour");
                let high = ui.data(|d| d.get_temp::<f32>(known)).unwrap_or(room);
                let mut ui = ui.new_child(UiBuilder::new().max_rect(row(area, &mut y, high.min(room))));
                let shown = egui::ScrollArea::vertical().id_salt("colour").show(&mut ui, |ui| {
                    padded(ui, |ui| panels::color_picker(app, ui));
                });
                if shown.content_size.y != high {
                    ui.data_mut(|d| d.insert_temp(known, shown.content_size.y));
                    ui.ctx().request_repaint();
                }
            }
            let high = d.heights(area.bottom() - y - titles + TITLE);
            app.references.rect = None;
            let mut above: Option<usize> = None;
            for (i, panel) in Panel::SHARE.into_iter().enumerate() {
                let edge = Rect::from_min_size(pos2(area.left(), y - 3.0), vec2(area.width(), 6.0));
                title(app, ui, panel, row(area, &mut y, TITLE));
                if !d.is_open(panel) {
                    continue;
                }
                let at = row(area, &mut y, high[i]);
                let mut inner = ui.new_child(UiBuilder::new().max_rect(at));
                inner.set_clip_rect(at.intersect(ui.clip_rect()));
                match panel {
                    Panel::Reference => reference::show(app, &mut inner),
                    Panel::Brushes => padded(&mut inner, |ui| panels::brushes(app, ui)),
                    _ => timeline::layer_list(app, &mut inner),
                }
                if let Some(above) = above.replace(i) {
                    let r = ui.interact(edge, Id::unique(("dock-split", i)), Sense::drag());
                    if r.dragged() {
                        app.prefs.dock.drag(above, i, high, r.drag_delta().y);
                    }
                    if r.hovered() || r.dragged() {
                        ui.ctx().set_cursor_icon(CursorIcon::ResizeVertical);
                    }
                }
            }
        },
    );
}

/// Takes the next so many points from the top.
fn row(area: Rect, y: &mut f32, height: f32) -> Rect {
    let r = Rect::from_min_size(pos2(area.left(), *y), vec2(area.width(), height.max(0.0)));
    *y = r.bottom();
    r
}

fn padded(ui: &mut Ui, show: impl FnOnce(&mut Ui)) {
    egui::Frame::NONE.inner_margin(egui::Margin::symmetric(10, 7)).show(ui, show);
}

/// The name of a panel, which opens and closes it.
fn title(app: &mut App, ui: &mut Ui, panel: Panel, rect: Rect) {
    let (_, name, _) = Panel::ALL[panel as usize];
    let open = app.prefs.dock.is_open(panel);
    let r = ui.interact(rect, Id::unique(("dock", name)), Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(rect, 0.0, if r.hovered() { theme::HOVER } else { theme::RAISED });
    p.hline(rect.x_range(), rect.top(), Stroke::new(1.0, theme::LINE));
    p.hline(rect.x_range(), rect.bottom() - 0.5, Stroke::new(1.0, theme::LINE));
    let arrow = Rect::from_center_size(rect.left_center() + vec2(14.0, 0.0), vec2(9.0, 9.0));
    let arrow = r.clone().with_new_rect(arrow);
    egui::collapsing_header::paint_default_icon(ui, if open { 1.0 } else { 0.0 }, &arrow);
    let at = rect.left_center() + vec2(26.0, 0.0);
    p.text(at, Align2::LEFT_CENTER, name, FontId::proportional(12.0), theme::TEXT);
    let mut right = rect.right() - 5.0;
    let mut button = |ui: &mut Ui, icon: Icon, tip: &str| {
        let at = Rect::from_min_size(pos2(right - 20.0, rect.center().y - 10.0), vec2(20.0, 20.0));
        right = at.left() - 2.0;
        let b = ui.interact(at, Id::unique(("dock", name, icon as usize)), Sense::click());
        theme::paint_icon_button(ui, icon, at, &b, false);
        b.on_hover_text(tip).clicked()
    };
    if panel == Panel::Colour && button(ui, Icon::Away, &Cmd::Dock.explain("Put the panels away", ui.ctx())) {
        app.run(Cmd::Dock, ui.ctx());
    }
    if panel == Panel::Reference && open && !app.references.is_empty() {
        if button(ui, Icon::Trash, "Take this picture away") {
            app.remove_reference();
        }
        if button(ui, Icon::Fit, "Show all of it") {
            app.whole_reference();
        }
        if button(ui, Icon::Plus, "Open pictures") {
            app.pick_reference();
        }
    }
    // Whose layers these are.
    if panel == Panel::Layers && app.project.shots.len() > 1 {
        for (cmd, icon) in [(Cmd::NextShot, Icon::Next), (Cmd::PrevShot, Icon::Prev)] {
            if button(ui, icon, &cmd.tip(ui.ctx())) {
                app.run(cmd, ui.ctx());
            }
        }
        let p = ui.painter_at(rect.with_min_x(rect.left() + 75.0));
        let at = pos2(right - 2.0, rect.center().y);
        p.text(at, Align2::RIGHT_CENTER, &app.shot().name, FontId::proportional(11.0), theme::DIM);
    }
    if r.clicked() {
        app.prefs.dock.open(panel, !open);
    }
}

/// What is left when the panels are put away.
fn strip(app: &mut App, ui: &mut Ui) {
    let frame = egui::Frame::NONE.fill(theme::PANEL).inner_margin(egui::Margin::symmetric(4, 5));
    egui::Panel::right("dock-strip").resizable(false).exact_size(36.0).frame(frame).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 4.0;
        let tip = Cmd::Dock.explain("Bring the panels back", ui.ctx());
        if theme::icon_button(ui, Icon::Back, 28.0, false, &tip).clicked() {
            app.run(Cmd::Dock, ui.ctx());
        }
        for (panel, name, icon) in Panel::ALL {
            if theme::icon_button(ui, icon, 28.0, false, name).clicked() {
                app.prefs.dock.open(panel, true);
                app.prefs.dock.on = true;
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_modes_follow_each_other() {
        let round: Vec<_> = std::iter::successors(Some(Mode::Animate), |m| Some(m.next())).take(4).collect();
        assert_eq!(round, [Mode::Animate, Mode::Paint, Mode::Edit, Mode::Animate]);
        assert!(Tool::ALL.iter().all(|t| Mode::Edit.has(t.0)));
        assert!(!Mode::Paint.has(Tool::Motion) && Mode::Paint.has(Tool::Brush));
    }

    #[test]
    fn panels_share_the_room() {
        let mut d = DockPrefs::default();
        let sum = |d: &DockPrefs, room: f32| d.heights(room).iter().sum::<f32>();
        assert!((sum(&d, 600.0) - 600.0).abs() < 1e-3 && d.heights(600.0)[0] == 0.0);
        d.open(Panel::Reference, true);
        assert!((sum(&d, 600.0) - 600.0).abs() < 1e-3 && d.heights(600.0).iter().all(|h| *h >= LEAST));
        assert_eq!(d.heights(300.0), [100.0; 3]);
        let high = d.heights(600.0);
        d.drag(0, 1, high, 25.0);
        let now = d.heights(600.0);
        assert!((now[0] - high[0] - 25.0).abs() < 1e-2 && (now[2] - high[2]).abs() < 1e-2, "{high:?} {now:?}");
        // Never less than they need.
        d.drag(0, 1, now, 900.0);
        assert!((d.heights(600.0)[1] - LEAST).abs() < 1e-2);
    }

    #[test]
    fn a_layer_in_a_closed_folder_is_out_of_sight() {
        let mut s = Shot::new("s");
        s.layers = vec![
            Layer { depth: 2, ..Layer::new("paint") },
            Layer { depth: 1, open: false, ..Layer::folder("inner") },
            Layer { open: true, ..Layer::folder("outer") },
        ]
        .into_iter()
        .map(std::sync::Arc::new)
        .collect();
        assert_eq!(closed_around(&s, 0), Some(1));
        s.layer_mut(2).open = false;
        assert_eq!((closed_around(&s, 0), closed_around(&s, 1), closed_around(&s, 2)), (Some(2), Some(2), None));
        s.layer_mut(1).open = true;
        s.layer_mut(2).open = true;
        assert_eq!(closed_around(&s, 0), None);
    }
}

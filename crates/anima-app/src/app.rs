//! Application state, and what every command does to it.

use crate::canvas::Canvas;
use crate::commands::{self, Cmd};
use crate::dialogs::{After, Dialog};
use crate::files::{Files, Recovery};
use crate::library::Library;
use crate::player::Player;
use crate::prefs::Prefs;
use crate::theme::{self, Icon};
use crate::thumbs::Thumbs;
use crate::timeline::Timeline;
use crate::{canvas, dialogs, panels, timeline};
use anima_core::history::Cursor;
use anima_core::{Behavior, Brush, History, Image, Instance, Layer, Mask, Project, Shot, StrokeMode};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Tool {
    Brush,
    Eraser,
    Line,
    Fill,
    Picker,
    Rect,
    Lasso,
    Transform,
    Hand,
}

impl Tool {
    pub const ALL: [(Tool, Icon); 9] = [
        (Tool::Brush, Icon::Brush),
        (Tool::Eraser, Icon::Eraser),
        (Tool::Line, Icon::Line),
        (Tool::Fill, Icon::Fill),
        (Tool::Picker, Icon::Picker),
        (Tool::Rect, Icon::Rect),
        (Tool::Lasso, Icon::Lasso),
        (Tool::Transform, Icon::Move),
        (Tool::Hand, Icon::Hand),
    ];

    pub fn paints(self) -> bool {
        matches!(self, Tool::Brush | Tool::Eraser | Tool::Line)
    }
}

pub struct Selection {
    pub mask: Arc<Mask>,
    /// Edges between selected and unselected pixels, in canvas pixels.
    pub outline: Vec<[(i32, i32); 2]>,
}

#[derive(Clone)]
pub enum Clip {
    Pixels(Arc<Image>),
    Drawings(Vec<Instance>),
}

/// What has to happen before a drawing can be changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Prepare {
    Nothing,
    NewDrawing,
    SplitHold,
}

/// The drawing an editing tool works on.
#[derive(Clone)]
pub struct Target {
    pub layer: usize,
    pub frame: u32,
    pub prepare: Prepare,
    pub image: Arc<Image>,
}

struct Toast {
    text: String,
    error: bool,
    until: f64,
}

/// With `ANIMA_STATS=1`, reports how long frames take on the CPU.
struct FrameTimes(Vec<f32>);

impl FrameTimes {
    fn new() -> Option<FrameTimes> {
        std::env::var_os("ANIMA_STATS").map(|_| FrameTimes(Vec::new()))
    }

    fn add(&mut self, seconds: f32) {
        self.0.push(seconds * 1000.0);
        if self.0.len() == 120 {
            self.0.sort_by(f32::total_cmp);
            eprintln!("frame ms: median {:.2}, 95% {:.2}, worst {:.2}", self.0[60], self.0[114], self.0[119]);
            self.0.clear();
        }
    }
}

pub struct App {
    frame_times: Option<FrameTimes>,
    pub project: Arc<Project>,
    pub cursor: Cursor,
    pub history: History,
    pub path: Option<PathBuf>,
    /// The state that is on disk.
    pub saved: Arc<Project>,

    pub prefs: Prefs,
    pub library: Library,
    pub tool: Tool,
    pub brush: Brush,
    pub eraser: Brush,
    pub mode: StrokeMode,
    /// Hue and saturation survive a trip through black.
    pub hsv: [f32; 3],

    pub canvas: Canvas,
    pub timeline: Timeline,
    pub thumbs: Thumbs,
    pub player: Option<Player>,
    pub selection: Option<Selection>,
    /// The transform tool changes every drawing of the layer.
    pub transform_all: bool,
    pub clip: Option<Clip>,

    pub files: Files,
    pub dialog: Option<Dialog>,
    pub hide_panels: bool,
    tab_pressed: bool,
    toasts: Vec<Toast>,
    title: String,
    closing: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, open: Vec<PathBuf>) -> App {
        theme::apply(&cc.egui_ctx);
        let prefs = Prefs::load();
        let n = &prefs.new;
        let mut project = Project::new("Untitled", n.width, n.height, n.fps);
        project.background = n.background;
        let project = Arc::new(project);
        let files = Files::new(cc.egui_ctx.clone());
        let library = Library::new(&files);
        let mut app = App {
            frame_times: FrameTimes::new(),
            saved: project.clone(),
            project,
            cursor: Cursor::default(),
            history: History::default(),
            path: None,
            brush: library.starting_brush().clone(),
            eraser: library.starting_eraser(),
            library,
            tool: Tool::Brush,
            mode: StrokeMode::Color,
            hsv: anima_core::color::rgb_to_hsv(prefs.fg),
            prefs,
            canvas: Canvas::default(),
            timeline: Timeline::default(),
            thumbs: Thumbs::new(files.ctx.clone()),
            player: None,
            selection: None,
            transform_all: false,
            clip: None,
            files,
            dialog: None,
            hide_panels: false,
            tab_pressed: false,
            toasts: Vec::new(),
            title: String::new(),
            closing: false,
        };
        let found = Recovery::find();
        if !found.is_empty() {
            app.dialog = Some(Dialog::Recover(found));
        }
        app.open_paths(open);
        app
    }

    // ---- Document access -------------------------------------------------

    pub fn shot(&self) -> &Shot {
        &self.project.shots[self.cursor.shot]
    }
    pub fn layer(&self) -> &Layer {
        &self.shot().layers[self.cursor.layer]
    }
    pub fn dirty(&self) -> bool {
        !Arc::ptr_eq(&self.project, &self.saved)
    }

    /// Changes the document as one undo step.
    pub fn edit<R>(&mut self, label: &str, f: impl FnOnce(&mut Project, &mut Cursor) -> R) -> R {
        self.edit_keyed(label, 0, f)
    }

    /// Like [`App::edit`]; steps with the same non-zero key merge until the
    /// pointer is released.
    pub fn edit_keyed<R>(&mut self, label: &str, key: u64, f: impl FnOnce(&mut Project, &mut Cursor) -> R) -> R {
        self.commit_float();
        self.history.record(label, key, &self.project, self.cursor);
        let r = f(Arc::make_mut(&mut self.project), &mut self.cursor);
        self.after_change();
        r
    }

    pub fn edit_shot<R>(&mut self, label: &str, f: impl FnOnce(&mut Shot, &mut Cursor) -> R) -> R {
        self.edit(label, |p, c| f(p.shot_mut(c.shot), c))
    }

    pub fn edit_layer<R>(&mut self, label: &str, idx: usize, f: impl FnOnce(&mut Layer) -> R) -> R {
        self.edit(label, |p, c| f(p.shot_mut(c.shot).layer_mut(idx)))
    }

    /// Changes something about the view of the document that undo should skip
    /// (folder open, layer visibility).
    pub fn tweak_layer(&mut self, idx: usize, f: impl FnOnce(&mut Layer)) {
        let shot = self.cursor.shot;
        f(Arc::make_mut(&mut self.project).shot_mut(shot).layer_mut(idx));
    }

    /// Keeps everything that points into the document valid.
    fn after_change(&mut self) {
        let p = &self.project;
        let c = &mut self.cursor;
        c.shot = c.shot.min(p.shots.len() - 1);
        c.layer = c.layer.min(p.shots[c.shot].layers.len() - 1);
        self.timeline.range = None;
        self.canvas.float = None;
    }

    /// Replaces the whole document.
    pub fn show_project(&mut self, project: Project, path: Option<PathBuf>) {
        self.stop();
        self.canvas = Canvas::default();
        self.timeline = Timeline::default();
        self.selection = None;
        self.project = Arc::new(project);
        self.saved = self.project.clone();
        self.path = path;
        self.history.clear();
        self.cursor = Cursor::default();
        self.cursor.layer = self.first_paint_layer();
        self.files.recovered = None;
    }

    pub fn first_paint_layer(&self) -> usize {
        let layers = &self.shot().layers;
        (0..layers.len()).rev().find(|i| !layers[*i].folder && self.shot().shown(*i)).unwrap_or(0)
    }

    pub fn go_to_shot(&mut self, shot: usize) {
        if shot == self.cursor.shot || shot >= self.project.shots.len() {
            return;
        }
        self.commit_float();
        self.timeline.range = None;
        self.timeline.scroll = egui::Vec2::ZERO;
        self.timeline.reveal_shot = true;
        self.cursor = Cursor { shot, layer: 0, frame: self.project.shots[shot].range().start };
        self.cursor.layer = self.first_paint_layer();
    }

    pub fn go_to_layer(&mut self, layer: usize) {
        if layer != self.cursor.layer {
            self.commit_float();
            self.cursor.layer = layer;
            self.timeline.range = None;
            self.timeline.reveal_layer = true;
        }
    }

    pub fn go_to_frame(&mut self, frame: u32) {
        if frame != self.cursor.frame {
            self.commit_float();
            self.cursor.frame = frame.min(99_999);
            self.timeline.range = None;
            self.timeline.reveal_frame = true;
        }
    }

    /// Finds the drawing under the playhead, or says why it cannot be drawn on.
    pub fn target(&self) -> Result<Target, String> {
        let (layer, frame) = (self.cursor.layer, self.cursor.frame);
        let l = self.layer();
        if l.folder {
            return Err("This is a folder. Select a layer inside it to draw.".into());
        }
        if l.locked {
            return Err(format!("“{}” is locked", l.name));
        }
        if !self.shot().shown(layer) {
            return Err(format!("“{}” is hidden", l.name));
        }
        let (prepare, image) = match (l.locate(frame), l.resolve(frame)) {
            (Some((i, off)), _) => {
                let split = off > 0 && self.prefs.auto_break;
                (if split { Prepare::SplitHold } else { Prepare::Nothing }, l.instances[i].image.clone())
            }
            // Before or after the drawings, where one is held or repeated:
            // what is painted on is what is seen.
            (None, Some(i)) => {
                let held = if frame < l.start { l.pre } else { l.post } == Behavior::Hold;
                let copy = held && self.prefs.auto_break;
                (if copy { Prepare::NewDrawing } else { Prepare::Nothing }, l.instances[i].image.clone())
            }
            (None, None) if self.prefs.auto_create => (Prepare::NewDrawing, Arc::new(Image::new())),
            (None, None) => return Err("There is no drawing here. Press N to add one.".into()),
        };
        Ok(Target { layer, frame, prepare, image })
    }

    /// Stores an edited drawing as one undo step.
    pub fn commit_drawing(&mut self, label: &str, target: &Target, image: Image) {
        self.edit_shot(label, |shot, _| {
            let l = shot.layer_mut(target.layer);
            match target.prepare {
                Prepare::Nothing => {}
                Prepare::NewDrawing => {
                    l.new_drawing(target.frame);
                }
                Prepare::SplitHold => {
                    l.split_instance(target.frame);
                }
            }
            if let Some(i) = l.resolve(target.frame) {
                l.instances[i].image = Arc::new(image);
            }
        });
    }

    pub fn set_selection(&mut self, mask: Option<Mask>) {
        self.selection =
            mask.filter(|m| !m.is_empty()).map(|m| Selection { outline: canvas::outline(&m), mask: Arc::new(m) });
    }

    /// The brush the current tool draws with.
    pub fn active_brush(&self) -> &Brush {
        if self.tool == Tool::Eraser {
            &self.eraser
        } else {
            &self.brush
        }
    }
    pub fn active_brush_mut(&mut self) -> &mut Brush {
        if self.tool == Tool::Eraser {
            &mut self.eraser
        } else {
            &mut self.brush
        }
    }

    pub fn set_color(&mut self, rgb: [f32; 3]) {
        self.prefs.fg = rgb;
        let [h, s, v] = anima_core::color::rgb_to_hsv(rgb);
        // Greys have no hue and black has no saturation: keep the old ones.
        self.hsv = [if s > 0.0 { h } else { self.hsv[0] }, if v > 0.0 { s } else { self.hsv[1] }, v];
    }

    // ---- Messages ---------------------------------------------------------

    pub fn toast(&mut self, text: impl Into<String>) {
        self.push_toast(text.into(), false);
    }
    pub fn error(&mut self, text: impl Into<String>) {
        let text = text.into();
        log::error!("{text}");
        self.push_toast(text, true);
    }
    fn push_toast(&mut self, text: String, error: bool) {
        let now = self.files.ctx.input(|i| i.time);
        self.toasts.retain(|t| t.text != text);
        if self.toasts.len() > 3 {
            self.toasts.remove(0);
        }
        let shown = if error { 7.0 } else { 3.0 };
        self.toasts.push(Toast { text, error, until: now + shown });
        self.files.ctx.request_repaint();
    }

    fn show_toasts(&mut self, ctx: &egui::Context, canvas: egui::Rect) {
        let now = ctx.input(|i| i.time);
        self.toasts.retain(|t| t.until > now);
        let mut at = egui::pos2(canvas.center().x, canvas.bottom() - 16.0);
        for (i, t) in self.toasts.iter().enumerate().rev() {
            let r = egui::Area::new(egui::Id::unique(("toast", i)))
                .order(egui::Order::Tooltip)
                .pivot(egui::Align2::CENTER_BOTTOM)
                .fixed_pos(at)
                .interactable(false)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).inner_margin(egui::Margin::symmetric(12, 7)).show(ui, |ui| {
                        ui.set_max_width(canvas.width().clamp(200.0, 560.0));
                        ui.label(egui::RichText::new(&t.text).color(if t.error { theme::DANGER } else { theme::TEXT }));
                    });
                });
            at.y -= r.response.rect.height() + 6.0;
        }
        if let Some(next) = self.toasts.iter().map(|t| t.until).reduce(f64::min) {
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((next - now).max(0.02)));
        }
    }

    // ---- Playback ---------------------------------------------------------

    pub fn stop(&mut self) {
        self.player = None;
    }

    pub fn toggle_play(&mut self) {
        if self.player.take().is_some() {
            return;
        }
        self.commit_float();
        let now = self.files.ctx.input(|i| i.time);
        self.player = Some(Player::start(&self.project, self.cursor, now, &self.prefs));
        if let Some(p) = &self.player {
            self.cursor.frame = p.from.frame;
        }
    }

    // ---- Commands ---------------------------------------------------------

    pub fn is_on(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Use(t) => self.tool == t,
            Cmd::OnionSkin => self.prefs.onion.on,
            Cmd::Play => self.player.is_some(),
            Cmd::FlipView => self.canvas.view.flip,
            Cmd::HidePanels => self.hide_panels,
            Cmd::ClipLayer => self.layer().clip,
            _ => false,
        }
    }

    pub fn can(&self, cmd: Cmd) -> bool {
        let l = self.layer();
        match cmd {
            Cmd::Undo => self.history.undo_label().is_some() || self.canvas.touched(),
            Cmd::Redo => self.history.redo_label().is_some(),
            Cmd::Paste => self.clip.is_some(),
            Cmd::Deselect | Cmd::InvertSelection => self.selection.is_some(),
            Cmd::Confirm => self.canvas.touched(),
            Cmd::ClearMarks => self.shot().marks.is_some(),
            Cmd::DeleteShot => self.project.shots.len() > 1,
            Cmd::PrevShot => self.cursor.shot > 0,
            Cmd::NextShot => self.cursor.shot + 1 < self.project.shots.len(),
            Cmd::SplitDrawing
            | Cmd::SplitLayer
            | Cmd::NewDrawing
            | Cmd::DuplicateDrawing
            | Cmd::DeleteDrawing
            | Cmd::RemoveDrawing
            | Cmd::Longer
            | Cmd::Shorter
            | Cmd::Copy
            | Cmd::Cut
            | Cmd::Clear => !l.folder,
            Cmd::MergeDown => l.folder || self.cursor.layer > 0,
            _ => true,
        }
    }

    /// Instances the timing commands act on: the selected range, or the
    /// drawing under the playhead.
    fn chosen(&self) -> Option<std::ops::RangeInclusive<usize>> {
        if let Some(r) = &self.timeline.range {
            return Some(r.clone());
        }
        self.layer().locate(self.cursor.frame).map(|(i, _)| i..=i)
    }

    /// The same for commands about pictures, which also reach the drawing
    /// that is held or repeated here.
    fn chosen_or_seen(&self) -> Option<std::ops::RangeInclusive<usize>> {
        self.chosen().or_else(|| self.layer().resolve(self.cursor.frame).map(|i| i..=i))
    }

    fn unlocked(&mut self) -> bool {
        let l = self.layer();
        if l.folder {
            self.toast("Folders have no drawings of their own");
            return false;
        }
        if l.locked {
            let text = format!("“{}” is locked", l.name);
            self.toast(text);
            return false;
        }
        true
    }

    pub fn run(&mut self, cmd: Cmd, ctx: &egui::Context) {
        if self.canvas.busy() || !self.can(cmd) {
            return;
        }
        if self.player.is_some() && !matches!(cmd, Cmd::Play | Cmd::OnionSkin | Cmd::HidePanels) {
            self.stop();
        }
        let (layer, frame) = (self.cursor.layer, self.cursor.frame);
        match cmd {
            Cmd::New => self.dialog = Some(Dialog::New(self.prefs.new.clone())),
            Cmd::Open => self.ask_then(After::Open(Vec::new())),
            Cmd::Save => self.save(None),
            Cmd::SaveAs => self.save_as(None),
            Cmd::Export => self.dialog = Some(Dialog::Export(dialogs::Export::new(self))),
            Cmd::ImportPictures => self.pick_pictures(),
            Cmd::ImportPhotoshop => self.pick_photoshop(),
            Cmd::ImportTvpaint => self.pick_tvpaint(),
            Cmd::ImportBrushes => self.pick_brushes(),
            Cmd::ProjectSettings => self.dialog = Some(Dialog::Settings(dialogs::Settings::new(&self.project))),
            Cmd::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Shortcuts => self.dialog = Some(Dialog::Shortcuts),

            Cmd::Undo => {
                if self.cancel_float() {
                    return;
                }
                if let Some(label) = self.history.undo(&mut self.project, &mut self.cursor) {
                    self.after_change();
                    self.toast(format!("Undo {}", label.to_lowercase()));
                }
            }
            Cmd::Redo => {
                self.cancel_float();
                if let Some(label) = self.history.redo(&mut self.project, &mut self.cursor) {
                    self.after_change();
                    self.toast(format!("Redo {}", label.to_lowercase()));
                }
            }
            Cmd::Copy => self.copy(ctx),
            Cmd::Cut => {
                self.copy(ctx);
                self.clear("Cut");
            }
            Cmd::Paste => self.paste(),
            Cmd::Clear => self.clear("Clear"),
            Cmd::SelectAll => self.set_selection(Some(Mask::full(self.project.canvas()))),
            Cmd::Deselect => self.selection = None,
            Cmd::InvertSelection => {
                if let Some(s) = &self.selection {
                    let mut full = Mask::new(self.project.canvas());
                    let r = full.rect;
                    let w = r.width() as usize;
                    for (y, row) in full.data.chunks_exact_mut(w.max(1)).enumerate() {
                        if let Some((x, src)) = s.mask.row(r.x0, r.y0 + y as i32, w) {
                            row[x..x + src.len()].copy_from_slice(src);
                        }
                    }
                    full.invert();
                    self.set_selection(Some(full));
                }
            }
            Cmd::Confirm => self.commit_float(),
            Cmd::Cancel => {
                if !self.cancel_float() && self.timeline.range.take().is_none() {
                    self.selection = None;
                }
            }

            Cmd::Use(tool) => {
                if tool != Tool::Transform {
                    self.commit_float();
                }
                self.tool = tool;
            }
            Cmd::Bigger | Cmd::Smaller => {
                let b = self.active_brush_mut();
                let s = b.shape.size;
                let step = if s < 10.0 { 1.0 } else { (s * 0.12).round() };
                let s = if cmd == Cmd::Bigger { s + step } else { s - if s <= 1.0 { 0.0 } else { step } };
                b.set_size(s.clamp(1.0, 1000.0));
                self.canvas.show_brush_until = ctx.input(|i| i.time) + 0.8;
            }
            Cmd::SwapColors => {
                let fg = self.prefs.fg;
                self.set_color(self.prefs.bg);
                self.prefs.bg = fg;
            }

            Cmd::NewDrawing => {
                if self.unlocked() {
                    let hold = self.prefs.exposure.max(1);
                    self.edit_shot("New drawing", |s, c| {
                        let l = s.layer_mut(c.layer);
                        let fits = l.locate(c.frame).is_none_or(|(_, off)| off == 0);
                        c.frame = l.new_drawing(c.frame);
                        if let Some((i, 0)) = l.locate(c.frame).filter(|_| fits) {
                            l.set_exposure(i, l.instances[i].len.max(hold));
                        }
                    });
                    self.timeline.reveal_frame = true;
                }
            }
            Cmd::DuplicateDrawing => {
                if let Some(r) = self.chosen().filter(|_| self.unlocked()) {
                    self.edit_shot("Duplicate drawing", |s, c| {
                        let l = s.layer_mut(c.layer);
                        let copies: Vec<_> =
                            l.instances[r.clone()].iter().map(|i| Instance::new(i.image.clone(), i.len)).collect();
                        let at = r.end() + 1;
                        l.instances.splice(at..at, copies);
                        c.frame = l.head(at);
                    });
                    self.timeline.reveal_frame = true;
                }
            }
            Cmd::SplitDrawing => {
                if self.unlocked() {
                    if self.layer().locate(frame).is_some_and(|(_, off)| off > 0) {
                        self.edit_layer("Split drawing", layer, |l| l.split_instance(frame));
                    } else {
                        self.toast("Move the playhead into a hold to split it");
                    }
                }
            }
            Cmd::DeleteDrawing | Cmd::RemoveDrawing => {
                if let Some(r) = self.chosen().filter(|_| self.unlocked()) {
                    let close = cmd == Cmd::RemoveDrawing;
                    self.edit_shot("Delete drawing", |s, c| {
                        let l = s.layer_mut(c.layer);
                        let head = l.head(*r.start());
                        for i in r.rev() {
                            if close {
                                l.remove_instance(i)
                            } else {
                                l.erase_instance(i)
                            }
                        }
                        if close {
                            c.frame = head.min(l.end().saturating_sub(1));
                        }
                    });
                }
            }
            Cmd::Longer | Cmd::Shorter => {
                if let Some(r) = self.chosen().filter(|_| self.unlocked()) {
                    let keep = self.timeline.range.clone();
                    self.edit_shot("Change exposure", |s, c| {
                        let l = s.layer_mut(c.layer);
                        for i in r {
                            let len = l.instances[i].len;
                            l.set_exposure(i, if cmd == Cmd::Longer { len + 1 } else { len - (len > 1) as u32 });
                        }
                        if keep.is_none() {
                            if let Some((i, _)) = l.locate(c.frame) {
                                c.frame = c.frame.min(l.head(i) + l.instances[i].len - 1);
                            }
                        }
                    });
                    self.timeline.range = keep;
                }
            }
            Cmd::PrevDrawing => {
                if let Some(f) = self.layer().prev_head(frame) {
                    self.go_to_frame(f);
                }
            }
            Cmd::NextDrawing => {
                if let Some(f) = self.layer().next_head(frame) {
                    self.go_to_frame(f);
                }
            }
            Cmd::PrevFrame => self.go_to_frame(frame.saturating_sub(1)),
            Cmd::NextFrame => self.go_to_frame(frame + 1),
            Cmd::FirstFrame => self.go_to_frame(self.shot().range().start),
            Cmd::LastFrame => self.go_to_frame(self.shot().range().end.saturating_sub(1)),
            Cmd::Play => {
                if self.canvas.touched() {
                    self.commit_float();
                } else {
                    self.toggle_play();
                }
            }
            Cmd::OnionSkin => self.prefs.onion.on = !self.prefs.onion.on,
            Cmd::MarkIn => self.edit_shot("Mark in", |s, c| {
                let end = s.marks.map_or(s.len() - 1, |m| m.1);
                s.marks = Some((c.frame, end.max(c.frame)));
            }),
            Cmd::MarkOut => self.edit_shot("Mark out", |s, c| {
                let start = s.marks.map_or(0, |m| m.0);
                s.marks = Some((start.min(c.frame), c.frame));
            }),
            Cmd::ClearMarks => self.edit_shot("Clear marks", |s, _| s.marks = None),

            Cmd::NewLayer => {
                self.edit_shot("New layer", |s, c| c.layer = s.insert_above(c.layer, Layer::new(s.free_layer_name())));
                self.timeline.reveal_layer = true;
            }
            Cmd::NewFolder => {
                self.edit_shot("New folder", |s, c| c.layer = s.insert_above(c.layer, Layer::folder("Folder")));
                self.timeline.reveal_layer = true;
            }
            Cmd::GroupLayer => self.edit_shot("Group", |s, c| c.layer = s.group(c.layer, "Folder")),
            Cmd::DuplicateLayer => self.edit_shot("Duplicate layer", |s, c| c.layer = s.duplicate_layer(c.layer)),
            Cmd::DeleteLayer => self.edit_shot("Delete layer", |s, c| {
                let below = s.span(c.layer).start.saturating_sub(1);
                s.remove_layer(c.layer);
                c.layer = below;
            }),
            Cmd::SplitLayer => {
                if self.unlocked() {
                    let l = self.layer();
                    if frame > l.start && frame < l.end() {
                        self.edit_shot("Split layer", |s, c| {
                            if s.split_layer(c.layer, c.frame) {
                                c.layer += 1;
                            }
                        });
                    } else {
                        self.toast("Move the playhead inside the layer to split it");
                    }
                }
            }
            Cmd::MergeDown => {
                let folder = self.layer().folder;
                let ok = self.edit_shot(if folder { "Flatten folder" } else { "Merge down" }, |s, c| {
                    if folder {
                        let start = s.span(c.layer).start;
                        let ok = s.flatten_folder(c.layer);
                        c.layer = if ok { start } else { c.layer };
                        ok
                    } else {
                        let ok = s.merge_down(c.layer);
                        c.layer -= ok as usize;
                        ok
                    }
                });
                if !ok {
                    self.history.discard_last();
                    self.toast("There is no matching layer directly below to merge with");
                }
            }
            Cmd::ClipLayer => self.edit_layer("Clip layer", layer, |l| l.clip = !l.clip),
            Cmd::ToggleLayer => self.edit_layer("Show / hide layer", layer, |l| l.visible = !l.visible),
            Cmd::LayerUp | Cmd::LayerDown => {
                let rows = self.timeline_rows();
                if let Some(at) = rows.iter().position(|r| *r == layer) {
                    let to = if cmd == Cmd::LayerUp { at.checked_sub(1) } else { Some(at + 1) };
                    if let Some(l) = to.and_then(|t| rows.get(t)) {
                        self.go_to_layer(*l);
                    }
                }
            }

            Cmd::NewShot => {
                self.edit("New shot", |p, c| {
                    p.shots.insert(c.shot + 1, Arc::new(Shot::new(p.free_shot_name())));
                    *c = Cursor { shot: c.shot + 1, layer: 0, frame: 0 };
                });
                self.timeline.reveal_shot = true;
            }
            Cmd::DuplicateShot => {
                self.edit("Duplicate shot", |p, c| {
                    let copy = p.shots[c.shot].duplicate();
                    p.shots.insert(c.shot + 1, Arc::new(copy));
                    c.shot += 1;
                });
                self.timeline.reveal_shot = true;
            }
            Cmd::DeleteShot => self.edit("Delete shot", |p, c| {
                p.remove_shot(c.shot);
                *c = Cursor { shot: c.shot.min(p.shots.len() - 1), layer: 0, frame: 0 };
            }),
            Cmd::SplitShot => {
                let ok = self.edit("Split shot", |p, c| {
                    let tail = p.shot_mut(c.shot).split_at(c.frame);
                    let ok = tail.is_some();
                    if let Some(tail) = tail {
                        p.shots.insert(c.shot + 1, Arc::new(tail));
                        *c = Cursor { shot: c.shot + 1, layer: c.layer, frame: 0 };
                    }
                    ok
                });
                if !ok {
                    self.history.discard_last();
                    self.toast("Move the playhead inside the shot to split it");
                }
                self.timeline.reveal_shot = true;
            }
            Cmd::PrevShot => self.go_to_shot(self.cursor.shot - 1),
            Cmd::NextShot => self.go_to_shot(self.cursor.shot + 1),

            Cmd::FitView => self.canvas.fit = true,
            Cmd::ActualSize => self.canvas.zoom_to(1.0),
            Cmd::ZoomIn => self.canvas.zoom_step(1),
            Cmd::ZoomOut => self.canvas.zoom_step(-1),
            Cmd::FlipView => self.canvas.view.flip = !self.canvas.view.flip,
            Cmd::ResetRotation => self.canvas.view.rot = 0.0,
            Cmd::HidePanels => self.hide_panels = !self.hide_panels,
        }
    }

    // ---- Clipboard ----------------------------------------------------------

    fn copy(&mut self, ctx: &egui::Context) {
        let l = self.layer();
        let clip = if let Some(f) = self.canvas.float.as_ref().filter(|f| f.touched) {
            Some(Clip::Pixels(f.preview.clone()))
        } else if let (Some(sel), Some(i)) = (&self.selection, l.resolve(self.cursor.frame)) {
            Some(Clip::Pixels(Arc::new(sel.mask.cut(&l.instances[i].image).0)))
        } else {
            self.chosen_or_seen().map(|r| Clip::Drawings(l.instances[r].to_vec()))
        };
        match clip {
            Some(Clip::Pixels(i)) if i.is_blank() => self.toast("Nothing to copy here"),
            Some(c) => {
                self.toast(match &c {
                    Clip::Pixels(_) => "Copied selection".to_owned(),
                    Clip::Drawings(d) if d.len() == 1 => "Copied drawing".to_owned(),
                    Clip::Drawings(d) => format!("Copied {} drawings", d.len()),
                });
                self.clip = Some(c);
                // The system only sends a paste event if there is something
                // on its clipboard.
                ctx.copy_text("Anima drawing".into());
            }
            None => self.toast("Nothing to copy here"),
        }
    }

    fn paste(&mut self) {
        match self.clip.clone() {
            Some(Clip::Pixels(image)) => match self.target() {
                Ok(t) => self.start_float(t, image, true),
                Err(e) => self.toast(e),
            },
            Some(Clip::Drawings(list)) => {
                if self.unlocked() {
                    self.edit_shot("Paste drawings", |s, c| {
                        let l = s.layer_mut(c.layer);
                        if l.locate(c.frame).is_none() {
                            // Hold the last drawing up to here, then append.
                            l.new_drawing(c.frame);
                            let (i, _) = l.locate(c.frame).unwrap();
                            l.instances.splice(i..=i, list.iter().map(|d| Instance::new(d.image.clone(), d.len)));
                            return;
                        }
                        let (i, _) = l.locate(c.frame).unwrap();
                        let at = i + 1;
                        l.instances.splice(at..at, list.iter().map(|d| Instance::new(d.image.clone(), d.len)));
                        c.frame = l.head(at);
                    });
                    self.timeline.reveal_frame = true;
                }
            }
            None => {}
        }
    }

    fn clear(&mut self, label: &str) {
        if self.canvas.touched() {
            self.drop_float(label);
            return;
        }
        if !self.unlocked() {
            return;
        }
        let Some(r) = self.chosen_or_seen() else { return };
        let mask = self.selection.as_ref().map(|s| s.mask.clone());
        self.edit_shot(label, |s, c| {
            let l = s.layer_mut(c.layer);
            for i in r {
                let image = &mut l.instances[i].image;
                *image = Arc::new(match &mask {
                    Some(m) => m.cut(image).1,
                    None => Image::new(),
                });
            }
        });
    }

    /// Changes the picture size, keeping the drawings centred.
    pub fn resize_canvas(p: &mut Project, w: u32, h: u32) {
        let (dx, dy) = ((w as i32 - p.width as i32) / 2, (h as i32 - p.height as i32) / 2);
        (p.width, p.height) = (w, h);
        if (dx, dy) == (0, 0) {
            return;
        }
        let mut done: std::collections::HashMap<u64, Arc<Image>> = Default::default();
        for s in 0..p.shots.len() {
            let shot = p.shot_mut(s);
            for l in 0..shot.layers.len() {
                for inst in &mut shot.layer_mut(l).instances {
                    let moved = done.entry(inst.image.rev()).or_insert_with(|| Arc::new(inst.image.translated(dx, dy)));
                    inst.image = moved.clone();
                }
            }
        }
    }

    // ---- Frame --------------------------------------------------------------

    fn update_title(&mut self, ctx: &egui::Context) {
        let name = self.path.as_ref().and_then(|p| p.file_stem()).map(|n| n.to_string_lossy().into_owned());
        let title = format!(
            "{}{} – Anima",
            if self.dirty() { "• " } else { "" },
            name.unwrap_or_else(|| self.project.name.clone())
        );
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }
    }

    pub fn finish_quit(&mut self, ctx: &egui::Context) {
        self.closing = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Tab hides the panels; do not let it wander through the widgets.
        if self.dialog.is_none() && !ctx.egui_wants_keyboard_input() {
            raw.events.retain(|e| match e {
                egui::Event::Key { key: egui::Key::Tab, pressed, modifiers, .. } if modifiers.is_none() => {
                    self.tab_pressed |= *pressed;
                    false
                }
                _ => true,
            });
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let (Some(times), Some(t)) = (&mut self.frame_times, frame.info().cpu_usage) {
            times.add(t);
        }
        self.finish_jobs(&ctx);
        self.thumbs.begin_frame(&ctx);
        self.library.poll(&ctx);

        if self.dialog.is_none() {
            for cmd in commands::pressed(&ctx) {
                self.run(cmd, &ctx);
            }
            if std::mem::take(&mut self.tab_pressed) {
                self.run(Cmd::HidePanels, &ctx);
            }
        }
        self.advance_playback(&ctx);

        if !self.hide_panels {
            panels::menu_bar(self, ui);
            panels::options_bar(self, ui);
            timeline::show(self, ui);
            panels::tool_strip(self, ui);
            panels::side_panel(self, ui);
        }
        let area = canvas::show(self, ui);
        dialogs::show(self, &ctx);
        self.show_tasks(&ctx, area);
        self.show_toasts(&ctx, area);
        self.take_dropped_files(&ctx);
        self.autosave(&ctx);
        self.open_picker(frame);

        if ctx.input(|i| i.pointer.any_released()) {
            self.history.seal();
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            if self.dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.ask_then(After::Quit);
            } else {
                self.closing = true;
            }
        }
        self.update_title(&ctx);
    }

    fn on_exit(&mut self) {
        self.prefs.save();
        self.library.save();
        self.files.forget_recovery();
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::CANVAS.to_normalized_gamma_f32()
    }
}

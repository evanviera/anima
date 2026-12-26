//! Application state, and what every command does to it.

use crate::audio::Speaker;
use crate::canvas::Canvas;
use crate::colors::Colors;
use crate::commands::{self, Cmd};
use crate::dialogs::{After, Dialog};
use crate::files::{Files, Recovery};
use crate::flip::Flipping;
use crate::groups;
use crate::keys::{KeyPrefs, Keymap};
use crate::library::Library;
use crate::nodes::{self, Nodes};
use crate::pegs::Pegs;
use crate::player::Player;
use crate::prefs::Prefs;
use crate::preview::Preview;
use crate::repeat::Action;
use crate::theme::{self, Icon};
use crate::thumbs::Thumbs;
use crate::timeline::Timeline;
use crate::{canvas, dialogs, panels, timeline};
use anima_core::camera;
use anima_core::history::Cursor;
use anima_core::{
    Behavior, Brush, History, IRect, Image, Instance, Layer, Mark, Mask, Project, Shot, StrokeMode, Timing,
};
use std::path::PathBuf;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Tool {
    Brush,
    Eraser,
    Smudge,
    Line,
    Shape,
    Fill,
    Picker,
    Rect,
    Lasso,
    Transform,
    /// Moves light table drawings, not the ones on the layer.
    Pegs,
    Camera,
    Hand,
}

impl Tool {
    pub const ALL: [(Tool, Icon); 13] = [
        (Tool::Brush, Icon::Brush),
        (Tool::Eraser, Icon::Eraser),
        (Tool::Smudge, Icon::Smudge),
        (Tool::Line, Icon::Line),
        (Tool::Shape, Icon::Shape),
        (Tool::Fill, Icon::Fill),
        (Tool::Picker, Icon::Picker),
        (Tool::Rect, Icon::Rect),
        (Tool::Lasso, Icon::Lasso),
        (Tool::Transform, Icon::Move),
        (Tool::Pegs, Icon::Pegs),
        (Tool::Camera, Icon::Camera),
        (Tool::Hand, Icon::Hand),
    ];

    pub fn paints(self) -> bool {
        matches!(self, Tool::Brush | Tool::Eraser | Tool::Smudge | Tool::Line)
    }
}

/// What the shape tool draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Form {
    Free,
    Rect,
    Ellipse,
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
    pub smudge: Brush,
    pub mode: StrokeMode,
    /// The shape, and whether it is filled.
    pub shape: (Form, bool),
    /// Hue and saturation survive a trip through black.
    pub hsv: [f32; 3],

    pub canvas: Canvas,
    pub timeline: Timeline,
    pub thumbs: Thumbs,
    pub preview: Preview,
    pub nodes: Nodes,
    /// The window with the groups is open.
    pub groups_open: bool,
    pub player: Option<Player>,
    pub selection: Option<Selection>,
    /// The transform tool changes every drawing of the layer.
    pub transform_all: bool,
    pub clip: Option<Clip>,
    /// A page to put a drawing aside.
    spare: Arc<Image>,
    /// For "repeat last action".
    pub last_action: Option<Arc<Action>>,
    pub flip: Option<Flipping>,
    pub pegs: Pegs,
    pub colors: Colors,
    pub speaker: Speaker,

    pub files: Files,
    pub dialog: Option<Dialog>,
    pub hide_panels: bool,
    tab_pressed: Option<egui::Modifiers>,
    toasts: Vec<Toast>,
    title: String,
    closing: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext, open: Vec<PathBuf>) -> App {
        theme::apply(&cc.egui_ctx);
        let prefs = Prefs::load();
        Keymap::new(&prefs.keys).install(&cc.egui_ctx);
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
            smudge: Brush::smudge(),
            library,
            tool: Tool::Brush,
            mode: StrokeMode::Color,
            shape: (Form::Free, true),
            hsv: anima_core::color::rgb_to_hsv(prefs.fg),
            prefs,
            canvas: Canvas::default(),
            timeline: Timeline::default(),
            thumbs: Thumbs::new(files.ctx.clone()),
            preview: Preview::default(),
            nodes: Nodes::default(),
            groups_open: false,
            player: None,
            selection: None,
            transform_all: false,
            clip: None,
            spare: Arc::new(Image::new()),
            last_action: None,
            flip: None,
            pegs: Pegs::default(),
            colors: Colors::default(),
            speaker: Speaker::default(),
            files,
            dialog: None,
            hide_panels: false,
            tab_pressed: None,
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
        let before = self.project.has_followers().then(|| self.project.clone());
        let r = f(Arc::make_mut(&mut self.project), &mut self.cursor);
        if let Some(before) = before {
            for name in Arc::make_mut(&mut self.project).follow(&before) {
                self.toast(format!("“{name}” has a timing of its own now"));
            }
        }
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
        self.refresh_sound();
    }

    /// Replaces the whole document.
    pub fn show_project(&mut self, project: Project, path: Option<PathBuf>) {
        self.stop();
        self.canvas = Canvas::default();
        self.timeline = Timeline::default();
        self.selection = None;
        self.flip = None;
        self.pegs = Pegs::default();
        self.colors = Colors::default();
        self.preview = Preview::default();
        self.nodes = Nodes::default();
        self.project = Arc::new(project);
        self.saved = self.project.clone();
        self.path = path;
        self.history.clear();
        self.cursor = Cursor::default();
        self.cursor.layer = self.first_paint_layer();
        self.files.recovered = None;
        self.prepare_sounds();
    }

    pub fn set_keys(&mut self, keys: KeyPrefs) {
        self.prefs.keys = keys;
        Keymap::new(&self.prefs.keys).install(&self.files.ctx);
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
        if l.coloring.is_some() {
            // Marks belong to the lines they are painted on: they count from
            // the frame on where these lines appear.
            if let Some((i, _)) = l.locate(frame) {
                let since = self.lines_since(layer, frame).max(l.head(i));
                let prepare = if since > l.head(i) { Prepare::SplitHold } else { Prepare::Nothing };
                return Ok(Target { layer, frame: since, prepare, image: l.instances[i].image.clone() });
            }
        }
        let free = l.timing == Timing::Free;
        let (prepare, image) = match (l.locate(frame), l.resolve(frame)) {
            (Some((i, off)), _) => {
                let split = off > 0 && self.prefs.auto_break && free;
                (if split { Prepare::SplitHold } else { Prepare::Nothing }, l.instances[i].image.clone())
            }
            // Before or after the drawings, where one is held or repeated:
            // what is painted on is what is seen.
            (None, Some(i)) => {
                let held = if frame < l.start { l.pre } else { l.post } == Behavior::Hold;
                let copy = held && self.prefs.auto_break && free;
                (if copy { Prepare::NewDrawing } else { Prepare::Nothing }, l.instances[i].image.clone())
            }
            (None, None) if !free => {
                let why = self.timing_note(layer).unwrap_or_default();
                return Err(format!("There is no drawing here. {why}"));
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

    /// What there is to select: all that the camera sees, and the paint of the
    /// current drawing.
    fn selectable(&self) -> IRect {
        let drawing = self.layer().resolve(self.cursor.frame).map(|i| self.layer().instances[i].image.tile_bounds());
        let stage = self.project.stage(self.shot());
        drawing.map_or(stage, |d| stage.union(&d))
    }

    pub fn set_selection(&mut self, mask: Option<Mask>) {
        self.selection =
            mask.filter(|m| !m.is_empty()).map(|m| Selection { outline: canvas::outline(&m), mask: Arc::new(m) });
    }

    /// The brush the current tool draws with.
    pub fn active_brush(&self) -> &Brush {
        self.brush_of(self.tool)
    }
    pub fn active_brush_mut(&mut self) -> &mut Brush {
        match self.tool {
            Tool::Eraser => &mut self.eraser,
            Tool::Smudge => &mut self.smudge,
            _ => &mut self.brush,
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
        let Some(p) = self.player.take() else { return };
        self.speaker.stop();
        if let Some(home) = p.home() {
            self.cursor = home;
            self.timeline.reveal_frame = true;
        }
    }

    pub fn toggle_play(&mut self) {
        if self.player.is_some() {
            return self.stop();
        }
        self.commit_float();
        let now = self.files.ctx.input(|i| i.time);
        self.player = Some(Player::start(&self.project, self.cursor, now, &self.prefs));
        if let Some(p) = &self.player {
            self.cursor.frame = p.from.frame;
        }
        self.play_sound();
    }

    // ---- Commands ---------------------------------------------------------

    pub fn is_on(&self, cmd: Cmd) -> bool {
        match cmd {
            Cmd::Use(t) => self.tool == t,
            Cmd::Shape(form, filled) => self.tool == Tool::Shape && self.shape == (form, filled),
            Cmd::Mode(m) => self.mode == m,
            Cmd::MovePegs => self.pegs.on,
            Cmd::LayerLight => self.layer().light_table,
            Cmd::LockTiming => self.layer().timing != Timing::Free,
            Cmd::PreviewAround => self.player.as_ref().is_some_and(|p| p.home().is_some()),
            Cmd::OnionSkin => self.prefs.onion.on,
            Cmd::Play => self.player.as_ref().is_some_and(|p| p.home().is_none()),
            Cmd::FlipView => self.canvas.view.flip,
            Cmd::LookThrough => self.canvas.look_through,
            Cmd::NodeEditor => self.nodes.open,
            Cmd::Groups => self.groups_open,
            Cmd::CameraKey => self.shot().camera.key_at(self.cursor.frame as i32).is_some(),
            Cmd::Peek => self.final_on(),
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
            Cmd::Paste | Cmd::PasteOver => self.clip.is_some(),
            Cmd::Deselect | Cmd::InvertSelection => self.selection.is_some(),
            Cmd::Confirm => self.canvas.touched(),
            Cmd::ClearMarks => self.shot().marks.is_some(),
            Cmd::DeleteShot => self.project.shots.len() > 1,
            Cmd::PrevShot => self.cursor.shot > 0,
            Cmd::NextShot => self.cursor.shot + 1 < self.project.shots.len(),
            Cmd::MovePegs => self.pegs.on || self.pegs.any_moved(),
            Cmd::PrevCameraKey => self.shot().camera.prev_key(self.cursor.frame as i32).is_some_and(|f| f >= 0),
            Cmd::NextCameraKey => self.shot().camera.next_key(self.cursor.frame as i32).is_some(),
            Cmd::ResetCamera => !camera::untouched(&self.shot().camera),
            Cmd::NewColorLayer => l.coloring.is_none(),
            Cmd::CarryColors => l.coloring.is_some(),
            Cmd::SplitDrawing
            | Cmd::SplitLayer
            | Cmd::InsertDrawing
            | Cmd::MarkAs(_)
            | Cmd::CopyToSpare
            | Cmd::SwapSpare
            | Cmd::BrushFromDrawing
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
            Cmd::CutToLayer
            | Cmd::CopyToLayer
            | Cmd::SetExposure
            | Cmd::RepeatDrawings
            | Cmd::Stretch
            | Cmd::JoinSame
            | Cmd::ReverseDrawings
            | Cmd::SelectDrawings
            | Cmd::DuplicateStructure
            | Cmd::DuplicateStructureBelow
            | Cmd::MatchBelow
            | Cmd::LockTiming => !l.folder && l.coloring.is_none(),
            _ => true,
        }
    }

    /// Instances the timing commands act on: the selected range, or the
    /// drawing under the playhead.
    pub fn chosen(&self) -> Option<std::ops::RangeInclusive<usize>> {
        if let Some(r) = &self.timeline.range {
            return Some(r.clone());
        }
        self.layer().locate(self.cursor.frame).map(|(i, _)| i..=i)
    }

    /// The same for commands about pictures, which also reach the drawing
    /// that is held or repeated here.
    pub fn chosen_or_seen(&self) -> Option<std::ops::RangeInclusive<usize>> {
        self.chosen().or_else(|| self.layer().resolve(self.cursor.frame).map(|i| i..=i))
    }

    pub fn unlocked(&mut self) -> bool {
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
        // The roll after a tap does not hold anything up.
        self.finish_flip();
        if self.canvas.busy() || self.flip.is_some() || !self.can(cmd) {
            return;
        }
        let goes_on = matches!(
            cmd,
            Cmd::Play
                | Cmd::PreviewAround
                | Cmd::OnionSkin
                | Cmd::HidePanels
                | Cmd::FullScreen
                | Cmd::FitView
                | Cmd::ActualSize
                | Cmd::ZoomIn
                | Cmd::ZoomOut
                | Cmd::FlipView
                | Cmd::RotateLeft
                | Cmd::RotateRight
                | Cmd::ResetRotation
                | Cmd::LookThrough
                | Cmd::NodeEditor
                | Cmd::Groups
        );
        if self.player.is_some() && !goes_on {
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
            Cmd::ImportSound => self.pick_sound(),
            Cmd::ImportBrushes => self.pick_brushes(),
            Cmd::ProjectSettings => self.dialog = Some(Dialog::Settings(dialogs::Settings::new(&self.project))),
            Cmd::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Shortcuts => self.dialog = Some(Dialog::Shortcuts(Default::default())),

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
            Cmd::Repeat => self.repeat(),
            Cmd::Copy => self.copy(ctx),
            Cmd::Cut => {
                self.copy(ctx);
                self.clear("Cut");
            }
            Cmd::Paste => self.paste(self.prefs.overwrite),
            Cmd::PasteOver
            | Cmd::CutToLayer
            | Cmd::CopyToLayer
            | Cmd::SetExposure
            | Cmd::RepeatDrawings
            | Cmd::Stretch
            | Cmd::JoinSame
            | Cmd::ReverseDrawings
            | Cmd::SelectDrawings
            | Cmd::DuplicateStructure
            | Cmd::DuplicateStructureBelow
            | Cmd::MatchBelow
            | Cmd::LockTiming => self.timing_command(cmd),
            Cmd::Clear | Cmd::DeleteDrawing if self.tool == Tool::Camera => {
                // The keys in hand are those of the camera.
                if self.shot().camera.key_at(frame as i32).is_some() {
                    self.toggle_camera_key();
                } else {
                    self.toast("The camera has no key here. Choose another tool to clear drawings.");
                }
            }
            Cmd::Clear => {
                self.clear("Clear");
                self.last_action = Some(Arc::new(Action::Clear));
            }
            Cmd::CopyToSpare | Cmd::SwapSpare => {
                let Some(t) = self.paint_target(false) else { return };
                let page = std::mem::replace(&mut self.spare, t.image.clone());
                if cmd == Cmd::SwapSpare {
                    self.commit_drawing("Swap with the spare page", &t, (*page).clone());
                    self.toast("Swapped with the spare page");
                } else {
                    self.toast("Copied to the spare page");
                }
            }
            Cmd::SelectAll => self.set_selection(Some(Mask::full(self.selectable()))),
            Cmd::Deselect => self.selection = None,
            Cmd::InvertSelection => {
                if let Some(s) = &self.selection {
                    let mut full = Mask::new(self.selectable());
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
            Cmd::Shape(form, filled) => {
                self.commit_float();
                (self.tool, self.shape) = (Tool::Shape, (form, filled));
            }
            Cmd::Mode(mode) => {
                self.mode = mode;
                if !matches!(self.tool, Tool::Brush | Tool::Line | Tool::Shape) {
                    self.commit_float();
                    self.tool = Tool::Brush;
                }
                self.toast(format!("Paint mode: {}", mode.label()));
            }
            Cmd::BrushFromDrawing => self.brush_from_drawing(),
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
                if self.timing_free() {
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
            Cmd::InsertDrawing => {
                if self.timing_free() {
                    let hold = self.prefs.exposure.max(1);
                    self.edit_shot("Insert drawing", |s, c| {
                        let l = s.layer_mut(c.layer);
                        c.frame = match l.locate(c.frame) {
                            Some((i, _)) => {
                                l.instances.insert(i, Instance::blank(hold));
                                l.head(i)
                            }
                            None => l.new_drawing(c.frame),
                        };
                    });
                    self.timeline.reveal_frame = true;
                }
            }
            Cmd::DuplicateDrawing => {
                if let Some(r) = self.chosen().filter(|_| self.timing_free()) {
                    self.edit_shot("Duplicate drawing", |s, c| {
                        let l = s.layer_mut(c.layer);
                        let copies: Vec<_> = l.instances[r.clone()].iter().map(Instance::copy).collect();
                        let at = r.end() + 1;
                        l.instances.splice(at..at, copies);
                        c.frame = l.head(at);
                    });
                    self.timeline.reveal_frame = true;
                }
            }
            Cmd::SplitDrawing => {
                if self.timing_free() {
                    if self.layer().locate(frame).is_some_and(|(_, off)| off > 0) {
                        self.edit_layer("Split drawing", layer, |l| l.split_instance(frame));
                    } else {
                        self.toast("Move the playhead into a hold to split it");
                    }
                }
            }
            Cmd::DeleteDrawing | Cmd::RemoveDrawing => {
                if let Some(r) = self.chosen().filter(|_| self.timing_free()) {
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
                if let Some(r) = self.chosen().filter(|_| self.timing_free()) {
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
            Cmd::MarkAs(mark) => {
                if let Some(r) = self.chosen_or_seen().filter(|_| self.unlocked()) {
                    let keep = self.timeline.range.clone();
                    self.edit_layer("Mark drawing", layer, |l| {
                        let list = &mut l.instances[r];
                        // The same key takes it away again.
                        let new = if list.iter().all(|i| i.mark == mark) { Mark::None } else { mark };
                        list.iter_mut().for_each(|i| i.mark = new);
                    });
                    self.timeline.range = keep;
                }
            }
            Cmd::PrevKey | Cmd::NextKey => {
                let l = self.layer();
                let list = l.instances.iter().enumerate();
                let keys: Vec<u32> = list.filter(|(_, i)| i.mark == Mark::Key).map(|(i, _)| l.head(i)).collect();
                let to = match cmd == Cmd::PrevKey {
                    // Without any keys, all drawings count.
                    true if keys.is_empty() => l.prev_head(frame),
                    false if keys.is_empty() => l.next_head(frame),
                    true => keys.into_iter().rev().find(|k| *k < frame),
                    false => keys.into_iter().find(|k| *k > frame),
                };
                if let Some(f) = to {
                    self.go_to_frame(f);
                }
            }
            Cmd::SelectBack | Cmd::SelectForward => {
                let l = self.layer();
                let Some((i, _)) = l.locate(frame) else { return };
                let to = if cmd == Cmd::SelectBack { i.saturating_sub(1) } else { (i + 1).min(l.instances.len() - 1) };
                let (f, range) = (l.head(to), self.timeline.range.clone().unwrap_or(i..=i));
                // The end that is not under the playhead stays.
                let anchor = if *range.start() == i { *range.end() } else { *range.start() };
                self.go_to_frame(f);
                self.timeline.range = Some(anchor.min(to)..=anchor.max(to));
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
            Cmd::PreviewAround => self.preview_around(),
            Cmd::OnionSkin => self.prefs.onion.on = !self.prefs.onion.on,
            Cmd::MovePegs => self.pegs.on = !self.pegs.on,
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
            Cmd::NewColorLayer => {
                self.edit_shot("New colour layer", |s, c| {
                    let name = format!("{} colour", s.layers[c.layer].name);
                    c.layer = s.insert_coloring(c.layer, name);
                });
                self.timeline.reveal_layer = true;
                self.toast("Paint rough marks: each area between the lines takes the colour of its mark");
            }
            Cmd::CarryColors => self.carry_colors(),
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
                if self.timing_free() {
                    let l = self.layer();
                    if frame > l.start && frame < l.end() {
                        self.edit_shot("Split layer", |s, c| {
                            c.layer = s.split_layer(c.layer, c.frame).unwrap_or(c.layer);
                        });
                    } else {
                        self.toast("Move the playhead inside the layer to split it");
                    }
                }
            }
            Cmd::MergeDown => {
                let folder = self.layer().folder;
                let canvas = self.project.stage(self.shot());
                let ok = self.edit_shot(if folder { "Flatten folder" } else { "Merge down" }, |s, c| {
                    if folder {
                        let start = s.span(c.layer).start;
                        let ok = s.flatten_folder(c.layer, canvas);
                        c.layer = if ok { start } else { c.layer };
                        ok
                    } else {
                        let ok = s.merge_down(c.layer, canvas);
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
            Cmd::RenameLayer => self.rename_layer(layer),
            Cmd::SoloLayer => self.edit_shot("Show only this layer", |s, c| show_only(s, c.layer)),
            Cmd::ShowAllLayers => self.edit_shot("Show all layers", |s, _| {
                (0..s.layers.len()).for_each(|i| s.layer_mut(i).visible = true);
            }),
            Cmd::LayerLight => self.tweak_layer(layer, |l| l.light_table = !l.light_table),
            Cmd::MoveLayerUp | Cmd::MoveLayerDown => {
                if let Some((gap, depth)) = step_layer(self.shot(), layer, cmd == Cmd::MoveLayerUp) {
                    self.edit_shot("Move layer", |s, c| c.layer = s.move_layer(c.layer, gap, depth));
                    self.timeline.reveal_layer = true;
                }
            }
            Cmd::PickLayer => match self.layer_under_pointer() {
                Some(l) => {
                    self.go_to_layer(l);
                    self.timeline.reveal_layer = true;
                    let text = format!("Layer “{}”", self.layer().name);
                    self.toast(text);
                }
                None => self.toast("Point at a drawing to go to its layer"),
            },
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
                    let ok = p.split_shot(c.shot, c.frame);
                    if ok {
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
            Cmd::RotateLeft => self.canvas.turn(-15.0),
            Cmd::RotateRight => self.canvas.turn(15.0),
            Cmd::ResetRotation => self.canvas.view.rot = 0.0,
            Cmd::CameraKey => self.toggle_camera_key(),
            Cmd::PrevCameraKey | Cmd::NextCameraKey => self.go_to_camera_key(cmd == Cmd::NextCameraKey),
            Cmd::ResetCamera => self.reset_camera(),
            Cmd::NodeEditor => self.toggle_node_editor(),
            Cmd::Groups => self.groups_open = !self.groups_open,
            Cmd::LookThrough => {
                if !self.camera_in_use() {
                    self.tool = Tool::Camera;
                }
                self.canvas.switch_view();
            }
            Cmd::HidePanels => self.hide_panels = !self.hide_panels,
            Cmd::FullScreen => {
                let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
            }

            Cmd::Flip | Cmd::Peek | Cmd::Pan | Cmd::Zoom | Cmd::Rotate | Cmd::Size => {}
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

    fn clear(&mut self, label: &str) {
        if self.canvas.touched() {
            self.drop_float(label);
            return;
        }
        if !self.unlocked() {
            return;
        }
        let Some(r) = self.chosen_or_seen() else { return };
        let (mask, keep) = (self.selection.as_ref().map(|s| s.mask.clone()), self.timeline.range.clone());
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
        self.timeline.range = keep;
    }

    /// Turns the selection or the drawing into a brush of its own.
    fn brush_from_drawing(&mut self) {
        let l = self.layer();
        let Some(image) = l.resolve(self.cursor.frame).map(|i| l.instances[i].image.clone()) else {
            return self.toast("There is no drawing here");
        };
        let part = self.selection.as_ref().map(|s| s.mask.cut(&image).0);
        let Some(brush) = Brush::from_drawing("My brush", part.as_ref().unwrap_or(&image)) else {
            return self.toast("There is nothing here to make a brush of");
        };
        self.library.save_preset(&brush);
        self.brush = self.library.current.as_deref().cloned().unwrap_or(brush);
        self.commit_float();
        self.tool = Tool::Brush;
        self.toast("Made a brush and put it under your presets");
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

/// Hides all other layers, or shows them again if they are hidden already.
pub fn show_only(s: &mut Shot, idx: usize) {
    let mut keep: Vec<usize> = s.span(idx).collect();
    let mut at = idx;
    while let Some(p) = s.parent(at) {
        keep.push(p);
        at = p;
    }
    let others: Vec<usize> = (0..s.layers.len()).filter(|i| !keep.contains(i)).collect();
    let hide = others.iter().any(|i| s.layers[*i].visible);
    others.iter().for_each(|i| s.layer_mut(*i).visible = !hide);
    keep.iter().for_each(|i| s.layer_mut(*i).visible = true);
}

/// Where a layer goes when it is moved by one place: (gap, depth).
fn step_layer(s: &Shot, idx: usize, up: bool) -> Option<(usize, u8)> {
    let (span, depth) = (s.span(idx), s.layers[idx].depth);
    if up {
        let next = s.layers[span.end..].iter().position(|l| l.depth <= depth)? + span.end;
        // The next one is either beside it or the folder it is in.
        Some((next + 1, s.layers[next].depth.min(depth)))
    } else {
        let below = span.start.checked_sub(1)?;
        match s.layers[below].depth {
            d if d >= depth => Some((s.span(below).start, depth)),
            d => Some((span.start, d)),
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        // Tab is a key like any other; do not let it wander through the widgets.
        if self.dialog.is_none() && !ctx.egui_wants_keyboard_input() {
            raw.events.retain(|e| match e {
                egui::Event::Key { key: egui::Key::Tab, pressed, modifiers, .. } if !modifiers.command => {
                    self.tab_pressed = pressed.then_some(*modifiers).or(self.tab_pressed);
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

        let keys = Keymap::get(&ctx);
        ctx.input(|i| keys.note(i));
        if self.dialog.is_none() {
            self.node_keys(&ctx);
            for cmd in commands::pressed(&ctx) {
                self.run(cmd, &ctx);
            }
            let tab = self.tab_pressed.take().and_then(|m| Keymap::get(&ctx).find(egui::Key::Tab, m));
            if let Some(cmd) = tab {
                self.run(cmd, &ctx);
            }
        }
        self.update_flip(&ctx);
        self.update_preview(&ctx);
        self.advance_playback(&ctx);

        if !self.hide_panels {
            panels::menu_bar(self, ui);
            panels::options_bar(self, ui);
            timeline::show(self, ui);
            panels::tool_strip(self, ui);
            if self.nodes.open {
                nodes::show(self, ui);
            } else {
                panels::side_panel(self, ui);
            }
        }
        groups::window(self, &ctx);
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
        self.report_sound_errors();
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_step_through_folders() {
        // From the bottom: a, (b, c) in f, d.
        let mut s = Shot::new("s");
        let inside = |n: &str| Layer { depth: 1, ..Layer::new(n) };
        s.set_layers(
            [Layer::new("a"), inside("b"), inside("c"), Layer::folder("f"), Layer::new("d")].map(Arc::new).into(),
        );
        let names = |s: &Shot| s.layers.iter().map(|l| format!("{}{}", l.name, l.depth)).collect::<Vec<_>>().join(" ");
        assert_eq!(names(&s), "a0 b1 c1 f0 d0");
        let step = |s: &Shot, i: usize, up: bool| {
            let mut s = s.clone();
            step_layer(&s, i, up).map(|(gap, depth)| s.move_layer(i, gap, depth));
            names(&s)
        };
        assert_eq!(step(&s, 1, true), "a0 c1 b1 f0 d0");
        assert_eq!(step(&s, 2, true), "a0 b1 f0 c0 d0", "out of the folder");
        assert_eq!(step(&s, 1, false), "a0 b0 c1 f0 d0", "out of the folder");
        assert_eq!(step(&s, 3, true), "a0 d0 b1 c1 f0");
        assert_eq!(step(&s, 4, false), "a0 d0 b1 c1 f0", "past the whole folder");
        assert_eq!(step(&s, 4, true), names(&s));
        assert_eq!(step(&s, 0, false), names(&s));
    }
}

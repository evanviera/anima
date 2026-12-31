//! Application state, and what every command does to it.

use crate::adjust::{self, Adjusting};
use crate::ai::{Ai, Setup};
use crate::audio::Speaker;
use crate::canvas::Canvas;
use crate::colors::Colors;
use crate::commands::{self, Cmd};
use crate::dialogs::{After, Dialog};
use crate::dock::{self, Dock};
use crate::drawings::PasteTo;
use crate::files::{Files, Recovery};
use crate::film;
use crate::flip::Flipping;
use crate::glide::Glide;
use crate::graph::{self, Graph};
use crate::groups;
use crate::guides::Trace;
use crate::keys::{Chain, KeyPrefs, Keymap};
use crate::library::Library;
use crate::motion_tool::Moving;
use crate::nodes::{self, dropper, Nodes};
use crate::outline::{outline, Edge};
use crate::palettes::Palettes;
use crate::pegs::Pegs;
use crate::player::Player;
use crate::prefs::Prefs;
use crate::preview::Preview;
use crate::record::Record;
use crate::reference::References;
use crate::repeat::{Action, Spot};
use crate::rough::{Altered, Hold};
use crate::select::{self, Selecting};
use crate::swap::{self, Swap};
use crate::theme::{self, Icon};
use crate::thumbs::Thumbs;
use crate::timeline::Timeline;
use crate::transform_tool::Way;
use crate::update::Updates;
use crate::{canvas, dialogs, panels, presets, push_tool, timeline};
use anima_core::history::Cursor;
use anima_core::{
    Behavior, Brush, History, IRect, Image, Instance, Layer, Mark, Mask, Project, Shot, StrokeMode, Timing,
};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Tool {
    Brush,
    /// A brush whose pixels are painted fully or not at all.
    Pencil,
    Eraser,
    Smudge,
    Line,
    Shape,
    Fill,
    /// Colours that go over into each other.
    Gradient,
    /// Fills what the pen goes around.
    LassoFill,
    Picker,
    Rect,
    Lasso,
    /// Selects what has the same colour.
    Wand,
    Transform,
    /// Pushes paint along with the pen.
    Push,
    /// Moves whole layers, over time if there are keys.
    Motion,
    /// Moves light table drawings, not the ones on the layer.
    Pegs,
    Camera,
    /// Sets up the perspective of the shot.
    Guide,
    Hand,
}

impl Tool {
    pub const ALL: [(Tool, Icon); 20] = [
        (Tool::Brush, Icon::Brush),
        (Tool::Pencil, Icon::Pencil),
        (Tool::Eraser, Icon::Eraser),
        (Tool::Smudge, Icon::Smudge),
        (Tool::Line, Icon::Line),
        (Tool::Shape, Icon::Shape),
        (Tool::Fill, Icon::Fill),
        (Tool::LassoFill, Icon::LassoFill),
        (Tool::Gradient, Icon::Gradient),
        (Tool::Picker, Icon::Picker),
        (Tool::Rect, Icon::Rect),
        (Tool::Lasso, Icon::Lasso),
        (Tool::Wand, Icon::Wand),
        (Tool::Transform, Icon::Move),
        (Tool::Push, Icon::Push),
        (Tool::Motion, Icon::Motion),
        (Tool::Pegs, Icon::Pegs),
        (Tool::Camera, Icon::Camera),
        (Tool::Guide, Icon::Guide),
        (Tool::Hand, Icon::Hand),
    ];

    pub fn paints(self) -> bool {
        matches!(self, Tool::Brush | Tool::Pencil | Tool::Eraser | Tool::Smudge | Tool::Line)
    }
}

/// What one is doing: there is a switch for it at the top.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash, Default)]
pub enum Mode {
    /// Drawing over time.
    #[default]
    Animate,
    /// Painting on the frame one is on, without a timeline.
    Paint,
    /// Cutting the film together.
    Edit,
}

impl Mode {
    pub const ALL: [Mode; 3] = [Mode::Animate, Mode::Paint, Mode::Edit];

    pub fn label(self) -> &'static str {
        match self {
            Mode::Animate => "Animate",
            Mode::Paint => "Paint",
            Mode::Edit => "Edit",
        }
    }

    pub fn next(self) -> Mode {
        Mode::ALL[(self as usize + 1) % 3]
    }

    /// Whether this tool is of any use here.
    pub fn has(self, tool: Tool) -> bool {
        match self {
            Mode::Paint => !matches!(tool, Tool::Motion | Tool::Pegs | Tool::Camera),
            Mode::Animate => tool != Tool::Wand,
            Mode::Edit => true,
        }
    }
}

/// What the shape tool draws.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Form {
    Free,
    Rect,
    Ellipse,
}

#[derive(Clone)]
pub struct Selection {
    pub mask: Arc<Mask>,
    /// Edges between selected and unselected pixels, in canvas pixels.
    pub outline: Vec<Edge>,
}

#[derive(Clone)]
pub enum Clip {
    Pixels(Arc<Image>),
    /// From one or more layers, the lowest first.
    Drawings(Vec<Row>),
}

/// Drawings copied from one layer.
#[derive(Clone)]
pub struct Row {
    pub name: String,
    /// Frames between the first of all copied drawings and these.
    pub after: u32,
    pub list: Vec<Instance>,
}

/// What has to happen before a drawing can be changed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Prepare {
    Nothing,
    NewDrawing,
    SplitHold,
    /// A new drawing that stays up to this frame, or to the next drawing.
    NewHold(u32),
    /// The blank layer gets one drawing for the whole shot of so many frames.
    WholeShot(u32),
}

/// The drawing an editing tool works on.
#[derive(Clone)]
pub struct Target {
    pub layer: usize,
    pub frame: u32,
    pub prepare: Prepare,
    pub image: Arc<Image>,
}

impl Target {
    pub fn spot(&self) -> Spot {
        Spot(self.layer, self.frame)
    }

    /// Puts a changed picture in its place.
    pub fn put(&self, shot: &mut Shot, image: Arc<Image>) {
        let l = shot.layer_mut(self.layer);
        match self.prepare {
            Prepare::Nothing => {}
            Prepare::NewDrawing => _ = l.new_drawing(self.frame),
            Prepare::SplitHold => _ = l.split_instance(self.frame),
            Prepare::NewHold(until) => {
                l.new_drawing(self.frame);
                if let Some((i, _)) = l.locate(self.frame).filter(|(i, _)| i + 1 == l.instances.len()) {
                    l.set_exposure(i, until.saturating_sub(self.frame).max(1));
                }
            }
            Prepare::WholeShot(len) => l.hold_throughout(len),
        }
        if let Some(i) = l.resolve(self.frame) {
            l.instances[i].image = image;
        }
    }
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
    /// When the time began that egui tells during a frame.
    pub frame_began: Instant,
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
    pub pencil: Brush,
    pub eraser: Brush,
    pub smudge: Brush,
    /// The size and the strength of the push tool.
    pub pusher: Brush,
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
    /// The window that replaces colours.
    pub swap: Option<Swap>,
    pub adjust: Adjusting,
    pub selecting: Selecting,
    pub references: References,
    /// Waits for the clipboard, for so many more frames.
    pub pasting: Option<(PasteTo, u8)>,
    /// Only the clean lines are shown.
    pub lines: Hold,
    pub altered: Altered,
    pub player: Option<Player>,
    pub selection: Option<Selection>,
    /// The transform tool changes every drawing of the layer.
    pub transform_all: bool,
    pub transform_way: Way,
    pub clip: Option<Clip>,
    /// A page to put a drawing aside.
    spare: Arc<Image>,
    /// For "repeat last action".
    pub last_action: Option<Arc<Action>>,
    pub flip: Option<Flipping>,
    /// Outlives the canvas, which starts anew with each project.
    pub reel: crate::canvas::Reel,
    pub pegs: Pegs,
    pub moving: Moving,
    pub record: Record,
    /// Edges of a drawing that tell its perspective.
    pub trace: Option<Trace>,
    pub palettes: Palettes,
    pub graph: Graph,
    pub gradient: crate::gradients::State,
    pub glide: Glide,
    pub colors: Colors,
    pub speaker: Speaker,
    /// Paint mode, as long as the film is not edited.
    pub painting: bool,
    pub dock: Dock,
    /// Edit mode.
    pub film: film::Film,
    pub ai: Ai,
    pub updates: Updates,

    pub files: Files,
    pub dialog: Option<Dialog>,
    pub hide_panels: bool,
    tab_pressed: Option<egui::Modifiers>,
    toasts: Vec<Toast>,
    title: String,
    closing: bool,
}

/// Without a capital at the start. Names in it keep theirs.
fn in_a_sentence(label: &str) -> String {
    let mut c = label.chars();
    c.next().map_or(String::new(), |first| first.to_lowercase().chain(c).collect())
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
            frame_began: Instant::now(),
            frame_times: FrameTimes::new(),
            saved: project.clone(),
            project,
            cursor: Cursor::default(),
            history: History::default(),
            path: None,
            brush: library.starting_brush().clone(),
            pencil: library.starting_pencil(),
            eraser: library.starting_eraser(),
            smudge: Brush::smudge(),
            pusher: push_tool::finger(),
            library,
            tool: Tool::Brush,
            mode: StrokeMode::Color,
            shape: (Form::Free, true),
            hsv: anima_core::color::rgb_to_hsv(prefs.fg),
            prefs,
            canvas: Canvas::default(),
            reel: Default::default(),
            timeline: Timeline::default(),
            thumbs: Thumbs::new(files.ctx.clone()),
            preview: Preview::default(),
            nodes: Nodes::default(),
            groups_open: false,
            swap: None,
            adjust: Adjusting::default(),
            selecting: Selecting::default(),
            references: References::default(),
            pasting: None,
            lines: Hold::default(),
            altered: Altered::default(),
            player: None,
            selection: None,
            transform_all: false,
            transform_way: Way::Free,
            clip: None,
            spare: Arc::new(Image::new()),
            last_action: None,
            flip: None,
            pegs: Pegs::default(),
            moving: Moving::default(),
            record: Record::default(),
            trace: None,
            palettes: Palettes::load(),
            graph: Graph::default(),
            gradient: Default::default(),
            glide: Glide::default(),
            colors: Colors::default(),
            speaker: Speaker::default(),
            painting: false,
            dock: Dock::default(),
            film: film::Film::default(),
            ai: Ai::default(),
            updates: Updates::default(),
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
        film::tidy_cache();
        app.switch_ai();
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
        let shot = self.project.shots[self.cursor.shot].clone();
        let r = f(Arc::make_mut(&mut self.project), &mut self.cursor);
        if let Some(before) = before {
            for name in Arc::make_mut(&mut self.project).follow(&before) {
                self.toast(format!("“{name}” has a timing of its own now"));
            }
        }
        if let Some(i) = self.project.shots.iter().position(|s| s.id == shot.id && s.marks.is_some()) {
            Arc::make_mut(&mut self.project).shot_mut(i).stretch_marks(&shot);
        }
        if !self.project.cuts.is_empty() {
            Arc::make_mut(&mut self.project).follow_shots();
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

    /// Takes back one step. Returns what it was.
    pub fn undo_step(&mut self) -> Option<String> {
        let before = self.project.canvas();
        let label = self.history.undo(&mut self.project, &mut self.cursor)?;
        self.after_step(before);
        self.toast(format!("Undo {}", in_a_sentence(&label)));
        Some(label)
    }

    /// The other way round.
    fn redo_step(&mut self) {
        let before = self.project.canvas();
        if let Some(label) = self.history.redo(&mut self.project, &mut self.cursor) {
            self.after_step(before);
            self.toast(format!("Redo {}", in_a_sentence(&label)));
        }
    }

    fn after_step(&mut self, before: anima_core::IRect) {
        // A scene may have another length than it had then.
        self.follow_scenes();
        self.after_change();
        if before != self.project.canvas() {
            // The project has another size again.
            self.selection = None;
            self.canvas.fit = true;
        }
    }

    /// Keeps everything that points into the document valid.
    fn after_change(&mut self) {
        let p = &self.project;
        let c = &mut self.cursor;
        c.shot = c.shot.min(p.shots.len() - 1);
        c.layer = c.layer.min(p.shots[c.shot].layers.len() - 1);
        self.timeline.range = None;
        self.timeline.picked.keep_with(p.shots[c.shot].layers[c.layer].id);
        self.canvas.float = None;
        self.refresh_sound();
        self.film_changed();
        self.refresh_film_sound();
    }

    /// Replaces the whole document.
    pub fn show_project(&mut self, mut project: Project, path: Option<PathBuf>) {
        if project.film_key == 0 {
            project.film_key = anima_core::film::letter::film_key(path.as_deref());
        }
        self.stop();
        self.canvas = Canvas::default();
        self.timeline = Timeline::default();
        self.selection = None;
        self.flip = None;
        self.pegs = Pegs::default();
        self.record = Record::default();
        self.trace = None;
        self.colors = Colors::default();
        self.preview = Preview::default();
        self.nodes = Nodes::default();
        let editing = self.film.on;
        self.film = film::Film::default();
        self.film.on = editing;
        self.project = Arc::new(project);
        self.saved = self.project.clone();
        self.path = path;
        self.history.clear();
        self.cursor = Cursor::default();
        self.cursor.layer = self.first_paint_layer();
        self.files.recovered = None;
        self.files.opened += 1;
        self.prepare_sounds();
        if self.film.on {
            self.prepare_film();
        }
    }

    pub fn set_keys(&mut self, keys: KeyPrefs) {
        self.prefs.keys = keys;
        // Changing one of the layouts makes a set of one's own.
        self.prefs.update_keys();
        Keymap::new(&self.prefs.keys).install(&self.files.ctx);
    }

    /// Takes another set of keys and puts one's own aside.
    pub fn switch_keys(&mut self, keys: KeyPrefs) {
        self.prefs.switch_keys(keys);
        self.set_keys(self.prefs.keys.clone());
        self.prefs.save();
    }

    /// What people know a command by, also one they made themselves.
    pub fn label(&self, cmd: Cmd) -> String {
        match cmd {
            Cmd::Preset(id) => format!("New layer: {}", self.prefs.layers.get(id).map_or("".into(), presets::title)),
            Cmd::Chain(id) => self.prefs.keys.chain(id).map_or(String::new(), |c| self.chain_name(c)),
            _ => cmd.label().into(),
        }
    }

    pub fn chain_name(&self, c: &Chain) -> String {
        match c.name.trim() {
            "" => c.cmds().map(|c| self.label(c)).collect::<Vec<_>>().join(", "),
            name => name.into(),
        }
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
        self.keep_in_view(|app| {
            app.cursor = Cursor { shot, layer: 0, frame: app.project.shots[shot].range().start };
            app.cursor.layer = app.first_paint_layer();
        });
    }

    pub fn go_to_layer(&mut self, layer: usize) {
        if layer != self.cursor.layer {
            self.commit_float();
            self.cursor.layer = layer;
            self.timeline.range = None;
            self.timeline.picked = Default::default();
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
        self.target_on(self.cursor.layer)
    }

    /// The same on any layer.
    pub fn target_on(&self, layer: usize) -> Result<Target, String> {
        let frame = self.cursor.frame;
        let l = &self.shot().layers[layer];
        if l.folder {
            return Err("This is a folder. Select a layer inside it to draw.".into());
        }
        if l.locked {
            return Err(format!("“{}” is locked", l.name));
        }
        if !self.shot().shown(layer) {
            return Err(format!("“{}” is hidden", l.name));
        }
        if self.place_of(layer).is_some_and(|m| m.invert().is_none()) {
            return Err(format!("“{}” is scaled down to nothing here", l.name));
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
        if self.painting {
            // One paints on what one sees, for as long as it is seen.
            let len = self.shot().len();
            if free && l.instances.len() == 1 && l.instances[0].image.is_blank() {
                let image = l.instances[0].image.clone();
                return Ok(Target { layer, frame, prepare: Prepare::WholeShot(len.max(frame + 1)), image });
            }
            if let Some(i) = l.resolve(frame) {
                return Ok(Target { layer, frame, prepare: Prepare::Nothing, image: l.instances[i].image.clone() });
            }
            if free {
                let image = Arc::new(Image::new());
                return Ok(Target { layer, frame, prepare: Prepare::NewHold(len), image });
            }
        }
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
        self.edit_shot(label, |shot, _| target.put(shot, Arc::new(image)));
    }

    /// What there is to select: all that the camera sees or all of the paper,
    /// and the paint of the current drawing.
    pub fn selectable(&self) -> IRect {
        if self.painting {
            return self.room();
        }
        let drawing = self.layer().resolve(self.cursor.frame).map(|i| self.layer().instances[i].image.tile_bounds());
        let stage = self.project.stage(self.shot());
        let back = self.place_of(self.cursor.layer).and_then(|m| m.invert());
        let stage = back.map_or(stage, |m| m.map_rect(&stage).intersect(&self.project.sheet()));
        drawing.map_or(stage, |d| stage.union(&d))
    }

    pub fn set_selection(&mut self, mask: Option<Mask>) {
        self.selection = mask.filter(|m| !m.is_empty()).map(|m| Selection { outline: outline(&m), mask: Arc::new(m) });
    }

    /// The brush the current tool draws with.
    pub fn active_brush(&self) -> &Brush {
        self.brush_of(self.tool)
    }
    pub fn active_brush_mut(&mut self) -> &mut Brush {
        match self.tool {
            Tool::Pencil => &mut self.pencil,
            Tool::Eraser => &mut self.eraser,
            Tool::Smudge => &mut self.smudge,
            Tool::Push => &mut self.pusher,
            _ => &mut self.brush,
        }
    }

    /// Draws with another brush from the library. The pencil has one of its own.
    pub fn choose_brush(&mut self, b: &Arc<Brush>) {
        match self.tool {
            Tool::Pencil => (self.pencil, self.library.pencil) = (Brush::clone(b), Some(b.clone())),
            _ => (self.brush, self.library.current) = (Brush::clone(b), Some(b.clone())),
        }
    }

    pub fn set_color(&mut self, rgb: [f32; 3]) {
        self.prefs.fg = rgb;
        self.hsv = anima_core::color::rgb_to_hsv_near(rgb, self.hsv);
    }

    // ---- Messages ---------------------------------------------------------

    /// The messages that are there now.
    #[cfg(test)]
    pub fn said(&self) -> Vec<String> {
        self.toasts.iter().map(|t| t.text.clone()).collect()
    }

    pub fn toast(&mut self, text: impl Into<String>) {
        self.push_toast(text.into(), false);
    }
    /// For what changes several times in a row: the last message that began
    /// the same way makes room for this one.
    pub fn toast_about(&mut self, what: &str, now: &str) {
        self.toasts.retain(|t| !t.text.starts_with(what));
        self.toast(format!("{what}: {now}"));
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
        self.stop_film();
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

    /// Around and around, or once. What plays goes on, but its sound has to know.
    pub fn toggle_loop(&mut self) {
        self.prefs.loop_playback = !self.prefs.loop_playback;
        let now = self.files.ctx.input(|i| i.time);
        if self.player.as_mut().is_some_and(|p| p.go_on(self.cursor, now)) {
            self.play_sound();
        }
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
            Cmd::Around(a) => self.prefs.around == a,
            Cmd::NodeEditor => self.nodes.open,
            Cmd::Groups => self.groups_open,
            Cmd::Notes => self.film.notes.open,
            Cmd::ReplaceColors => self.swap.is_some(),
            Cmd::RoughEraser => self.tool == Tool::Eraser && self.prefs.rough.erase,
            Cmd::Lines => self.lines.on(),
            Cmd::ShowGuide => self.prefs.guides.show,
            Cmd::SnapGuide => self.prefs.guides.snap,
            Cmd::MatchGuide => self.trace.is_some(),
            Cmd::Record => self.record.armed,
            Cmd::CameraKey => self.shot().camera.has_key(self.cursor.frame as i32),
            Cmd::MotionKey => self.on_motion_key(),
            Cmd::StillLayers => self.canvas.at_home,
            Cmd::MotionGraph => self.graph.open,
            Cmd::Peek => self.final_on(),
            Cmd::HidePanels => self.hide_panels,
            Cmd::ClipLayer => self.layer().clip,
            Cmd::Go(mode) => self.now() == mode,
            Cmd::Dock => self.prefs.dock.on,
            Cmd::Panel(p) => self.prefs.dock.on && self.prefs.dock.is_open(p),
            Cmd::Film(d) => self.is_on_film(d),
            _ => false,
        }
    }

    pub fn can(&self, cmd: Cmd) -> bool {
        match (cmd, cmd.place()) {
            (Cmd::Film(d), _) => return self.film.on && self.can_film(d),
            (Cmd::Copy | Cmd::Cut, _) if self.film.on => return !self.film.selected.is_empty(),
            (Cmd::Paste, _) if self.film.on => return self.film.can_paste(),
            (Cmd::Deselect, _) if self.film.on => return true,
            (_, commands::Place::Draw) if self.film.on => return false,
            (_, commands::Place::Animate) if self.now() != Mode::Animate => return false,
            (_, commands::Place::Paint) if self.now() != Mode::Paint => return false,
            _ => {}
        }
        let l = self.layer();
        match cmd {
            Cmd::Undo => self.history.undo_label().is_some() || self.canvas.touched(),
            Cmd::Redo => self.history.redo_label().is_some(),
            // Other apps may have something on the clipboard.
            Cmd::Paste | Cmd::PasteOver => true,
            Cmd::Deselect | Cmd::InvertSelection | Cmd::Selected(_) => self.selection.is_some(),
            Cmd::Confirm => self.canvas.touched(),
            Cmd::ClearMarks => self.shot().marks.is_some(),
            Cmd::Letters => self.has_letters(),
            Cmd::DeleteShot => self.project.shots.len() > 1,
            Cmd::PrevShot => self.cursor.shot > 0,
            Cmd::NextShot => self.cursor.shot + 1 < self.project.shots.len(),
            Cmd::MovePegs => self.pegs.on || self.pegs.any_moved(),
            Cmd::PrevCameraKey => self.shot().camera.prev_key(self.cursor.frame as i32).is_some_and(|f| f >= 0),
            Cmd::NextCameraKey => self.shot().camera.next_key(self.cursor.frame as i32).is_some(),
            Cmd::ResetCamera => !self.shot().camera.is_untouched(),
            Cmd::RemoveGuide => self.shot().guide.is_some(),
            // Without a camera it begins to use one. In Paint one sees it all.
            Cmd::LookThrough => !self.painting,
            Cmd::PrevMotionKey
            | Cmd::NextMotionKey
            | Cmd::ClearMotionKeys
            | Cmd::ResetMotion
            | Cmd::ClearMotion
            | Cmd::CopyMotion
            | Cmd::PasteMotion
            | Cmd::BakeMotion
            | Cmd::StillLayers => self.can_motion(cmd),
            Cmd::NewColorLayer => l.coloring.is_none(),
            Cmd::CarryColors => l.coloring.is_some(),
            Cmd::Preset(id) => self.prefs.layers.get(id).is_some(),
            Cmd::CopyToSpare | Cmd::SwapSpare | Cmd::BrushFromDrawing => !l.folder,
            Cmd::SplitDrawing
            | Cmd::SplitLayer
            | Cmd::InsertDrawing
            | Cmd::MarkAs(_)
            | Cmd::NewDrawing
            | Cmd::DuplicateDrawing
            | Cmd::DeleteDrawing
            | Cmd::RemoveDrawing
            | Cmd::Longer
            | Cmd::Shorter
            | Cmd::Copy
            | Cmd::Cut
            | Cmd::Clear
            | Cmd::ClearRough => !self.drawn().is_empty(),
            Cmd::MergeDown => l.folder || self.cursor.layer > 0 || self.several(),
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
            | Cmd::LockTiming => self.drawn().iter().any(|i| self.shot().layers[*i].coloring.is_none()),
            Cmd::MatchBelow => !l.folder && l.coloring.is_none(),
            _ => true,
        }
    }

    /// The drawings of the current layer that commands about timing act on.
    pub fn chosen(&self) -> Option<std::ops::RangeInclusive<usize>> {
        self.chosen_on(self.cursor.layer)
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
                | Cmd::FrameAll
                | Cmd::FrameSelected
                | Cmd::FitView
                | Cmd::ActualSize
                | Cmd::ZoomIn
                | Cmd::ZoomOut
                | Cmd::FlipView
                | Cmd::RotateLeft
                | Cmd::RotateRight
                | Cmd::ResetRotation
                | Cmd::LookThrough
                | Cmd::Around(_)
                | Cmd::NextAround
                | Cmd::PrevAround
                | Cmd::NodeEditor
                | Cmd::StillLayers
                | Cmd::MotionGraph
                | Cmd::Groups
                | Cmd::Notes
                | Cmd::ReplaceColors
                | Cmd::Dock
                | Cmd::Panel(_)
        );
        if self.run_writing(cmd) {
            return;
        }
        if self.film.on && self.run_editing(cmd, ctx) {
            return;
        }
        if (self.player.is_some() || self.film.play.is_some()) && !goes_on {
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
            Cmd::ImportStoryboard => self.pick_storyboard(),
            Cmd::ImportSound => self.pick_sound(),
            Cmd::ImportBrushes => self.pick_brushes(),
            Cmd::ResizeProject => self.open_resize(),
            Cmd::ProjectSettings => self.dialog = Some(Dialog::Settings(dialogs::Settings::new(&self.project))),
            Cmd::Quit => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            Cmd::Chain(id) => {
                let Some(chain) = self.prefs.keys.chain(id).cloned() else { return };
                let mark = self.history.mark();
                chain.cmds().for_each(|c| self.run(c, ctx));
                self.history.join(mark, &self.chain_name(&chain));
            }
            Cmd::EditMode => self.go(self.now().next()),
            Cmd::Go(mode) => self.go(mode),
            Cmd::Dock => self.prefs.dock.on = !self.prefs.dock.on,
            Cmd::Panel(p) => self.toggle_panel(p),
            // See `run_editing`.
            Cmd::Film(_) => {}
            Cmd::Curve(act) => self.graph_act(ctx, act),
            Cmd::Node(act) => self.node_act(ctx, act),
            Cmd::Shortcuts => self.dialog = Some(Dialog::Shortcuts(Default::default())),
            Cmd::Update => self.show_updates(),
            Cmd::ConnectAi => self.dialog = Some(Dialog::ConnectAi(Setup::new())),

            Cmd::Undo => {
                if self.cancel_float() {
                    return;
                }
                self.undo_step();
            }
            Cmd::Redo => {
                self.cancel_float();
                self.redo_step();
            }
            Cmd::Repeat => self.repeat(),
            Cmd::Copy => self.copy(ctx),
            Cmd::Cut => {
                self.copy(ctx);
                self.clear("Cut");
            }
            Cmd::Paste => self.ask_to_paste(PasteTo::Drawing { over: self.prefs.overwrite }, ctx),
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
                if self.shot().camera.has_key(frame as i32) {
                    self.toggle_camera_key();
                } else {
                    self.toast("The camera has no key here. Choose another tool to clear drawings.");
                }
            }
            Cmd::Clear | Cmd::DeleteDrawing if self.tool == Tool::Motion => {
                if self.on_motion_key() {
                    self.motion_command(Cmd::MotionKey);
                } else {
                    self.toast("The layer has no key here. Choose another tool to clear drawings.");
                }
            }
            Cmd::Clear => {
                self.clear("Clear");
                self.last_action = Some(Arc::new(Action::Clear));
            }
            Cmd::ClearRough => self.clear_rough(),
            Cmd::Retouch(effect) => self.retouch(effect),
            Cmd::LastFilter => self.last_filter(),
            Cmd::ReplaceColors => {
                self.swap = match self.swap {
                    Some(_) => None,
                    None => Some(Swap::new(self)),
                }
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
            Cmd::Reselect => self.select_again(),
            Cmd::SelectPaint => self.select_paint(self.cursor.layer, canvas::Combine::Replace),
            Cmd::Selected(edge) => self.open_edging(edge),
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
            Cmd::Distort | Cmd::Warp => {
                self.run(Cmd::Use(Tool::Transform), ctx);
                self.refresh_float();
                self.set_transform_way(if cmd == Cmd::Warp { Way::Warp } else { Way::Distort });
            }
            Cmd::Confirm => self.commit_float(),
            Cmd::Cancel => {
                let ready = std::mem::take(&mut self.record.armed);
                if ready || self.trace.take().is_some() || self.leave_shape() || self.gradient.last.take().is_some() {
                    return;
                }
                if !self.cancel_float() && self.timeline.range.take().is_none() {
                    if self.several() {
                        self.only_layer(layer);
                    } else {
                        self.selection = None;
                    }
                }
            }

            Cmd::Use(tool) => {
                if tool != Tool::Transform {
                    self.commit_float();
                }
                self.tool = tool;
                self.trace = None;
                self.record.armed &= matches!(tool, Tool::Motion | Tool::Camera);
                if tool == Tool::Guide {
                    self.begin_guide();
                }
            }
            Cmd::ShowGuide | Cmd::SnapGuide | Cmd::MatchGuide | Cmd::RemoveGuide => self.guide_command(cmd),
            Cmd::Record => self.arm_recording(),
            Cmd::Shape(form, filled) => {
                self.commit_float();
                (self.tool, self.shape) = (Tool::Shape, (form, filled));
            }
            Cmd::Mode(mode) => {
                self.mode = mode;
                let paints = [Tool::Brush, Tool::Pencil, Tool::Line, Tool::Shape, Tool::Gradient, Tool::LassoFill];
                if !paints.contains(&self.tool) {
                    self.commit_float();
                    self.tool = Tool::Brush;
                }
                self.toast(format!("Paint mode: {}", mode.label()));
            }
            Cmd::BrushFromDrawing => self.brush_from_drawing(),
            Cmd::RoughEraser => self.rough_eraser(),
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

            Cmd::DefaultColors => {
                self.set_color([0.0; 3]);
                self.prefs.bg = [1.0; 3];
            }
            Cmd::Opacity(percent) => {
                let b = self.active_brush_mut();
                b.opacity = percent as f32 / 100.0;
                self.toast(format!("Opacity {percent} %"));
            }
            Cmd::FillFront | Cmd::FillBack => {
                self.commit_float();
                if let Some(t) = self.paint_target(false) {
                    self.act(Action::FillAll { back: cmd == Cmd::FillBack }, &t);
                }
            }

            Cmd::NewDrawing
            | Cmd::InsertDrawing
            | Cmd::DuplicateDrawing
            | Cmd::SplitDrawing
            | Cmd::DeleteDrawing
            | Cmd::RemoveDrawing
            | Cmd::Longer
            | Cmd::Shorter
            | Cmd::MarkAs(_) => self.drawing_command(cmd),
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
                self.select_drawings(anchor.min(to)..=anchor.max(to));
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

            Cmd::CarryColors => self.carry_colors(),
            Cmd::LayerPresets => self.dialog = Some(Dialog::Presets(presets::Editor::new(0))),
            Cmd::SavePreset => self.save_preset(),
            Cmd::NewLayer
            | Cmd::Preset(_)
            | Cmd::NewColorLayer
            | Cmd::NewFolder
            | Cmd::GroupLayer
            | Cmd::DuplicateLayer
            | Cmd::DeleteLayer
            | Cmd::SplitLayer
            | Cmd::MergeDown
            | Cmd::ClipLayer
            | Cmd::ToggleLayer
            | Cmd::RenameLayer
            | Cmd::SoloLayer
            | Cmd::ShowAllLayers
            | Cmd::LayerLight
            | Cmd::MoveLayerUp
            | Cmd::MoveLayerDown
            | Cmd::PickLayer
            | Cmd::LayerUp
            | Cmd::LayerDown
            | Cmd::AddLayerUp
            | Cmd::AddLayerDown
            | Cmd::SelectLayers => self.layer_command(cmd),

            Cmd::NewShot => self.new_shot(),
            Cmd::DuplicateShot => self.duplicate_shots(),
            Cmd::DeleteShot => self.delete_shots(),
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

            Cmd::FrameAll | Cmd::FrameSelected => self.frame_view(ctx, cmd == Cmd::FrameSelected),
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
            Cmd::MotionKey
            | Cmd::PrevMotionKey
            | Cmd::NextMotionKey
            | Cmd::ClearMotionKeys
            | Cmd::ResetMotion
            | Cmd::ClearMotion
            | Cmd::CopyMotion
            | Cmd::PasteMotion
            | Cmd::BakeMotion => self.motion_command(cmd),
            Cmd::MotionGraph => self.graph.open = !self.graph.open,
            Cmd::StillLayers => {
                self.commit_float();
                self.canvas.at_home = !self.canvas.at_home;
            }
            Cmd::Groups => self.groups_open = !self.groups_open,
            Cmd::Notes => self.film.notes.open = !self.film.notes.open,
            Cmd::Letters => self.show_letters(),
            Cmd::LookThrough => {
                if !self.camera_in_use() {
                    self.tool = Tool::Camera;
                }
                self.canvas.switch_view();
            }
            Cmd::Around(a) => self.set_around(a),
            Cmd::NextAround => self.set_around(self.prefs.around.step(1)),
            Cmd::PrevAround => self.set_around(self.prefs.around.step(-1)),
            Cmd::HidePanels => self.hide_panels = !self.hide_panels,
            Cmd::FullScreen => {
                let on = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!on));
            }

            Cmd::Flip | Cmd::Peek | Cmd::Lines | Cmd::Pan | Cmd::Zoom | Cmd::Rotate | Cmd::Size => {}
        }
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
        let brush = self.library.save_preset(&brush);
        self.commit_float();
        if self.tool != Tool::Pencil {
            self.tool = Tool::Brush;
        }
        self.choose_brush(&brush);
        self.toast("Made a brush and put it under your presets");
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

    /// The panels and the canvas for drawing. Returns where the canvas is.
    fn show_drawing(&mut self, ui: &mut egui::Ui, ctx: &egui::Context) -> egui::Rect {
        self.update_flip(ctx);
        self.update_preview(ctx);
        self.update_lines(ctx);
        self.advance_playback(ctx);

        if !self.hide_panels {
            panels::menu_bar(self, ui);
            panels::options_bar(self, ui);
            if self.graph.open && !self.painting {
                graph::show(self, ui);
            }
            if !self.painting {
                timeline::show(self, ui);
            }
            panels::tool_strip(self, ui);
            if self.painting {
                dock::show(self, ui);
            } else if self.nodes.open {
                nodes::show(self, ui);
            } else {
                panels::side_panel(self, ui);
            }
        }
        if !self.painting {
            groups::window(self, ctx);
        }
        film::notes::window(self, ctx);
        swap::window(self, ctx);
        adjust::window(self, ctx);
        select::window(self, ctx);
        canvas::show(self, ui)
    }

    /// Nothing has to be answered before one can move around.
    fn free_to_glide(&self, ctx: &egui::Context) -> bool {
        self.dialog.is_none() && !egui::Popup::is_any_open(ctx) && !dropper::waiting(ctx)
    }

    pub fn finish_quit(&mut self, ctx: &egui::Context) {
        self.closing = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, ctx: &egui::Context, raw: &mut egui::RawInput) {
        let typing = ctx.egui_wants_keyboard_input();
        ctx.data_mut(|d| d.insert_temp(crate::commands::typing(), typing));
        // Tab is a key like any other; do not let it wander through the widgets.
        if self.dialog.is_none() && !typing {
            raw.events.retain(|e| match e {
                egui::Event::Key { key: egui::Key::Tab, pressed, modifiers, .. } if !modifiers.command => {
                    self.tab_pressed = pressed.then_some(*modifiers).or(self.tab_pressed);
                    false
                }
                _ => true,
            });
        }
        if !typing {
            raw.events.iter_mut().for_each(crate::keys::pad_point);
        }
        let free = self.free_to_glide(ctx);
        self.glide.filter(ctx, raw, &self.prefs.keys.hand, free);
    }

    fn logic(&mut self, ctx: &egui::Context, _: &mut eframe::Frame) {
        self.frame_began = Instant::now();
        // Neither has to wait until somebody looks at the window again.
        self.finish_jobs(ctx);
        self.watch_scenes();
        self.watch_letters();
        self.serve_ai(ctx);
        #[cfg(target_os = "macos")]
        if crate::quit::asked() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if let (Some(times), Some(t)) = (&mut self.frame_times, frame.info().cpu_usage) {
            times.add(t);
        }
        self.thumbs.begin_frame(&ctx);
        self.library.poll(&ctx);

        let keys = Keymap::get(&ctx);
        ctx.input(|i| keys.note(i));
        if self.dialog.is_none() {
            self.node_keys(&ctx);
            self.graph_keys(&ctx);
            self.adjust_keys(&ctx);
            self.edging_keys(&ctx);
            self.wait_for_clipboard(&ctx);
            for cmd in commands::pressed(&ctx) {
                self.run(cmd, &ctx);
            }
            #[cfg(target_os = "macos")]
            for cmd in crate::appmenu::chosen() {
                self.run(cmd, &ctx);
            }
            if let Some(m) = self.tab_pressed.take() {
                if !self.node_tab(&ctx, m) {
                    keys.find(egui::Key::Tab, m).into_iter().for_each(|cmd| self.run(cmd, &ctx));
                }
            }
        }
        let area = match self.film.on {
            true => film::show(self, ui),
            false => self.show_drawing(ui, &ctx),
        };
        dialogs::show(self, &ctx);
        self.glide.cursor(&ctx, &self.prefs.keys.hand, self.free_to_glide(&ctx));
        if !self.film.on {
            self.shape_bar(&ctx);
            self.check_gradient();
            self.gradient_window(&ctx);
        }
        self.show_tasks(&ctx, area);
        self.show_toasts(&ctx, area);
        self.take_dropped_files(&ctx);
        self.autosave(&ctx);
        self.keep_up_to_date(&ctx);
        self.open_picker(frame);

        // Another button may still hold something.
        if ctx.input(|i| i.pointer.any_released() && !i.pointer.any_down()) {
            self.history.seal();
        }
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            self.finish_what_goes_on();
            if self.dirty() {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                self.ask_then(After::Quit);
            } else {
                self.closing = true;
            }
        }
        self.update_title(&ctx);
        self.report_sound_errors();
        #[cfg(target_os = "macos")]
        crate::quit::unsaved((self.dirty() || self.film.is_in_the_middle()) && !self.closing);
    }

    fn on_exit(&mut self) {
        self.ai = Ai::default();
        self.prefs.updates.trouble = self.updates.install().err();
        self.prefs.save();
        self.library.save();
        self.leave_recovery();
        self.updates.open_again(self.path.as_deref());
    }

    fn clear_color(&self, _: &egui::Visuals) -> [f32; 4] {
        theme::CANVAS.to_normalized_gamma_f32()
    }
}

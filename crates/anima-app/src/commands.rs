//! Every command in one table: menus, buttons, tooltips and shortcuts are all
//! generated from it.

use crate::app::{App, Form, Tool};
use crate::keys::{self, Keymap};
use anima_core::{Mark, StrokeMode};
use egui::{Key, KeyboardShortcut, Modifiers};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Cmd {
    New,
    Open,
    Save,
    SaveAs,
    Export,
    ImportPictures,
    ImportPhotoshop,
    ImportTvpaint,
    ImportSound,
    ImportBrushes,
    ProjectSettings,
    Quit,

    Undo,
    Redo,
    Repeat,
    Cut,
    Copy,
    Paste,
    Clear,
    PasteOver,
    CutToLayer,
    CopyToLayer,
    SelectAll,
    Deselect,
    InvertSelection,
    ClearRough,
    ReplaceColors,
    CopyToSpare,
    SwapSpare,
    Confirm,
    Cancel,

    Use(Tool),
    /// A shape, and whether it is filled.
    Shape(Form, bool),
    Mode(StrokeMode),
    Bigger,
    Smaller,
    SwapColors,
    RoughEraser,
    BrushFromDrawing,

    NewDrawing,
    InsertDrawing,
    DuplicateDrawing,
    SplitDrawing,
    DeleteDrawing,
    RemoveDrawing,
    Longer,
    Shorter,
    SetExposure,
    RepeatDrawings,
    Stretch,
    JoinSame,
    ReverseDrawings,
    SelectDrawings,
    MarkAs(Mark),
    PrevDrawing,
    NextDrawing,
    PrevKey,
    NextKey,
    SelectBack,
    SelectForward,
    PrevFrame,
    NextFrame,
    FirstFrame,
    LastFrame,
    Play,
    PreviewAround,
    OnionSkin,
    MovePegs,
    MarkIn,
    MarkOut,
    ClearMarks,

    NewLayer,
    /// A new layer made with the preset of this number.
    Preset(u32),
    LayerPresets,
    SavePreset,
    NewColorLayer,
    CarryColors,
    NewFolder,
    GroupLayer,
    DuplicateLayer,
    DuplicateStructure,
    DuplicateStructureBelow,
    MatchBelow,
    LockTiming,
    DeleteLayer,
    RenameLayer,
    SplitLayer,
    MergeDown,
    ClipLayer,
    ToggleLayer,
    SoloLayer,
    ShowAllLayers,
    LayerLight,
    LayerUp,
    LayerDown,
    AddLayerUp,
    AddLayerDown,
    SelectLayers,
    MoveLayerUp,
    MoveLayerDown,
    PickLayer,

    NewShot,
    DuplicateShot,
    DeleteShot,
    SplitShot,
    PrevShot,
    NextShot,
    CameraKey,
    PrevCameraKey,
    NextCameraKey,
    ResetCamera,
    LookThrough,
    NodeEditor,
    Groups,

    FitView,
    ActualSize,
    ZoomIn,
    ZoomOut,
    FlipView,
    RotateLeft,
    RotateRight,
    ResetRotation,
    HidePanels,
    FullScreen,
    /// Several commands in one, by the number of the set.
    Chain(u32),
    Shortcuts,

    // These work while the key is held down.
    Flip,
    Peek,
    Lines,
    Pan,
    Zoom,
    Rotate,
    Size,
}

const N: Modifiers = Modifiers::NONE;
const C: Modifiers = Modifiers::COMMAND;
const S: Modifiers = Modifiers::SHIFT;

const CS: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
const CA: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);

const fn k(m: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(m, key)
}

use Cmd::*;

/// (section, commands). Copy, cut and paste arrive as system events and are
/// listed here only for display.
pub const TABLE: &[(&str, &[(Cmd, &str, &[KeyboardShortcut])])] = &[
    (
        "File",
        &[
            (New, "New project…", &[k(C, Key::N)]),
            (Open, "Open…", &[k(C, Key::O)]),
            (Save, "Save", &[k(C, Key::S)]),
            (SaveAs, "Save as…", &[k(CS, Key::S)]),
            (Export, "Export…", &[k(CS, Key::E)]),
            (ImportPictures, "Import pictures as a layer…", &[k(C, Key::I)]),
            (ImportPhotoshop, "Import Photoshop file as layers…", &[]),
            (ImportTvpaint, "Import TVPaint project…", &[]),
            (ImportSound, "Import sound…", &[]),
            (ImportBrushes, "Import Photoshop brushes…", &[]),
            (ProjectSettings, "Project settings…", &[]),
            (Quit, "Quit", &[k(C, Key::Q)]),
        ],
    ),
    (
        "Edit",
        &[
            (Undo, "Undo", &[k(C, Key::Z)]),
            (Redo, "Redo", &[k(CS, Key::Z), k(C, Key::Y)]),
            (Repeat, "Repeat last action", &[k(N, Key::Enter)]),
            (Cut, "Cut", &[k(C, Key::X)]),
            (Copy, "Copy", &[k(C, Key::C)]),
            (Paste, "Paste", &[k(C, Key::V)]),
            (PasteOver, "Paste over what is there", &[k(CS, Key::V)]),
            (CutToLayer, "Cut to a new layer", &[k(CS, Key::X)]),
            (CopyToLayer, "Copy to a new layer", &[k(CS, Key::C)]),
            (Clear, "Clear drawing or selection", &[k(N, Key::Delete), k(N, Key::Backspace)]),
            (ClearRough, "Clear rough lines", &[k(CA, Key::B)]),
            (ReplaceColors, "Replace colours…", &[k(CA, Key::R)]),
            (SelectAll, "Select all", &[k(C, Key::A)]),
            (Deselect, "Deselect", &[k(C, Key::D)]),
            (InvertSelection, "Invert selection", &[k(CS, Key::I)]),
            (CopyToSpare, "Copy drawing to the spare page", &[k(S, Key::J)]),
            (SwapSpare, "Swap drawing with the spare page", &[k(N, Key::J)]),
            (Confirm, "Apply transform", &[]),
            (Cancel, "Cancel", &[k(N, Key::Escape)]),
        ],
    ),
    (
        "Tools",
        &[
            (Use(Tool::Brush), "Brush", &[k(N, Key::B)]),
            (Use(Tool::Eraser), "Eraser", &[k(N, Key::E)]),
            (Use(Tool::Smudge), "Smudge", &[k(N, Key::S)]),
            (Use(Tool::Line), "Line", &[k(N, Key::U)]),
            (Use(Tool::Shape), "Shape", &[k(N, Key::A)]),
            (Use(Tool::Fill), "Fill", &[k(N, Key::G)]),
            (Use(Tool::Picker), "Colour picker (hold Alt)", &[k(N, Key::I)]),
            (Use(Tool::Rect), "Rectangle selection", &[k(N, Key::M)]),
            (Use(Tool::Lasso), "Lasso selection", &[k(N, Key::L)]),
            (Use(Tool::Transform), "Move and transform", &[k(N, Key::V)]),
            (Use(Tool::Pegs), "Shift and trace", &[k(N, Key::Q)]),
            (Use(Tool::Camera), "Camera", &[k(S, Key::C)]),
            (Use(Tool::Hand), "Pan", &[k(N, Key::H)]),
            (Bigger, "Bigger brush", &[k(N, Key::CloseBracket)]),
            (Smaller, "Smaller brush", &[k(N, Key::OpenBracket)]),
            (SwapColors, "Swap colours", &[k(N, Key::X)]),
            (RoughEraser, "Eraser for rough lines only", &[k(S, Key::B)]),
            (BrushFromDrawing, "Brush from drawing or selection", &[k(C, Key::B)]),
        ],
    ),
    (
        "Animation",
        &[
            (NewDrawing, "New drawing", &[k(N, Key::N)]),
            (InsertDrawing, "Insert a drawing before this one", &[k(S, Key::N)]),
            (DuplicateDrawing, "Duplicate drawing", &[k(N, Key::D)]),
            (SplitDrawing, "Split drawing here", &[k(N, Key::K)]),
            (DeleteDrawing, "Delete drawing, keep timing", &[k(S, Key::Delete), k(S, Key::Backspace)]),
            (RemoveDrawing, "Delete drawing, close gap", &[k(C, Key::Delete), k(C, Key::Backspace)]),
            (Longer, "Hold one frame longer", &[k(N, Key::Equals), k(N, Key::Plus)]),
            (Shorter, "Hold one frame shorter", &[k(N, Key::Minus)]),
            (SetExposure, "Type the exposure", &[k(S, Key::E)]),
            (RepeatDrawings, "Repeat drawings…", &[k(CS, Key::R)]),
            (Stretch, "Stretch to a length…", &[k(CS, Key::T)]),
            (JoinSame, "Join identical neighbours", &[]),
            (ReverseDrawings, "Reverse drawings", &[]),
            (SelectDrawings, "Select all drawings of the layer", &[k(CS, Key::A)]),
            (MarkAs(Mark::Key), "Mark as key", &[k(N, Key::Num1)]),
            (MarkAs(Mark::Breakdown), "Mark as breakdown", &[k(N, Key::Num2)]),
            (MarkAs(Mark::Inbetween), "Mark as in-between", &[k(N, Key::Num3)]),
            (MarkAs(Mark::Fix), "Mark to fix", &[k(N, Key::Num4)]),
            (PrevDrawing, "Previous drawing", &[k(N, Key::Comma)]),
            (NextDrawing, "Next drawing", &[k(N, Key::Period)]),
            (PrevKey, "Previous key", &[k(S, Key::Comma)]),
            (NextKey, "Next key", &[k(S, Key::Period)]),
            (SelectBack, "Select one more drawing to the left", &[k(S, Key::ArrowLeft)]),
            (SelectForward, "Select one more drawing to the right", &[k(S, Key::ArrowRight)]),
            (PrevFrame, "Previous frame", &[k(N, Key::ArrowLeft)]),
            (NextFrame, "Next frame", &[k(N, Key::ArrowRight)]),
            (FirstFrame, "First frame", &[k(N, Key::Home)]),
            (LastFrame, "Last frame", &[k(N, Key::End)]),
            (Play, "Play / stop", &[k(N, Key::P), k(S, Key::Space)]),
            (PreviewAround, "Play the drawings around this one", &[k(N, Key::W)]),
            (OnionSkin, "Light table (onion skin)", &[k(N, Key::O)]),
            (MovePegs, "Use shifted light table drawings", &[k(S, Key::Q)]),
            (MarkIn, "Mark in", &[k(S, Key::I)]),
            (MarkOut, "Mark out", &[k(S, Key::O)]),
            (ClearMarks, "Clear in and out", &[k(S, Key::X)]),
        ],
    ),
    (
        "Layer",
        &[
            (NewLayer, "New layer", &[k(CS, Key::N)]),
            (LayerPresets, "Edit layer presets…", &[]),
            (SavePreset, "Save this layer as a preset…", &[]),
            (NewColorLayer, "New colour layer for these lines", &[]),
            (CarryColors, "Carry colour marks to the next drawings", &[]),
            (NewFolder, "New folder", &[]),
            (GroupLayer, "Put layers in a folder", &[k(C, Key::G)]),
            (DuplicateLayer, "Duplicate layer", &[k(C, Key::J)]),
            (DuplicateStructure, "Duplicate structure above", &[k(CS, Key::D)]),
            (DuplicateStructureBelow, "Duplicate structure below", &[]),
            (MatchBelow, "Match timing of the layer below", &[]),
            (LockTiming, "Lock / unlock timing", &[]),
            (DeleteLayer, "Delete layer", &[k(CS, Key::Delete), k(CS, Key::Backspace)]),
            (RenameLayer, "Rename layer", &[k(C, Key::R)]),
            (SplitLayer, "Split layer here", &[k(S, Key::K)]),
            (MergeDown, "Merge down / merge selected", &[k(C, Key::E)]),
            (ClipLayer, "Clip to layer below", &[k(CS, Key::G)]),
            (ToggleLayer, "Show / hide layer", &[k(S, Key::H)]),
            (SoloLayer, "Show only these layers", &[]),
            (ShowAllLayers, "Show all layers", &[]),
            (LayerLight, "Keep layer on the light table", &[k(C, Key::L)]),
            (LayerUp, "Layer above", &[k(N, Key::ArrowUp)]),
            (LayerDown, "Layer below", &[k(N, Key::ArrowDown)]),
            (AddLayerUp, "Select the layer above as well", &[k(S, Key::ArrowUp)]),
            (AddLayerDown, "Select the layer below as well", &[k(S, Key::ArrowDown)]),
            (SelectLayers, "Select all layers", &[k(CA, Key::A)]),
            (MoveLayerUp, "Move layer up", &[k(C, Key::ArrowUp)]),
            (MoveLayerDown, "Move layer down", &[k(C, Key::ArrowDown)]),
            (Groups, "Groups…", &[]),
            (PickLayer, "Go to the layer under the pointer", &[k(S, Key::V)]),
        ],
    ),
    (
        "Shot",
        &[
            (NewShot, "New shot", &[]),
            (DuplicateShot, "Duplicate shot", &[]),
            (DeleteShot, "Delete shot", &[]),
            (SplitShot, "Split shot here", &[k(CS, Key::K)]),
            (PrevShot, "Previous shot", &[k(N, Key::PageUp)]),
            (NextShot, "Next shot", &[k(N, Key::PageDown)]),
            (CameraKey, "Set / remove camera key", &[k(S, Key::D)]),
            (PrevCameraKey, "Previous camera key", &[]),
            (NextCameraKey, "Next camera key", &[]),
            (ResetCamera, "Reset camera", &[]),
            (NodeEditor, "Compositor", &[k(S, Key::G), k(S, Key::F3)]),
        ],
    ),
    (
        "View",
        &[
            (FitView, "Fit in window", &[k(C, Key::Num0)]),
            (ActualSize, "Actual pixels", &[k(C, Key::Num1)]),
            (ZoomIn, "Zoom in", &[k(C, Key::Equals), k(C, Key::Plus)]),
            (ZoomOut, "Zoom out", &[k(C, Key::Minus)]),
            (FlipView, "Flip view", &[k(N, Key::F)]),
            (RotateLeft, "Turn left by 15°", &[k(S, Key::PageDown)]),
            (RotateRight, "Turn right by 15°", &[k(S, Key::PageUp)]),
            (ResetRotation, "Reset rotation", &[k(S, Key::R)]),
            (LookThrough, "Look through the camera", &[k(S, Key::T)]),
            (HidePanels, "Hide panels", &[k(N, Key::Tab)]),
            (FullScreen, "Full screen", &[k(N, Key::F11)]),
            (Shortcuts, "Keyboard shortcuts…", &[k(N, Key::F1)]),
        ],
    ),
    (
        HELD,
        &[
            (Flip, "Flip: tap, or hold and move the pen", &[k(N, Key::Z)]),
            (Peek, "Final picture: hold to see it, tap to keep it on", &[k(N, Key::Y)]),
            (Lines, "Lines without the rough: hold to see them, tap to keep it on", &[k(N, Key::Num0)]),
            (Pan, "Pan", &[k(N, Key::Space)]),
            (Zoom, "Zoom by dragging", &[k(C, Key::Space)]),
            (Rotate, "Rotate the paper", &[k(N, Key::R)]),
            (Size, "Change the size of the brush by dragging", &[k(N, Key::C)]),
        ],
    ),
    (
        PAINT,
        &[
            (Mode(StrokeMode::Color), "Paint normally", &[k(N, Key::F2)]),
            (Mode(StrokeMode::Behind), "Paint behind", &[k(N, Key::F3)]),
            (Mode(StrokeMode::Erase), "Paint: erase", &[k(N, Key::F4)]),
            (Mode(StrokeMode::Shade), "Paint: shade", &[k(N, Key::F5)]),
            (Mode(StrokeMode::Light), "Paint: light", &[k(N, Key::F6)]),
            (Mode(StrokeMode::Recolor), "Paint: recolour", &[k(N, Key::F7)]),
            (Mode(StrokeMode::Smudge), "Paint: smudge", &[k(N, Key::F8)]),
            (Shape(Form::Free, true), "Filled freehand shape", &[]),
            (Shape(Form::Free, false), "Closed freehand line", &[]),
            (Shape(Form::Rect, true), "Filled rectangle", &[]),
            (Shape(Form::Rect, false), "Rectangle", &[]),
            (Shape(Form::Ellipse, true), "Filled ellipse", &[]),
            (Shape(Form::Ellipse, false), "Ellipse", &[]),
        ],
    ),
];

/// Sections without a menu: the first needs a key, the second is in the
/// options of the tools.
pub const HELD: &str = "Hold the key";
pub const PAINT: &str = "Paint modes and shapes";

fn all() -> impl Iterator<Item = &'static (Cmd, &'static str, &'static [KeyboardShortcut])> {
    TABLE.iter().flat_map(|(_, list)| list.iter())
}

impl Cmd {
    /// Name in the preferences file.
    pub fn id(self) -> String {
        format!("{self:?}")
    }

    /// The other way round.
    pub fn from_id(id: &str) -> Option<Cmd> {
        all().map(|e| e.0).find(|c| c.id() == id).or_else(|| {
            let (name, number) = id.strip_suffix(')')?.split_once('(')?;
            match name {
                "Preset" => Some(Preset(number.parse().ok()?)),
                "Chain" => Some(Chain(number.parse().ok()?)),
                _ => None,
            }
        })
    }

    /// Whether it can be one of several that run after each other.
    pub fn can_chain(self) -> bool {
        !self.is_held() && !matches!(self, Chain(_) | Confirm | Quit)
    }

    /// Empty for those that people made themselves: see [`App::label`].
    pub fn label(self) -> &'static str {
        all().find(|e| e.0 == self).map_or("", |e| e.1)
    }

    pub fn shortcut(self, ctx: &egui::Context) -> String {
        Keymap::get(ctx).of(self).first().map_or(String::new(), |k| keys::shown(k, ctx))
    }

    /// Label plus shortcut, for tooltips.
    pub fn tip(self, ctx: &egui::Context) -> String {
        match self.shortcut(ctx) {
            s if s.is_empty() => self.label().to_owned(),
            s => format!("{}  ({s})", self.label()),
        }
    }

    /// Commands that make sense to repeat while the key is held.
    fn repeats(self) -> bool {
        matches!(
            self,
            Undo | Redo
                | Bigger
                | Smaller
                | Longer
                | Shorter
                | PrevDrawing
                | NextDrawing
                | PrevKey
                | NextKey
                | PrevCameraKey
                | NextCameraKey
                | SelectBack
                | SelectForward
                | PrevFrame
                | NextFrame
                | LayerUp
                | LayerDown
                | AddLayerUp
                | AddLayerDown
                | RotateLeft
                | RotateRight
                | ZoomIn
                | ZoomOut
        )
    }

    /// Held keys are looked at where they matter instead of being run.
    pub fn is_held(self) -> bool {
        matches!(self, Flip | Peek | Lines | Pan | Zoom | Rotate | Size)
    }
}

/// Commands triggered by this frame's key presses.
pub fn pressed(ctx: &egui::Context) -> Vec<Cmd> {
    if ctx.egui_wants_keyboard_input() {
        return Vec::new();
    }
    let map = Keymap::get(ctx);
    // Escape closes an open menu and nothing else.
    let menu = egui::Popup::is_any_open(ctx);
    ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Copy => map.find(Key::C, C).or(Some(Copy)),
                // Windows turns Shift + Delete into this as well.
                egui::Event::Cut if i.modifiers.shift && !i.modifiers.command => map.find(Key::Delete, S),
                egui::Event::Cut => map.find(Key::X, C).or(Some(Cut)),
                egui::Event::Paste(_) | egui::Event::PasteImage(_) => map.find(Key::V, C).or(Some(Paste)),
                egui::Event::Key { key, pressed: true, repeat, modifiers, .. } => {
                    map.find(*key, *modifiers).filter(|c| !repeat || c.repeats())
                }
                _ => None,
            })
            .filter(|c| !c.is_held() && !(menu && *c == Cancel))
            .collect()
    })
}

/// Menu entry for a command.
pub fn item(app: &mut App, ui: &mut egui::Ui, cmd: Cmd) {
    let button = egui::Button::new(cmd.label()).shortcut_text(cmd.shortcut(ui.ctx()));
    let button = button.selected(app.is_on(cmd));
    if ui.add_enabled(app.can(cmd), button).clicked() {
        ui.close();
        app.run(cmd, ui.ctx());
    }
}

/// Icon button for a command.
pub fn icon(app: &mut App, ui: &mut egui::Ui, cmd: Cmd, icon: crate::theme::Icon, size: f32) -> egui::Response {
    let tip = cmd.tip(ui.ctx());
    let on = app.is_on(cmd);
    let enabled = app.can(cmd);
    let r = ui.add_enabled_ui(enabled, |ui| crate::theme::icon_button(ui, icon, size, on, &tip)).inner;
    if r.clicked() {
        app.run(cmd, ui.ctx());
    }
    r
}

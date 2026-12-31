//! Every command in one table: menus, buttons, tooltips and shortcuts are all
//! generated from it.

use crate::adjust::Effect;
use crate::app::{App, Form, Mode as Work, Tool};
use crate::around::{self, Surround};
use crate::dock;
use crate::film::{self, Do};
use crate::graph;
use crate::keys::{self, Keymap};
use crate::nodes;
use crate::select::Edge;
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
    ImportStoryboard,
    ImportSound,
    ImportBrushes,
    ProjectSettings,
    ResizeProject,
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
    Reselect,
    /// Everything that is painted on the layer.
    SelectPaint,
    Selected(Edge),
    ClearRough,
    ReplaceColors,
    /// An adjustment or a filter.
    Retouch(Effect),
    LastFilter,
    CopyToSpare,
    SwapSpare,
    Distort,
    Warp,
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
    Notes,
    Letters,
    ShowGuide,
    SnapGuide,
    MatchGuide,
    RemoveGuide,
    /// The next drag is a move that is recorded.
    Record,

    MotionKey,
    PrevMotionKey,
    NextMotionKey,
    ClearMotionKeys,
    /// The curves between the keys.
    MotionGraph,
    /// Shows layers where they were drawn.
    StillLayers,
    CopyMotion,
    PasteMotion,
    ResetMotion,
    ClearMotion,
    BakeMotion,

    /// All that belongs to the view under the pointer.
    FrameAll,
    /// Only what is selected there.
    FrameSelected,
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
    ConnectAi,
    Update,
    /// On to the next mode.
    EditMode,
    Go(Work),
    /// The panels on the right while painting.
    Dock,
    Panel(dock::Panel),
    /// Black and white.
    DefaultColors,
    /// Of the brush, in percent.
    Opacity(u8),
    FillFront,
    FillBack,
    /// The colour around the canvas.
    Around(Surround),
    NextAround,
    PrevAround,
    /// Something that is done to the film.
    Film(Do),
    /// Something for the graph while the pointer is over it.
    Curve(graph::Act),
    /// The same for the compositor.
    Node(nodes::Act),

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
const A: Modifiers = Modifiers::ALT;
const AS: Modifiers = Modifiers::ALT.plus(Modifiers::SHIFT);

/// Where a command works. The same key can mean one thing while drawing and
/// another while editing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Place {
    /// While animating and while painting.
    Draw,
    /// What has to do with time.
    Animate,
    Paint,
    Edit,
    Both,
    /// With the pointer over the graph.
    Graph,
    /// With the pointer over the compositor.
    Nodes,
}

impl Place {
    /// Places whose keys come before those of the rest of the program, so that
    /// they can mean something else there.
    pub fn is_apart(self) -> bool {
        matches!(self, Place::Edit | Place::Graph | Place::Nodes)
    }
}

const fn k(m: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(m, key)
}

use Cmd::*;

pub type Section = (&'static str, &'static [(Cmd, &'static str, &'static [KeyboardShortcut])]);

/// (section, commands). Copy, cut and paste arrive as system events and are
/// listed here only for display.
pub const TABLE: &[Section] = &[
    (
        "File",
        &[
            (New, "New project…", &[k(C, Key::N)]),
            (Open, "Open…", &[k(C, Key::O)]),
            (Save, "Save", &[k(C, Key::S)]),
            (SaveAs, "Save as…", &[k(CS, Key::S)]),
            (ImportPictures, "Import pictures as a layer…", &[k(C, Key::I)]),
            (ImportPhotoshop, "Import Photoshop file as layers…", &[]),
            (ImportSound, "Import sound…", &[]),
            (ImportTvpaint, "Import TVPaint project…", &[]),
            (ImportStoryboard, "Import Storyboard Pro project…", &[]),
            (ImportBrushes, "Import Photoshop brushes…", &[]),
            (Export, "Export…", &[k(CS, Key::E)]),
            (Letters, "What films have sent…", &[]),
            (ProjectSettings, "Project settings…", &[]),
            (ResizeProject, "Resize project…", &[]),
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
            (FillFront, "Fill with the colour", &[k(A, Key::Backspace), k(A, Key::Delete)]),
            (FillBack, "Fill with the background colour", &[k(C, Key::Backspace), k(C, Key::Delete)]),
            (ClearRough, "Clear rough lines", &[k(CA, Key::B)]),
            (ReplaceColors, "Replace colours…", &[k(CA, Key::R)]),
            (CopyToSpare, "Copy drawing to the spare page", &[k(S, Key::J)]),
            (SwapSpare, "Swap drawing with the spare page", &[k(N, Key::J)]),
            (Distort, "Distort: pull the corners", &[]),
            (Warp, "Warp: bend it like a sheet", &[]),
            (Confirm, "Apply transform", &[]),
            (Cancel, "Cancel", &[k(N, Key::Escape)]),
        ],
    ),
    (
        "Select",
        &[
            (SelectAll, "Select all", &[k(C, Key::A)]),
            (Deselect, "Deselect", &[k(C, Key::D)]),
            (InvertSelection, "Invert selection", &[k(CS, Key::I)]),
            (Reselect, "Select again", &[k(CS, Key::D)]),
            (SelectPaint, "Select what is painted", &[]),
            (Selected(Edge::Feather), "Feather…", &[k(S, Key::F6)]),
            (Selected(Edge::Grow), "Grow…", &[]),
            (Selected(Edge::Shrink), "Shrink…", &[]),
            (SelectDrawings, "Select all drawings of the layer", &[k(CS, Key::A)]),
            (SelectBack, "Select one more drawing to the left", &[k(S, Key::ArrowLeft)]),
            (SelectForward, "Select one more drawing to the right", &[k(S, Key::ArrowRight)]),
            (SelectLayers, "Select all layers", &[k(CA, Key::A)]),
            (AddLayerUp, "Select the layer above as well", &[k(S, Key::ArrowUp)]),
            (AddLayerDown, "Select the layer below as well", &[k(S, Key::ArrowDown)]),
        ],
    ),
    (
        "Image",
        &[
            (Retouch(Effect::Hue), "Hue and saturation…", &[k(C, Key::U)]),
            (Retouch(Effect::Brightness), "Brightness and contrast…", &[]),
            (Retouch(Effect::Levels), "Levels…", &[k(C, Key::L)]),
            (Retouch(Effect::Curves), "Curves…", &[k(C, Key::M)]),
            (Retouch(Effect::Balance), "Colour balance…", &[k(C, Key::B)]),
            (Retouch(Effect::GradientMap), "Gradient map…", &[]),
            (Retouch(Effect::Invert), "Invert colours", &[k(C, Key::I)]),
            (Retouch(Effect::Desaturate), "Desaturate", &[k(CS, Key::U)]),
        ],
    ),
    (
        "Filter",
        &[
            (LastFilter, "Last filter again", &[k(CA, Key::F)]),
            (Retouch(Effect::SoftBlur), "Soft blur…", &[]),
            (Retouch(Effect::DirectionalBlur), "Directional blur…", &[]),
            (Retouch(Effect::ZoomBlur), "Zoom blur…", &[]),
            (Retouch(Effect::LensBlur), "Lens blur…", &[]),
            (Retouch(Effect::Sharpen), "Sharpen…", &[]),
            (Retouch(Effect::Noise), "Noise…", &[]),
        ],
    ),
    (
        "Tools",
        &[
            (Use(Tool::Brush), "Brush", &[k(N, Key::B)]),
            (Use(Tool::Pencil), "Pencil: hard edges only", &[k(N, Key::T)]),
            (Use(Tool::Eraser), "Eraser", &[k(N, Key::E)]),
            (Use(Tool::Smudge), "Smudge", &[k(N, Key::S)]),
            (Use(Tool::Line), "Line", &[k(N, Key::U)]),
            (Use(Tool::Shape), "Shape", &[k(N, Key::A)]),
            (Use(Tool::Fill), "Fill", &[k(N, Key::G)]),
            (Use(Tool::LassoFill), "Lasso fill", &[k(S, Key::L)]),
            (Use(Tool::Gradient), "Gradient", &[k(S, Key::F)]),
            (
                Use(Tool::Picker),
                if cfg!(target_os = "macos") { "Colour picker (hold Option)" } else { "Colour picker (hold Alt)" },
                &[k(N, Key::I)],
            ),
            (Use(Tool::Rect), "Rectangle selection", &[k(N, Key::M)]),
            (Use(Tool::Lasso), "Lasso selection", &[k(N, Key::L)]),
            (Use(Tool::Wand), "Wand: select by colour", &[k(N, Key::W)]),
            (Use(Tool::Transform), "Move and transform", &[k(N, Key::V), k(C, Key::T)]),
            (Use(Tool::Push), "Push lines into place", &[k(S, Key::U)]),
            (Use(Tool::Motion), "Move and animate whole layers", &[k(S, Key::M)]),
            (Use(Tool::Pegs), "Shift and trace", &[k(N, Key::Q)]),
            (Use(Tool::Camera), "Camera", &[k(S, Key::C)]),
            (Use(Tool::Guide), "Perspective", &[k(S, Key::P)]),
            (Use(Tool::Hand), "Pan", &[k(N, Key::H)]),
        ],
    ),
    (
        "Brush",
        &[
            (Bigger, "Bigger brush", &[k(N, Key::CloseBracket)]),
            (Smaller, "Smaller brush", &[k(N, Key::OpenBracket)]),
            (SwapColors, "Swap colours", &[k(N, Key::X)]),
            (DefaultColors, "Black and white", &[k(N, Key::D)]),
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
            (MarkAs(Mark::Key), "Mark as key", &[k(N, Key::Num1)]),
            (MarkAs(Mark::Breakdown), "Mark as breakdown", &[k(N, Key::Num2)]),
            (MarkAs(Mark::Inbetween), "Mark as in-between", &[k(N, Key::Num3)]),
            (MarkAs(Mark::Fix), "Mark to fix", &[k(N, Key::Num4)]),
            (OnionSkin, "Light table (onion skin)", &[k(N, Key::O)]),
            (MovePegs, "Use shifted light table drawings", &[k(S, Key::Q)]),
        ],
    ),
    (
        "Playback",
        &[
            (Play, "Play / stop", &[k(N, Key::P), k(S, Key::Space)]),
            (PreviewAround, "Play the drawings around this one", &[k(N, Key::W)]),
            (PrevDrawing, "Previous drawing", &[k(N, Key::Comma)]),
            (NextDrawing, "Next drawing", &[k(N, Key::Period)]),
            (PrevKey, "Previous key", &[k(S, Key::Comma)]),
            (NextKey, "Next key", &[k(S, Key::Period)]),
            (PrevFrame, "Previous frame", &[k(N, Key::ArrowLeft)]),
            (NextFrame, "Next frame", &[k(N, Key::ArrowRight)]),
            (FirstFrame, "First frame", &[k(C, Key::Home)]),
            (LastFrame, "Last frame", &[k(N, Key::End), k(C, Key::End)]),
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
            (NewFolder, "New folder", &[]),
            (DuplicateLayer, "Duplicate layer", &[k(C, Key::J)]),
            (DuplicateStructure, "Duplicate structure above", &[k(CS, Key::D)]),
            (DuplicateStructureBelow, "Duplicate structure below", &[]),
            (RenameLayer, "Rename layer", &[k(C, Key::R)]),
            (GroupLayer, "Put layers in a folder", &[k(C, Key::G)]),
            (DeleteLayer, "Delete layer", &[k(CS, Key::Delete), k(CS, Key::Backspace)]),
            (SplitLayer, "Split layer here", &[k(S, Key::K)]),
            (MergeDown, "Merge down / merge selected", &[k(C, Key::E)]),
            (ClipLayer, "Clip to layer below", &[k(CS, Key::G)]),
            (MatchBelow, "Match timing of the layer below", &[]),
            (LockTiming, "Lock / unlock timing", &[]),
            (CarryColors, "Carry colour marks to the next drawings", &[]),
            (ToggleLayer, "Show / hide layer", &[k(S, Key::H)]),
            (SoloLayer, "Show only these layers", &[]),
            (ShowAllLayers, "Show all layers", &[]),
            (LayerLight, "Keep layer on the light table", &[k(C, Key::L)]),
            (MoveLayerUp, "Move layer up", &[k(C, Key::ArrowUp)]),
            (MoveLayerDown, "Move layer down", &[k(C, Key::ArrowDown)]),
            (LayerUp, "Layer above", &[k(N, Key::ArrowUp)]),
            (LayerDown, "Layer below", &[k(N, Key::ArrowDown)]),
            (PickLayer, "Go to the layer under the pointer", &[k(S, Key::V)]),
            (Groups, "Groups…", &[]),
        ],
    ),
    (
        "Motion",
        &[
            (Record, "Record a move with the pen", &[k(S, Key::W)]),
            (MotionKey, "Set / remove layer key", &[k(S, Key::A)]),
            (PrevMotionKey, "Previous layer key", &[k(A, Key::Comma)]),
            (NextMotionKey, "Next layer key", &[k(A, Key::Period)]),
            (ClearMotionKeys, "Remove all layer keys", &[]),
            (CopyMotion, "Copy motion", &[]),
            (PasteMotion, "Paste motion", &[]),
            (ResetMotion, "Put the layer back here", &[]),
            (ClearMotion, "Remove motion", &[]),
            (BakeMotion, "Turn motion into drawings…", &[]),
            (StillLayers, "Show layers without motion", &[]),
        ],
    ),
    (
        "Shot",
        &[
            (NewShot, "New shot", &[]),
            (DuplicateShot, "Duplicate shot", &[]),
            (SplitShot, "Split shot here", &[k(CS, Key::K)]),
            (DeleteShot, "Delete shot", &[]),
            (PrevShot, "Previous shot", &[k(N, Key::PageUp)]),
            (NextShot, "Next shot", &[k(N, Key::PageDown)]),
            (CameraKey, "Set / remove camera key", &[k(S, Key::D)]),
            (PrevCameraKey, "Previous camera key", &[]),
            (NextCameraKey, "Next camera key", &[]),
            (ResetCamera, "Reset camera", &[]),
        ],
    ),
    (
        "View",
        &[
            (ZoomIn, "Zoom in", &[k(C, Key::Equals), k(C, Key::Plus)]),
            (ZoomOut, "Zoom out", &[k(C, Key::Minus)]),
            (FitView, "Fit in window", &[k(C, Key::Num0)]),
            (ActualSize, "Actual pixels", &[k(C, Key::Num1)]),
            (FrameAll, "Show all of what is under the pointer", &[k(N, Key::Home)]),
            (FrameSelected, "Show what is selected there", &[k(N, keys::PAD_POINT), k(S, Key::Home)]),
            (FlipView, "Flip view", &[k(N, Key::F)]),
            (RotateLeft, "Turn left by 15°", &[k(S, Key::PageDown)]),
            (RotateRight, "Turn right by 15°", &[k(S, Key::PageUp)]),
            (ResetRotation, "Reset rotation", &[k(S, Key::R)]),
            (LookThrough, "Look through the camera", &[k(S, Key::T)]),
            // With Space held down, see `around`.
            (NextAround, "Next colour around the canvas", &[]),
            (PrevAround, "Previous colour around the canvas", &[]),
            (Around(Surround::Black), "Around the canvas: black", &[]),
            (Around(Surround::Dark), "Around the canvas: dark grey", &[]),
            (Around(Surround::Grey), "Around the canvas: grey", &[]),
            (Around(Surround::Middle), "Around the canvas: medium grey", &[]),
            (Around(Surround::Light), "Around the canvas: light grey", &[]),
            (Around(Surround::White), "Around the canvas: white", &[]),
            (Around(Surround::Blue), "Around the canvas: blue", &[]),
            (ShowGuide, "Show the perspective guide", &[k(C, Key::Semicolon)]),
            (SnapGuide, "Draw along the guide", &[k(CS, Key::Semicolon)]),
            (MatchGuide, "Match the guide to the drawing", &[]),
            (RemoveGuide, "Remove the guide", &[]),
            (Notes, "Notes…", &[]),
        ],
    ),
    (
        "Window",
        &[
            (Go(Work::Animate), "Animate", &[k(CA, Key::Num1)]),
            (Go(Work::Paint), "Paint", &[k(CA, Key::Num2)]),
            (Go(Work::Edit), "Edit", &[k(CA, Key::Num3)]),
            (EditMode, "Next mode", &[k(S, Key::Tab)]),
            (NodeEditor, "Compositor", &[k(S, Key::G), k(S, Key::F3)]),
            (MotionGraph, "Graph of the motion", &[k(S, Key::F6)]),
            (Dock, "Panels on the right", &[]),
            (Panel(dock::Panel::Colour), "Colour", &[]),
            (Panel(dock::Panel::Reference), "Reference", &[]),
            (Panel(dock::Panel::Brushes), "Brushes", &[]),
            (Panel(dock::Panel::Layers), "Layers", &[]),
            (HidePanels, "Hide panels", &[k(N, Key::Tab)]),
            (FullScreen, "Full screen", &[k(N, Key::F11)]),
        ],
    ),
    (
        "Help",
        &[
            (Shortcuts, "Keyboard shortcuts…", &[k(N, Key::F1)]),
            (ConnectAi, "Connect AI apps…", &[]),
            (Update, "Look for updates…", &[]),
        ],
    ),
    (
        CUTTING,
        &[
            (Film(Do::Use(film::Tool::Select)), "Select and move", &[k(N, Key::V)]),
            (Film(Do::Use(film::Tool::After)), "Select everything after", &[k(N, Key::A)]),
            (Film(Do::Use(film::Tool::Ripple)), "Ripple: trim, and the rest moves along", &[k(N, Key::B)]),
            (Film(Do::Use(film::Tool::Roll)), "Roll: move the cut between two clips", &[k(N, Key::N)]),
            (Film(Do::Use(film::Tool::Stretch)), "Stretch: faster or slower", &[k(N, Key::R)]),
            (Film(Do::Use(film::Tool::Razor)), "Razor: cut in two", &[k(N, Key::C)]),
            (Film(Do::Use(film::Tool::Slip)), "Slip: another part of the clip", &[k(N, Key::Y)]),
            (Film(Do::Use(film::Tool::Slide)), "Slide: move between its neighbours", &[k(N, Key::U)]),
            (Film(Do::Use(film::Tool::Punch)), "Punch in: draw a frame on the picture", &[k(N, Key::P)]),
            (Film(Do::Use(film::Tool::Hand)), "Hand", &[k(N, Key::H)]),
            (Film(Do::Use(film::Tool::Zoom)), "Zoom the timeline", &[k(N, Key::Z)]),
        ],
    ),
    (
        "Clip",
        &[
            (Film(Do::Draw), "Draw on this shot", &[k(N, Key::Enter)]),
            (Film(Do::Match), "Open the source at this frame", &[k(N, Key::F)]),
            (Film(Do::Split), "Split here", &[k(C, Key::K)]),
            (Film(Do::SplitAll), "Split all tracks here", &[k(CS, Key::K)]),
            (Film(Do::TrimStart), "Trim the start to the playhead", &[k(N, Key::Q)]),
            (Film(Do::TrimEnd), "Trim the end to the playhead", &[k(N, Key::W)]),
            (Film(Do::Extend), "Bring the selected edge to the playhead", &[k(N, Key::E)]),
            (Film(Do::EdgeBack), "Selected edge one frame back", &[k(C, Key::ArrowLeft)]),
            (Film(Do::EdgeForward), "Selected edge one frame on", &[k(C, Key::ArrowRight)]),
            (Film(Do::Left), "Move one frame to the left", &[k(A, Key::ArrowLeft)]),
            (Film(Do::Right), "Move one frame to the right", &[k(A, Key::ArrowRight)]),
            (Film(Do::FarLeft), "Move five frames to the left", &[k(AS, Key::ArrowLeft)]),
            (Film(Do::FarRight), "Move five frames to the right", &[k(AS, Key::ArrowRight)]),
            (Film(Do::Up), "Move one track up", &[k(A, Key::ArrowUp)]),
            (Film(Do::Down), "Move one track down", &[k(A, Key::ArrowDown)]),
            (Film(Do::Speed), "Speed and length…", &[k(C, Key::R)]),
            (Film(Do::Reverse), "Play backwards", &[]),
            (Film(Do::Freeze), "Freeze from here on", &[k(CS, Key::F)]),
            (Film(Do::Whole), "Follow the length of the shot or scene again", &[]),
            (Film(Do::BreakUp), "Break up into its shots", &[k(C, Key::B)]),
            (Film(Do::Together), "Put back as one clip", &[]),
            (Film(Do::Note), "Note about this shot…", &[k(S, Key::N)]),
            (Film(Do::Dissolve), "Dissolve at the cut", &[k(C, Key::D)]),
            (Film(Do::ResetZoom), "Take the punch-in away", &[]),
            (Film(Do::Louder), "Louder", &[k(N, Key::CloseBracket)]),
            (Film(Do::Quieter), "Quieter", &[k(N, Key::OpenBracket)]),
            (Film(Do::Detach), "Give the sound a clip of its own", &[]),
            (Film(Do::Link), "Link / unlink", &[k(C, Key::L)]),
            (Film(Do::Enable), "Switch clip on / off", &[k(S, Key::E)]),
            (Film(Do::PasteInsert), "Paste, the rest moves along", &[k(CS, Key::V)]),
            (Film(Do::Delete), "Delete, leave a gap", &[k(N, Key::Delete), k(N, Key::Backspace)]),
            (Film(Do::RippleDelete), "Delete, close the gap", &[k(S, Key::Delete), k(S, Key::Backspace)]),
            (Film(Do::Here), "Select the clip at the playhead", &[k(N, Key::D)]),
        ],
    ),
    (
        "Film",
        &[
            (Film(Do::Insert), "Insert here, the rest moves along", &[k(N, Key::Comma)]),
            (Film(Do::Overwrite), "Put over what is here", &[k(N, Key::Period)]),
            (Film(Do::Append), "Add at the end", &[k(S, Key::Period)]),
            (Film(Do::Lift), "Lift from in to out, leave a gap", &[k(N, Key::Semicolon)]),
            (Film(Do::Extract), "Take out from in to out, close the gap", &[k(N, Key::Quote)]),
            (Film(Do::NewShot), "New empty shot here", &[k(CS, Key::N)]),
            (Film(Do::AddMissing), "Add the shots that are missing", &[]),
            (Film(Do::Title), "New title", &[k(C, Key::T)]),
            (Film(Do::Record), "Record your voice", &[k(S, Key::R)]),
            (Film(Do::AddVideo), "New picture track", &[]),
            (Film(Do::AddAudio), "New sound track", &[]),
            (Film(Do::Marker), "Marker", &[k(N, Key::M)]),
            (Film(Do::PrevMarker), "Previous marker", &[k(CS, Key::M)]),
            (Film(Do::NextMarker), "Next marker", &[k(S, Key::M)]),
            (Film(Do::Import), "Import sounds, pictures, movies and scenes…", &[k(C, Key::I)]),
            (Film(Do::Send), "Send to Premiere / Resolve…", &[]),
            (Film(Do::Tell), "Send to the scenes…", &[]),
            (Film(Do::Looks), "Final look", &[k(S, Key::Y)]),
            (Film(Do::AddNew), "Add what is new in the scenes", &[]),
            (Film(Do::Version), "Duplicate this edit", &[]),
            (Film(Do::Linked), "Linked clips are selected together", &[]),
            (Film(Do::Snap), "Snap to cuts and markers", &[k(N, Key::S)]),
            (Film(Do::Mixer), "Mixer", &[k(N, Key::G)]),
            (Film(Do::ZoomIn), "Zoom in", &[k(N, Key::Equals), k(N, Key::Plus)]),
            (Film(Do::ZoomOut), "Zoom out", &[k(N, Key::Minus)]),
            (Film(Do::ZoomFit), "Show the whole film", &[k(N, Key::Backslash)]),
        ],
    ),
    (
        FILM_PLAYBACK,
        &[
            (Film(Do::Play), "Play / stop", &[k(N, Key::Space)]),
            (Film(Do::Back), "Play backwards, again for faster", &[k(N, Key::J)]),
            (Film(Do::Halt), "Stop", &[k(N, Key::K)]),
            (Film(Do::Forward), "Play forwards, again for faster", &[k(N, Key::L)]),
            (Film(Do::Loop), "Loop playback", &[]),
            (Film(Do::PrevFrame), "Previous frame", &[k(N, Key::ArrowLeft)]),
            (Film(Do::NextFrame), "Next frame", &[k(N, Key::ArrowRight)]),
            (Film(Do::Back5), "Five frames back", &[k(S, Key::ArrowLeft)]),
            (Film(Do::Forward5), "Five frames on", &[k(S, Key::ArrowRight)]),
            (Film(Do::PrevCut), "Previous cut", &[k(N, Key::ArrowUp)]),
            (Film(Do::NextCut), "Next cut", &[k(N, Key::ArrowDown)]),
            (Film(Do::Start), "Start", &[k(C, Key::Home)]),
            (Film(Do::End), "End", &[k(N, Key::End), k(C, Key::End)]),
            (Film(Do::MarkIn), "Mark in", &[k(N, Key::I)]),
            (Film(Do::MarkOut), "Mark out", &[k(N, Key::O)]),
            (Film(Do::MarkClip), "Mark in and out around the clip", &[k(N, Key::X)]),
            (Film(Do::ClearMarks), "Clear in and out", &[k(CS, Key::X)]),
            (Film(Do::GoToIn), "Go to in", &[k(S, Key::I)]),
            (Film(Do::GoToOut), "Go to out", &[k(S, Key::O)]),
        ],
    ),
    (
        GRAPH,
        &[
            (Curve(graph::Act::Interpolation), "How it goes on to the next key…", &[k(N, Key::T)]),
            (Curve(graph::Act::Handles), "Kind of handles…", &[k(N, Key::V)]),
            (Curve(graph::Act::Beyond), "Before the first and after the last key…", &[k(S, Key::E)]),
            (Curve(graph::Act::Move), "Move keys (X or Y: only that way)", &[k(N, Key::G)]),
            (Curve(graph::Act::Scale), "Scale keys (X or Y: only that way)", &[k(N, Key::S)]),
            (Curve(graph::Act::Duplicate), "Duplicate keys and move them", &[k(S, Key::D)]),
            (Curve(graph::Act::Add), "Add keys at the playhead", &[k(N, Key::I)]),
            (Curve(graph::Act::Delete), "Delete keys", &[k(N, Key::X), k(N, Key::Delete), k(N, Key::Backspace)]),
            (Curve(graph::Act::Box), "Select with a box", &[k(N, Key::B)]),
            (Curve(graph::Act::All), "Select all keys, or none", &[k(N, Key::A), k(C, Key::A)]),
            (Curve(graph::Act::Nothing), "Select nothing", &[k(A, Key::A)]),
            (Curve(graph::Act::Invert), "Select the other keys instead", &[k(C, Key::I)]),
            (Curve(graph::Act::Earlier), "Select all keys up to the playhead", &[k(N, Key::OpenBracket)]),
            (Curve(graph::Act::Later), "Select all keys from the playhead on", &[k(N, Key::CloseBracket)]),
            (Curve(graph::Act::Hide), "Hide curves", &[k(N, Key::H)]),
            (Curve(graph::Act::HideOthers), "Hide the other curves", &[k(S, Key::H)]),
            (Curve(graph::Act::ShowAll), "Show all curves again", &[k(A, Key::H)]),
        ],
    ),
    (
        NODES,
        &[
            (Node(nodes::Act::Add), "Add a node…", &[k(S, Key::A)]),
            (Node(nodes::Act::Move), "Move nodes", &[k(N, Key::G)]),
            (Node(nodes::Act::Duplicate), "Duplicate nodes", &[k(S, Key::D)]),
            (Node(nodes::Act::Delete), "Delete nodes", &[k(N, Key::X), k(N, Key::Delete), k(N, Key::Backspace)]),
            (Node(nodes::Act::Mute), "Switch nodes on / off", &[k(N, Key::M)]),
            (Node(nodes::Act::Fold), "Fold nodes", &[k(N, Key::H)]),
            (Node(nodes::Act::Rename), "Rename a node", &[k(N, Key::F2)]),
            (Node(nodes::Act::Frame), "Put a frame around nodes", &[k(C, Key::J)]),
            (Node(nodes::Act::Group), "Make a node group", &[k(C, Key::G)]),
            (Node(nodes::Act::Ungroup), "Take a node group apart", &[k(CA, Key::G)]),
            (Node(nodes::Act::Open), "Open a node group, or leave it", &[k(N, Key::Tab)]),
            (Node(nodes::Act::All), "Select all nodes, or none", &[k(N, Key::A), k(C, Key::A)]),
            (Node(nodes::Act::Nothing), "Select nothing", &[k(A, Key::A)]),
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
            (Mode(StrokeMode::Blend), "Paint: blend", &[k(N, Key::F9)]),
            (Shape(Form::Free, true), "Filled freehand shape", &[]),
            (Shape(Form::Free, false), "Closed freehand line", &[]),
            (Shape(Form::Rect, true), "Filled rectangle", &[]),
            (Shape(Form::Rect, false), "Rectangle", &[]),
            (Shape(Form::Ellipse, true), "Filled ellipse", &[]),
            (Shape(Form::Ellipse, false), "Ellipse", &[]),
            (Opacity(10), "Opacity 10 %", &[k(N, Key::Num1)]),
            (Opacity(20), "Opacity 20 %", &[k(N, Key::Num2)]),
            (Opacity(30), "Opacity 30 %", &[k(N, Key::Num3)]),
            (Opacity(40), "Opacity 40 %", &[k(N, Key::Num4)]),
            (Opacity(50), "Opacity 50 %", &[k(N, Key::Num5)]),
            (Opacity(60), "Opacity 60 %", &[k(N, Key::Num6)]),
            (Opacity(70), "Opacity 70 %", &[k(N, Key::Num7)]),
            (Opacity(80), "Opacity 80 %", &[k(N, Key::Num8)]),
            (Opacity(90), "Opacity 90 %", &[k(N, Key::Num9)]),
            (Opacity(100), "Opacity 100 %", &[k(N, Key::Num0)]),
        ],
    ),
];

/// What Edit mode has under the headings Tools and Playback.
pub const CUTTING: &str = "Cutting tools";
pub const FILM_PLAYBACK: &str = "Film playback";

/// With the pointer over one of these.
pub const GRAPH: &str = "Graph";
pub const NODES: &str = "Compositor";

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

    pub fn place(self) -> Place {
        match self {
            Film(_) => Place::Edit,
            Curve(_) => Place::Graph,
            Node(_) => Place::Nodes,
            New | Open | Save | SaveAs | Export | ImportTvpaint | ImportStoryboard | ProjectSettings
            | ResizeProject | Letters | Quit => Place::Both,
            Undo | Redo | Cut | Copy | Paste | SelectAll | Deselect | Cancel => Place::Both,
            FrameAll | FrameSelected => Place::Both,
            HidePanels | FullScreen | Shortcuts | ConnectAi | Update | EditMode | Go(_) => Place::Both,
            Dock | Panel(_) | DefaultColors | Opacity(_) | FillFront | FillBack => Place::Paint,
            Retouch(_) | LastFilter => Place::Paint,
            Use(Tool::Wand) | Reselect | SelectPaint | Selected(_) => Place::Paint,
            // There is no time while painting.
            Use(Tool::Motion | Tool::Pegs | Tool::Camera) | Lines => Place::Animate,
            ImportSound | PasteOver | SelectDrawings | SelectBack | SelectForward => Place::Animate,
            NewDrawing | InsertDrawing | DuplicateDrawing | SplitDrawing | DeleteDrawing | RemoveDrawing => {
                Place::Animate
            }
            Longer | Shorter | SetExposure | RepeatDrawings | Stretch | JoinSame | ReverseDrawings => Place::Animate,
            MarkAs(_) | OnionSkin | MovePegs | Flip | Play | PreviewAround => Place::Animate,
            PrevDrawing | NextDrawing | PrevKey | NextKey | PrevFrame | NextFrame | FirstFrame | LastFrame => {
                Place::Animate
            }
            MarkIn | MarkOut | ClearMarks => Place::Animate,
            Preset(_) | LayerPresets | SavePreset | NewColorLayer | CarryColors | SplitLayer | LayerLight | Groups => {
                Place::Animate
            }
            DuplicateStructure | DuplicateStructureBelow | MatchBelow | LockTiming => Place::Animate,
            NewShot | DuplicateShot | DeleteShot | SplitShot => Place::Animate,
            CameraKey | PrevCameraKey | NextCameraKey | ResetCamera | LookThrough | Record => Place::Animate,
            MotionKey | PrevMotionKey | NextMotionKey | ClearMotionKeys | MotionGraph | StillLayers => Place::Animate,
            CopyMotion | PasteMotion | ResetMotion | ClearMotion | BakeMotion | NodeEditor => Place::Animate,
            _ => Place::Draw,
        }
    }

    /// Whether it can be one of several that run after each other.
    pub fn can_chain(self) -> bool {
        !self.is_held() && !self.place().is_apart() && !matches!(self, Chain(_) | Confirm | Quit | EditMode | Go(_))
    }

    /// Empty for those that people made themselves: see [`App::label`].
    pub fn label(self) -> &'static str {
        all().find(|e| e.0 == self).map_or("", |e| e.1)
    }

    pub fn shortcut(self, ctx: &egui::Context) -> String {
        let map = Keymap::get(ctx);
        let own = map.main(self).map(|k| keys::shown(&k, ctx));
        own.or_else(|| around::shown(self, &map, ctx)).unwrap_or_default()
    }

    /// The key, for use in a sentence. The name of the command if it has none.
    pub fn key_or_name(self, ctx: &egui::Context) -> String {
        match self.shortcut(ctx) {
            s if s.is_empty() => format!("“{}”", self.label()),
            s => s,
        }
    }

    /// Label plus shortcut, for tooltips.
    pub fn tip(self, ctx: &egui::Context) -> String {
        self.explain(self.label(), ctx)
    }

    /// Some other text plus shortcut.
    pub fn explain(self, text: &str, ctx: &egui::Context) -> String {
        match self.shortcut(ctx) {
            s if s.is_empty() => text.to_owned(),
            s => format!("{text}  ({s})"),
        }
    }

    /// Commands that make sense to repeat while the key is held.
    fn repeats(self) -> bool {
        if let Film(d) = self {
            return d.repeats();
        }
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
                | PrevMotionKey
                | NextMotionKey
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

/// Where it is kept if there was typing before this frame's keys came in.
/// Escape has ended it by the time they are looked at.
pub fn typing() -> egui::Id {
    egui::Id::unique("typing")
}

/// Commands triggered by this frame's key presses.
pub fn pressed(ctx: &egui::Context) -> Vec<Cmd> {
    if ctx.egui_wants_keyboard_input() {
        return Vec::new();
    }
    let map = Keymap::get(ctx);
    // Escape closes an open menu, or leaves a field, and does nothing else.
    let menu = egui::Popup::is_any_open(ctx) || ctx.data(|d| d.get_temp(typing())).unwrap_or(false);
    ctx.input(|i| {
        i.events
            .iter()
            .enumerate()
            .filter_map(|(n, e)| match e {
                _ if let Some(cmd) = around::pressed(i, &map, n) => Some(cmd),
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

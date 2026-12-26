//! Every command in one table: menus, buttons, tooltips and shortcuts are all
//! generated from it.

use crate::app::{App, Tool};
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
    ImportBrushes,
    ProjectSettings,
    Quit,

    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    Clear,
    SelectAll,
    Deselect,
    InvertSelection,
    Confirm,
    Cancel,

    Use(Tool),
    Bigger,
    Smaller,
    SwapColors,

    NewDrawing,
    DuplicateDrawing,
    SplitDrawing,
    DeleteDrawing,
    RemoveDrawing,
    Longer,
    Shorter,
    PrevDrawing,
    NextDrawing,
    PrevFrame,
    NextFrame,
    FirstFrame,
    LastFrame,
    Play,
    OnionSkin,
    MarkIn,
    MarkOut,
    ClearMarks,

    NewLayer,
    NewFolder,
    GroupLayer,
    DuplicateLayer,
    DeleteLayer,
    SplitLayer,
    MergeDown,
    ClipLayer,
    ToggleLayer,
    LayerUp,
    LayerDown,

    NewShot,
    DuplicateShot,
    DeleteShot,
    SplitShot,
    PrevShot,
    NextShot,

    FitView,
    ActualSize,
    ZoomIn,
    ZoomOut,
    FlipView,
    ResetRotation,
    HidePanels,
    Shortcuts,
}

const N: Modifiers = Modifiers::NONE;
const C: Modifiers = Modifiers::COMMAND;
const S: Modifiers = Modifiers::SHIFT;

const CS: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);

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
            (Cut, "Cut", &[k(C, Key::X)]),
            (Copy, "Copy", &[k(C, Key::C)]),
            (Paste, "Paste", &[k(C, Key::V)]),
            (Clear, "Clear", &[k(N, Key::Delete), k(N, Key::Backspace)]),
            (SelectAll, "Select all", &[k(C, Key::A)]),
            (Deselect, "Deselect", &[k(C, Key::D)]),
            (InvertSelection, "Invert selection", &[k(CS, Key::I)]),
            (Confirm, "Apply transform", &[]),
            (Cancel, "Cancel", &[k(N, Key::Escape)]),
        ],
    ),
    (
        "Tools",
        &[
            (Use(Tool::Brush), "Brush", &[k(N, Key::B)]),
            (Use(Tool::Eraser), "Eraser", &[k(N, Key::E)]),
            (Use(Tool::Line), "Line", &[k(N, Key::U)]),
            (Use(Tool::Fill), "Fill", &[k(N, Key::G)]),
            (Use(Tool::Picker), "Colour picker (hold Alt)", &[k(N, Key::I)]),
            (Use(Tool::Rect), "Rectangle selection", &[k(N, Key::M)]),
            (Use(Tool::Lasso), "Lasso selection", &[k(N, Key::L)]),
            (Use(Tool::Transform), "Move and transform", &[k(N, Key::V)]),
            (Use(Tool::Hand), "Pan (hold Space)", &[k(N, Key::H)]),
            (Bigger, "Bigger brush", &[k(N, Key::CloseBracket)]),
            (Smaller, "Smaller brush", &[k(N, Key::OpenBracket)]),
            (SwapColors, "Swap colours", &[k(N, Key::X)]),
        ],
    ),
    (
        "Animation",
        &[
            (NewDrawing, "New drawing", &[k(N, Key::N)]),
            (DuplicateDrawing, "Duplicate drawing", &[k(N, Key::D)]),
            (SplitDrawing, "Split drawing here", &[k(N, Key::K)]),
            (DeleteDrawing, "Delete drawing, keep timing", &[k(S, Key::Delete), k(S, Key::Backspace)]),
            (RemoveDrawing, "Delete drawing, close gap", &[k(C, Key::Delete), k(C, Key::Backspace)]),
            (Longer, "Hold one frame longer", &[k(N, Key::Equals), k(N, Key::Plus), k(S, Key::Plus)]),
            (Shorter, "Hold one frame shorter", &[k(N, Key::Minus)]),
            (PrevDrawing, "Previous drawing", &[k(N, Key::Comma)]),
            (NextDrawing, "Next drawing", &[k(N, Key::Period)]),
            (PrevFrame, "Previous frame", &[k(N, Key::ArrowLeft)]),
            (NextFrame, "Next frame", &[k(N, Key::ArrowRight)]),
            (FirstFrame, "First frame", &[k(N, Key::Home)]),
            (LastFrame, "Last frame", &[k(N, Key::End)]),
            (Play, "Play / stop", &[k(N, Key::Enter)]),
            (OnionSkin, "Light table (onion skin)", &[k(N, Key::O)]),
            (MarkIn, "Mark in", &[k(S, Key::I)]),
            (MarkOut, "Mark out", &[k(S, Key::O)]),
            (ClearMarks, "Clear marks", &[k(S, Key::X)]),
        ],
    ),
    (
        "Layer",
        &[
            (NewLayer, "New layer", &[k(CS, Key::N)]),
            (NewFolder, "New folder", &[]),
            (GroupLayer, "Put layer in a folder", &[k(C, Key::G)]),
            (DuplicateLayer, "Duplicate layer", &[k(C, Key::J)]),
            (DeleteLayer, "Delete layer", &[k(CS, Key::Delete), k(CS, Key::Backspace)]),
            (SplitLayer, "Split layer here", &[k(S, Key::K)]),
            (MergeDown, "Merge down / flatten folder", &[k(C, Key::E)]),
            (ClipLayer, "Clip to layer below", &[k(CS, Key::G)]),
            (ToggleLayer, "Show / hide layer", &[k(S, Key::H)]),
            (LayerUp, "Layer above", &[k(N, Key::ArrowUp)]),
            (LayerDown, "Layer below", &[k(N, Key::ArrowDown)]),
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
        ],
    ),
    (
        "View",
        &[
            (FitView, "Fit in window", &[k(C, Key::Num0)]),
            (ActualSize, "Actual pixels", &[k(C, Key::Num1)]),
            (ZoomIn, "Zoom in", &[k(C, Key::Equals), k(C, Key::Plus), k(CS, Key::Plus)]),
            (ZoomOut, "Zoom out", &[k(C, Key::Minus)]),
            (FlipView, "Flip view", &[k(N, Key::F)]),
            (ResetRotation, "Reset rotation", &[k(S, Key::R)]),
            (HidePanels, "Hide panels", &[k(N, Key::Tab)]),
            (Shortcuts, "Keyboard shortcuts", &[k(N, Key::F1)]),
        ],
    ),
];

fn all() -> impl Iterator<Item = &'static (Cmd, &'static str, &'static [KeyboardShortcut])> {
    TABLE.iter().flat_map(|(_, list)| list.iter())
}

impl Cmd {
    pub fn label(self) -> &'static str {
        all().find(|e| e.0 == self).map_or("", |e| e.1)
    }

    pub fn shortcut(self, ctx: &egui::Context) -> String {
        let Some(k) = all().find(|e| e.0 == self).and_then(|e| e.2.first()) else { return String::new() };
        let mac = ctx.os() == egui::os::OperatingSystem::Mac;
        let names = if mac { egui::ModifierNames::SYMBOLS } else { egui::ModifierNames::NAMES };
        let modifiers = names.format(&k.modifiers, mac);
        let glue = if modifiers.is_empty() || mac { "" } else { "+" };
        // The fonts have no arrows for these.
        let key = match k.logical_key {
            key @ (Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight) => key.name(),
            key => key.symbol_or_name(),
        };
        format!("{modifiers}{glue}{key}")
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
                | PrevFrame
                | NextFrame
                | LayerUp
                | LayerDown
                | ZoomIn
                | ZoomOut
        )
    }
}

/// Commands triggered by this frame's key presses.
pub fn pressed(ctx: &egui::Context) -> Vec<Cmd> {
    if ctx.egui_wants_keyboard_input() {
        return Vec::new();
    }
    let find = |key: Key, m: Modifiers| {
        all().find(|e| e.2.iter().any(|s| s.logical_key == key && m.matches_exact(s.modifiers))).map(|e| e.0)
    };
    ctx.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::Copy => Some(Copy),
                egui::Event::Cut => Some(Cut),
                egui::Event::Paste(_) | egui::Event::PasteImage(_) => Some(Paste),
                egui::Event::Key { key, pressed: true, repeat, modifiers, .. } => {
                    find(*key, *modifiers).filter(|c| !repeat || c.repeats())
                }
                _ => None,
            })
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
pub fn icon(app: &mut App, ui: &mut egui::Ui, cmd: Cmd, icon: crate::theme::Icon, size: f32) {
    let tip = cmd.tip(ui.ctx());
    let on = app.is_on(cmd);
    let enabled = app.can(cmd);
    let r = ui.add_enabled_ui(enabled, |ui| crate::theme::icon_button(ui, icon, size, on, &tip)).inner;
    if r.clicked() {
        app.run(cmd, ui.ctx());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortcuts_are_unique() {
        let mut seen: Vec<(KeyboardShortcut, Cmd)> = Vec::new();
        for (cmd, _, keys) in all() {
            for key in *keys {
                if let Some((_, other)) = seen.iter().find(|(k, _)| k == key) {
                    panic!("{key:?} is used by {other:?} and {cmd:?}");
                }
                seen.push((*key, *cmd));
            }
        }
    }
}

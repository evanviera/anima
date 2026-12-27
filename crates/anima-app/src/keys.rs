//! Which key does what: the two layouts that come with the program, changes
//! made by the user, and reading a TVPaint keyboard file.

use crate::app::{Form, Tool};
use crate::commands::{Cmd, Place, TABLE};
use anima_core::{Mark, StrokeMode};
use egui::{Key, KeyboardShortcut, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Layout {
    #[default]
    Anima,
    TVPaint,
}

impl Layout {
    pub const ALL: [(Layout, &'static str); 2] = [(Layout::Anima, "Anima"), (Layout::TVPaint, "TVPaint style")];
}

/// What a drag does while one of the [`HELD_KEYS`] is held.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Go {
    /// Whatever it does there anyway.
    #[default]
    Own,
    Pan,
    Zoom,
    Rotate,
    /// The size of the brush.
    Size,
}

/// The point on the number pad. It would look like the other one if nobody told
/// them apart: see [`pad_point`].
pub const PAD_POINT: Key = Key::F35;

/// Gives the point on the number pad a key of its own.
pub fn pad_point(e: &mut egui::Event) {
    if let egui::Event::Key { key: key @ (Key::Period | Key::Comma), physical_key: None, .. } = e {
        *key = PAD_POINT;
    }
}

const ALT: Modifiers = Modifiers::ALT;
/// Combinations that can turn a drag into something else.
pub const HELD_KEYS: [Modifiers; 4] = [
    ALT,
    ALT.plus(Modifiers::SHIFT),
    ALT.plus(Modifiers::COMMAND),
    ALT.plus(Modifiers::COMMAND).plus(Modifiers::SHIFT),
];

/// How one gets around with the pen or the mouse.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Hand {
    /// In the timelines, the graph and the compositor, in the order of
    /// [`HELD_KEYS`].
    pub lines: [Go; 4],
    pub canvas: [Go; 4],
    /// The wheel changes the brush; with Ctrl it zooms.
    pub wheel_resizes: bool,
}

impl Default for Hand {
    fn default() -> Hand {
        Hand {
            lines: [Go::Pan, Go::Zoom, Go::Zoom, Go::Own],
            canvas: [Go::Own, Go::Pan, Go::Zoom, Go::Rotate],
            wheel_resizes: false,
        }
    }
}

impl Hand {
    fn which(m: Modifiers) -> Option<usize> {
        // On a Mac both keys may stand for Ctrl.
        let ctrl = m.command || m.ctrl || m.mac_cmd;
        m.alt.then_some(m.shift as usize + 2 * ctrl as usize)
    }
    pub fn in_lines(&self, m: Modifiers) -> Go {
        Hand::which(m).map_or(Go::Own, |i| self.lines[i])
    }
    pub fn on_canvas(&self, m: Modifiers) -> Go {
        Hand::which(m).map_or(Go::Own, |i| self.canvas[i])
    }
}

/// The part that is stored in the preferences.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyPrefs {
    pub layout: Layout,
    pub hand: Hand,
    /// Keys of single commands that differ from the layout.
    pub changed: BTreeMap<String, Vec<String>>,
    pub chains: Vec<Chain>,
}

/// Several commands that one key runs in order.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Chain {
    /// The number in [`Cmd::Chain`].
    pub id: u32,
    /// Empty to go by what it does.
    pub name: String,
    pub steps: Vec<String>,
}

impl Chain {
    pub fn cmds(&self) -> impl Iterator<Item = Cmd> + '_ {
        self.steps.iter().filter_map(|s| Cmd::from_id(s)).filter(|c| c.can_chain())
    }
}

/// Where the TVPaint style differs from Anima's own keys.
const TVPAINT: &[(Cmd, &str)] = &[
    (Cmd::Undo, "U Ctrl+Z"),
    (Cmd::Redo, "Shift+U Ctrl+Shift+Z Ctrl+Y"),
    (Cmd::Repeat, "Enter"),
    (Cmd::Clear, "Backspace Delete Shift+K"),
    (Cmd::Use(Tool::Brush), "D"),
    (Cmd::Use(Tool::Line), "L"),
    (Cmd::Use(Tool::Fill), "F"),
    (Cmd::Shape(Form::Free, true), "H"),
    (Cmd::Shape(Form::Rect, false), "R"),
    (Cmd::Shape(Form::Rect, true), "Shift+R"),
    (Cmd::Use(Tool::Lasso), "Shift+S"),
    (Cmd::Use(Tool::Picker), "Semicolon"),
    (Cmd::Use(Tool::Transform), "T Ctrl+T"),
    (Cmd::SwapColors, "N"),
    (Cmd::SwapSpare, "J"),
    (Cmd::CopyToSpare, "Shift+J"),
    (Cmd::BrushFromDrawing, "B"),
    (Cmd::NewDrawing, "I"),
    (Cmd::InsertDrawing, "Shift+I"),
    (Cmd::PrevDrawing, "Ctrl+Left"),
    (Cmd::NextDrawing, "Ctrl+Right"),
    (Cmd::PrevFrame, "Left"),
    (Cmd::NextFrame, "Right"),
    (Cmd::PrevKey, "PageUp"),
    (Cmd::NextKey, "PageDown"),
    (Cmd::Flip, "Z"),
    (Cmd::PreviewAround, "W"),
    (Cmd::Play, "Shift+W Shift+P"),
    (Cmd::OnionSkin, "Ctrl+L O"),
    (Cmd::NewLayer, "Ctrl+N Ctrl+Shift+N"),
    (Cmd::RenameLayer, "Ctrl+R"),
    (Cmd::MergeDown, "Ctrl+E"),
    (Cmd::PickLayer, "Comma"),
    (Cmd::MoveLayerUp, "Ctrl+Up"),
    (Cmd::MoveLayerDown, "Ctrl+Down"),
    (Cmd::PrevShot, "Ctrl+PageUp"),
    (Cmd::NextShot, "Ctrl+PageDown"),
    (Cmd::FlipView, "X"),
    (Cmd::RotateLeft, "Shift+PageDown"),
    (Cmd::RotateRight, "Shift+PageUp"),
    (Cmd::ResetRotation, "Shift+Home"),
    (Cmd::Rotate, "C"),
    (Cmd::Size, "P"),
    (Cmd::HidePanels, "F12 Tab"),
    (Cmd::Shortcuts, "Ctrl+K F1"),
];

/// What TVPaint calls things. None marks what is left out on purpose because
/// it means nothing here.
fn from_tvpaint(name: &str) -> Option<Cmd> {
    use Cmd::*;
    Some(match name {
        "PrevInstance" => PrevDrawing,
        "NextInstance" => NextDrawing,
        "LayerLeft" => PrevFrame,
        "LayerRight" => NextFrame,
        "LayerPrevKey" | "BookmarkPrev" => PrevKey,
        "LayerNextKey" | "BookmarkNext" => NextKey,
        "BookmarkToggle" => MarkAs(Mark::Key),
        "LayerFirstImage" => FirstFrame,
        "LayerLastImage" => LastFrame,
        "LayerLeftSelection" => SelectBack,
        "LayerRightSelection" => SelectForward,
        "PlayFlip" => Flip,
        "PlayPreviewCurrentFrame" => PreviewAround,
        "PlayPreview" => Play,
        "AddInstance" => Longer,
        "RemoveInstance" => Shorter,
        "AppendImage" | "UserAppendImage" | "UserAppendImageProject" => NewDrawing,
        "InsertImage" | "UserInsertImage" | "UserInsertImageProject" => InsertDrawing,

        "Undo" | "UndoProject" | "MultiUndo" => Undo,
        "Redo" | "RedoProject" | "MultiRedo" => Redo,
        "Clear" | "SelectDel" => Clear,
        "ShapeApply" => Repeat,
        "ShapeAbort" => Cancel,
        "Cut" => Cut,
        "Copy" => Copy,
        "Paste" => Paste,
        "SelectAll" => SelectAll,
        "SelectClear" => Deselect,
        "SelectInvert" => InvertSelection,
        "SwapSpare" => SwapSpare,
        "CopyToSpare" => CopyToSpare,

        "ShapeFreeHandLine" | "ShapeFreeHandDot" => Use(Tool::Brush),
        "ShapeLine" => Use(Tool::Line),
        "ShapeFlood" => Use(Tool::Fill),
        "ShapeFreeHandFill" => Shape(Form::Free, true),
        "ShapeRectangle" => Shape(Form::Rect, false),
        "ShapeRectangleFill" => Shape(Form::Rect, true),
        "ShapeEllipse" | "ShapeCircle" => Shape(Form::Ellipse, false),
        "ShapeEllipseFill" | "ShapeCircleFill" => Shape(Form::Ellipse, true),
        "SelectShapeFreeHand" => Use(Tool::Lasso),
        "SelectShapeRectangle" => Use(Tool::Rect),
        "Position" => Use(Tool::Transform),
        "PicColor" => Use(Tool::Picker),
        "SwapABPen" => SwapColors,
        "SelectRectangleBrush" | "SelectFreeHandBrush" => BrushFromDrawing,
        "IncreaseToolsSize" | "IncreaseToolsSize2" => Bigger,
        "DecreaseToolsSize" | "DecreaseToolsSize2" => Smaller,
        // The order of the drawing modes in TVPaint's list.
        "Drawing Mode 1" => Mode(StrokeMode::Color),
        "Drawing Mode 2" => Mode(StrokeMode::Behind),
        "Drawing Mode 3" => Mode(StrokeMode::Erase),
        "Drawing Mode 4" => Mode(StrokeMode::Shade),
        "Drawing Mode 5" => Mode(StrokeMode::Light),
        "Drawing Mode 6" => Mode(StrokeMode::Recolor),
        "Drawing Mode 7" => Mode(StrokeMode::Smudge),

        "NewLayer" => NewLayer,
        "LayerUp" => LayerUp,
        "LayerDown" => LayerDown,
        "LayerUpSelection" => AddLayerUp,
        "LayerDownSelection" => AddLayerDown,
        "LayerMoveUp" => MoveLayerUp,
        "LayerMoveDown" => MoveLayerDown,
        "LayerMergeSelected" | "LayerMerge" => MergeDown,
        "LayerTogglePelureMode" => OnionSkin,
        "LayerRename" => RenameLayer,
        "LayerPickLayer" => PickLayer,
        "LayerDuplicate" => DuplicateLayer,
        "DisplayAllLayer" => ShowAllLayers,

        "ZoomIn" => ZoomIn,
        "ZoomOut" => ZoomOut,
        "ZoomCenter" | "ZoomFit" => FitView,
        "ZoomOneOne" => ActualSize,
        "ZoomFlipX" => FlipView,
        "ZoomShake" => Pan,
        "ZoomRotateReset" => ResetRotation,
        "ZoomRotateAdd15" => RotateRight,
        "ZoomRotateSub15" => RotateLeft,
        "HideShowWindows" => HidePanels,
        "FullScreen" => FullScreen,
        "SelectFreeResizeBrush" => Size,
        "ConfigureKeyboard" | "Help" => Shortcuts,
        "PrevProject" => PrevShot,
        "NextProject" => NextShot,

        "NewProject" => New,
        "LoadProject" => Open,
        "SaveProject" => Save,
        "SaveAsProject" => SaveAs,
        "SaveSequence" => Export,
        "Quit" => Quit,
        _ => return None,
    })
}

/// Keys that need Shift on some keyboards and not on others.
fn symbol(k: Key) -> bool {
    matches!(
        k,
        Key::Plus
            | Key::Colon
            | Key::Pipe
            | Key::Questionmark
            | Key::Exclamationmark
            | Key::Quote
            | Key::OpenCurlyBracket
            | Key::CloseCurlyBracket
    )
}

/// Ctrl and the like, which only count together with another key.
pub fn is_modifier(k: Key) -> bool {
    use Key::*;
    matches!(k, ShiftLeft | ShiftRight | ControlLeft | ControlRight | AltLeft | AltRight | SuperLeft | SuperRight | Fn)
}

/// The same key, whether or not Shift was needed to type it.
pub fn tidy(key: Key, mut m: Modifiers) -> KeyboardShortcut {
    if symbol(key) {
        m.shift = false;
    }
    // On a Mac the command key is reported twice.
    let ctrl = m.ctrl && !m.command;
    KeyboardShortcut::new(Modifiers { alt: m.alt, ctrl, shift: m.shift, mac_cmd: false, command: m.command }, key)
}

/// "Ctrl+Shift+Z", the same on every system.
pub fn to_text(s: &KeyboardShortcut) -> String {
    let m = s.modifiers;
    let names = [(m.command, "Ctrl+"), (m.ctrl, "Control+"), (m.alt, "Alt+"), (m.shift, "Shift+")];
    names.iter().filter(|n| n.0).map(|n| n.1).collect::<String>() + s.logical_key.name()
}

pub fn from_text(text: &str) -> Option<KeyboardShortcut> {
    let mut m = Modifiers::NONE;
    let mut rest = text;
    while let Some((name, tail)) = rest.split_once('+').filter(|(n, t)| !n.is_empty() && !t.is_empty()) {
        match name {
            "Ctrl" => m.command = true,
            "Control" => m.ctrl = true,
            "Alt" => m.alt = true,
            "Shift" => m.shift = true,
            _ => return None,
        }
        rest = tail;
    }
    Some(tidy(Key::from_name(rest)?, m))
}

/// For people to read, with the names their system uses.
pub fn shown(s: &KeyboardShortcut, ctx: &egui::Context) -> String {
    let mac = ctx.os() == egui::os::OperatingSystem::Mac;
    let names = if mac { egui::ModifierNames::SYMBOLS } else { egui::ModifierNames::NAMES };
    let modifiers = names.format(&s.modifiers, mac);
    let glue = if modifiers.is_empty() || mac { "" } else { "+" };
    // The fonts have no arrows for these.
    let key = match s.logical_key {
        key @ (Key::ArrowUp | Key::ArrowDown | Key::ArrowLeft | Key::ArrowRight) => key.name(),
        Key::PageUp => "Page up",
        Key::PageDown => "Page down",
        PAD_POINT => "Numpad .",
        key => key.symbol_or_name(),
    };
    format!("{modifiers}{glue}{key}")
}

/// The keys in use.
#[derive(Default)]
pub struct Keymap {
    keys: HashMap<Cmd, Vec<KeyboardShortcut>>,
    /// Keys that are down and have given a command already.
    spent: Mutex<HashSet<Key>>,
    /// The film is being edited, where other keys count.
    editing: AtomicBool,
}

/// Commands with the same number cannot share a key. What is done to the film
/// comes first in Edit mode, and what is about the curves over the graph, so
/// these can use keys that mean something else everywhere else.
fn ring(c: Cmd) -> usize {
    match c.place() {
        Place::Draw | Place::Both => 0,
        Place::Edit => 1,
        Place::Graph => 2,
        Place::Nodes => 3,
    }
}

fn clash(a: Cmd, b: Cmd) -> bool {
    a != b && ring(a) == ring(b)
}

impl Keymap {
    pub fn new(p: &KeyPrefs) -> Keymap {
        let all = TABLE.iter().flat_map(|(_, list)| list.iter());
        let mut map = Keymap {
            keys: all
                .clone()
                .map(|(c, _, k)| (*c, k.iter().map(|k| tidy(k.logical_key, k.modifiers)).collect()))
                .collect(),
            spent: Mutex::default(),
            editing: AtomicBool::new(false),
        };
        if p.layout == Layout::TVPaint {
            let parse = |t: &str| t.split(' ').filter_map(from_text).collect::<Vec<_>>();
            map.change(&TVPAINT.iter().map(|(c, t)| (*c, parse(t))).collect::<Vec<_>>());
        }
        let known: HashMap<String, Cmd> = all.map(|e| (e.0.id(), e.0)).collect();
        let changed = p.changed.iter().filter_map(|(id, list)| {
            let cmd = known.get(id).copied().or_else(|| Cmd::from_id(id))?;
            Some((cmd, list.iter().filter_map(|t| from_text(t)).collect::<Vec<_>>()))
        });
        map.change(&changed.collect::<Vec<_>>());
        map
    }

    /// Gives commands other keys and takes these from all the rest.
    fn change(&mut self, list: &[(Cmd, Vec<KeyboardShortcut>)]) {
        for (cmd, keys) in &mut self.keys {
            keys.retain(|k| !list.iter().any(|(by, taken)| clash(*by, *cmd) && taken.contains(k)));
        }
        for (cmd, keys) in list {
            self.keys.insert(*cmd, keys.clone());
        }
    }

    /// The keymap the program is using at the moment.
    pub fn get(ctx: &egui::Context) -> Arc<Keymap> {
        ctx.data(|d| d.get_temp::<Arc<Keymap>>(egui::Id::NULL)).unwrap_or_default()
    }

    pub fn install(self, ctx: &egui::Context) {
        self.set_editing(Keymap::get(ctx).editing.load(Ordering::Relaxed));
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, Arc::new(self)));
    }

    pub fn of(&self, cmd: Cmd) -> &[KeyboardShortcut] {
        self.keys.get(&cmd).map_or(&[], |k| k)
    }

    /// Which of the two modes the keys are for.
    pub fn set_editing(&self, on: bool) {
        self.editing.store(on, Ordering::Relaxed);
    }

    /// The key to show next to a command: the first that leads there.
    pub fn main(&self, cmd: Cmd) -> Option<KeyboardShortcut> {
        let list = self.of(cmd);
        let works = |k: &&KeyboardShortcut| self.find(k.logical_key, k.modifiers) == Some(cmd);
        list.iter().find(works).or(list.first().filter(|_| cmd.place() != Place::Both)).copied()
    }

    pub fn find(&self, key: Key, m: Modifiers) -> Option<Cmd> {
        let own = if self.editing.load(Ordering::Relaxed) { Place::Edit } else { Place::Draw };
        self.find_in(own, key, m).or_else(|| self.find_in(Place::Both, key, m))
    }

    /// The command of only this place.
    pub fn find_in(&self, place: Place, key: Key, m: Modifiers) -> Option<Cmd> {
        let pressed = tidy(key, m);
        let mut all = self.keys.iter().filter(|(c, list)| c.place() == place && list.contains(&pressed));
        all.next().map(|e| *e.0)
    }

    /// To be called once a frame, before anything asks what is held.
    ///
    /// Whoever lets go of Ctrl before Z after Ctrl+Z is not holding Z.
    pub fn note(&self, i: &egui::InputState) {
        let mut spent = self.spent.lock().unwrap();
        for e in &i.events {
            let egui::Event::Key { key, pressed, modifiers, repeat: false, .. } = e else { continue };
            if *pressed && self.find(*key, *modifiers).is_some_and(|c| !c.is_held()) {
                spent.insert(*key);
            } else {
                spent.remove(key);
            }
        }
        // Another window may have got the release.
        spent.retain(|k| i.key_down(*k));
    }

    /// Whether a key of the command is held down right now, or was pressed and
    /// let go again since the last frame.
    pub fn held(&self, i: &egui::InputState, cmd: Cmd) -> bool {
        let spent = self.spent.lock().unwrap();
        let is = |s: &KeyboardShortcut, m: Modifiers| s.modifiers == tidy(Key::A, m).modifiers || symbol(s.logical_key);
        self.of(cmd).iter().any(|s| {
            let k = s.logical_key;
            let tapped = |e: &egui::Event| match e {
                egui::Event::Key { key, pressed: true, repeat: false, modifiers, .. } => {
                    *key == k && is(s, *modifiers) && self.find(k, *modifiers).is_none_or(|c| c == cmd)
                }
                _ => false,
            };
            match i.key_down(k) {
                true => !spent.contains(&k) && is(s, i.modifiers),
                false => i.events.iter().any(tapped),
            }
        })
    }
}

impl KeyPrefs {
    pub fn chain(&self, id: u32) -> Option<&Chain> {
        self.chains.iter().find(|c| c.id == id)
    }

    /// Adds a set of commands and returns its number.
    pub fn add_chain(&mut self, steps: Vec<String>) -> u32 {
        let id = self.chains.iter().map(|c| c.id).max().unwrap_or(0) + 1;
        self.chains.push(Chain { id, name: String::new(), steps });
        id
    }

    pub fn remove_chain(&mut self, id: u32) {
        self.chains.retain(|c| c.id != id);
        self.changed.remove(&Cmd::Chain(id).id());
    }

    /// The layout as it comes. Sets of commands stay, without their keys.
    pub fn reset(&mut self) {
        self.changed.clear();
    }

    /// Sets the keys of one command. Returns the one they were taken from.
    pub fn assign(&mut self, cmd: Cmd, keys: Vec<KeyboardShortcut>) -> Option<Cmd> {
        let now = Keymap::new(self);
        let mut taken = None;
        for (other, list) in now.keys.iter().filter(|(c, _)| clash(cmd, **c)) {
            if list.iter().any(|k| keys.contains(k)) {
                let rest = list.iter().filter(|k| !keys.contains(k)).map(to_text).collect();
                self.changed.insert(other.id(), rest);
                taken = Some(*other);
            }
        }
        self.changed.insert(cmd.id(), keys.iter().map(to_text).collect());
        taken
    }
}

/// A TVPaint keyboard file, as far as Anima has the same things.
pub struct TvpaintKeys {
    pub keys: KeyPrefs,
    /// The wheel is set to change the size of the brush.
    pub wheel_resizes: bool,
    /// How many functions got a key.
    pub known: usize,
    /// (function, its key) for the rest.
    pub unknown: Vec<(String, String)>,
}

/// "Ctrl Shift Page Up" and the like.
fn tvpaint_key(name: &str) -> Option<KeyboardShortcut> {
    let mut m = Modifiers::NONE;
    let mut rest = name;
    loop {
        if let Some(t) = rest.strip_prefix("Ctrl ") {
            (m.command, rest) = (true, t);
        } else if let Some(t) = rest.strip_prefix("Shift ") {
            (m.shift, rest) = (true, t);
        } else if let Some(t) = rest.strip_prefix("Alt ") {
            (m.alt, rest) = (true, t);
        } else if let Some(t) = rest.strip_prefix("Pad ") {
            rest = t;
        } else {
            break;
        }
    }
    let shifted = |m: Modifiers| Modifiers { shift: true, ..m };
    let (key, m) = match rest {
        "Page Up" => (Key::PageUp, m),
        "Page Down" => (Key::PageDown, m),
        "Del" => (Key::Delete, m),
        "braquet" => (Key::OpenBracket, m),
        "equal" => (Key::Equals, m),
        // These two have no name of their own and arrive as the key they
        // share on most keyboards.
        "<" => (Key::Comma, shifted(m)),
        ">" => (Key::Period, shifted(m)),
        "*" => (Key::Num8, shifted(m)),
        other => (Key::from_name(other)?, m),
    };
    Some(tidy(key, m))
}

/// What Anima does without being told to: every layer can be animated.
const GIVEN: &[&str] = &["LayerMakeAnim"];

/// `old` is what is in use so far. Of that, the sets of commands and the keys
/// for things that only Anima has are kept.
pub fn read_tvpaint(data: &[u8], old: &KeyPrefs) -> Result<TvpaintKeys, String> {
    // Plain Latin text; every byte is a character.
    let text: String = data.iter().map(|b| *b as char).collect();
    if !text.lines().any(|l| l.trim().eq_ignore_ascii_case("[Keyboard]")) {
        return Err("this is not a TVPaint keyboard file".into());
    }
    let mut out = TvpaintKeys {
        keys: KeyPrefs { layout: Layout::TVPaint, chains: old.chains.clone(), ..Default::default() },
        wheel_resizes: false,
        known: 0,
        unknown: Vec::new(),
    };
    let mut found: Vec<(Cmd, Vec<KeyboardShortcut>)> = Vec::new();
    let mut active = false;
    for line in text.lines().map(str::trim) {
        if line.starts_with('[') && line.ends_with(']') && !line.contains('=') {
            active = line.eq_ignore_ascii_case("[Keyboard]");
            continue;
        }
        // The key can be "=" itself, so look from the right.
        let Some((key, function)) = line.rsplit_once('=').filter(|_| active) else { continue };
        let (key, function) = (key.trim(), function.trim());
        if function.is_empty() || function.eq_ignore_ascii_case("none") {
            continue;
        }
        if key == "Wheel Up" {
            out.wheel_resizes |= function.starts_with("IncreaseToolsSize");
        }
        if key.contains("Wheel") || key.contains("Button") {
            continue;
        }
        // Several functions for one key run one after the other.
        let names = function.split(',').map(str::trim).filter(|n| !n.is_empty() && !GIVEN.contains(n));
        let Some(k) = tvpaint_key(key) else {
            out.unknown.extend(names.map(|n| (n.to_owned(), key.to_owned())));
            continue;
        };
        let mut cmds = Vec::new();
        for n in names {
            match from_tvpaint(n) {
                Some(cmd) => cmds.push(cmd),
                None => out.unknown.push((n.to_owned(), key.to_owned())),
            }
        }
        let chained: Vec<Cmd> = cmds.iter().copied().filter(|c| c.can_chain()).collect();
        let cmd = match (cmds[..].first(), chained.len()) {
            (None, _) => continue,
            (Some(only), 0 | 1) => *chained.first().unwrap_or(only),
            _ => {
                let steps: Vec<String> = chained.into_iter().map(Cmd::id).collect();
                let same = out.keys.chains.iter().find(|c| c.steps == steps).map(|c| c.id);
                Cmd::Chain(same.unwrap_or_else(|| out.keys.add_chain(steps)))
            }
        };
        match found.iter_mut().find(|f| f.0 == cmd) {
            Some(f) if !f.1.contains(&k) => f.1.push(k),
            Some(_) => {}
            None => found.push((cmd, vec![k])),
        }
    }
    if found.is_empty() {
        return Err("there are no keys in this file that Anima knows".into());
    }
    out.known = found.iter().map(|f| f.1.len()).sum();
    // Holding Space to pan is too useful to lose to another key.
    if let Some(f) = found.iter_mut().find(|f| f.0 == Cmd::Pan) {
        f.1.push(KeyboardShortcut::new(Modifiers::NONE, Key::Space));
    }
    out.keys.changed = found.into_iter().map(|(c, k)| (c.id(), k.iter().map(to_text).collect())).collect();
    let taken: HashSet<String> = out.keys.changed.values().flatten().cloned().collect();
    for (id, keys) in &old.changed {
        if matches!(Cmd::from_id(id), Some(Cmd::Chain(_) | Cmd::Preset(_))) {
            let own = out.keys.changed.entry(id.clone()).or_default();
            own.extend(keys.iter().filter(|k| !taken.contains(*k)).cloned());
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(p: &KeyPrefs) -> Keymap {
        let map = Keymap::new(p);
        let mut seen: HashMap<(String, usize), Cmd> = HashMap::new();
        for (cmd, keys) in &map.keys {
            for k in keys {
                assert_eq!(from_text(&to_text(k)), Some(*k), "{}", to_text(k));
                if let Some(other) = seen.insert((to_text(k), ring(*cmd)), *cmd) {
                    panic!("{} is used by {other:?} and {cmd:?}", to_text(k));
                }
            }
        }
        map
    }

    #[test]
    fn letting_go_of_ctrl_first_holds_nothing() {
        let mut p = KeyPrefs { layout: Layout::TVPaint, ..Default::default() };
        p.assign(Cmd::Flip, vec![from_text("Z").unwrap()]);
        let map = Keymap::new(&p);
        let ctx = egui::Context::default();
        let step = |keys: &[(bool, Modifiers)], now: Modifiers| {
            let key = |(pressed, modifiers): &(bool, Modifiers)| egui::Event::Key {
                key: Key::Z,
                physical_key: None,
                pressed: *pressed,
                repeat: false,
                modifiers: *modifiers,
            };
            let mut input = egui::RawInput { events: keys.iter().map(key).collect(), ..Default::default() };
            input.events.push(egui::Event::ModifiersChanged(now));
            let mut held = false;
            let mut out = ctx.run_ui(input, |ui| {
                ui.input(|i| {
                    map.note(i);
                    held = map.held(i, Cmd::Flip);
                })
            });
            out.textures_delta.clear();
            held
        };
        let ctrl = Modifiers { ctrl: true, command: true, ..Modifiers::NONE };
        assert!(!step(&[(true, ctrl)], ctrl));
        assert!(!step(&[], Modifiers::NONE), "Ctrl is up again, Z is not");
        assert!(!step(&[(false, Modifiers::NONE)], Modifiers::NONE));
        assert!(step(&[(true, Modifiers::NONE)], Modifiers::NONE));
        assert!(step(&[], Modifiers::NONE));
        assert!(!step(&[(false, Modifiers::NONE)], Modifiers::NONE));
        // Down and up again between two frames.
        assert!(!step(&[(true, ctrl), (false, ctrl)], Modifiers::NONE));
        assert!(step(&[(true, Modifiers::NONE), (false, Modifiers::NONE)], Modifiers::NONE));
        assert!(!step(&[], Modifiers::NONE));
    }

    #[test]
    fn every_key_does_one_thing() {
        for (layout, _) in Layout::ALL {
            let map = check(&KeyPrefs { layout, ..Default::default() });
            assert_eq!(map.find(Key::Enter, Modifiers::NONE), Some(Cmd::Repeat));
        }
        for (cmd, keys) in TVPAINT {
            let n = keys.split(' ').filter_map(from_text).count();
            assert_eq!(n, keys.split(' ').count(), "{cmd:?}: {keys}");
        }
    }

    #[test]
    fn changing_a_key_takes_it_from_the_other_command() {
        let mut p = KeyPrefs::default();
        let k = from_text("Ctrl+S").unwrap();
        assert_eq!(p.assign(Cmd::Flip, vec![k]), Some(Cmd::Save));
        let map = check(&p);
        assert_eq!((map.of(Cmd::Flip), map.of(Cmd::Save).len()), (&[k][..], 0));
        assert_eq!(p.assign(Cmd::Save, vec![k]), Some(Cmd::Flip));
        assert_eq!(check(&p).of(Cmd::Flip).len(), 0);
    }

    #[test]
    fn editing_has_keys_of_its_own() {
        use crate::film::{self, Do};
        let mut p = KeyPrefs { layout: Layout::TVPaint, ..Default::default() };
        let k = |t: &str| from_text(t).unwrap();
        p.assign(Cmd::PrevDrawing, vec![k("V")]);
        let map = check(&p);
        let find = |t: &str| map.find(k(t).logical_key, k(t).modifiers);
        assert_eq!((find("V"), find("U"), find("Space")), (Some(Cmd::PrevDrawing), Some(Cmd::Undo), Some(Cmd::Pan)));
        assert_eq!(map.main(Cmd::Undo), Some(k("U")));
        map.set_editing(true);
        let tool = |t| Some(Cmd::Film(Do::Use(t)));
        assert_eq!((find("V"), find("U")), (tool(film::Tool::Select), tool(film::Tool::Slide)));
        assert_eq!((find("Space"), find("Ctrl+S")), (Some(Cmd::Film(Do::Play)), Some(Cmd::Save)));
        assert_eq!((find("Ctrl+Z"), map.main(Cmd::Undo)), (Some(Cmd::Undo), Some(k("Ctrl+Z"))));
        assert_eq!(find("Shift+B"), None, "drawing keys do nothing here");
        // Nobody loses a key to the other mode.
        assert_eq!(p.assign(Cmd::Film(Do::Split), vec![k("V")]), Some(Cmd::Film(Do::Use(film::Tool::Select))));
        assert_eq!(check(&p).of(Cmd::PrevDrawing), [k("V")]);
    }

    #[test]
    fn tvpaint_keyboard_files() {
        let file = b"[Keyboard]\r\nV=PrevInstance\r\nB=NextInstance\r\nShift Z=PlayPreview\r\nCtrl Shift Up=BookmarkToggle\r\n\
            Page Up=LayerPrevKey\r\nbraquet=ZoomFlipX\r\n]=ZoomFlipX\r\nCtrl Pad 0=ZoomOneOne\r\nE=none\r\n\
            Ctrl N=NewLayer, LayerMakeAnim\r\nA=ZoomShake\r\nY=FlipBrushY\r\n>=ZoomIn\r\n+=AddInstance\r\n\
            Wheel Up=IncreaseToolsSize\r\nMiddle Button=ShowPanel\r\n[Other]\r\nQ=Undo\r\n";
        let r = read_tvpaint(file, &KeyPrefs::default()).unwrap();
        let map = check(&r.keys);
        let find = |t: &str| from_text(t).and_then(|k| map.find(k.logical_key, k.modifiers));
        assert_eq!((find("V"), find("B")), (Some(Cmd::PrevDrawing), Some(Cmd::NextDrawing)));
        assert_eq!((find("OpenBracket"), find("CloseBracket")), (Some(Cmd::FlipView), Some(Cmd::FlipView)));
        assert_eq!((find("Ctrl+N"), find("Ctrl+0")), (Some(Cmd::NewLayer), Some(Cmd::ActualSize)));
        assert_eq!(
            (find("A"), find("Space"), find("Shift+Period")),
            (Some(Cmd::Pan), Some(Cmd::Pan), Some(Cmd::ZoomIn))
        );
        assert_eq!(map.find(Key::Plus, Modifiers::SHIFT), Some(Cmd::Longer), "Shift is needed on some keyboards");
        assert_eq!(find("Ctrl+Shift+Up"), Some(Cmd::MarkAs(Mark::Key)));
        // What the file does not mention comes from the TVPaint style.
        assert_eq!((find("Enter"), find("D")), (Some(Cmd::Repeat), Some(Cmd::Use(Tool::Brush))));
        assert!(find("Q") != Some(Cmd::Undo), "another section");
        assert_eq!((r.wheel_resizes, r.known), (true, 12));
        assert_eq!(r.unknown, [("FlipBrushY".to_owned(), "Y".to_owned())]);
        assert!(read_tvpaint(b"hello", &KeyPrefs::default()).is_err());
    }

    #[test]
    fn several_commands_on_a_key() {
        let file = b"[Keyboard]\r\nCtrl N=NewLayer, LayerMakeAnim\r\nY=NewLayer, AppendImage,NoIdea,LayerRight\r\n\
            Ctrl Y=NewLayer,AppendImage,LayerRight\r\nQ=Clear,Undo\r\nCtrl B=LayerMakeAnim\r\n";
        let mut old = KeyPrefs::default();
        let own = old.add_chain(vec![Cmd::Clear.id(), Cmd::NextDrawing.id()]);
        old.assign(Cmd::Chain(own), vec![from_text("Q").unwrap(), from_text("Alt+Q").unwrap()]);
        old.assign(Cmd::Preset(2), vec![from_text("Alt+2").unwrap()]);
        let r = read_tvpaint(file, &old).unwrap();
        let map = check(&r.keys);
        let find = |t: &str| from_text(t).and_then(|k| map.find(k.logical_key, k.modifiers));
        assert_eq!(find("Ctrl+N"), Some(Cmd::NewLayer), "nothing else is left of it");
        let steps = |t: &str| match find(t) {
            Some(Cmd::Chain(id)) => r.keys.chain(id).unwrap().cmds().collect(),
            _ => Vec::new(),
        };
        assert_eq!(steps("Y"), [Cmd::NewLayer, Cmd::NewDrawing, Cmd::NextFrame]);
        assert_eq!(find("Y"), find("Ctrl+Y"), "the same ones are one set");
        assert_eq!((steps("Q"), steps("Alt+Q")), (vec![Cmd::Clear, Cmd::Undo], vec![Cmd::Clear, Cmd::NextDrawing]));
        assert_eq!((r.keys.chains.len(), find("Alt+2")), (3, Some(Cmd::Preset(2))));
        assert_eq!(r.unknown, [("NoIdea".to_owned(), "Y".to_owned())]);

        // It survives being stored, and can go again.
        let mut p: KeyPrefs = serde_json::from_str(&serde_json::to_string(&r.keys).unwrap()).unwrap();
        assert_eq!(p.chains, r.keys.chains);
        let id = p.chains[1].id;
        p.remove_chain(id);
        assert!(!check(&p).keys.contains_key(&Cmd::Chain(id)));
        p.reset();
        assert_eq!((p.chains.len(), p.changed.len()), (2, 0));
        // A set cannot run itself, nor anything that needs its key held.
        let c = Chain { steps: ["Chain(1)", "Flip", "Undo", "What"].map(String::from).into(), ..Default::default() };
        assert_eq!(c.cmds().collect::<Vec<_>>(), [Cmd::Undo]);
        for (_, list) in TABLE {
            list.iter().for_each(|e| assert_eq!(Cmd::from_id(&e.0.id()), Some(e.0)));
        }
    }
}

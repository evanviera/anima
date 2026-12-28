//! Which key does what: the layouts that come with the program and the changes
//! made by the user.

mod blender;
mod sets;
mod storyboard;
mod tvpaint;

pub use sets::EXTENSION;
pub use sets::{read, Read};

use crate::app::{Form, Mode, Tool};
use crate::commands::{Cmd, Place, TABLE};
use anima_core::Mark;
use egui::{Key, KeyboardShortcut, Modifiers};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Serialize, Deserialize)]
pub enum Layout {
    #[default]
    Anima,
    TVPaint,
    Storyboard,
}

impl Layout {
    pub const ALL: [Layout; 3] = [Layout::Anima, Layout::TVPaint, Layout::Storyboard];

    pub fn label(self) -> &'static str {
        match self {
            Layout::Anima => "Anima",
            Layout::TVPaint => "TVPaint style",
            Layout::Storyboard => "Storyboard Pro style",
        }
    }

    /// Where it differs from Anima's own keys.
    fn table(self) -> &'static [(Cmd, &'static str)] {
        match self {
            Layout::Anima => &[],
            Layout::TVPaint => TVPAINT,
            Layout::Storyboard => STORYBOARD,
        }
    }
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

/// A set of keys, as it is stored in the preferences and shared with others.
#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyPrefs {
    /// Empty for a layout as it comes.
    pub name: String,
    /// Which Anima has written it: see [`KeyPrefs::update`].
    #[serde(default)]
    pub version: u32,
    pub layout: Layout,
    pub hand: Hand,
    /// Keys of single commands that differ from the layout.
    pub changed: BTreeMap<String, Vec<String>>,
    pub chains: Vec<Chain>,
}

impl Default for KeyPrefs {
    fn default() -> KeyPrefs {
        KeyPrefs::of(Layout::Anima)
    }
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
    (Cmd::FrameSelected, "F35 Alt+Home"),
    (Cmd::New, "Ctrl+Alt+N"),
    (Cmd::DuplicateDrawing, "Alt+D"),
    (Cmd::SplitLayer, "Alt+K"),
    (Cmd::LayerLight, "Alt+L"),
    (Cmd::MarkIn, "Alt+I"),
    (Cmd::MarkOut, "Alt+O"),
    (Cmd::Undo, "U Ctrl+Z"),
    (Cmd::Redo, "Shift+U Ctrl+Shift+Z Ctrl+Y"),
    (Cmd::Repeat, "Enter"),
    (Cmd::Clear, "Backspace Delete Shift+K"),
    (Cmd::Use(Tool::Brush), "D"),
    (Cmd::Use(Tool::Pencil), "Alt+B"),
    (Cmd::Use(Tool::Line), "L"),
    (Cmd::Use(Tool::Fill), "F"),
    (Cmd::Use(Tool::Gradient), "Shift+F"),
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
    (Cmd::Record, "Alt+W"),
    (Cmd::Use(Tool::Guide), "Alt+P"),
    (Cmd::Use(Tool::Push), "Alt+U"),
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

/// Where the Storyboard Pro style does. Its tools are on Alt and a letter.
const STORYBOARD: &[(Cmd, &str)] = &[
    (Cmd::Use(Tool::Brush), "B Alt+B"),
    (Cmd::Use(Tool::Pencil), "Alt+Slash"),
    (Cmd::Use(Tool::Eraser), "E Alt+E"),
    (Cmd::Use(Tool::Transform), "Alt+S"),
    (Cmd::Use(Tool::Fill), "Alt+I G"),
    (Cmd::Use(Tool::Picker), "I Alt+D"),
    (Cmd::Use(Tool::Line), "Alt+Backslash"),
    (Cmd::Use(Tool::Motion), "Alt+M"),
    (Cmd::Shape(Form::Rect, false), "Alt+8"),
    (Cmd::Shape(Form::Ellipse, false), "Alt+9"),
    (Cmd::OnionSkin, "Alt+O"),
    (Cmd::ZoomOut, "1 Ctrl+Minus"),
    (Cmd::ZoomIn, "2 Ctrl+Equals Ctrl+Plus"),
    (Cmd::FlipView, "4"),
    (Cmd::RotateLeft, "C"),
    (Cmd::RotateRight, "V"),
    (Cmd::FitView, "Shift+M Ctrl+0"),
    (Cmd::Size, "O"),
    (Cmd::MarkAs(Mark::Key), "Alt+1"),
    (Cmd::MarkAs(Mark::Breakdown), "Alt+2"),
    (Cmd::MarkAs(Mark::Inbetween), "Alt+3"),
    (Cmd::MarkAs(Mark::Fix), "Alt+4"),
];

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

/// The signs on the keys of a Mac if there is a font for them, words otherwise.
fn modifier_names(ctx: &egui::Context) -> egui::ModifierNames<'static> {
    let signs = egui::ModifierNames::SYMBOLS;
    let all = [signs.mac_alt, signs.ctrl, signs.shift, signs.mac_cmd].concat();
    let font = egui::FontId::proportional(12.5);
    let drawn = ctx.os().is_mac() && ctx.fonts_mut(|f| f.has_glyphs(&font, &all));
    if drawn {
        signs
    } else {
        egui::ModifierNames::NAMES
    }
}

/// "Ctrl+Alt" for people to read.
pub fn held_name(m: Modifiers, ctx: &egui::Context) -> String {
    modifier_names(ctx).format(&m, ctx.os().is_mac())
}

/// A sentence that names Ctrl or Alt, with what these keys are called here.
pub fn in_words(text: &str) -> String {
    if cfg!(target_os = "macos") {
        for_mac(text)
    } else {
        text.to_owned()
    }
}

fn for_mac(text: &str) -> String {
    text.replace("Ctrl", "Cmd").replace("Alt", "Option")
}

/// For people to read, with the names their system uses.
pub fn shown(s: &KeyboardShortcut, ctx: &egui::Context) -> String {
    let names = modifier_names(ctx);
    let modifiers = names.format(&s.modifiers, ctx.os().is_mac());
    let glue = if modifiers.is_empty() { "" } else { names.concat };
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
    /// While painting and editing other keys count.
    mode: Mutex<Mode>,
}

/// Commands with the same number cannot share a key. What is done to the film
/// comes first in Edit mode, what only painters need in Paint, and what is
/// about the curves over the graph, so these can use keys that mean something
/// else everywhere else.
fn ring(c: Cmd) -> usize {
    match c.place() {
        Place::Draw | Place::Animate | Place::Both => 0,
        Place::Edit => 1,
        Place::Graph => 2,
        Place::Nodes => 3,
        Place::Paint => 4,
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
            mode: Mutex::default(),
        };
        let parse = |t: &str| t.split(' ').filter_map(from_text).collect::<Vec<_>>();
        map.change(&p.layout.table().iter().map(|(c, t)| (*c, parse(t))).collect::<Vec<_>>());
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
        self.set_mode(Keymap::get(ctx).mode());
        ctx.data_mut(|d| d.insert_temp(egui::Id::NULL, Arc::new(self)));
    }

    pub fn of(&self, cmd: Cmd) -> &[KeyboardShortcut] {
        self.keys.get(&cmd).map_or(&[], |k| k)
    }

    /// Which of the modes the keys are for.
    pub fn set_mode(&self, to: Mode) {
        *self.mode.lock().unwrap() = to;
    }

    fn mode(&self) -> Mode {
        *self.mode.lock().unwrap()
    }

    /// The key to show next to a command: the first that leads there.
    pub fn main(&self, cmd: Cmd) -> Option<KeyboardShortcut> {
        let list = self.of(cmd);
        let works = |k: &&KeyboardShortcut| self.find(k.logical_key, k.modifiers) == Some(cmd);
        // Something else may have it here.
        let gone = cmd.place() == Place::Both || cmd.place() == Place::Draw && self.mode() == Mode::Paint;
        list.iter().find(works).or(list.first().filter(|_| !gone)).copied()
    }

    pub fn find(&self, key: Key, m: Modifiers) -> Option<Cmd> {
        let own: &[Place] = match self.mode() {
            Mode::Animate => &[Place::Draw, Place::Animate, Place::Both],
            Mode::Paint => &[Place::Paint, Place::Draw, Place::Both],
            Mode::Edit => &[Place::Edit, Place::Both],
        };
        own.iter().find_map(|p| self.find_in(*p, key, m))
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
        if cmd.place() == Place::Animate && self.mode() != Mode::Animate {
            return false;
        }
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

#[cfg(test)]
pub mod tests {
    use super::*;

    #[test]
    fn keys_are_never_shown_as_empty_boxes() {
        use egui::os::OperatingSystem::{Mac, Nix};
        let keys = ["Ctrl+Shift+N", "Alt+Up", "Control+Shift+Alt+Delete"].map(|k| from_text(k).unwrap());
        let read = |os, setup: fn(&egui::Context)| {
            let ctx = egui::Context::default();
            setup(&ctx);
            ctx.set_os(os);
            let mut out = Vec::new();
            let mut full = ctx.run_ui(Default::default(), |ui| {
                out = keys.iter().map(|k| shown(k, ui.ctx())).collect();
                let font = egui::FontId::proportional(12.5);
                assert!(out.iter().all(|t| ui.ctx().fonts_mut(|f| f.has_glyphs(&font, t))), "{out:?}");
            });
            full.textures_delta.clear();
            out
        };
        // The fonts of egui have no signs for them.
        assert_eq!(read(Mac, |_| ()), ["Shift+Cmd+N", "Option+Up", "Ctrl+Shift+Option+Delete"]);
        assert_eq!(read(Nix, |_| ())[..2], ["Ctrl+Shift+N", "Alt+Up"]);
        #[cfg(target_os = "macos")]
        assert_eq!(read(Mac, crate::theme::apply), ["⇧⌘N", "⌥Up", "⌃⇧⌥Delete"]);
        assert_eq!(for_mac("Ctrl + wheel, then Alt"), "Cmd + wheel, then Option");
    }

    pub fn check(p: &KeyPrefs) -> Keymap {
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
        let mut p = KeyPrefs::of(Layout::TVPaint);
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
        for layout in Layout::ALL {
            let map = check(&KeyPrefs::of(layout));
            let find = |t: &str| map.find(from_text(t).unwrap().logical_key, from_text(t).unwrap().modifiers);
            assert_eq!((find("Enter"), find("Home")), (Some(Cmd::Repeat), Some(Cmd::FrameAll)));
            for (cmd, keys) in layout.table() {
                let n = keys.split(' ').filter_map(from_text).count();
                assert_eq!(n, keys.split(' ').count(), "{cmd:?}: {keys}");
            }
            // What Anima has on a key should be on one here as well.
            for (cmd, ..) in TABLE.iter().flat_map(|t| t.1).filter(|e| !e.2.is_empty()) {
                let fine = !map.of(*cmd).is_empty() || *cmd == Cmd::Use(Tool::Hand);
                assert!(fine, "{layout:?}: {cmd:?} has no key");
            }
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
        let mut p = KeyPrefs::of(Layout::TVPaint);
        let k = |t: &str| from_text(t).unwrap();
        p.assign(Cmd::PrevDrawing, vec![k("V")]);
        let map = check(&p);
        let find = |t: &str| map.find(k(t).logical_key, k(t).modifiers);
        assert_eq!((find("V"), find("U"), find("Space")), (Some(Cmd::PrevDrawing), Some(Cmd::Undo), Some(Cmd::Pan)));
        assert_eq!(map.main(Cmd::Undo), Some(k("U")));
        map.set_mode(Mode::Edit);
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
    fn painting_has_the_keys_painters_know() {
        for layout in Layout::ALL {
            let map = check(&KeyPrefs::of(layout));
            let find = |t: &str| from_text(t).and_then(|k| map.find(k.logical_key, k.modifiers));
            let before = ["Ctrl+Backspace", "Ctrl+Z", "Delete"].map(find);
            assert_eq!(before, [Some(Cmd::RemoveDrawing), Some(Cmd::Undo), Some(Cmd::Clear)]);
            map.set_mode(Mode::Paint);
            let now = ["Ctrl+Backspace", "Ctrl+Z", "Delete"].map(find);
            assert_eq!(now, [Some(Cmd::FillBack), Some(Cmd::Undo), Some(Cmd::Clear)]);
            assert_eq!((find("5"), find("D")), (Some(Cmd::Opacity(50)), Some(Cmd::DefaultColors)));
            // What is about time does nothing here.
            let off = |c: &&Cmd| c.place() == Place::Animate;
            assert_eq!(
                map.keys
                    .keys()
                    .filter(off)
                    .find(|c| map.of(**c).iter().any(|k| { map.find(k.logical_key, k.modifiers) == Some(**c) })),
                None
            );
        }
    }
}

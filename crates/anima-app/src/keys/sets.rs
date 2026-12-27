//! Sets of keys: going from one to another, back to how it was, and sharing
//! them as files.

use super::{blender, from_text, storyboard, to_text, tvpaint, Hand, KeyPrefs, Keymap, Layout};
use crate::commands::{Cmd, TABLE};
use crate::prefs::Prefs;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Files with a set of keys end in this.
pub const EXTENSION: &str = "animakeys";

/// Goes up when keys that people may have changed get another meaning.
pub const VERSION: u32 = 1;

/// A set of keys that was read from a file.
pub struct Read {
    /// The program it comes from.
    pub from: &'static str,
    pub keys: KeyPrefs,
    /// What it is called, if the file says so.
    pub name: Option<String>,
    /// How many functions got a key.
    pub known: usize,
    /// (function, its key) for the rest.
    pub unknown: Vec<(String, String)>,
}

impl Read {
    pub fn new(from: &'static str, keys: KeyPrefs) -> Read {
        Read { from, keys, name: None, known: 0, unknown: Vec::new() }
    }
}

#[derive(Serialize, Deserialize)]
struct File {
    kind: String,
    #[serde(flatten)]
    keys: KeyPrefs,
}

const KIND: &str = "Anima keys";

/// Reads a set of keys, by the ending of the file. `now` is what is in use.
pub fn read(data: &[u8], extension: &str, now: &KeyPrefs) -> Result<Read, String> {
    match extension {
        "cfg" => tvpaint::read(data, now),
        "xml" => storyboard::read(data, now),
        "py" => blender::read(data, now),
        _ => {
            let file: Option<File> = serde_json::from_slice(data).ok().filter(|f: &File| f.kind == KIND);
            let mut keys = file.ok_or("this is not a file with Anima keys")?.keys;
            keys.update();
            keys.changed.retain(|id, _| !matches!(Cmd::from_id(id), None | Some(Cmd::Preset(_))));
            // Those for one's own layers are nobody else's.
            keys.keep_presets(now);
            let known = Keymap::new(&keys).keys.values().map(Vec::len).sum();
            let name = Some(keys.name.trim().chars().take(60).collect()).filter(|n: &String| !n.is_empty());
            Ok(Read { known, name, ..Read::new("Anima", keys) })
        }
    }
}

impl KeyPrefs {
    /// A layout as it comes.
    pub fn of(layout: Layout) -> KeyPrefs {
        KeyPrefs {
            name: String::new(),
            version: VERSION,
            layout,
            hand: Hand::default(),
            changed: BTreeMap::new(),
            chains: Vec::new(),
        }
    }

    pub fn is_plain(&self) -> bool {
        KeyPrefs { name: String::new(), ..self.clone() } == KeyPrefs::of(self.layout)
    }

    pub fn title(&self) -> &str {
        match self.name.as_str() {
            "" => self.layout.label(),
            name => name,
        }
    }

    /// Brings a set up to date that an older Anima has written.
    pub fn update(&mut self) {
        if self.version < 1 {
            // Home was the first frame until then. It shows everything now.
            let first = Cmd::FirstFrame.id();
            let used = self.changed.values().flatten().any(|k| k == "Ctrl+Home");
            if let Some(keys) = self.changed.get_mut(&first).filter(|k| k.iter().any(|k| k == "Home")) {
                keys.retain(|k| k != "Home");
                keys.extend((!used).then(|| "Ctrl+Home".to_owned()));
            }
        }
        self.version = VERSION;
    }

    /// Takes over what somebody made for themselves in another set: sets of
    /// commands and layers of their own. Keys that are taken stay as they are.
    pub(super) fn keep_own(&mut self, old: &KeyPrefs) {
        self.keep(old, |c| matches!(c, Cmd::Chain(_) | Cmd::Preset(_)));
    }

    fn keep_presets(&mut self, old: &KeyPrefs) {
        self.keep(old, |c| matches!(c, Cmd::Preset(_)));
    }

    fn keep(&mut self, old: &KeyPrefs, which: fn(Cmd) -> bool) {
        let taken: HashSet<String> = self.changed.values().flatten().cloned().collect();
        for (id, keys) in old.changed.iter().filter(|(id, _)| Cmd::from_id(id).is_some_and(which)) {
            let own = self.changed.entry(id.clone()).or_default();
            own.extend(keys.iter().filter(|k| !taken.contains(*k)).cloned());
        }
    }

    /// What goes into a file for others.
    pub fn to_file(&self) -> Vec<u8> {
        let mut keys = KeyPrefs { name: self.title().to_owned(), ..self.clone() };
        keys.changed.retain(|id, _| !matches!(Cmd::from_id(id), Some(Cmd::Preset(_))));
        serde_json::to_vec_pretty(&File { kind: KIND.into(), keys }).unwrap_or_default()
    }

    /// Gives a command the keys of the layout again. Returns the one they were
    /// taken from.
    pub fn restore(&mut self, cmd: Cmd) -> Option<Cmd> {
        let taken = self.assign(cmd, Keymap::new(&KeyPrefs::of(self.layout)).of(cmd).to_vec());
        self.tidy_up();
        taken
    }

    /// The layout as it comes. Sets of commands stay, without their keys.
    pub fn reset(&mut self) {
        self.changed.clear();
        self.hand = Hand::default();
    }

    /// Forgets changes that change nothing.
    pub fn tidy_up(&mut self) {
        let plain = Keymap::new(&KeyPrefs::of(self.layout));
        let same = |id: &str, keys: &[String]| {
            let Some(cmd) = Cmd::from_id(id) else { return false };
            let now: Vec<_> = keys.iter().filter_map(|k| from_text(k)).collect();
            now == plain.of(cmd) && !matches!(cmd, Cmd::Chain(_) | Cmd::Preset(_))
        };
        self.changed.retain(|id, keys| !same(id, keys));
    }

    /// Commands that have a key in the layout and none in this set.
    pub fn without_key(&self) -> Vec<Cmd> {
        let (plain, now) = (Keymap::new(&KeyPrefs::of(self.layout)), Keymap::new(self));
        let all = TABLE.iter().flat_map(|(_, list)| list.iter().map(|e| e.0));
        all.filter(|c| now.of(*c).is_empty() && !plain.of(*c).is_empty()).collect()
    }

    /// Gives a command one key more. Used for files that only know some of the
    /// commands.
    pub(super) fn add(&mut self, cmd: Cmd, keys: Vec<egui::KeyboardShortcut>) {
        self.assign(cmd, keys);
        debug_assert!(self.changed[&cmd.id()].iter().all(|k| to_text(&from_text(k).unwrap()) == *k));
    }
}

impl Prefs {
    /// A name that no other set has.
    pub fn free_key_name(&self, wish: &str) -> String {
        let wish = wish.trim();
        let taken = |n: &str| {
            let all = self.key_sets.iter().chain([&self.keys]).map(|s| s.name.as_str());
            all.chain(Layout::ALL.map(Layout::label)).any(|o| o.eq_ignore_ascii_case(n))
        };
        let mut names = std::iter::once(wish.to_owned()).chain((2..).map(|n| format!("{wish} {n}")));
        names.find(|n| !n.is_empty() && !taken(n)).unwrap()
    }

    /// Puts the set in use aside, if it is one's own, and takes another one.
    pub fn switch_keys(&mut self, keys: KeyPrefs) {
        self.key_sets.retain(|s| s.name != keys.name || keys.name.is_empty());
        let old = std::mem::replace(&mut self.keys, keys);
        if !old.name.is_empty() && old.name != self.keys.name {
            self.key_sets.push(old);
            self.key_sets.sort_by_key(|s| s.name.to_lowercase());
        }
    }

    /// Brings all sets up to date after they were loaded.
    pub fn update_keys(&mut self) {
        self.key_sets.iter_mut().chain([&mut self.keys]).for_each(KeyPrefs::update);
        if self.keys.name.is_empty() && !self.keys.is_plain() {
            self.keys.name = self.free_key_name("My keys");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::check;
    use super::*;
    use crate::keys::Go;

    fn k(t: &str) -> egui::KeyboardShortcut {
        from_text(t).unwrap()
    }

    #[test]
    fn sets_can_be_shared() {
        let mut p = KeyPrefs { name: "Mine".into(), ..KeyPrefs::of(Layout::TVPaint) };
        p.assign(Cmd::Undo, vec![k("Q")]);
        let id = p.add_chain(vec![Cmd::Clear.id(), Cmd::NextDrawing.id()]);
        p.assign(Cmd::Chain(id), vec![k("Alt+Q")]);
        p.assign(Cmd::Preset(3), vec![k("Alt+3")]);
        p.hand.lines[1] = Go::Own;
        let mut other = KeyPrefs::default();
        other.assign(Cmd::Preset(1), vec![k("Alt+1")]);
        let r = read(&p.to_file(), EXTENSION, &other).unwrap().keys;
        p.changed.remove("Preset(3)");
        p.changed.insert("Preset(1)".into(), vec!["Alt+1".into()]);
        assert_eq!(r, p, "everything but the layers, which are the other one's own");
        check(&r);
        assert!(read(b"{}", EXTENSION, &other).is_err());
        assert!(read(br#"{"kind":"Anima keys","changed":{"Nonsense":["Q"],"Undo":["What"]}}"#, "json", &other).is_ok());
    }

    #[test]
    fn older_files_keep_the_first_frame() {
        let old = r#"{"layout":"TVPaint","changed":{"FirstFrame":["Home"],"Undo":["U"]}}"#;
        let mut p = Prefs { keys: serde_json::from_str(old).unwrap(), ..Default::default() };
        assert_eq!(p.keys.version, 0);
        p.update_keys();
        assert_eq!((p.keys.name.as_str(), p.keys.version), ("My keys", VERSION));
        let map = check(&p.keys);
        assert_eq!((map.of(Cmd::FrameAll), map.of(Cmd::FirstFrame)), (&[k("Home")][..], &[k("Ctrl+Home")][..]));
        // Those who have put it there since then mean it.
        p.keys.assign(Cmd::FirstFrame, vec![k("Home")]);
        p.update_keys();
        assert_eq!(check(&p.keys).of(Cmd::FirstFrame), [k("Home")]);
    }

    #[test]
    fn one_at_a_time_and_none_gets_lost() {
        let mut p = Prefs::default();
        p.switch_keys(KeyPrefs::of(Layout::TVPaint));
        assert!(p.key_sets.is_empty() && p.keys.is_plain());
        p.keys.assign(Cmd::Undo, vec![k("Q")]);
        p.update_keys();
        p.switch_keys(KeyPrefs::of(Layout::Anima));
        assert_eq!((p.key_sets.len(), p.keys.title()), (1, "Anima"));
        assert_eq!((p.free_key_name("my keys"), p.free_key_name("Anima")), ("my keys 2".into(), "Anima 2".into()));
        let mine = p.key_sets[0].clone();
        p.switch_keys(mine);
        assert_eq!((p.key_sets.len(), p.keys.title()), (0, "My keys"));
    }

    #[test]
    fn single_commands_go_back() {
        let mut p = KeyPrefs::default();
        p.assign(Cmd::Undo, vec![k("B")]);
        assert_eq!(p.changed.len(), 2, "the brush has lost its key");
        assert_eq!(p.without_key(), [Cmd::Use(crate::app::Tool::Brush)]);
        assert_eq!(p.restore(Cmd::Use(crate::app::Tool::Brush)), Some(Cmd::Undo));
        assert_eq!(p.changed.keys().collect::<Vec<_>>(), ["Undo"]);
        p.restore(Cmd::Undo);
        assert!(p.is_plain());
    }
}

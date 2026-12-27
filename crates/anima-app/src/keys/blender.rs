//! Reading the keymaps that Blender exports: the parts about getting around,
//! curves and nodes. All the rest is about things that Anima does not have.

use super::{tidy, Go, Hand, KeyPrefs, Read, PAD_POINT};
use crate::commands::Cmd;
use crate::{graph, nodes};
use egui::{Key, KeyboardShortcut, Modifiers};

/// These files are little Python programs around one big value. It is read
/// without running anything.
#[derive(Debug, PartialEq)]
enum Py {
    List(Vec<Py>),
    Dict(Vec<(Py, Py)>),
    Text(String),
    Number(f64),
    Flag(bool),
    None,
}

impl Py {
    fn get(&self, key: &str) -> Option<&Py> {
        let Py::Dict(list) = self else { return None };
        list.iter().find(|(k, _)| k.text() == Some(key)).map(|e| &e.1)
    }
    fn text(&self) -> Option<&str> {
        if let Py::Text(t) = self {
            Some(t)
        } else {
            None
        }
    }
    fn list(&self) -> &[Py] {
        if let Py::List(l) = self {
            l
        } else {
            &[]
        }
    }
    fn is(&self, key: &str) -> bool {
        matches!(self.get(key), Some(Py::Flag(true))) || matches!(self.get(key), Some(Py::Number(n)) if *n > 0.0)
    }
}

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    /// The next character that is not a space or in a remark.
    fn peek(&mut self) -> Option<char> {
        loop {
            self.rest = self.rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\\');
            match self.rest.strip_prefix('#') {
                Some(remark) => self.rest = remark.split_once('\n').map_or("", |r| r.1),
                None => return self.rest.chars().next(),
            }
        }
    }

    fn take(&mut self, c: char) -> bool {
        let is = self.peek() == Some(c);
        if is {
            self.rest = &self.rest[c.len_utf8()..];
        }
        is
    }

    fn value(&mut self, depth: usize) -> Option<Py> {
        if depth > 40 {
            return None;
        }
        let c = self.peek()?;
        match c {
            '[' | '(' => {
                self.take(c);
                let end = if c == '[' { ']' } else { ')' };
                let mut list = Vec::new();
                while !self.take(end) {
                    list.push(self.value(depth + 1)?);
                    if !self.take(',') && self.peek() != Some(end) {
                        return None;
                    }
                }
                Some(Py::List(list))
            }
            '{' => {
                self.take(c);
                let mut list = Vec::new();
                while !self.take('}') {
                    let key = self.value(depth + 1)?;
                    if !self.take(':') {
                        return None;
                    }
                    list.push((key, self.value(depth + 1)?));
                    if !self.take(',') && self.peek() != Some('}') {
                        return None;
                    }
                }
                Some(Py::Dict(list))
            }
            '"' | '\'' => {
                self.take(c);
                let (mut out, mut escaped) = (String::new(), false);
                for (i, d) in self.rest.char_indices() {
                    if d == c && !escaped {
                        self.rest = &self.rest[i + 1..];
                        return Some(Py::Text(out));
                    }
                    escaped = d == '\\' && !escaped;
                    if !escaped {
                        out.push(d);
                    }
                }
                None
            }
            _ => {
                let end = self.rest.find(|c: char| !c.is_alphanumeric() && !"+-._".contains(c));
                let (word, rest) = self.rest.split_at(end.unwrap_or(self.rest.len()));
                self.rest = rest;
                match word {
                    "True" => Some(Py::Flag(true)),
                    "False" => Some(Py::Flag(false)),
                    "None" => Some(Py::None),
                    n => n.parse().ok().map(Py::Number),
                }
            }
        }
    }
}

fn key(name: &str) -> Option<Key> {
    let digits = ["ZERO", "ONE", "TWO", "THREE", "FOUR", "FIVE", "SIX", "SEVEN", "EIGHT", "NINE"];
    if let Some(n) = digits.iter().position(|d| *d == name) {
        return Key::from_name(&n.to_string());
    }
    Some(match name {
        "LEFT_ARROW" => Key::ArrowLeft,
        "RIGHT_ARROW" => Key::ArrowRight,
        "UP_ARROW" => Key::ArrowUp,
        "DOWN_ARROW" => Key::ArrowDown,
        "HOME" => Key::Home,
        "END" => Key::End,
        "PAGE_UP" => Key::PageUp,
        "PAGE_DOWN" => Key::PageDown,
        "SPACE" => Key::Space,
        "TAB" => Key::Tab,
        "RET" => Key::Enter,
        "BACK_SPACE" => Key::Backspace,
        "DEL" => Key::Delete,
        "INSERT" => Key::Insert,
        "MINUS" => Key::Minus,
        "PLUS" => Key::Plus,
        "EQUAL" => Key::Equals,
        "COMMA" => Key::Comma,
        "PERIOD" => Key::Period,
        "NUMPAD_PERIOD" => PAD_POINT,
        "SEMI_COLON" => Key::Semicolon,
        "QUOTE" => Key::Quote,
        "SLASH" => Key::Slash,
        "BACK_SLASH" => Key::Backslash,
        "LEFT_BRACKET" => Key::OpenBracket,
        "RIGHT_BRACKET" => Key::CloseBracket,
        "ACCENT_GRAVE" => Key::Backtick,
        // Letters and F1 to F24.
        n if n.len() <= 3 => Key::from_name(n)?,
        _ => return None,
    })
}

/// What a function of Blender is here. `with` looks up its settings.
fn from_blender<'a>(map: &str, function: &str, with: impl Fn(&str) -> Option<&'a Py>) -> Option<Cmd> {
    use graph::Act as G;
    use nodes::Act as N;
    let text = |name: &str| with(name).and_then(Py::text).unwrap_or("");
    let (curves, nodes) = (map == "Graph Editor", map == "Node Editor");
    Some(match function {
        "view3d.view_all" | "graph.view_all" | "node.view_all" | "action.view_all" => Cmd::FrameAll,
        "view3d.view_selected" | "graph.view_selected" | "node.view_selected" | "action.view_selected" => {
            Cmd::FrameSelected
        }
        "graph.interpolation_type" => Cmd::Curve(G::Interpolation),
        "graph.handle_type" => Cmd::Curve(G::Handles),
        "graph.extrapolation_type" => Cmd::Curve(G::Beyond),
        "transform.translate" if curves => Cmd::Curve(G::Move),
        "transform.resize" if curves => Cmd::Curve(G::Scale),
        "graph.duplicate_move" => Cmd::Curve(G::Duplicate),
        "graph.keyframe_insert" => Cmd::Curve(G::Add),
        "graph.delete" => Cmd::Curve(G::Delete),
        "wm.call_menu" if text("name") == "GRAPH_MT_delete" => Cmd::Curve(G::Delete),
        "graph.select_box" => Cmd::Curve(G::Box),
        "graph.select_all" => Cmd::Curve(match text("action") {
            "DESELECT" => G::Nothing,
            "INVERT" => G::Invert,
            _ => G::All,
        }),
        "graph.hide" if matches!(with("unselected"), Some(Py::Flag(true))) => Cmd::Curve(G::HideOthers),
        "graph.hide" => Cmd::Curve(G::Hide),
        "graph.reveal" => Cmd::Curve(G::ShowAll),
        "node.add_search" => Cmd::Node(N::Add),
        "wm.call_menu" if text("name") == "NODE_MT_add" => Cmd::Node(N::Add),
        "transform.translate" | "node.translate_attach" if nodes => Cmd::Node(N::Move),
        "node.duplicate_move" => Cmd::Node(N::Duplicate),
        "node.delete" => Cmd::Node(N::Delete),
        "node.mute_toggle" => Cmd::Node(N::Mute),
        "node.hide_toggle" => Cmd::Node(N::Fold),
        "node.join" => Cmd::Node(N::Frame),
        "node.group_make" => Cmd::Node(N::Group),
        "node.group_ungroup" => Cmd::Node(N::Ungroup),
        "node.group_edit" => Cmd::Node(N::Open),
        "node.select_all" => match text("action") {
            "DESELECT" => Cmd::Node(N::Nothing),
            "INVERT" => return None,
            _ => Cmd::Node(N::All),
        },
        _ => return None,
    })
}

/// It adds to what is in use, for there is no drawing in a Blender file.
pub fn read(data: &[u8], old: &KeyPrefs) -> Result<Read, String> {
    let text = String::from_utf8_lossy(data);
    let wrong = || "this is not a keymap that Blender has exported".to_owned();
    let (_, rest) = text.split_once("keyconfig_data").ok_or_else(wrong)?;
    let rest = &rest[rest.find('[').ok_or_else(wrong)?..];
    let all = Reader { rest }.value(0).ok_or_else(wrong)?;
    let mut out = Read::new("Blender", old.clone());
    let mut found: Vec<(Cmd, Vec<KeyboardShortcut>)> = Vec::new();
    for map in all.list() {
        let [Py::Text(map), _, items] = map.list() else { continue };
        for item in items.get("items").map_or(&[][..], Py::list) {
            let [Py::Text(function), event, more] = item.list() else { continue };
            if matches!(more.get("active"), Some(Py::Flag(false))) {
                continue;
            }
            // Ctrl and the key of a Mac are one here.
            let command = event.is("ctrl") || event.is("oskey");
            let m = Modifiers { alt: event.is("alt"), shift: event.is("shift"), command, ..Modifiers::NONE };
            let what = event.get("type").and_then(Py::text).unwrap_or("");
            if matches!(what, "LEFTMOUSE" | "PEN" | "EVT_TWEAK_L") {
                let go = match function.as_str() {
                    "view2d.pan" | "view3d.move" => Go::Pan,
                    "view2d.zoom" | "view3d.zoom" => Go::Zoom,
                    _ => continue,
                };
                let hand = &mut out.keys.hand;
                let list = if map == "View2D" { &mut hand.lines } else { &mut hand.canvas };
                if let Some(i) = Hand::which(m) {
                    list[i] = go;
                    out.known += 1;
                }
                continue;
            }
            let settings = more.get("properties").map_or(&[][..], Py::list);
            let with = |name: &str| settings.iter().map(Py::list).find(|p| p[0].text() == Some(name)).map(|p| &p[1]);
            let Some((cmd, key)) = from_blender(map, function, with).zip(key(what)) else { continue };
            let k = tidy(key, m);
            match found.iter_mut().find(|f| f.0 == cmd) {
                Some(f) if f.1.contains(&k) => {}
                Some(f) => f.1.push(k),
                None => found.push((cmd, vec![k])),
            }
        }
    }
    out.known += found.iter().map(|f| f.1.len()).sum::<usize>();
    if out.known == 0 {
        return Err("there is nothing in this file about getting around, curves or nodes".into());
    }
    // What works everywhere takes no key from anything else.
    let now = super::Keymap::new(old);
    for (cmd, keys) in &mut found {
        keys.retain(|k| super::ring(*cmd) > 0 || now.find(k.logical_key, k.modifiers).is_none_or(|c| c == *cmd));
        if keys.is_empty() {
            keys.extend(now.of(*cmd));
        }
    }
    found.into_iter().for_each(|(cmd, keys)| out.keys.add(cmd, keys));
    out.keys.tidy_up();
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::from_text;
    use super::super::tests::check;
    use super::*;

    const FILE: &str = r#"keyconfig_version = (3, 2, 44)
keyconfig_data = \
[("View2D",
  {"space_type": 'EMPTY', "region_type": 'WINDOW'},
  {"items":
   [("view2d.pan", {"type": 'LEFTMOUSE', "value": 'CLICK_DRAG', "shift": True, "alt": True}, None),
    ("view2d.zoom", {"type": 'LEFTMOUSE', "value": 'CLICK_DRAG', "alt": True}, None),  # the other way round
    ("view2d.zoom_in", {"type": 'WHEELINMOUSE', "value": 'PRESS'}, None),
    ],
   },
  ),
 ("Graph Editor",
  {"space_type": 'GRAPH_EDITOR', "region_type": 'WINDOW'},
  {"items":
   [("graph.extrapolation_type", {"type": 'Q', "value": 'PRESS', "ctrl": True}, None),
    ("graph.select_all", {"type": 'A', "value": 'PRESS', "shift": 1},
     {"properties": [("action", 'DESELECT')]}),
    ("graph.hide", {"type": 'J', "value": 'PRESS'}, {"active":False}),
    ("graph.view_all", {"type": 'C', "value": 'PRESS', "shift": True}, None),
    ("graph.view_selected", {"type": 'NUMPAD_PERIOD', "value": 'PRESS', "repeat": -1.5e0}, None),
    ],
   },
  ),
 ]

if __name__ == "__main__":
    pass
"#;

    #[test]
    fn blender_files() {
        let mut old = KeyPrefs::default();
        old.assign(Cmd::Undo, vec![from_text("U").unwrap()]);
        let r = read(FILE.as_bytes(), &old).unwrap();
        let map = check(&r.keys);
        assert_eq!((r.keys.hand.lines[..2].to_vec(), r.known), (vec![Go::Zoom, Go::Pan], 6));
        assert_eq!(r.keys.hand.canvas, Hand::default().canvas);
        let of = |c: Cmd| map.of(c).to_vec();
        assert_eq!(of(Cmd::Curve(graph::Act::Beyond)), [from_text("Ctrl+Q").unwrap()]);
        assert_eq!(of(Cmd::Curve(graph::Act::Nothing)), [from_text("Shift+A").unwrap()]);
        assert_eq!(of(Cmd::FrameSelected), [KeyboardShortcut::new(Modifiers::NONE, PAD_POINT)]);
        assert_eq!(of(Cmd::Undo), [from_text("U").unwrap()], "one's own stay");
        assert_eq!(of(Cmd::FrameAll), [from_text("Home").unwrap()], "Shift + C is the camera");
        assert_eq!(of(Cmd::Curve(graph::Act::Hide)), [from_text("H").unwrap()], "that one was switched off");
        for bad in ["", "keyconfig_data = [", "keyconfig_data = [(1, 2", "keyconfig_data = [('A' 'B')]"] {
            assert!(read(bad.as_bytes(), &old).is_err(), "{bad}");
        }
        let deep = format!("keyconfig_data = {}", "[".repeat(100_000));
        assert!(read(deep.as_bytes(), &old).is_err());
    }
}

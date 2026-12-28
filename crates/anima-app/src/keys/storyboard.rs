//! Reading the keyboard files that Storyboard Pro writes. They hold what
//! somebody has changed, and nothing about the rest.

use super::{symbol, tidy, KeyPrefs, Layout, Read};
use crate::app::{Form, Tool};
use crate::commands::Cmd;
use egui::{Key, KeyboardShortcut, Modifiers};

/// What Storyboard Pro calls things, without the ending "_KEY".
fn from_storyboard(name: &str) -> Option<Cmd> {
    use Cmd::*;
    Some(match name {
        "DRAWING_BRUSH_TOOL" => Use(Tool::Brush),
        "DRAWING_PENCIL_TOOL" => Use(Tool::Pencil),
        "DRAWING_ERASER_TOOL" => Use(Tool::Eraser),
        "DRAWING_SELECT_TOOL" => Use(Tool::Transform),
        "DRAWING_PAINT_TOOL" => Use(Tool::Fill),
        "DRAWING_COLOR_DROPPER_TOOL" => Use(Tool::Picker),
        "DRAWING_LINE_TOOL" => Use(Tool::Line),
        "DRAWING_RECTANGLE_TOOL" => Shape(Form::Rect, false),
        "DRAWING_ELLIPSE_TOOL" => Shape(Form::Ellipse, false),
        "DRAWING_HAND_TOOL" => Pan,
        "DRAWING_ZOOM_TOOL" => Zoom,
        "RESIZE_PEN_STYLE_TOOL" => Size,
        "RESET_PAN_AND_ZOOM" | "RESET_ZOOM" => FitView,
        "OVERRIDE_ZOOM_IN" => ZoomIn,
        "OVERRIDE_ZOOM_OUT" => ZoomOut,
        "TOGGLE_PLAYBACK" => Play,
        "ADD_FRAME" => Longer,
        "REMOVE_FRAME" => Shorter,
        "SPLIT_PANEL" => SplitDrawing,
        "SELECT_ALL_PANELS_IN_CURRENT_SCENE" => SelectDrawings,
        "NEW_SCENE" => NewShot,
        "ADD_VECTOR_LAYER" | "ADD_BITMAP_LAYER" => NewLayer,
        "GROUP_SELECTED_LAYERS" => GroupLayer,
        _ => return None,
    })
}

/// "Ctrl+Shift+PgUp" and the like.
fn key(text: &str) -> Option<KeyboardShortcut> {
    let (mut m, mut rest) = (Modifiers::NONE, text);
    while let Some((name, tail)) = rest.split_once('+').filter(|(n, t)| !n.is_empty() && !t.is_empty()) {
        match name {
            "Ctrl" => m.command = true,
            "Meta" => m.ctrl = true,
            "Alt" => m.alt = true,
            "Shift" => m.shift = true,
            // The key on the number pad.
            "Num" => {}
            _ => return None,
        }
        rest = tail;
    }
    let key = match rest {
        "PgUp" => Key::PageUp,
        "PgDown" => Key::PageDown,
        "Del" => Key::Delete,
        "Ins" => Key::Insert,
        "Esc" => Key::Escape,
        "Return" => Key::Enter,
        "~" => Key::Backtick,
        other => Key::from_name(other)?,
    };
    debug_assert!(!symbol(key) || !tidy(key, m).modifiers.shift);
    Some(tidy(key, m))
}

/// The value of something like `id="…"` in a tag.
fn value(tag: &str, name: &str) -> Option<String> {
    let start = tag.find(&format!(" {name}=\""))? + name.len() + 3;
    let text = &tag[start..start + tag[start..].find('"')?];
    let signs = [("&lt;", "<"), ("&gt;", ">"), ("&quot;", "\""), ("&apos;", "'"), ("&amp;", "&")];
    Some(signs.iter().fold(text.to_owned(), |t, (from, to)| t.replace(from, to)))
}

pub fn read(data: &[u8], old: &KeyPrefs) -> Result<Read, String> {
    let text = String::from_utf8_lossy(data);
    if !text.contains("<shortcuts") {
        return Err("this is not a keyboard file from Storyboard Pro".into());
    }
    let mut out =
        Read::new("Storyboard Pro", KeyPrefs { chains: old.chains.clone(), ..KeyPrefs::of(Layout::Storyboard) });
    let mut found: Vec<(Cmd, Vec<KeyboardShortcut>)> = Vec::new();
    let mut id = String::new();
    for tag in text.split('<').skip(1).filter_map(|t| t.split_once('>')).map(|t| t.0) {
        if tag.starts_with("shortcut ") {
            id = value(tag, "id").unwrap_or_default().trim_end_matches("_KEY").to_owned();
        }
        let Some(name) = value(tag, "key").filter(|k| tag.starts_with("flavour ") && !k.is_empty()) else { continue };
        match (from_storyboard(&id), key(&name)) {
            (Some(cmd), Some(k)) => match found.iter_mut().find(|f| f.0 == cmd) {
                Some(f) if f.1.contains(&k) => {}
                Some(f) => f.1.push(k),
                None => found.push((cmd, vec![k])),
            },
            _ => out.unknown.push((id.to_lowercase().replace('_', " "), name)),
        }
    }
    if found.is_empty() {
        return Err("there are no keys in this file that Anima knows".into());
    }
    out.known = found.iter().map(|f| f.1.len()).sum();
    found.into_iter().for_each(|(cmd, keys)| out.keys.add(cmd, keys));
    out.keys.keep_own(old);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::tests::check;
    use super::super::{from_text, to_text};
    use super::*;

    #[test]
    fn storyboard_pro_files() {
        let entry = |id: &str, key: &str| {
            format!("<shortcut id=\"{id}\">\n <flavour key=\"{key}\" id=\"Toon Boom Storyboard\"/>\n</shortcut>\n")
        };
        let file = [
            "<?xml version='1.0' encoding='UTF-8'?>\n<shortcuts currentFlavour=\"Toon Boom Storyboard\">".to_owned(),
            entry("DRAWING_ERASER_TOOL_KEY", "Shift+D"),
            entry("RESIZE_PEN_STYLE_TOOL_KEY", "G"),
            entry("RESET_ZOOM_KEY", ""),
            entry("ADD_FRAME_KEY", "Ctrl+="),
            entry("BLUR_BITMAP_LAYER_KEY", "Alt+&lt;"),
            "</shortcuts>".to_owned(),
        ];
        let r = read(file.concat().as_bytes(), &KeyPrefs::default()).unwrap();
        let map = check(&r.keys);
        let of = |c: Cmd| map.of(c).iter().map(to_text).collect::<Vec<_>>();
        assert_eq!((of(Cmd::Use(Tool::Eraser)), of(Cmd::Size)), (vec!["Shift+D".into()], vec!["G".to_owned()]));
        assert_eq!(map.of(Cmd::Longer), [from_text("Ctrl+Equals").unwrap()]);
        // The rest is as Storyboard Pro comes.
        assert_eq!(map.of(Cmd::OnionSkin), [from_text("Alt+O").unwrap()]);
        assert_eq!((r.known, r.unknown), (3, vec![("blur bitmap layer".to_owned(), "Alt+<".to_owned())]));
        assert_eq!(key("Ctrl+Shift+PgUp").map(|k| to_text(&k)), Some("Ctrl+Shift+PageUp".into()));
        assert_eq!(key("Ctrl++").map(|k| to_text(&k)), Some("Ctrl+Plus".into()));
        assert!(read(b"<html>", &KeyPrefs::default()).is_err());
    }
}

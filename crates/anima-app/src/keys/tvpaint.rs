//! Reading the keyboard files that TVPaint writes.

use super::{tidy, to_text, KeyPrefs, Layout, Read};
use crate::app::{Form, Tool};
use crate::commands::Cmd;
use anima_core::{Mark, StrokeMode};
use egui::{Key, KeyboardShortcut, Modifiers};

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
pub fn read(data: &[u8], old: &KeyPrefs) -> Result<Read, String> {
    // Plain Latin text; every byte is a character.
    let text: String = data.iter().map(|b| *b as char).collect();
    if !text.lines().any(|l| l.trim().eq_ignore_ascii_case("[Keyboard]")) {
        return Err("this is not a TVPaint keyboard file".into());
    }
    let mut out = Read::new("TVPaint", KeyPrefs { chains: old.chains.clone(), ..KeyPrefs::of(Layout::TVPaint) });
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
            out.keys.hand.wheel_resizes |= function.starts_with("IncreaseToolsSize");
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
    // Home shows all of what the pointer is over. The first frame is on Ctrl +
    // Home, unless that has something else to do.
    let home = |t: &str| super::from_text(t).unwrap();
    let used = found.iter().any(|f| f.1.contains(&home("Ctrl+Home")));
    if let Some(f) = found.iter_mut().find(|f| f.0 == Cmd::FirstFrame && f.1.contains(&home("Home"))) {
        f.1.retain(|k| *k != home("Home"));
        f.1.extend((!used).then(|| home("Ctrl+Home")));
    }
    // Holding Space to pan is too useful to lose to another key.
    if let Some(f) = found.iter_mut().find(|f| f.0 == Cmd::Pan) {
        f.1.push(KeyboardShortcut::new(Modifiers::NONE, Key::Space));
    }
    out.keys.changed = found.into_iter().map(|(c, k)| (c.id(), k.iter().map(to_text).collect())).collect();
    out.keys.keep_own(old);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::super::from_text;
    use super::super::tests::check;
    use super::*;
    use crate::commands::TABLE;
    use crate::keys::Chain;

    #[test]
    fn tvpaint_keyboard_files() {
        let file = b"[Keyboard]\r\nV=PrevInstance\r\nB=NextInstance\r\nShift Z=PlayPreview\r\nCtrl Shift Up=BookmarkToggle\r\n\
            Page Up=LayerPrevKey\r\nbraquet=ZoomFlipX\r\n]=ZoomFlipX\r\nCtrl Pad 0=ZoomOneOne\r\nE=none\r\n\
            Ctrl N=NewLayer, LayerMakeAnim\r\nA=ZoomShake\r\nHome=LayerFirstImage\r\nY=FlipBrushY\r\n>=ZoomIn\r\n+=AddInstance\r\n\
            Wheel Up=IncreaseToolsSize\r\nMiddle Button=ShowPanel\r\n[Other]\r\nQ=Undo\r\n";
        let r = read(file, &KeyPrefs::default()).unwrap();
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
        assert_eq!((find("Home"), find("Ctrl+Home")), (Some(Cmd::FrameAll), Some(Cmd::FirstFrame)));
        assert!(find("Q") != Some(Cmd::Undo), "another section");
        assert_eq!((r.keys.hand.wheel_resizes, r.known), (true, 13));
        assert_eq!(r.unknown, [("FlipBrushY".to_owned(), "Y".to_owned())]);
        assert!(read(b"hello", &KeyPrefs::default()).is_err());
    }

    #[test]
    fn several_commands_on_a_key() {
        let file = b"[Keyboard]\r\nCtrl N=NewLayer, LayerMakeAnim\r\nY=NewLayer, AppendImage,NoIdea,LayerRight\r\n\
            Ctrl Y=NewLayer,AppendImage,LayerRight\r\nQ=Clear,Undo\r\nCtrl B=LayerMakeAnim\r\n";
        let mut old = KeyPrefs::default();
        let own = old.add_chain(vec![Cmd::Clear.id(), Cmd::NextDrawing.id()]);
        old.assign(Cmd::Chain(own), vec![from_text("Q").unwrap(), from_text("Alt+Q").unwrap()]);
        old.assign(Cmd::Preset(2), vec![from_text("Alt+2").unwrap()]);
        let r = read(file, &old).unwrap();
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

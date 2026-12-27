//! The dialog that connects AI apps: the switch, and what to tell each app.

use crate::app::App;
use crate::dialogs::Outcome;
use crate::{prefs, theme};
use egui::{RichText, Ui};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const NAME: &str = "anima";

/// How an AI app starts the helper.
struct Entry {
    command: String,
    args: Vec<String>,
    /// Why this would not work for long.
    moves: bool,
}

impl Entry {
    fn new() -> Entry {
        let var = |name| std::env::var_os(name).map(PathBuf::from);
        // An AppImage is unpacked somewhere else each time.
        let exe = var("APPIMAGE").or_else(|| std::env::current_exe().ok()).unwrap_or_else(|| "anima".into());
        let command = exe.to_string_lossy().into_owned();
        let mut args = vec!["mcp".to_owned()];
        // AI apps do not pass these on.
        if var("ANIMA_HOME").or(var("XDG_CONFIG_HOME").filter(|_| cfg!(target_os = "linux"))).is_some() {
            args.push(prefs::dir().to_string_lossy().into_owned());
        }
        let moves =
            cfg!(target_os = "macos") && ["/AppTranslocation/", "/Volumes/"].iter().any(|p| command.contains(p));
        Entry { command, args, moves }
    }

    fn json(&self) -> Value {
        json!({ "command": self.command, "args": self.args })
    }

    /// For the settings of any AI app.
    fn settings(&self) -> String {
        serde_json::to_string_pretty(&json!({ "mcpServers": { NAME: self.json() } })).expect("plain data")
    }

    fn claude_code(&self) -> String {
        let all: Vec<String> = std::iter::once(&self.command).chain(&self.args).map(|a| quoted(a)).collect();
        format!("claude mcp add --scope user {NAME} -- {}", all.join(" "))
    }
}

/// For a command line.
fn quoted(arg: &str) -> String {
    let plain = |c: char| c.is_ascii_alphanumeric() || "/._-+:".contains(c);
    match arg {
        a if !a.is_empty() && a.chars().all(plain) => a.into(),
        a if cfg!(windows) => format!("\"{a}\""),
        a => format!("'{}'", a.replace('\'', r"'\''")),
    }
}

/// Where the Claude app keeps its settings, if it is on this computer.
fn claude_settings() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let mut places = Vec::new();
    if cfg!(target_os = "windows") {
        // From the store it has a folder of its own that stands in for the
        // usual one.
        let packages = var("LOCALAPPDATA").and_then(|d| std::fs::read_dir(d.join("Packages")).ok());
        let own = packages.into_iter().flatten().flatten();
        let own = own.filter(|e| e.file_name().to_string_lossy().starts_with("Claude_"));
        places.extend(own.map(|e| e.path().join("LocalCache").join("Roaming").join("Claude")));
        places.extend(var("APPDATA").map(|d| d.join("Claude")));
    } else if cfg!(target_os = "macos") {
        places.extend(var("HOME").map(|d| d.join("Library/Application Support/Claude")));
    } else {
        places.extend(var("XDG_CONFIG_HOME").or(var("HOME").map(|h| h.join(".config"))).map(|d| d.join("Claude")));
    }
    places.into_iter().find(|d| d.is_dir()).map(|d| d.join("claude_desktop_config.json"))
}

fn read_settings(path: &Path) -> Result<Value, String> {
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(json!({})),
        Err(e) => return Err(e.to_string()),
    };
    let text = text.trim_start_matches('\u{feff}').trim();
    if text.is_empty() {
        return Ok(json!({}));
    }
    let v: Value = serde_json::from_str(text).map_err(|e| format!("the file has a mistake in it: {e}"))?;
    match v.is_object() && v.get("mcpServers").is_none_or(|s| s.is_object()) {
        true => Ok(v),
        false => Err("the file looks different from what was expected".into()),
    }
}

/// Adds Anima to the settings and leaves the rest as it is.
fn add_to_settings(path: &Path, entry: &Entry) -> Result<(), String> {
    let mut v = read_settings(path)?;
    v["mcpServers"][NAME] = entry.json();
    let text = serde_json::to_string_pretty(&v).expect("plain data");
    // Where a link leads, not in place of it.
    let real = path.canonicalize().unwrap_or_else(|_| path.to_owned());
    prefs::write_safely(&real, text.as_bytes()).map_err(|e| e.to_string())
}

#[derive(PartialEq)]
enum Claude {
    NotHere,
    Without,
    /// It would start a program that is somewhere else.
    Old,
    With,
}

pub struct Setup {
    entry: Entry,
    settings: Option<PathBuf>,
    claude: Claude,
    /// It has been added just now, or why not.
    added: Option<Result<(), String>>,
    copied: Option<(&'static str, f64)>,
}

impl Setup {
    pub fn new() -> Setup {
        let (entry, settings) = (Entry::new(), claude_settings());
        let mut s = Setup { entry, settings, claude: Claude::NotHere, added: None, copied: None };
        s.look();
        s
    }

    fn look(&mut self) {
        self.claude = match &self.settings {
            None => Claude::NotHere,
            Some(p) => match read_settings(p).ok().and_then(|v| v["mcpServers"].get(NAME).cloned()) {
                None => Claude::Without,
                Some(v) if v == self.entry.json() => Claude::With,
                Some(_) => Claude::Old,
            },
        };
    }
}

pub fn show(ui: &mut Ui, s: &mut Setup, app: &mut App) -> Outcome {
    ui.set_width(470.0);
    ui.heading("Connect AI apps");
    ui.label(
        "An AI app such as Claude can work in the project you have open: set up shots and layers, find what is left \
         to do, lay out the edit, look at frames, clean up drawings on a layer of its own, export.",
    );
    if ui.checkbox(&mut app.prefs.ai, "Let AI apps on this computer work with Anima").changed() {
        app.switch_ai();
        app.prefs.save();
    }
    if app.prefs.ai {
        ui.separator();
        if s.entry.moves {
            let text = "Move Anima to the Applications folder and open it from there first. Where it is now, AI apps \
                        would not find it again.";
            ui.label(RichText::new(text).color(theme::DANGER));
        }
        ui.add_enabled_ui(!s.entry.moves, |ui| apps(ui, s));
        ui.separator();
        ui.weak(match &app.ai.last {
            Some((who, when)) => match when.elapsed().as_secs() / 60 {
                0 => format!("{who} was here just now"),
                1 => format!("{who} was here a minute ago"),
                n if n < 120 => format!("{who} was here {n} minutes ago"),
                n => format!("{who} was here {} hours ago", n / 60),
            },
            None => "No AI app has done anything here yet".into(),
        });
    }
    ui.weak(
        "Each change is a step that you can undo. An AI app gets to see what it asks for, pictures of your frames \
         too, and usually sends it to the company that runs it.",
    );
    ui.add_space(4.0);
    let mut out = Outcome::Stay;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
        if ui.button("Close").clicked() {
            out = Outcome::Close;
        }
    });
    out
}

/// One row for each kind of AI app.
fn apps(ui: &mut Ui, s: &mut Setup) {
    egui::Grid::new("ai apps").num_columns(2).spacing([16.0, 10.0]).show(ui, |ui| {
        ui.label("Claude app");
        ui.vertical(|ui| claude_app(ui, s));
        ui.end_row();
        ui.label("Claude Code");
        ui.vertical(|ui| {
            let line = s.entry.claude_code();
            ui.horizontal(|ui| {
                copy(ui, s, "Copy command", &line);
                ui.weak("Run it once in a terminal");
            });
        });
        ui.end_row();
        ui.label("Other apps");
        let text = s.entry.settings();
        ui.horizontal(|ui| {
            copy(ui, s, "Copy settings", &text);
            ui.weak("For their list of MCP servers");
        });
        ui.end_row();
    });
}

fn claude_app(ui: &mut Ui, s: &mut Setup) {
    ui.horizontal(|ui| match s.claude {
        Claude::NotHere => _ = ui.weak("It is not on this computer"),
        Claude::With if s.added.is_some() => _ = ui.label("Anima is added. Quit Claude and open it again"),
        Claude::With => _ = ui.label("Anima is in its settings"),
        Claude::Without | Claude::Old => {
            let text = if s.claude == Claude::Old { "Update Anima in Claude" } else { "Add Anima to Claude" };
            let path = s.settings.clone().expect("it is there");
            if ui.button(text).on_hover_text(format!("Changes {}", path.display())).clicked() {
                s.added = Some(add_to_settings(&path, &s.entry));
                s.look();
            }
        }
    });
    if let Some(Err(e)) = &s.added {
        let text = format!(
            "That did not work: {e}. Copy the settings below, and put them in by hand: in Claude under Settings, \
             Developer, Edit Config."
        );
        ui.label(RichText::new(text).color(theme::DANGER));
    }
}

fn copy(ui: &mut Ui, s: &mut Setup, label: &'static str, text: &str) {
    let now = ui.input(|i| i.time);
    let fresh = s.copied.filter(|c| c.0 == label && now - c.1 < 2.0);
    if fresh.is_some() {
        ui.ctx().request_repaint_after_secs(2.0);
    }
    // As wide with either word, so that nothing jumps.
    let shown = if fresh.is_some() { "Copied" } else { label };
    if ui.add(egui::Button::new(shown).min_size(egui::vec2(110.0, 0.0))).on_hover_text(text).clicked() {
        ui.ctx().copy_text(text.into());
        s.copied = Some((label, now));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry() -> Entry {
        Entry {
            command: "/Applications/My Anima.app/Contents/MacOS/anima".into(),
            args: vec!["mcp".into()],
            moves: false,
        }
    }

    #[test]
    fn settings_keep_what_is_in_them() {
        let dir = std::env::temp_dir().join(format!("anima-setup-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("claude_desktop_config.json");
        add_to_settings(&path, &entry()).unwrap();
        assert_eq!(read_settings(&path).unwrap()["mcpServers"][NAME], entry().json());
        let old = r#"{ "theme": "dark", "mcpServers": { "files": { "command": "x" } }, "a": [1, 2.5] }"#;
        std::fs::write(&path, format!("\u{feff}{old}")).unwrap();
        add_to_settings(&path, &entry()).unwrap();
        let mut v = read_settings(&path).unwrap();
        assert_eq!(v["mcpServers"].as_object_mut().unwrap().remove(NAME), Some(entry().json()));
        assert_eq!(v, serde_json::from_str::<Value>(old).unwrap());
        // Never over something that cannot be read.
        for odd in ["{ \"theme\": ", "[]", r#"{ "mcpServers": 3 }"#] {
            std::fs::write(&path, odd).unwrap();
            assert!(add_to_settings(&path, &entry()).is_err());
            assert_eq!(std::fs::read_to_string(&path).unwrap(), odd);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn commands_can_be_pasted() {
        let line = entry().claude_code();
        let quote = if cfg!(windows) { '"' } else { '\'' };
        let path = format!("{quote}/Applications/My Anima.app/Contents/MacOS/anima{quote}");
        assert_eq!(line, format!("claude mcp add --scope user anima -- {path} mcp"));
        assert_eq!(quoted("/usr/bin/anima"), "/usr/bin/anima");
    }
}

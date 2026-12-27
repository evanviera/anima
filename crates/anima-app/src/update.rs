//! Keeps Anima up to date. Once a day it asks GitHub for a small file that
//! names the newest version. That file counts only with a signature by the
//! update key of Anima, and the new version only if it is the one the file
//! describes. So it does not matter who sent them.

use crate::app::App;
use crate::dialogs::{button_row, Dialog, Outcome};
use crate::theme;
use anima_core::export::program;
use base64::prelude::{Engine, BASE64_STANDARD};
use ed25519_dalek::{Signature, VerifyingKey};
use egui::{RichText, Ui};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
/// The public half of the update key. Without one there are no updates. The
/// other half is made by `scripts/make-update-key.sh`.
const KEY: &str = include_str!("update-key.txt");
const RELEASES: &str = "https://github.com/evanviera/anima/releases";
const ID: &str = "app.anima.Anima";
const SYSTEM: &str = std::env::consts::OS;
const DAY: u64 = 24 * 60 * 60;
/// Folders for new versions start like this, next to the program.
const FOLDER: &str = ".anima-update-";
const STOPPED: &str = "It was stopped.";

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UpdatePrefs {
    pub on: bool,
    /// When Anima last looked, in seconds since 1970.
    pub looked: u64,
    /// Why the last update did not work, to say so the next time.
    pub trouble: Option<String>,
}

impl Default for UpdatePrefs {
    fn default() -> Self {
        UpdatePrefs { on: true, looked: 0, trouble: None }
    }
}

/// What the signed file says about the newest version.
#[derive(Clone, Debug, PartialEq, Deserialize)]
pub struct Release {
    pub version: String,
    /// By operating system.
    #[serde(default)]
    files: BTreeMap<String, File>,
}

#[derive(Clone, Debug, PartialEq, Deserialize)]
struct File {
    name: String,
    size: u64,
    sha256: String,
}

impl Release {
    /// Reads the file if its signature is right.
    fn read(text: &[u8], signature: &str, key: &VerifyingKey) -> Result<Release, String> {
        let wrong = || "The update is not signed by Anima.".to_owned();
        let bytes = BASE64_STANDARD.decode(signature.trim()).map_err(|_| wrong())?;
        let signature = Signature::from_slice(&bytes).map_err(|_| wrong())?;
        key.verify_strict(text, &signature).map_err(|_| wrong())?;
        let r: Release = serde_json::from_slice(text).map_err(|e| format!("The update could not be read: {e}"))?;
        let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || ".-_".contains(c));
        if parts(&r.version).is_none() || !r.files.values().all(|f| plain(&f.name) && !f.name.starts_with('.')) {
            return Err("The update could not be read.".into());
        }
        Ok(r)
    }

    fn page(&self) -> String {
        format!("{RELEASES}/tag/v{}", self.version)
    }
}

fn key() -> Option<VerifyingKey> {
    let bytes = BASE64_STANDARD.decode(KEY.trim()).ok()?;
    VerifyingKey::from_bytes(&bytes.try_into().ok()?).ok()
}

fn parts(version: &str) -> Option<[u32; 3]> {
    let all: Option<Vec<u32>> = version.split('.').map(|n| n.parse().ok()).collect();
    all?.try_into().ok()
}

fn newer(a: &str, b: &str) -> bool {
    parts(a) > parts(b)
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |t| t.as_secs())
}

/// Somewhere else to look, to try updates out. They need the same signature.
fn elsewhere() -> Option<String> {
    std::env::var("ANIMA_UPDATES").ok().filter(|s| !s.is_empty())
}

/// How far a download is, and whether it should end.
#[derive(Default)]
pub struct Way {
    got: AtomicU64,
    stop: AtomicBool,
}

/// Loads a file with curl, which macOS, Windows and nearly every Linux have.
/// It knows about certificates and proxies.
fn fetch(url: &str, to: &Path, most: u64, way: &Way) -> Result<(), String> {
    let mut cmd = program(if cfg!(target_os = "macos") { "/usr/bin/curl" } else { "curl" });
    cmd.args(["--fail", "--location", "--silent", "--show-error", "--connect-timeout", "20"]);
    // Gives up on a connection that is as good as dead.
    cmd.args(["--speed-limit", "200", "--speed-time", "40", "--max-filesize", &most.to_string()]);
    if elsewhere().is_none() {
        cmd.args(["--proto", "=https"]);
    }
    cmd.arg("--output").arg(to).arg(url);
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("curl did not start: {e}"))?;
    let status = loop {
        let got = to.metadata().map_or(0, |m| m.len());
        way.got.store(got, Relaxed);
        if way.stop.load(Relaxed) || got > most {
            _ = child.kill();
            _ = child.wait();
            return Err(STOPPED.into());
        }
        match child.try_wait().map_err(|e| e.to_string())? {
            Some(status) => break status,
            None => std::thread::sleep(Duration::from_millis(40)),
        }
    };
    if status.success() {
        return Ok(());
    }
    let mut why = String::new();
    _ = child.stderr.take().map(|mut e| e.read_to_string(&mut why));
    log::warn!("could not load {url}: {}", why.trim());
    Err("GitHub could not be reached.".into())
}

/// A folder that is gone in the end.
struct Scratch(PathBuf);

impl Scratch {
    fn new(path: PathBuf) -> std::io::Result<Scratch> {
        let mut b = std::fs::DirBuilder::new();
        // Nobody else gets to change what is in there.
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut b, 0o700);
        b.create(&path)?;
        Ok(Scratch(path))
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Asks for the newest version, which may be the one that is running.
fn look() -> Result<Release, String> {
    let key = key().ok_or("This build of Anima cannot look for updates.")?;
    let id = getrandom::u64().map_err(|e| e.to_string())?;
    let dir = Scratch::new(std::env::temp_dir().join(format!("anima-look-{id:x}"))).map_err(|e| e.to_string())?;
    let from = elsewhere().unwrap_or_else(|| format!("{RELEASES}/latest/download"));
    let get = |name: &str| {
        let to = dir.0.join(name);
        fetch(&format!("{from}/{name}"), &to, 1 << 20, &Way::default())?;
        std::fs::read(&to).map_err(|e| e.to_string())
    };
    let (text, signature) = (get("update.json")?, get("update.sig")?);
    Release::read(&text, &String::from_utf8_lossy(&signature), &key)
}

/// Where the program is that can be replaced, or why that does not work.
fn installed() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().and_then(|e| e.canonicalize()).map_err(|e| e.to_string())?;
    installed_at(&exe)
}

fn installed_at(exe: &Path) -> Result<PathBuf, String> {
    if !cfg!(target_os = "macos") {
        return Err("On this system Anima cannot replace itself yet.".into());
    }
    let app = exe.ancestors().nth(3).filter(|a| exe.starts_with(a.join("Contents/MacOS")));
    let app = app.filter(|a| a.extension().is_some_and(|e| e == "app"));
    let app = app.ok_or("This copy of Anima is not an app that can be replaced.")?;
    let path = app.to_string_lossy();
    if path.contains("/AppTranslocation/") || path.starts_with("/Volumes/Anima") {
        return Err("Quit Anima, move it to the Applications folder and open it from there. Then it can update \
                    itself."
            .into());
    }
    Ok(app.into())
}

/// A new version that is ready to take the place of this one.
pub struct Staged {
    version: String,
    app: PathBuf,
    new: PathBuf,
    folder: Scratch,
}

impl Staged {
    /// Loads and checks a new version. It is put next to the old one, so that
    /// they can change places in no time.
    fn load(r: &Release, way: &Way) -> Result<Staged, String> {
        let app = installed()?;
        let file = r.files.get(SYSTEM).ok_or("There is no new version for this system.")?;
        let folder = app.with_file_name(format!("{FOLDER}{}", std::process::id()));
        _ = std::fs::remove_dir_all(&folder);
        let folder = Scratch::new(folder)
            .map_err(|e| format!("Anima may not change the folder that it is in ({e}). Update it by hand."))?;
        let from = elsewhere().unwrap_or_else(|| format!("{RELEASES}/download/v{}", r.version));
        let zip = folder.0.join("new.zip");
        fetch(&format!("{from}/{}", file.name), &zip, file.size, way)?;
        if hash(&zip).map_err(|e| e.to_string())? != file.sha256 {
            return Err("The download is damaged.".into());
        }
        let new = unpack(&zip, &folder.0)?;
        check(&new, &app, &r.version)?;
        _ = std::fs::remove_file(zip);
        Ok(Staged { version: r.version.clone(), app, new, folder })
    }

    /// Puts the new version in the place of the old one, or leaves everything
    /// as it was.
    fn install(&self) -> Result<(), String> {
        let old = self.folder.0.join("old.app");
        let failed = |e: std::io::Error| format!("The new version could not be put in place: {e}");
        std::fs::rename(&self.app, &old).map_err(failed)?;
        std::fs::rename(&self.new, &self.app).map_err(|e| {
            _ = std::fs::rename(&old, &self.app);
            failed(e)
        })
    }
}

fn hash(path: &Path) -> std::io::Result<String> {
    let (mut file, mut hash, mut part) = (std::fs::File::open(path)?, Sha256::new(), vec![0; 1 << 16]);
    loop {
        match file.read(&mut part)? {
            0 => return Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => hash.update(&part[..n]),
        }
    }
}

/// Runs a tool of the system. Its output, or what it complains about.
fn tool(name: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = program(name).args(args).stdin(Stdio::null()).output().map_err(|e| format!("{name}: {e}"))?;
    let text = [out.stdout, out.stderr].map(|t| String::from_utf8_lossy(&t).trim().to_owned()).join("\n");
    if out.status.success() {
        Ok(text)
    } else {
        Err(text.trim().to_owned())
    }
}

fn unpack(zip: &Path, folder: &Path) -> Result<PathBuf, String> {
    let to = folder.join("new");
    tool("/usr/bin/ditto", &["-x".as_ref(), "-k".as_ref(), zip.as_ref(), to.as_ref()])
        .map_err(|e| format!("The download could not be unpacked: {e}"))?;
    Ok(to.join("Anima.app"))
}

/// Whether this is the version that was announced, signed by the same
/// developer as the one that is running.
fn check(new: &Path, running: &Path, version: &str) -> Result<(), String> {
    let info = new.join("Contents/Info.plist");
    let is = ["-extract", "CFBundleShortVersionString", "raw"].map(AsRef::as_ref);
    let is = tool("/usr/bin/plutil", &[&is[..], &[info.as_ref()]].concat())?;
    if is.trim() != version {
        return Err(format!("The download is version {} instead of {version}.", is.trim()));
    }
    let mut must = format!("=identifier \"{ID}\" and anchor apple generic");
    // Builds that were made for testing are not signed by anyone.
    let about = tool("/usr/bin/codesign", &["-dv".as_ref(), running.as_ref()]).unwrap_or_default();
    let team = about.lines().find_map(|l| l.strip_prefix("TeamIdentifier=")).filter(|t| *t != "not set");
    if let Some(team) = team {
        must += &format!(" and certificate leaf[subject.OU] = \"{team}\"");
    }
    let args = ["--verify", "--strict", "-R", &must].map(AsRef::as_ref);
    tool("/usr/bin/codesign", &[&args[..], &[new.as_ref()]].concat())
        .map(drop)
        .map_err(|e| format!("The signature of the new version is wrong: {e}"))
}

/// Removes what updates by windows that are closed now have left behind.
fn clean_up() {
    let Ok(app) = installed() else { return };
    let Some(all) = app.parent().and_then(|p| p.read_dir().ok()) else { return };
    for e in all.flatten() {
        let name = e.file_name();
        let owner = name.to_str().and_then(|n| n.strip_prefix(FOLDER)).and_then(|n| n.parse::<u32>().ok());
        if owner.is_some_and(|id| tool("/bin/ps", &["-p".as_ref(), id.to_string().as_ref()]).is_err()) {
            _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// `anima update`: looks for a new version and installs it, without a window.
/// With `again` also if it is the one that is there.
pub fn from_command_line(again: bool) -> Result<(), String> {
    println!("Anima {VERSION}. Looking for a newer version…");
    let r = look()?;
    if !newer(&r.version, VERSION) && !(again && r.version == VERSION) {
        println!("This is the newest version.");
        return Ok(());
    }
    println!("Loading {}…", r.version);
    Staged::load(&r, &Way::default())?.install()?;
    println!("Installed.");
    Ok(())
}

#[derive(Default)]
enum State {
    #[default]
    Quiet,
    Looking,
    Newest,
    Found(Release),
    Loading(Release, Arc<Way>),
    Ready(Staged),
    Failed(Option<Release>, String),
}

#[derive(Default)]
pub struct Updates {
    state: State,
    /// Not before this time, after something went wrong.
    wait: u64,
    cleaned: bool,
    /// Open Anima again after it was closed.
    pub restart: bool,
    app: Option<PathBuf>,
}

impl Updates {
    /// For the button in the menu bar.
    pub fn news(&self) -> Option<String> {
        match &self.state {
            State::Found(r) => Some(format!("Update to {}", r.version)),
            State::Loading(r, way) => Some(format!("Updating… {:.0} %", 100.0 * loaded(r, way))),
            State::Ready(_) => Some("Restart to update".into()),
            _ => None,
        }
    }

    /// While closing: puts the new version in place if there is one.
    pub fn install(&mut self) -> Result<(), String> {
        match std::mem::take(&mut self.state) {
            State::Ready(new) => {
                self.app = Some(new.app.clone());
                new.install()
            }
            State::Loading(_, way) => {
                way.stop.store(true, Relaxed);
                Ok(())
            }
            _ => Ok(()),
        }
    }

    /// After everything else: opens Anima with the project that was open, if
    /// that was asked for.
    pub fn open_again(&self, project: Option<&Path>) {
        let Some(app) = self.app.as_ref().filter(|_| self.restart) else { return };
        let mut cmd = program("/usr/bin/open");
        cmd.arg("-n").arg(app);
        if let Some(p) = project {
            cmd.arg("--args").arg(p);
        }
        if let Err(e) = cmd.status() {
            log::error!("could not open Anima again: {e}");
        }
    }
}

fn loaded(r: &Release, way: &Way) -> f32 {
    let size = r.files.get(SYSTEM).map_or(1, |f| f.size.max(1));
    (way.got.load(Relaxed) as f32 / size as f32).min(1.0)
}

impl App {
    /// Looks for a new version now and then.
    pub fn keep_up_to_date(&mut self, ctx: &egui::Context) {
        if matches!(self.updates.state, State::Loading(..)) {
            ctx.request_repaint_after(Duration::from_millis(200));
        }
        // Starting has to be quick, so everything else goes first.
        if key().is_none() || ctx.input(|i| i.time) < 5.0 {
            return;
        }
        if !std::mem::replace(&mut self.updates.cleaned, true) {
            std::thread::spawn(clean_up);
            if let Some(why) = self.prefs.updates.trouble.take() {
                self.error(format!("Anima could not be updated. {why}"));
            }
        }
        let now = now();
        // A clock that was set back must not stop this for good.
        let due = now.abs_diff(self.prefs.updates.looked) >= DAY && now >= self.updates.wait;
        if self.prefs.updates.on && due && matches!(self.updates.state, State::Quiet | State::Newest) {
            self.look_for_update(false);
        }
    }

    /// The command: says how things are, and looks if it does not know.
    pub fn show_updates(&mut self) {
        if matches!(self.updates.state, State::Quiet | State::Newest | State::Failed(None, _)) {
            self.look_for_update(true);
        }
        self.dialog = Some(Dialog::Update);
    }

    fn look_for_update(&mut self, asked: bool) {
        self.updates.state = State::Looking;
        self.files.aside(move || {
            let found = look();
            Box::new(move |app| {
                app.prefs.updates.looked = now();
                app.updates.state = match found {
                    Ok(r) if newer(&r.version, VERSION) && r.files.contains_key(SYSTEM) => State::Found(r),
                    Ok(_) => State::Newest,
                    // Nobody asked, so nobody has to know. It tries again in
                    // an hour.
                    Err(_) if !asked && !matches!(app.dialog, Some(Dialog::Update)) => {
                        (app.prefs.updates.looked, app.updates.wait) = (0, now() + DAY / 24);
                        State::Quiet
                    }
                    Err(e) => State::Failed(None, e),
                };
            })
        });
    }

    fn load_update(&mut self, r: Release) {
        let way = Arc::new(Way::default());
        self.updates.state = State::Loading(r.clone(), way.clone());
        self.files.aside(move || {
            let new = Staged::load(&r, &way);
            Box::new(move |app| {
                app.updates.state = match new {
                    Ok(new) => State::Ready(new),
                    Err(_) if way.stop.load(Relaxed) => State::Found(r),
                    Err(e) => {
                        if !matches!(app.dialog, Some(Dialog::Update)) {
                            app.error(format!("Anima could not be updated. {e}"));
                        }
                        State::Failed(Some(r), e)
                    }
                };
            })
        });
    }
}

pub fn dialog(ui: &mut Ui, app: &mut App) -> Outcome {
    ui.set_width(400.0);
    let mut out = Outcome::Stay;
    let main = |text: &str| egui::Button::new(RichText::new(text).color(egui::Color32::BLACK)).fill(theme::ACCENT);
    let close = |ui: &mut Ui, text: &str, out: &mut Outcome| {
        if ui.button(text).clicked() {
            *out = Outcome::Close;
        }
    };
    match &app.updates.state {
        State::Quiet | State::Looking => {
            ui.heading("Looking for a newer version…");
            ui.add(egui::Spinner::new());
            button_row(ui, |ui| close(ui, "Close", &mut out));
        }
        State::Newest => {
            ui.heading("Anima is up to date");
            ui.label(format!("You have version {VERSION}, which is the newest."));
            button_row(ui, |ui| close(ui, "Close", &mut out));
        }
        State::Found(r) => {
            ui.heading(format!("Anima {} is out", r.version));
            ui.horizontal(|ui| {
                ui.label(format!("You have {VERSION}."));
                ui.hyperlink_to("See what is new", r.page());
            });
            let why = installed().err();
            if let Some(why) = &why {
                ui.label(why);
            }
            button_row(ui, |ui| {
                if why.is_some() {
                    if ui.add(main("Open the download page")).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(r.page()));
                    }
                } else if ui.add(main("Download and install")).clicked() {
                    let r = r.clone();
                    out = Outcome::Do(Box::new(move |app| {
                        app.load_update(r);
                        app.dialog = Some(Dialog::Update);
                    }));
                }
                close(ui, "Later", &mut out);
            });
        }
        State::Loading(r, way) => {
            ui.heading(format!("Loading Anima {}…", r.version));
            ui.add(egui::ProgressBar::new(loaded(r, way)).show_percentage());
            ui.weak("You can go on working in the meantime.");
            button_row(ui, |ui| {
                if ui.add(main("Go on working")).clicked() {
                    out = Outcome::Close;
                }
                if ui.button("Stop").clicked() {
                    way.stop.store(true, Relaxed);
                }
            });
        }
        State::Ready(new) => {
            ui.heading(format!("Anima {} is ready", new.version));
            ui.label(
                "It takes the place of this version as soon as you quit. Your project opens again after a restart.",
            );
            button_row(ui, |ui| {
                if ui.add(main("Restart now")).clicked() {
                    out = Outcome::Do(Box::new(|app| app.ask_then(crate::dialogs::After::Restart)));
                }
                close(ui, "When I quit", &mut out);
            });
        }
        State::Failed(r, why) => {
            ui.heading("Anima could not be updated");
            ui.label(why);
            button_row(ui, |ui| {
                if ui.add(main("Try again")).clicked() {
                    let r = r.clone();
                    out = Outcome::Do(Box::new(move |app| {
                        match r {
                            Some(r) => app.load_update(r),
                            None => app.look_for_update(true),
                        }
                        app.dialog = Some(Dialog::Update);
                    }));
                }
                if ui.button("Open the download page").clicked() {
                    let url = r.as_ref().map_or(RELEASES.into(), Release::page);
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
                close(ui, "Close", &mut out);
            });
        }
    }
    ui.separator();
    ui.checkbox(&mut app.prefs.updates.on, "Look for updates once a day");
    ui.weak("Anima asks GitHub for the newest version. Nothing about you or your work is sent.");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::{Signer, SigningKey};

    const TEXT: &str =
        r#"{"version":"1.2.0","files":{"macos":{"name":"Anima-1.2.0-macOS.zip","size":5,"sha256":"ab"}}}"#;

    fn signed(text: &str) -> (VerifyingKey, String) {
        let key = SigningKey::from_bytes(&[7; 32]);
        (key.verifying_key(), BASE64_STANDARD.encode(key.sign(text.as_bytes()).to_bytes()))
    }

    #[test]
    fn only_signed_news_count() {
        let (key, signature) = signed(TEXT);
        let r = Release::read(TEXT.as_bytes(), &format!("{signature}\n"), &key).unwrap();
        assert_eq!((r.version.as_str(), r.files["macos"].size), ("1.2.0", 5));
        assert!(Release::read(TEXT.replace("1.2.0", "1.3.0").as_bytes(), &signature, &key).is_err());
        assert!(Release::read(TEXT.as_bytes(), "", &key).is_err());
        let other = SigningKey::from_bytes(&[8; 32]).verifying_key();
        assert!(Release::read(TEXT.as_bytes(), &signature, &other).is_err());
    }

    /// The script that signs and the app have to agree.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_release_script_is_understood() {
        let dir = Scratch::new(std::env::temp_dir().join(format!("anima-sign-{}", std::process::id()))).unwrap();
        std::fs::write(dir.0.join("Anima-1.2.0-macOS-update.zip"), "hello").unwrap();
        let script = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/sign-update.sh");
        let run = |args: &[&std::ffi::OsStr]| {
            let mut cmd = program("bash");
            let out = cmd.arg(script).args(args).env("ANIMA_UPDATE_KEY", BASE64_STANDARD.encode([7; 32])).output();
            let out = out.unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        };
        let key = SigningKey::from_bytes(&[7; 32]).verifying_key();
        assert_eq!(run(&["public".as_ref()]).trim(), BASE64_STANDARD.encode(key.as_bytes()));
        run(&["1.2.0".as_ref(), dir.0.as_ref()]);
        let read = |name| std::fs::read(dir.0.join(name)).unwrap();
        let r = Release::read(&read("update.json"), &String::from_utf8(read("update.sig")).unwrap(), &key).unwrap();
        let zip = dir.0.join(&r.files["macos"].name);
        assert_eq!((r.version.as_str(), r.files["macos"].size), ("1.2.0", 5));
        assert_eq!(hash(&zip).unwrap(), r.files["macos"].sha256);
    }

    #[test]
    fn names_stay_in_their_folder() {
        for name in ["../Anima.zip", "a/b.zip", "", ".hidden", "a b.zip", "a\\\\b.zip"] {
            let text = TEXT.replace("Anima-1.2.0-macOS.zip", name);
            let (key, signature) = signed(&text);
            assert!(Release::read(text.as_bytes(), &signature, &key).is_err(), "{name}");
        }
    }

    #[test]
    fn versions_are_compared_as_numbers() {
        assert!(newer("0.10.0", "0.9.9") && newer("1.0.0", "0.99.99") && newer("0.2.1", "0.2.0"));
        assert!(!newer("0.2.0", "0.2.0") && !newer("0.1.9", "0.2.0") && !newer("nonsense", "0.2.0"));
        assert!(parts(VERSION).is_some());
    }

    #[test]
    fn the_update_key_can_be_read() {
        assert_eq!(key().is_some(), !KEY.trim().is_empty());
    }

    #[test]
    fn places_change_or_everything_stays() {
        let dir = std::env::temp_dir().join(format!("anima-swap-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("Anima.app")).unwrap();
        std::fs::write(dir.join("Anima.app/v"), "old").unwrap();
        let folder = Scratch::new(dir.join("new")).unwrap();
        let (app, new) = (dir.join("Anima.app"), folder.0.join("Anima.app"));
        let s = Staged { version: "1.0.0".into(), app: app.clone(), new: new.clone(), folder };
        assert!(s.install().is_err(), "there is nothing new");
        assert_eq!(std::fs::read(app.join("v")).unwrap(), b"old");
        std::fs::create_dir(&new).unwrap();
        std::fs::write(new.join("v"), "new").unwrap();
        s.install().unwrap();
        assert_eq!(std::fs::read(app.join("v")).unwrap(), b"new");
        drop(s);
        assert_eq!(dir.read_dir().unwrap().count(), 1, "nothing is left over");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn files_are_loaded_and_checked() {
        let dir = Scratch::new(std::env::temp_dir().join(format!("anima-fetch-{}", std::process::id()))).unwrap();
        let (from, to) = (dir.0.join("a"), dir.0.join("b"));
        std::fs::write(&from, "hello").unwrap();
        // Only secure connections, unless somebody tries things out.
        let url = format!("file://{}", from.display());
        assert!(fetch(&url, &to, 100, &Way::default()).is_err());
        assert_eq!(hash(&from).unwrap(), "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn only_apps_in_their_place_are_replaced() {
        let at = |p: &str| installed_at(Path::new(p)).ok();
        assert_eq!(at("/Applications/Anima.app/Contents/MacOS/anima"), Some("/Applications/Anima.app".into()));
        assert_eq!(at("/Volumes/Anima/Anima.app/Contents/MacOS/anima"), None);
        assert_eq!(at("/private/var/folders/x/AppTranslocation/y/d/Anima.app/Contents/MacOS/anima"), None);
        assert_eq!(at("/Users/me/anima/target/release/anima"), None);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn apps_by_others_are_refused() {
        let dir = Scratch::new(std::env::temp_dir().join(format!("anima-check-{}", std::process::id()))).unwrap();
        let app = dir.0.join("Anima.app");
        std::fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
        std::fs::copy("/bin/echo", app.join("Contents/MacOS/anima")).unwrap();
        let info = format!(
            "<?xml version=\"1.0\"?><plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{ID}</string>\
             <key>CFBundleExecutable</key><string>anima</string><key>CFBundleShortVersionString</key>\
             <string>1.2.0</string></dict></plist>"
        );
        std::fs::write(app.join("Contents/Info.plist"), info).unwrap();
        tool("/usr/bin/codesign", &["--force", "--sign", "-", app.to_str().unwrap()].map(AsRef::as_ref)).unwrap();
        assert!(check(&app, &app, "1.3.0").unwrap_err().contains("instead of"));
        assert!(check(&app, &app, "1.2.0").unwrap_err().contains("signature"));
        let zip = dir.0.join("a.zip");
        let pack = ["-c", "-k", "--keepParent", app.to_str().unwrap(), zip.to_str().unwrap()];
        tool("/usr/bin/ditto", &pack.map(AsRef::as_ref)).unwrap();
        assert!(unpack(&zip, &dir.0).unwrap().join("Contents/MacOS/anima").exists());
    }
}

//! Everything that touches the disk, always off the UI thread.

use crate::app::App;
use crate::commands::Cmd;
use crate::dialogs::{After, Dialog};
use crate::{film, keys, prefs};
use anima_core::export::Progress;
use anima_core::film::movie;
use anima_core::geom::IRect;
use anima_core::history::Cursor;
use anima_core::sound::{self, Clip, Sound};
use anima_core::{abr, export, file, palette, psd, storyboard, tvpaint, Layer, Project};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError, Weak};

/// Runs on the UI thread once background work is done.
pub type Done = Box<dyn FnOnce(&mut App) + Send>;

pub struct Task {
    id: u64,
    label: String,
    progress: Option<Arc<Progress>>,
}

pub enum PickKind {
    Open,
    OpenMany,
    Save(String),
    Folder,
}

/// A native file dialog to be shown at the end of the frame.
pub struct Pick {
    pub title: String,
    pub kind: PickKind,
    pub filters: Vec<(&'static str, Vec<&'static str>)>,
    pub then: Box<dyn FnOnce(&mut App, Vec<PathBuf>) + Send>,
}

pub struct Files {
    pub ctx: egui::Context,
    tx: Sender<Done>,
    rx: Receiver<Done>,
    tasks: Vec<Task>,
    /// Files that were dropped at a time, and nobody knows where yet.
    dropped: Option<(Vec<PathBuf>, f64)>,
    next_id: u64,
    /// How many projects have been opened. Tells one from the other.
    pub opened: u64,
    pick: Option<Pick>,
    picking: bool,
    recovery: Option<Recovery>,
    last_autosave: f64,
    autosaved: Option<Arc<Project>>,
    /// Recovery file the current project came from.
    pub recovered: Option<PathBuf>,
}

/// Threads for work that may take a while. Painting uses rayon's own pool, so
/// a stroke never has to wait for a thumbnail or an export.
pub fn workers() -> &'static rayon::ThreadPool {
    static POOL: std::sync::LazyLock<rayon::ThreadPool> = std::sync::LazyLock::new(|| {
        let n = std::thread::available_parallelism().map_or(2, |n| n.get());
        let name = |i| format!("worker {i}");
        rayon::ThreadPoolBuilder::new().num_threads((n * 3 / 4).max(1)).thread_name(name).build().expect("threads")
    });
    &POOL
}

pub const PICTURES: [&str; 5] = ["png", "jpg", "jpeg", "gif", "webp"];
pub const PHOTOSHOP: [&str; 2] = ["psd", "psb"];
pub const TVPAINT: [&str; 2] = ["tvpp", "tvp"];
/// Storyboard Pro: a packed project, and the board in the folder of one.
pub const STORYBOARD: [&str; 2] = ["sbpz", "sboard"];

/// A project made from another program's file, and what got lost on the way.
fn convert(path: &Path, progress: &Progress) -> Result<(Project, Vec<String>), String> {
    if is_storyboard(path) {
        // Can be bigger than what fits in memory, so it reads as it goes.
        return storyboard::open(path, progress).map(|i| (i.project, i.notes)).map_err(|e| e.to_string());
    }
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    if TVPAINT.contains(&extension(path).as_str()) {
        let mut i = tvpaint::import(&data, &stem(path), progress).map_err(|e| e.to_string())?;
        for s in &i.sounds {
            // Where it was, or next to the project.
            let near = path.with_file_name(s.name());
            let clip = Clip::read(Path::new(&s.path)).or_else(|_| Clip::read(&near));
            match clip {
                Ok(clip) => {
                    let start = (s.offset * i.project.fps as f64).round() as i64;
                    let sound = Sound::new(Arc::new(clip), start);
                    i.project.sounds.push(Sound { volume: s.volume, muted: s.muted, ..sound });
                }
                Err(_) => i.notes.push(format!(
                    "The sound “{}” is not part of the TVPaint file. Put it next to the project and import again, \
                     or drop it on the window to add it to a shot.",
                    s.name()
                )),
            }
        }
        return Ok((i.project, i.notes));
    }
    let i = psd::import(&data).map_err(|e| e.to_string())?;
    let mut p = Project::new(stem(path), i.width, i.height, 24.0);
    p.background = None;
    p.shot_mut(0).set_layers(i.layers.into_iter().map(Arc::new).collect());
    Ok((p, i.notes))
}

/// Layers of a Photoshop file for a canvas of another size, in a folder if
/// there are several.
pub fn read_photoshop(path: &Path, canvas: IRect) -> Result<(Vec<Layer>, Vec<String>), String> {
    let data = std::fs::read(path).map_err(|e| e.to_string())?;
    let i = psd::import(&data).map_err(|e| e.to_string())?;
    let (dx, dy) = ((canvas.width() - i.width as i32) / 2, (canvas.height() - i.height as i32) / 2);
    let mut layers = i.layers;
    if (dx, dy) != (0, 0) {
        for inst in layers.iter_mut().flat_map(|l| &mut l.instances) {
            inst.image = Arc::new(inst.image.translated(dx, dy));
        }
    }
    if layers.len() > 1 {
        layers.iter_mut().for_each(|l| l.depth = l.depth.saturating_add(1));
        layers.push(Layer::folder(stem(path)));
    }
    Ok((layers, i.notes))
}

/// A file that was read as a project.
pub struct Opened {
    pub project: Project,
    /// It came from another program: what got lost on the way.
    pub converted: Option<Vec<String>>,
}

pub fn read_project(path: &Path, progress: &Progress) -> Result<Opened, String> {
    if is_foreign(path) {
        return convert(path, progress).map(|(project, notes)| Opened { project, converted: Some(notes) });
    }
    file::load(path).map(|project| Opened { project, converted: None }).map_err(|e| e.to_string())
}

/// A project of another program.
fn is_foreign(path: &Path) -> bool {
    let ext = extension(path);
    TVPAINT.contains(&ext.as_str()) || PHOTOSHOP.contains(&ext.as_str()) || is_storyboard(path)
}

/// Also the folder of a Storyboard Pro project that is not packed.
fn is_storyboard(path: &Path) -> bool {
    STORYBOARD.contains(&extension(path).as_str()) || storyboard::is_folder(path)
}

impl Files {
    pub fn new(ctx: egui::Context) -> Files {
        let (tx, rx) = channel();
        Files {
            ctx,
            tx,
            rx,
            tasks: Vec::new(),
            dropped: None,
            next_id: 1,
            opened: 0,
            pick: None,
            picking: false,
            recovery: None,
            last_autosave: 0.0,
            autosaved: None,
            recovered: None,
        }
    }

    /// Runs `work` on another thread; what it returns runs on this one.
    pub fn background(&self, work: impl FnOnce() -> Done + Send + 'static) {
        self.aside(move || workers().install(work));
    }

    /// The same for something that mostly waits.
    pub fn aside(&self, work: impl FnOnce() -> Done + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(work());
            ctx.request_repaint();
        });
    }

    /// Like [`Files::background`], and tells the user that it is going on.
    pub fn task(
        &mut self,
        label: String,
        progress: Option<Arc<Progress>>,
        work: impl FnOnce() -> Done + Send + 'static,
    ) {
        let id = self.next_id;
        self.next_id += 1;
        self.tasks.push(Task { id, label, progress });
        self.background(move || {
            let done = work();
            Box::new(move |app| {
                app.files.tasks.retain(|t| t.id != id);
                done(app);
            })
        });
    }

    /// Like [`Files::task`], for something that only this project is to get.
    /// Nothing happens if another one is open by the time it is done.
    pub fn task_here(&mut self, label: String, work: impl FnOnce() -> Done + Send + 'static) {
        let opened = self.opened;
        self.task(label.clone(), None, move || {
            let done = work();
            Box::new(move |app| {
                if app.files.opened == opened {
                    done(app);
                } else {
                    app.toast(format!("{label}: not done, as another project was opened"));
                }
            })
        });
    }

    #[cfg(test)]
    pub fn is_busy(&self) -> bool {
        !self.tasks.is_empty()
    }

    /// Dialogs for files are not shown.
    #[cfg(test)]
    pub fn no_picking(&mut self) {
        (self.pick, self.picking) = (None, true);
    }

    pub fn forget_recovery(&mut self) {
        self.recovery = None;
    }
}

pub fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

pub fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

impl App {
    pub fn finish_jobs(&mut self, _ctx: &egui::Context) {
        // Each step of a drag begins again with the film from before it, so
        // whatever came in between would be gone.
        if self.film.is_dragging() {
            return;
        }
        while let Ok(done) = self.files.rx.try_recv() {
            done(self);
        }
    }

    pub fn pick(&mut self, pick: Pick) {
        if !self.files.picking {
            self.files.pick = Some(pick);
        }
    }

    pub fn open_picker(&mut self, frame: &eframe::Frame) {
        let Some(pick) = self.files.pick.take() else { return };
        let mut d = rfd::AsyncFileDialog::new().set_title(&pick.title).set_parent(frame);
        for (name, ext) in &pick.filters {
            d = d.add_filter(*name, ext);
        }
        let near = self.path.as_ref().or(self.prefs.recent.first()).and_then(|p| p.parent());
        if let Some(dir) = near.filter(|d| d.is_dir()) {
            d = d.set_directory(dir);
        }
        let then = pick.then;
        self.files.picking = true;
        // The dialogs are created here because macOS insists on the main
        // thread; only the waiting happens elsewhere.
        let one = |f: Option<rfd::FileHandle>| f.map(|f| f.path().to_owned()).into_iter().collect::<Vec<_>>();
        type Wait = std::pin::Pin<Box<dyn std::future::Future<Output = Vec<PathBuf>> + Send>>;
        let wait: Wait = match pick.kind {
            PickKind::Open => {
                let f = d.pick_file();
                Box::pin(async move { one(f.await) })
            }
            PickKind::OpenMany => {
                let f = d.pick_files();
                Box::pin(async move { f.await.unwrap_or_default().iter().map(|f| f.path().to_owned()).collect() })
            }
            PickKind::Save(name) => {
                let f = d.set_file_name(name).save_file();
                Box::pin(async move { one(f.await) })
            }
            PickKind::Folder => {
                let f = d.pick_folder();
                Box::pin(async move { one(f.await) })
            }
        };
        let (tx, ctx) = (self.files.tx.clone(), self.files.ctx.clone());
        std::thread::spawn(move || {
            let paths = pollster::block_on(wait);
            let done: Done = Box::new(move |app| {
                app.files.picking = false;
                if !paths.is_empty() {
                    then(app, paths);
                }
            });
            let _ = tx.send(done);
            ctx.request_repaint();
        });
    }

    // ---- Projects -----------------------------------------------------------

    /// Does something that would lose unsaved work, after asking.
    pub fn ask_then(&mut self, after: After) {
        self.finish_what_goes_on();
        if self.dirty() {
            self.dialog = Some(Dialog::Unsaved(after));
        } else {
            self.go_ahead(after);
        }
    }

    pub fn go_ahead(&mut self, after: After) {
        match after {
            After::New(n) => {
                let mut p = Project::new("Untitled", n.width, n.height, n.fps);
                p.background = n.background;
                self.prefs.new = n;
                self.show_project(p, None);
            }
            After::Open(mut paths) if !paths.is_empty() => {
                let first = paths.remove(0);
                self.open_project(first, paths);
            }
            After::Open(_) => self.pick(Pick {
                title: "Open".into(),
                kind: PickKind::Open,
                filters: vec![
                    ("Everything Anima opens", [&[file::EXTENSION][..], &TVPAINT, &STORYBOARD, &PHOTOSHOP].concat()),
                    ("Anima projects", vec![file::EXTENSION]),
                    ("TVPaint projects", TVPAINT.to_vec()),
                    ("Storyboard Pro projects", STORYBOARD.to_vec()),
                    ("Photoshop files", PHOTOSHOP.to_vec()),
                ],
                then: Box::new(|app, mut paths| app.open_project(paths.remove(0), Vec::new())),
            }),
            After::Quit | After::Restart => {
                self.updates.restart = matches!(after, After::Restart);
                let ctx = self.files.ctx.clone();
                self.finish_quit(&ctx);
            }
        }
    }

    /// Opens a file as the project; `others` are imported once it is there.
    pub fn open_project(&mut self, path: PathBuf, others: Vec<PathBuf>) {
        if is_foreign(&path) {
            return self.open_converted(path, others);
        }
        let now = Arc::downgrade(&self.project);
        self.files.task(format!("Opening {}", stem(&path)), None, move || {
            let r = file::load(&path).map(|p| (p.missing_files(), p));
            Box::new(move |app| match r {
                Ok(_) if app.has_gone_on(&now) => app.ask_again(path, others),
                Ok((missing, p)) => {
                    app.prefs.add_recent(&path);
                    app.show_project(p, Some(path));
                    app.show_missing(&missing);
                    app.open_paths(others);
                }
                Err(e) => {
                    app.prefs.recent.retain(|r| *r != path);
                    app.error(format!("Could not open {}: {e}", path.display()));
                }
            })
        });
    }

    /// Whether there is unsaved work that was done since then.
    fn has_gone_on(&self, then: &Weak<Project>) -> bool {
        self.film.is_in_the_middle() || then.as_ptr() != Arc::as_ptr(&self.project) && self.dirty()
    }

    /// Opening took a while, and there is something to lose now.
    fn ask_again(&mut self, path: PathBuf, others: Vec<PathBuf>) {
        self.ask_then(After::Open([vec![path], others].concat()));
    }

    fn open_converted(&mut self, path: PathBuf, others: Vec<PathBuf>) {
        let progress = Arc::new(Progress::default());
        let shown = (!PHOTOSHOP.contains(&extension(&path).as_str())).then(|| progress.clone());
        let now = Arc::downgrade(&self.project);
        self.files.task(format!("Importing {}", stem(&path)), shown, move || {
            let r = convert(&path, &progress);
            Box::new(move |app| match r {
                Ok(_) if app.has_gone_on(&now) => app.ask_again(path, others),
                Ok((p, notes)) => {
                    app.prefs.add_recent(&path);
                    app.show_project(p, None);
                    app.needs_saving();
                    app.show_notes(&stem(&path), notes);
                    app.open_paths(others);
                }
                Err(_) if progress.cancel.load(Ordering::Relaxed) => {}
                Err(e) => app.error(format!("Could not open {}: {e}", path.display())),
            })
        });
    }

    /// Makes a project that came from elsewhere count as unsaved.
    pub fn needs_saving(&mut self) {
        self.saved = Arc::new(Project::clone(&self.project));
    }

    fn show_notes(&mut self, name: &str, lines: Vec<String>) {
        if lines.is_empty() {
            self.toast(format!("Imported {name}"));
            return;
        }
        match &mut self.dialog {
            // Several files at once share a report.
            Some(Dialog::Notes { title, lines: all }) => {
                title.push_str(&format!(", {name}"));
                all.extend(lines);
            }
            d => *d = Some(Dialog::Notes { title: format!("Imported {name}"), lines }),
        }
    }

    pub fn save(&mut self, after: Option<After>) {
        self.commit_float();
        match self.path.clone() {
            Some(path) => self.save_to(path, after),
            None => self.save_as(after),
        }
    }

    pub fn save_as(&mut self, after: Option<After>) {
        self.commit_float();
        let name = self.path.as_ref().map_or_else(|| self.project.name.clone(), |p| stem(p));
        self.pick(Pick {
            title: "Save project".into(),
            kind: PickKind::Save(format!("{name}.{}", file::EXTENSION)),
            filters: vec![("Anima projects", vec![file::EXTENSION])],
            then: Box::new(move |app, mut paths| {
                let mut path = paths.remove(0);
                if extension(&path) != file::EXTENSION {
                    let mut name = path.into_os_string();
                    name.push(format!(".{}", file::EXTENSION));
                    path = name.into();
                }
                app.save_to(path, after);
            }),
        });
    }

    pub fn save_to(&mut self, path: PathBuf, after: Option<After>) {
        if self.project.scenes().iter().any(|l| l.path == path) {
            return self.error(format!("“{}” is a scene of this film. Choose another name", stem(&path)));
        }
        let project = self.project.clone();
        self.files.task(format!("Saving {}", stem(&path)), None, move || {
            let r = file::save(&project, &path);
            Box::new(move |app| match r {
                Ok(()) => {
                    app.was_saved(path, project);
                    if let Some(after) = after {
                        app.ask_then(after);
                    }
                }
                Err(e) => app.error(format!("Could not save {}: {e}", path.display())),
            })
        });
    }

    pub fn was_saved(&mut self, path: PathBuf, project: Arc<Project>) {
        self.toast(format!("Saved {}", stem(&path)));
        self.prefs.add_recent(&path);
        self.path = Some(path);
        self.saved = project;
        self.files.recovery = None;
        if let Some(old) = self.files.recovered.take() {
            Recovery::delete(&old);
        }
    }

    // ---- Import -------------------------------------------------------------

    pub fn pick_pictures(&mut self) {
        self.pick(Pick {
            title: "Import pictures as a layer".into(),
            kind: PickKind::OpenMany,
            filters: vec![("Pictures", PICTURES.to_vec())],
            then: Box::new(|app, paths| app.import_pictures(paths)),
        });
    }

    pub fn import_pictures(&mut self, paths: Vec<PathBuf>) {
        let (canvas, sheet) = (self.project.canvas(), self.project.sheet());
        let (start, shot) = (self.cursor.frame, self.project.shots[self.cursor.shot].id);
        self.files.task(format!("Importing {} pictures", paths.len()), None, move || {
            let r = export::import_sequence(&paths, canvas, sheet, start);
            Box::new(move |app| match r {
                Ok(mut layer) => {
                    let Some(s) = app.project.shots.iter().position(|s| s.id == shot) else { return };
                    app.go_to_shot(s);
                    // One picture is there all the time when there is no time.
                    let whole = app.painting && layer.instances.len() == 1;
                    app.keep_in_view(|app| {
                        app.edit_shot("Import pictures", |s, c| {
                            if whole {
                                layer.hold_throughout(s.len());
                            }
                            c.layer = s.insert_above(c.layer, layer);
                        })
                    });
                    app.timeline.reveal_layer = true;
                }
                Err(e) => app.error(format!("Could not import: {e}")),
            })
        });
    }

    pub fn pick_photoshop(&mut self) {
        self.pick(Pick {
            title: "Import a Photoshop file into this shot".into(),
            kind: PickKind::Open,
            filters: vec![("Photoshop files", PHOTOSHOP.to_vec())],
            then: Box::new(|app, paths| paths.into_iter().for_each(|p| app.import_photoshop(p))),
        });
    }

    pub fn pick_tvpaint(&mut self) {
        self.pick(Pick {
            title: "Import a TVPaint project".into(),
            kind: PickKind::Open,
            filters: vec![("TVPaint projects", TVPAINT.to_vec())],
            then: Box::new(|app, mut paths| app.ask_then(After::Open(vec![paths.remove(0)]))),
        });
    }

    pub fn pick_storyboard(&mut self) {
        self.pick(Pick {
            title: "Import a Storyboard Pro project".into(),
            kind: PickKind::Open,
            filters: vec![("Storyboard Pro projects", STORYBOARD.to_vec())],
            then: Box::new(|app, mut paths| app.ask_then(After::Open(vec![paths.remove(0)]))),
        });
    }

    /// Adds the layers of a Photoshop file to the current shot, in a folder.
    pub fn import_photoshop(&mut self, path: PathBuf) {
        let (canvas, shot) = (self.project.canvas(), self.project.shots[self.cursor.shot].id);
        self.files.task(format!("Importing {}", stem(&path)), None, move || {
            let r = read_photoshop(&path, canvas);
            Box::new(move |app| match r {
                Ok((layers, notes)) => {
                    let Some(s) = app.project.shots.iter().position(|s| s.id == shot) else { return };
                    app.go_to_shot(s);
                    app.keep_in_view(|app| {
                        app.edit_shot("Import Photoshop file", |s, c| c.layer = s.insert_stack(c.layer, layers))
                    });
                    app.timeline.reveal_layer = true;
                    app.show_notes(&stem(&path), notes);
                }
                Err(e) => app.error(format!("Could not import {}: {e}", path.display())),
            })
        });
    }

    pub fn pick_sound(&mut self) {
        self.pick(Pick {
            title: "Import sound".into(),
            kind: PickKind::OpenMany,
            filters: vec![("Sound", sound::EXTENSIONS.to_vec())],
            then: Box::new(|app, paths| paths.into_iter().for_each(|p| app.import_sound(p))),
        });
    }

    pub fn import_sound(&mut self, path: PathBuf) {
        let shot = self.shot().id;
        self.files.task(format!("Importing {}", stem(&path)), None, move || {
            let r = Clip::read(&path);
            Box::new(move |app| match r {
                Ok(clip) => {
                    let Some(s) = app.project.shots.iter().position(|s| s.id == shot) else { return };
                    app.go_to_shot(s);
                    app.add_sound(clip);
                }
                Err(e) => app.error(format!("Could not import {}: {e}", path.display())),
            })
        });
    }

    pub fn pick_keys(&mut self) {
        let all = vec![keys::EXTENSION, "cfg", "xml", "py"];
        self.pick(Pick {
            title: "Import keys".into(),
            kind: PickKind::Open,
            filters: vec![("Keys of Anima, TVPaint, Storyboard Pro or Blender", all)],
            then: Box::new(|app, mut paths| app.import_keys(paths.remove(0))),
        });
    }

    /// Makes a new set of keys from a file and takes it into use.
    pub fn import_keys(&mut self, path: PathBuf) {
        let now = self.prefs.keys.clone();
        let r =
            std::fs::read(&path).map_err(|e| e.to_string()).and_then(|data| keys::read(&data, &extension(&path), &now));
        let mut r = match r {
            Ok(r) => r,
            Err(e) => return self.error(format!("Could not import {}: {e}", path.display())),
        };
        let mut lines = Vec::new();
        r.keys.name = now.name.clone();
        if r.keys == now {
            lines.push(format!("All {} keys that Anima knows from this file work like that already.", r.known));
        } else {
            let name = r.name.take().unwrap_or_else(|| stem(&path));
            r.keys.name = self.prefs.free_key_name(&name);
            lines.push(format!("Your keys are now “{}”, with {} keys from the file.", r.keys.name, r.known));
            lines.push(format!("“{}” is still there: see the list of presets.", now.title()));
            self.switch_keys(r.keys);
        }
        if self.prefs.keys.hand.wheel_resizes && !now.hand.wheel_resizes {
            let wheel = "The mouse wheel changes the size of the brush, as in TVPaint. Ctrl + wheel zooms.";
            lines.push(crate::keys::in_words(wheel));
        }
        if r.from == "Blender" {
            lines.push("From Blender, Anima takes getting around, the curves and the nodes.".into());
        }
        if !r.unknown.is_empty() {
            lines.push("Anima has nothing like these yet:".into());
            let list: Vec<String> = r.unknown.iter().map(|(f, k)| format!("{f} ({k})")).collect();
            lines.push(list.join(", "));
        }
        let gone: Vec<String> = self.prefs.keys.without_key().into_iter().map(|c| self.label(c)).collect();
        if !gone.is_empty() {
            lines.push("These have no key now, because the file uses it for something else:".into());
            lines.push(gone.join(", "));
        }
        let tip = "Every key can be changed under View, Keyboard shortcuts";
        lines.push(Cmd::Shortcuts.explain(tip, &self.files.ctx));
        self.dialog = Some(Dialog::Notes { title: format!("Keys from {}", r.from), lines });
    }

    /// Writes the keys in use to a file for others.
    pub fn export_keys(&mut self) {
        let keys = self.prefs.keys.clone();
        let name = format!("{}.{}", keys.title(), keys::EXTENSION);
        self.pick(Pick {
            title: "Export keys".into(),
            kind: PickKind::Save(name),
            filters: vec![("Anima keys", vec![keys::EXTENSION])],
            then: Box::new(move |app, mut paths| {
                let path = paths.remove(0);
                match prefs::write_safely(&path, &keys.to_file()) {
                    Ok(()) => app.toast(format!("Saved “{}” to {}", keys.title(), path.display())),
                    Err(e) => app.error(format!("Could not save {}: {e}", path.display())),
                }
            }),
        });
    }

    pub fn pick_brushes(&mut self) {
        self.pick(Pick {
            title: "Import Photoshop brushes".into(),
            kind: PickKind::OpenMany,
            filters: vec![("Photoshop brushes", vec!["abr"])],
            then: Box::new(|app, paths| paths.into_iter().for_each(|p| app.import_brushes(p))),
        });
    }

    pub fn import_brushes(&mut self, path: PathBuf) {
        let name = stem(&path);
        self.files.task(format!("Importing {name}"), None, move || {
            let r = std::fs::read(&path)
                .map_err(|e| e.to_string())
                .and_then(|data| abr::import(&data, &name).map(|i| (i, data)).map_err(|e| e.to_string()))
                .and_then(|(i, data)| {
                    // Keep our own copy, so the brushes are there next time.
                    let copy = prefs::dir().join("brushes").join(format!("{name}.abr"));
                    prefs::write_safely(&copy, &data).map_err(|e| e.to_string()).map(|_| i)
                });
            Box::new(move |app| match r {
                Ok(i) => {
                    let mut but = Vec::new();
                    if !i.skipped.is_empty() {
                        but.push(format!("{} could not be read", i.skipped.len()));
                    }
                    if !i.differs.is_empty() {
                        but.push(format!("{} differ from Photoshop", i.differs.len()));
                    }
                    let but = match but.is_empty() {
                        true => String::new(),
                        false => format!(" ({}: point at the set to see which)", but.join(", ")),
                    };
                    app.toast(format!("Imported {} brushes from {name}{but}", i.brushes.len()));
                    app.library.add_group(&name, i);
                    app.library.open_group = Some(name);
                }
                Err(e) => app.error(format!("Could not import {name}: {e}")),
            })
        });
    }

    pub fn take_dropped_files(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        if self.film.on && !paths.is_empty() {
            // Those for the film go where they are dropped.
            let (media, rest) = paths.into_iter().partition(|p| film::is_media(&extension(p)));
            self.film.dropped(media, ctx.input(|i| i.time));
            return self.open_paths(rest);
        }
        if !paths.is_empty() && self.references.rect.is_some() {
            // The pointer only says where it is once it moves again.
            self.files.dropped = Some((paths, ctx.input(|i| i.time)));
            return self.place_dropped_files(ctx);
        }
        self.open_paths(paths);
        self.place_dropped_files(ctx);
    }

    /// Pictures that are dropped on the reference panel are only to be looked at.
    fn place_dropped_files(&mut self, ctx: &egui::Context) {
        let Some((paths, when)) = self.files.dropped.take() else { return };
        let (now, moves, pos) = ctx.input(|i| (i.time, i.pointer.delta() != egui::Vec2::ZERO, i.pointer.latest_pos()));
        if !moves && now < when + 0.4 {
            self.files.dropped = Some((paths, when));
            return ctx.request_repaint();
        }
        let there = self.references.rect.zip(pos).is_some_and(|(r, p)| r.contains(p));
        let (pictures, rest): (Vec<_>, Vec<_>) =
            paths.into_iter().partition(|p| there && PICTURES.contains(&extension(p).as_str()));
        self.open_paths(rest);
        if there && !pictures.is_empty() {
            self.open_references(pictures, true);
        }
    }

    /// Files dropped on the window or given on the command line.
    pub fn open_paths(&mut self, paths: Vec<PathBuf>) {
        let (mut projects, mut layers, mut sounds) = (Vec::new(), Vec::new(), Vec::new());
        let (movies, paths): (Vec<_>, Vec<_>) =
            paths.into_iter().partition(|p| movie::EXTENSIONS.contains(&extension(p).as_str()));
        if !movies.is_empty() {
            self.import_media(movies, None);
        }
        for path in paths {
            match extension(&path).as_str() {
                "abr" => self.import_brushes(path),
                e if palette::READS.contains(&e) => self.import_palette(path),
                keys::EXTENSION | "cfg" | "xml" | "py" => self.import_keys(path),
                e if sound::EXTENSIONS.contains(&e) => sounds.push(path),
                e if e == file::EXTENSION || TVPAINT.contains(&e) || is_storyboard(&path) => projects.push(path),
                e if PHOTOSHOP.contains(&e) || PICTURES.contains(&e) => layers.push(path),
                anima_core::film::letter::EXTENSION => self
                    .toast("A film has sent this to one of its scenes. Open that scene, and Anima shows what is in it"),
                _ => self.error(format!("Anima cannot open {}", path.display())),
            }
        }
        let is_photoshop = |p: &PathBuf| PHOTOSHOP.contains(&extension(p).as_str());
        if projects.len() > 1 {
            self.toast("One project at a time: only the first was opened. In Edit, several can be linked as scenes");
        }
        if !projects.is_empty() {
            projects.truncate(1);
            projects.append(&mut layers);
            projects.append(&mut sounds);
            return self.ask_then(After::Open(projects));
        }
        sounds.into_iter().for_each(|p| self.import_sound(p));
        if self.path.is_none() && !self.dirty() {
            // In place of an untouched new project, with a size of its own.
            if let Some(i) = layers.iter().position(is_photoshop) {
                let first = layers.remove(i);
                return self.open_project(first, layers);
            }
        }
        let (photoshop, pictures): (Vec<_>, Vec<_>) = layers.into_iter().partition(is_photoshop);
        photoshop.into_iter().for_each(|p| self.import_photoshop(p));
        if !pictures.is_empty() {
            self.import_pictures(pictures);
        }
    }

    // ---- Progress -----------------------------------------------------------

    pub fn show_tasks(&mut self, ctx: &egui::Context, canvas: egui::Rect) {
        if self.files.tasks.is_empty() {
            return;
        }
        egui::Area::new(egui::Id::unique("tasks"))
            .order(egui::Order::Foreground)
            .pivot(egui::Align2::RIGHT_TOP)
            .fixed_pos(canvas.right_top() + egui::vec2(-12.0, 12.0))
            .show(ctx, |ui| {
                egui::Frame::popup(ui.style()).inner_margin(10).show(ui, |ui| {
                    ui.set_width(240.0);
                    for t in &self.files.tasks {
                        ui.horizontal(|ui| {
                            if t.progress.is_none() {
                                ui.add(egui::Spinner::new().size(14.0));
                            }
                            ui.add(egui::Label::new(&t.label).truncate());
                        });
                        if let Some(p) = &t.progress {
                            let (done, total) = (p.done.load(Ordering::Relaxed), p.total.load(Ordering::Relaxed));
                            ui.horizontal(|ui| {
                                let bar = egui::ProgressBar::new(done as f32 / total.max(1) as f32);
                                ui.add(bar.desired_width(170.0).text(format!("{done} / {total}")));
                                if ui.button("Stop").clicked() {
                                    p.cancel.store(true, Ordering::Relaxed);
                                }
                            });
                            ctx.request_repaint_after(std::time::Duration::from_millis(100));
                        }
                    }
                });
            });
    }

    // ---- Recovery -----------------------------------------------------------

    /// Every few minutes, writes unsaved work to a file of its own. The
    /// project file is only ever touched by an explicit save.
    pub fn autosave(&mut self, ctx: &egui::Context) {
        let known = self.files.autosaved.as_ref().is_some_and(|p| Arc::ptr_eq(p, &self.project));
        if !self.dirty() || known {
            return;
        }
        let every = self.prefs.autosave.max(0.05) as f64 * 60.0;
        let now = ctx.input(|i| i.time);
        let wait = self.files.last_autosave + every - now;
        if wait > 0.0 {
            // Also when nobody touches anything until then.
            ctx.request_repaint_after(std::time::Duration::from_secs_f64(wait + 0.01));
            return;
        }
        if self.canvas.busy() || self.player.is_some() {
            return; // these draw new frames anyway
        }
        self.files.last_autosave = now;
        self.files.autosaved = Some(self.project.clone());
        if self.files.recovery.is_none() {
            match Recovery::create() {
                Ok(r) => self.files.recovery = Some(r),
                Err(e) => return log::warn!("no recovery file: {e}"),
            }
        }
        let Some(r) = &self.files.recovery else { return };
        let (path, journal, project) = (r.path.clone(), r.journal.clone(), self.project.clone());
        self.files.background(move || {
            let r = journal.lock().unwrap_or_else(PoisonError::into_inner).save(&project);
            Box::new(move |app| match r {
                Ok(()) if app.files.recovery.is_none() => Recovery::delete(&path), // saved meanwhile
                Ok(()) => {}
                Err(e) => log::warn!("autosave failed: {e}"),
            })
        });
    }

    /// While closing. Unsaved work at this point is work that nobody was asked
    /// about, because the system wanted to be quick. It is offered the next time.
    pub fn leave_recovery(&mut self) {
        if !self.dirty() {
            return self.files.forget_recovery();
        }
        let kept = match self.files.recovery.take() {
            Some(r) => Ok(r),
            None => Recovery::create().map_err(Into::into),
        };
        match kept.and_then(|r| r.keep(&self.project)) {
            Ok(()) => _ = self.files.recovered.take().map(|old| Recovery::delete(&old)),
            Err(e) => log::error!("unsaved work is lost: {e}"),
        }
    }

    pub fn open_recovered(&mut self, path: PathBuf) {
        self.files.task("Recovering".into(), None, move || {
            let r = file::load(&path).map(|p| (p.missing_files(), p));
            Box::new(move |app| match r {
                Ok((missing, p)) => {
                    app.show_project(p, None);
                    app.show_missing(&missing);
                    // Unsaved until the user saves it somewhere.
                    app.needs_saving();
                    app.files.recovered = Some(path);
                    app.cursor = Cursor { layer: app.first_paint_layer(), ..Default::default() };
                }
                Err(e) => app.error(format!("Could not recover {}: {e}", path.display())),
            })
        });
    }
}

/// A recovery file, and a lock that tells other instances it is in use.
pub struct Recovery {
    pub path: PathBuf,
    journal: Arc<Mutex<file::Journal>>,
    lock: Option<std::fs::File>,
}

impl Recovery {
    fn dir() -> PathBuf {
        prefs::dir().join("recovery")
    }

    fn create() -> std::io::Result<Recovery> {
        std::fs::create_dir_all(Self::dir())?;
        let time = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_secs();
        let path = Self::dir().join(format!("{time}-{}.{}", std::process::id(), file::EXTENSION));
        let lock = std::fs::File::create(path.with_extension("lock"))?;
        lock.lock()?;
        let journal = Arc::new(Mutex::new(file::Journal::new(path.clone())));
        Ok(Recovery { path, journal, lock: Some(lock) })
    }

    /// Leaves the file behind, with this in it, for the next start.
    fn keep(self, project: &Project) -> Result<(), file::FileError> {
        let me = std::mem::ManuallyDrop::new(self);
        let mut journal = me.journal.lock().unwrap_or_else(PoisonError::into_inner);
        journal.save(project)
    }

    /// Files left behind by instances that did not exit normally.
    pub fn find() -> Vec<PathBuf> {
        let Ok(dir) = std::fs::read_dir(Self::dir()) else { return Vec::new() };
        let mut out: Vec<PathBuf> = dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| extension(p) == file::EXTENSION)
            .filter(|p| std::fs::File::open(p.with_extension("lock")).is_ok_and(|f| f.try_lock().is_ok()))
            .collect();
        out.sort();
        out
    }

    pub fn delete(path: &Path) {
        let _ = std::fs::remove_file(path);
        let _ = std::fs::remove_file(path.with_extension("lock"));
    }
}

impl Drop for Recovery {
    fn drop(&mut self) {
        self.lock = None;
        Self::delete(&self.path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_kept_recovery_file_outlives_its_owner() {
        let path = std::env::temp_dir().join(format!("anima-keep-{}.anima", std::process::id()));
        let recovery = || Recovery {
            path: path.clone(),
            journal: Arc::new(Mutex::new(file::Journal::new(path.clone()))),
            lock: None,
        };
        let project = Project::new("Kept", 64, 64, 24.0);
        recovery().keep(&project).unwrap();
        assert_eq!(file::load(&path).unwrap().name, "Kept");
        drop(recovery());
        assert!(!path.exists());
    }
}

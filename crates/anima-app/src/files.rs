//! Everything that touches the disk, always off the UI thread.

use crate::app::App;
use crate::dialogs::{After, Dialog};
use crate::prefs;
use anima_core::export::Progress;
use anima_core::history::Cursor;
use anima_core::{abr, export, file, Project};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;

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
    next_id: u64,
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

impl Files {
    pub fn new(ctx: egui::Context) -> Files {
        let (tx, rx) = channel();
        Files {
            ctx,
            tx,
            rx,
            tasks: Vec::new(),
            next_id: 1,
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
        let (tx, ctx) = (self.tx.clone(), self.ctx.clone());
        std::thread::spawn(move || {
            let _ = tx.send(workers().install(work));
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

    pub fn forget_recovery(&mut self) {
        self.recovery = None;
    }
}

pub fn extension(path: &Path) -> String {
    path.extension().unwrap_or_default().to_string_lossy().to_lowercase()
}

fn stem(path: &Path) -> String {
    path.file_stem().unwrap_or_default().to_string_lossy().into_owned()
}

impl App {
    pub fn finish_jobs(&mut self, _ctx: &egui::Context) {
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
            After::Open(Some(path)) => self.open_project(path),
            After::Open(None) => self.pick(Pick {
                title: "Open".into(),
                kind: PickKind::Open,
                filters: vec![("Anima projects", vec![file::EXTENSION])],
                then: Box::new(|app, paths| app.open_project(paths[0].clone())),
            }),
            After::Quit => {
                let ctx = self.files.ctx.clone();
                self.finish_quit(&ctx);
            }
        }
    }

    pub fn open_project(&mut self, path: PathBuf) {
        self.files.task(format!("Opening {}", stem(&path)), None, move || {
            let r = file::load(&path);
            Box::new(move |app| match r {
                Ok(p) => {
                    app.prefs.add_recent(&path);
                    app.show_project(p, Some(path));
                }
                Err(e) => {
                    app.prefs.recent.retain(|r| *r != path);
                    app.error(format!("Could not open {}: {e}", path.display()));
                }
            })
        });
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

    fn save_to(&mut self, path: PathBuf, after: Option<After>) {
        let project = self.project.clone();
        self.files.task(format!("Saving {}", stem(&path)), None, move || {
            let r = file::save(&project, &path);
            Box::new(move |app| match r {
                Ok(()) => {
                    app.toast(format!("Saved {}", stem(&path)));
                    app.prefs.add_recent(&path);
                    app.path = Some(path);
                    app.saved = project;
                    app.files.recovery = None;
                    if let Some(old) = app.files.recovered.take() {
                        Recovery::delete(&old);
                    }
                    if let Some(after) = after {
                        app.ask_then(after);
                    }
                }
                Err(e) => app.error(format!("Could not save {}: {e}", path.display())),
            })
        });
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
        let (canvas, start, shot) = (self.project.canvas(), self.cursor.frame, self.project.shots[self.cursor.shot].id);
        self.files.task(format!("Importing {} pictures", paths.len()), None, move || {
            let r = export::import_sequence(&paths, canvas, start);
            Box::new(move |app| match r {
                Ok(layer) => {
                    let Some(s) = app.project.shots.iter().position(|s| s.id == shot) else { return };
                    app.go_to_shot(s);
                    app.edit_shot("Import pictures", |s, c| c.layer = s.insert_above(c.layer, layer));
                    app.timeline.reveal_layer = true;
                }
                Err(e) => app.error(format!("Could not import: {e}")),
            })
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
                    let skipped = match i.skipped.len() {
                        0 => String::new(),
                        n => format!(" ({n} could not be read)"),
                    };
                    app.toast(format!("Imported {} brushes from {name}{skipped}", i.brushes.len()));
                    app.library.add_group(&name, i.brushes);
                    app.library.open_group = Some(name);
                }
                Err(e) => app.error(format!("Could not import {name}: {e}")),
            })
        });
    }

    pub fn take_dropped_files(&mut self, ctx: &egui::Context) {
        let paths: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_owned()).collect());
        self.open_paths(paths);
    }

    /// Files dropped on the window or given on the command line.
    pub fn open_paths(&mut self, paths: Vec<PathBuf>) {
        let mut pictures = Vec::new();
        for path in paths {
            match extension(&path).as_str() {
                "abr" => self.import_brushes(path),
                e if e == file::EXTENSION => self.ask_then(After::Open(Some(path))),
                e if PICTURES.contains(&e) => pictures.push(path),
                _ => self.error(format!("Anima cannot open {}", path.display())),
            }
        }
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
        let now = ctx.input(|i| i.time);
        let every = self.prefs.autosave.max(0.05) as f64 * 60.0;
        if now - self.files.last_autosave < every {
            return;
        }
        let known = self.files.autosaved.as_ref().is_some_and(|p| Arc::ptr_eq(p, &self.project));
        if !self.dirty() || known || self.canvas.busy() || self.player.is_some() {
            return;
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
        let (path, project) = (r.path.clone(), self.project.clone());
        self.files.background(move || {
            let r = file::save(&project, &path);
            Box::new(move |app| match r {
                Ok(()) if app.files.recovery.is_none() => Recovery::delete(&path), // saved meanwhile
                Ok(()) => {}
                Err(e) => log::warn!("autosave failed: {e}"),
            })
        });
    }

    pub fn open_recovered(&mut self, path: PathBuf) {
        self.files.task("Recovering".into(), None, move || {
            let r = file::load(&path);
            Box::new(move |app| match r {
                Ok(p) => {
                    app.show_project(p, None);
                    // Unsaved until the user saves it somewhere.
                    app.saved = Arc::new(Project::clone(&app.project));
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
        Ok(Recovery { path, lock: Some(lock) })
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

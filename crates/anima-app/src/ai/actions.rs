//! What AI apps can do beyond changing the project: files, exports, undo and
//! where the user is.

use super::link::Answer;
use crate::app::App;
use crate::files::{self, extension, PHOTOSHOP, PICTURES, STORYBOARD, TVPAINT};
use anima_core::api::{self, find_layer, find_shot, parse, Kind, Tool};
use anima_core::doc::Instance;
use anima_core::export::{self, Progress, Range, Still};
use anima_core::film::{movie, xml};
use anima_core::sound::{self, Clip, Sound};
use anima_core::{file, Layer, Project};
use serde::Deserialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

const FORMATS: [&str; 6] = ["mp4", "mov", "gif", "png_sequence", "png_frame", "premiere"];

pub fn tools() -> Vec<Tool> {
    vec![
        Tool {
            name: "import_files",
            title: "Import files into a shot",
            about:
                "Puts files into a shot: pictures as a layer with one drawing after the other, Photoshop files with \
                    all their layers, sound files below the layers. For movies and other projects, and for sounds and \
                    pictures that are part of the film and not of a shot, use add_clips.",
            kind: Kind::Changes,
            takes: json!({
                "files": { "type": "array", "items": { "type": "string" }, "description": "Full paths on the user's computer" },
                "shot": { "type": "string", "description": "Id or name of the shot. The one the user is in if left out" },
                "separate_layers": { "type": "boolean", "description": "Each picture gets a layer of its own and is held for the whole shot, such as for backgrounds" },
            }),
            needs: &["files"],
        },
        Tool {
            name: "export",
            title: "Export",
            about: "Writes the film, one shot, all shots in a row or a single frame to a file. premiere writes a \
                    folder with the edit for Premiere Pro or DaVinci Resolve and all the media it needs. Long exports \
                    go on in the background: the answer then has a task to ask check_tasks about.",
            kind: Kind::Removes,
            takes: json!({
                "format": { "type": "string", "enum": FORMATS },
                "path": { "type": "string", "description": "Full path of the new file. For png_sequence the folder the pictures go into, for premiere the folder in which a new one is made" },
                "shot": { "type": "string", "description": "Id or name of a shot to export instead of the film" },
                "all_shots": { "type": "boolean", "description": "All shots in their order instead of the film" },
                "frame": { "type": "integer", "description": "For png_frame: which frame of the film or of the shot. The first one if left out" },
                "paper": { "type": "boolean", "description": "For PNG: false leaves out the paper, so that the pictures are see-through. true if left out" },
                "overwrite": { "type": "boolean", "description": "Files that are there already may be replaced. Ask the user first" },
            }),
            needs: &["format", "path"],
        },
        Tool {
            name: "check_tasks",
            title: "Check on exports",
            about:
                "Says how far exports and other long work has got. With a task it waits until that one is done, for \
                    up to 40 seconds.",
            kind: Kind::Looks,
            takes: json!({
                "task": { "type": "string", "description": "Such as t1. All of them if left out" },
                "stop": { "type": "boolean", "description": "Stops that task" },
            }),
            needs: &[],
        },
        Tool {
            name: "open_project",
            title: "Open a project",
            about: "Opens another project in place of the one that is open, or starts a new one, which has one empty \
                    shot. Give either path or new. This is refused as long as there are changes that have not been saved. Ids are different \
                    afterwards.",
            kind: Kind::Changes,
            takes: json!({
                "path": { "type": "string", "description": "Full path of an .anima file, or of a TVPaint, Storyboard Pro or Photoshop file to make a project of" },
                "new": {
                    "type": "object",
                    "properties": {
                        "name": { "type": "string" },
                        "width": { "type": "integer" },
                        "height": { "type": "integer" },
                        "frames_per_second": { "type": "number" },
                        "paper": { "type": ["string", "null"], "description": "Colour such as #ffffff, or null for see-through" },
                    },
                    "additionalProperties": false,
                },
            }),
            needs: &[],
        },
        Tool {
            name: "save",
            title: "Save the project",
            about:
                "Saves the project to its file, or to another one if there is a path. Only save when the user wants \
                    that.",
            kind: Kind::Changes,
            takes: json!({
                "path": { "type": "string", "description": "Full path of an .anima file. Needed if the project has no file yet" },
                "overwrite": { "type": "boolean", "description": "Another project that is there already may be replaced. Ask the user first" },
            }),
            needs: &[],
        },
        Tool {
            name: "undo",
            title: "Undo your last change",
            about: "Takes back the last change that was made this way. This is only possible as long as the user has \
                    not done anything after it.",
            kind: Kind::Changes,
            takes: json!({}),
            needs: &[],
        },
        Tool {
            name: "show",
            title: "Show something to the user",
            about: "Goes to a place in the project, so that the user sees it: a shot with a layer and a frame, or a \
                    frame of the film in the editor. This changes nothing.",
            kind: Kind::Changes,
            takes: json!({
                "shot": { "type": "string", "description": "Id or name" },
                "layer": { "type": "string", "description": "Id, or name in that shot" },
                "frame": { "type": "integer", "description": "Frame of the shot" },
                "film_frame": { "type": "integer", "description": "Frame of the film, instead of all the others" },
            }),
            needs: &[],
        },
    ]
}

// ---- Long work -----------------------------------------------------------------

/// Work that goes on in the background.
pub struct Job {
    id: u64,
    label: String,
    progress: Arc<Progress>,
    result: Mutex<Option<Result<Value, String>>>,
    done: Condvar,
}

impl Job {
    fn finish(&self, r: Result<Value, String>) {
        *self.result.lock().unwrap() = Some(r);
        self.done.notify_all();
    }

    fn state(&self) -> Value {
        let mut v = json!({ "task": format!("t{}", self.id), "what": self.label });
        match &*self.result.lock().unwrap() {
            Some(Ok(r)) => (v["state"], v["result"]) = (json!("done"), r.clone()),
            Some(Err(e)) => (v["state"], v["error"]) = (json!("failed"), json!(e)),
            None => {
                v["state"] = json!("running");
                let total = self.progress.total.load(Ordering::Relaxed);
                if total > 0 {
                    (v["done"], v["of"]) = (json!(self.progress.done.load(Ordering::Relaxed)), json!(total));
                }
            }
        }
        v
    }

    /// What came of it, or how far it is if that takes longer.
    pub fn wait(&self, most: Duration) -> Result<api::Found, String> {
        let r = self.result.lock().unwrap();
        let (r, _) = self.done.wait_timeout_while(r, most, |r| r.is_none()).unwrap();
        if let Some(r) = &*r {
            return r.clone().map(Into::into);
        }
        drop(r);
        let mut v = self.state();
        v["note"] = json!("This is still going on. Ask check_tasks about it.");
        Ok(v.into())
    }
}

/// A path as an AI app may write it.
fn full_path(text: &str) -> Result<PathBuf, String> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
    let path = match (text.strip_prefix("~/").or(text.strip_prefix("~\\")), home) {
        (Some(rest), Some(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(text),
    };
    match path.is_absolute() {
        true => Ok(path),
        false => Err(format!("“{text}” is not a full path")),
    }
}

/// Reads a file that is to be part of the film.
pub fn read_media(text: &str) -> Result<anima_core::film::Source, String> {
    anima_core::film::Source::read(&full_path(text)?).map_err(|e| format!("Could not read {text}: {e}"))
}

/// Where a new file can go.
fn new_file(path: &Path, overwrite: bool) -> Result<(), String> {
    if path.is_dir() {
        return Err(format!("{} is a folder", path.display()));
    }
    if path.exists() && !overwrite {
        return Err(format!(
            "{} is there already. Choose another name, or ask the user and use overwrite",
            path.display()
        ));
    }
    match path.parent().filter(|p| p.is_dir()) {
        Some(_) => Ok(()),
        None => Err(format!("There is no folder for {}", path.display())),
    }
}

fn with_ending(path: PathBuf, ending: &str) -> PathBuf {
    if extension(&path) == ending {
        return path;
    }
    let mut name = path.into_os_string();
    name.push(format!(".{ending}"));
    name.into()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Import {
    files: Vec<String>,
    shot: Option<String>,
    #[serde(default)]
    separate_layers: bool,
}

/// What was read, ready to go into a shot.
#[derive(Default)]
struct Imported {
    /// Layers that belong together, the lowest first.
    stacks: Vec<Vec<Layer>>,
    sounds: Vec<Clip>,
    notes: Vec<String>,
}

impl Imported {
    fn read(p: &Project, paths: &[PathBuf], len: u32, start: u32, separate: bool) -> Result<Imported, String> {
        let mut out = Imported::default();
        let mut pictures = Vec::new();
        for path in paths {
            let failed = |e: String| format!("Could not read {}: {e}", path.display());
            match extension(path).as_str() {
                e if PICTURES.contains(&e) => pictures.push(path.clone()),
                e if PHOTOSHOP.contains(&e) => {
                    let (layers, notes) = files::read_photoshop(path, p.canvas()).map_err(failed)?;
                    out.stacks.push(layers);
                    out.notes.extend(notes);
                }
                // First, as the sound of a movie can be read as well.
                e if movie::EXTENSIONS.contains(&e) => {
                    return Err(failed("movies go into the film. Use add_clips".into()));
                }
                e if sound::EXTENSIONS.contains(&e) => out.sounds.push(Clip::read(path).map_err(failed)?),
                e if e == file::EXTENSION || TVPAINT.contains(&e) || STORYBOARD.contains(&e) => {
                    return Err(failed("it is a project of its own. Use open_project".into()));
                }
                _ => return Err(failed("Anima does not know this kind of file".into())),
            }
        }
        let read = |list: &[PathBuf], start| export::import_sequence(list, p.canvas(), p.sheet(), start);
        if separate {
            for path in &pictures {
                let mut layer = read(std::slice::from_ref(path), 0)?;
                layer.instances.iter_mut().for_each(|i: &mut Instance| i.len = len);
                out.stacks.push(vec![layer]);
            }
        } else if !pictures.is_empty() {
            out.stacks.push(vec![read(&pictures, start)?]);
        }
        Ok(out)
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Export {
    format: String,
    path: String,
    shot: Option<String>,
    #[serde(default)]
    all_shots: bool,
    frame: Option<u32>,
    paper: Option<bool>,
    #[serde(default)]
    overwrite: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct CheckTasks {
    task: Option<String>,
    stop: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OpenProject {
    path: Option<String>,
    new: Option<Value>,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Save {
    path: Option<String>,
    overwrite: bool,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct Show {
    shot: Option<String>,
    layer: Option<String>,
    frame: Option<u32>,
    film_frame: Option<u32>,
}

const UNSAVED: &str =
    "The project that is open has changes that have not been saved. Ask the user whether to save them \
                       (save does that), then try again.";

impl App {
    /// Does one of the things above.
    pub fn act_for_ai(&mut self, client: &str, tool: &str, args: Value) -> Result<Answer, String> {
        let now = |v: Value| Ok(Answer::Now(Ok(v.into())));
        match tool {
            "import_files" => self.ai_import(client, parse(args)?).map(Answer::Later),
            "export" => self.ai_export(parse(args)?).map(Answer::Later),
            "check_tasks" => {
                let a: CheckTasks = parse(args)?;
                let Some(t) = a.task else {
                    return now(json!({ "tasks": self.ai.jobs.iter().map(|j| j.state()).collect::<Vec<_>>() }));
                };
                let job = self.ai.jobs.iter().find(|j| format!("t{}", j.id) == t);
                let job = job.ok_or_else(|| format!("There is no task {t}"))?.clone();
                if a.stop {
                    job.progress.cancel.store(true, Ordering::Relaxed);
                }
                Ok(Answer::Later(job))
            }
            "open_project" => self.ai_open(client, parse(args)?),
            "save" => self.ai_save(parse(args)?).map(Answer::Later),
            "undo" => self.ai_undo().and_then(now),
            "show" => self.ai_show(parse(args)?).and_then(now),
            _ => Err(format!(
                "There is no action called {tool}. Anima may have been updated: ask the user to restart it"
            )),
        }
    }

    /// Starts long work. What it returns is finished in the window.
    fn ai_job<T: Send + 'static>(
        &mut self,
        label: String,
        counts: bool,
        work: impl FnOnce(&Progress) -> Result<T, String> + Send + 'static,
        then: impl FnOnce(&mut App, T) -> Result<Value, String> + Send + 'static,
    ) -> Arc<Job> {
        self.ai.last_job += 1;
        let job = Arc::new(Job {
            id: self.ai.last_job,
            label: label.clone(),
            progress: Arc::default(),
            result: Mutex::new(None),
            done: Condvar::new(),
        });
        if self.ai.jobs.len() >= 20 {
            self.ai.jobs.retain(|j| j.result.lock().unwrap().is_none());
        }
        self.ai.jobs.push(job.clone());
        let (it, shown) = (job.clone(), counts.then(|| job.progress.clone()));
        self.files.task(label, shown, move || {
            let r = work(&it.progress);
            Box::new(move |app| {
                let r = r.and_then(|r| then(app, r));
                it.finish(r);
            })
        });
        job
    }

    fn ai_import(&mut self, client: &str, a: Import) -> Result<Arc<Job>, String> {
        let shot = a.shot.map_or(Ok(self.cursor.shot), |s| find_shot(&self.project, &s))?;
        let s = &self.project.shots[shot];
        let (id, len) = (s.id, s.len());
        let start = if shot == self.cursor.shot { self.cursor.frame } else { s.range().start };
        let paths = a.files.iter().map(|f| full_path(f)).collect::<Result<Vec<_>, _>>()?;
        if paths.is_empty() {
            return Err("Say which files to import".into());
        }
        let label = match &paths[..] {
            [one] => format!("Importing {}", files::stem(one)),
            _ => format!("Importing {} files", paths.len()),
        };
        let (project, client) = (self.project.clone(), client.to_owned());
        let read = move |_: &Progress| Imported::read(&project, &paths, len, start, a.separate_layers);
        Ok(self.ai_job(label, false, read, move |app, new| {
            app.free_for_ai()?;
            let mut p = (*app.project).clone();
            let shot = p.shots.iter().position(|s| s.id == id).ok_or("The shot is gone")?;
            let s = p.shot_mut(shot);
            let mut layers = Vec::new();
            for stack in new.stacks {
                layers.extend(stack.iter().map(|l| json!({ "id": format!("l{}", l.id), "name": l.name })));
                s.insert_stack(s.layers.len() - 1, stack);
            }
            let mut sounds = Vec::new();
            for clip in new.sounds {
                sounds.push(clip.name.clone());
                let clip = p.known_clip(Arc::new(clip));
                let s = p.shot_mut(shot);
                let start = s.range().start as i64;
                s.sounds.push(Sound::new(clip, start));
            }
            let mut value = json!({ "shot": p.shots[shot].name, "layers": layers, "sounds": sounds });
            if !new.notes.is_empty() {
                value["notes"] = json!(new.notes);
            }
            app.store_for_ai(&client, "Import files", p);
            Ok(value)
        }))
    }

    fn ai_export(&mut self, a: Export) -> Result<Arc<Job>, String> {
        let shot = a.shot.as_deref().map(|s| find_shot(&self.project, s)).transpose()?;
        let range = match (shot, a.all_shots) {
            (Some(_), true) => return Err("Either one shot or all_shots".into()),
            (Some(s), _) => Range::Shot(s),
            (_, true) => Range::Project,
            _ => Range::Film,
        };
        if range == Range::Film && self.cut().is_empty() {
            return Err("The film is empty".into());
        }
        let mut path = full_path(&a.path)?;
        let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let paper = a.paper.unwrap_or(true);
        let mut still = None;
        match a.format.as_str() {
            "mp4" | "mov" | "gif" => {
                path = with_ending(path, &a.format);
                new_file(&path, a.overwrite)?;
            }
            "png_frame" => {
                let (first, end) = match shot {
                    Some(s) => (self.project.shots[s].range().start, self.project.shots[s].len()),
                    None if a.all_shots => return Err("A frame of a shot or of the film, not of all_shots".into()),
                    None => (self.cut().range().start, self.cut().len()),
                };
                let f = a.frame.map_or(Some(first), |f| f.checked_sub(1)).filter(|f| *f < end);
                let f = f.ok_or_else(|| format!("There is no such frame. The last one is {end}"))?;
                still = Some(shot.map_or(Still::Film(f), |s| Still::Shot(s, f)));
                path = with_ending(path, "png");
                new_file(&path, a.overwrite)?;
            }
            "png_sequence" => {
                if !path.is_dir() {
                    new_file(&path, false)?;
                }
                let first = path.join(format!("{name}.0001.png"));
                if first.exists() && !a.overwrite {
                    new_file(&first, false)?;
                }
            }
            "premiere" if range != Range::Film => return Err("Only the film can be sent to Premiere".into()),
            "premiere" if !path.is_dir() => new_file(&path, false)?,
            "premiere" => {}
            f => return Err(format!("There is no format {f}. There are: {}", FORMATS.join(", "))),
        }
        if ["mp4", "mov"].contains(&a.format.as_str()) {
            export::ffmpeg()?;
        }
        let (project, film, format) = (self.project.clone(), self.project.name.clone(), a.format);
        let own = self.path.clone();
        let work = move |progress: &Progress| -> Result<(PathBuf, Vec<String>), String> {
            let dir = |p: &Path| std::fs::create_dir_all(p).map_err(|e| format!("{}: {e}", p.display()));
            // With the scenes that are linked, as they are now.
            let (project, mut notes) = match range {
                Range::Film => project.to_export(own.as_deref())?,
                _ => ((*project).clone(), Vec::new()),
            };
            match format.as_str() {
                "gif" => export::export_gif(&project, range, &path, progress)?,
                "png_frame" => export::export_frame(&project, still.expect("set above"), paper, &path)?,
                "png_sequence" => {
                    dir(&path)?;
                    export::export_sequence(&project, range, paper, &path, &name, progress)?;
                    notes.push(format!("The pictures are called {name}.0001.png and so on."));
                }
                "premiere" => {
                    dir(&path)?;
                    let sent = xml::send(&project, &project.film(), &path, &film, progress)?;
                    notes.extend(sent.notes);
                    return Ok((sent.file, notes));
                }
                _ => notes.extend(export::export_movie(&project, range, &path, progress)?),
            }
            Ok((path, notes))
        };
        Ok(self.ai_job("Exporting".into(), still.is_none(), work, |app, (path, notes)| {
            app.toast(format!("Exported to {}", path.display()));
            let mut value = json!({ "exported": path.display().to_string() });
            if !notes.is_empty() {
                value["notes"] = json!(notes);
            }
            Ok(value)
        }))
    }

    fn ai_open(&mut self, client: &str, a: OpenProject) -> Result<Answer, String> {
        self.free_for_ai()?;
        if self.dirty() {
            return Err(UNSAVED.into());
        }
        match (a.path, a.new) {
            (Some(path), None) => {
                let path = full_path(&path)?;
                if !path.is_file() {
                    return Err(format!("There is no file {}", path.display()));
                }
                let (from, label) = (path.clone(), format!("Opening {}", files::stem(&path)));
                let read = move |progress: &Progress| files::read_project(&from, progress);
                Ok(Answer::Later(self.ai_job(label, false, read, move |app, new| {
                    app.free_for_ai()?;
                    if app.dirty() {
                        return Err(UNSAVED.into());
                    }
                    app.prefs.add_recent(&path);
                    let foreign = new.converted.is_some();
                    app.show_project(new.project, (!foreign).then_some(path));
                    if foreign {
                        app.needs_saving();
                    }
                    let mut value = app.told_for_ai();
                    if let Some(notes) = new.converted.filter(|n| !n.is_empty()) {
                        value["notes"] = json!(notes);
                    }
                    Ok(value)
                })))
            }
            (None, Some(new)) => {
                let n = &self.prefs.new;
                let mut p = Project::new("Untitled", n.width, n.height, n.fps);
                p.background = n.background;
                api::change(&mut p, "change_project", new, &Default::default(), &mut Default::default())?;
                self.show_project(p, None);
                self.toast(format!("{client} started a new project"));
                Ok(Answer::Now(Ok(self.told_for_ai().into())))
            }
            _ => Err("Give either path or new".into()),
        }
    }

    fn ai_save(&mut self, a: Save) -> Result<Arc<Job>, String> {
        self.free_for_ai()?;
        let path = match a.path {
            Some(p) => with_ending(full_path(&p)?, file::EXTENSION),
            None => self.path.clone().ok_or("The project has no file yet. Ask the user where to save it")?,
        };
        if self.path.as_ref() != Some(&path) {
            new_file(&path, a.overwrite)?;
        }
        self.commit_float();
        let (project, to) = (self.project.clone(), path.clone());
        let label = format!("Saving {}", files::stem(&path));
        let work = move |_: &Progress| {
            file::save(&project, &to).map_err(|e| format!("Could not save {}: {e}", to.display()))?;
            Ok(project)
        };
        Ok(self.ai_job(label, false, work, move |app, project| {
            let value = json!({ "saved": path.display().to_string() });
            app.was_saved(path, project);
            Ok(value)
        }))
    }

    fn ai_undo(&mut self) -> Result<Value, String> {
        self.free_for_ai()?;
        let last = self.history.last();
        if last.is_none() || !self.ai.steps.contains(&last.unwrap_or_default()) || self.canvas.touched() {
            return Err("The last change was not made by you, so only the user can undo it".into());
        }
        self.ai.steps.pop();
        self.stop();
        let label = self.undo_step().ok_or("There is nothing to undo")?;
        Ok(json!({ "undone": label }))
    }

    fn ai_show(&mut self, a: Show) -> Result<Value, String> {
        self.free_for_ai()?;
        let frame = |f: u32| f.checked_sub(1).ok_or("Frames count from 1");
        if let Some(f) = a.film_frame {
            let f = frame(f)?;
            self.set_editing(true);
            self.scrub_film(f);
            return Ok(self.user_for_ai());
        }
        let shot = match (&a.shot, &a.layer) {
            (Some(s), _) => find_shot(&self.project, s)?,
            // An id says which shot it is in.
            (None, Some(l)) => {
                find_layer(&self.project, None, l)
                    .or_else(|_| find_layer(&self.project, Some(&format!("s{}", self.shot().id)), l))?
                    .0
            }
            _ => self.cursor.shot,
        };
        let id = format!("s{}", self.project.shots[shot].id);
        let layer = a.layer.map(|l| find_layer(&self.project, Some(&id), &l)).transpose()?;
        let at = a.frame.map(frame).transpose()?;
        self.stop();
        self.set_editing(false);
        self.go_to_shot(shot);
        if let Some((_, l)) = layer {
            self.go_to_layer(l);
        }
        if let Some(f) = at {
            self.go_to_frame(f);
        }
        Ok(self.user_for_ai())
    }
}

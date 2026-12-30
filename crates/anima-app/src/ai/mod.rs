//! Lets AI apps on the same computer work with the project that is open, if
//! the user has turned that on.
//!
//! An AI app starts `anima mcp` ([`server`]), which passes every action on to
//! the window ([`link`]). There it is done between two frames, like a command
//! of the user, or in the background if it only looks at something.

mod actions;
mod link;
pub mod server;
mod setup;

pub use setup::{show as setup_dialog, Setup};

use crate::app::App;
use crate::dialogs::Dialog;
use crate::files::workers;
use crate::prefs;
use anima_core::api::{self, Done, Kind};
use anima_core::film::Source;
use anima_core::Project;
use link::{Answer, Call, Link};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub struct Ai {
    tx: Sender<Call>,
    rx: Receiver<Call>,
    link: Option<Link>,
    /// Calls that have to wait until the user lets go.
    waiting: Vec<Call>,
    /// Undo steps that were made for AI apps, the newest last.
    steps: Vec<u64>,
    /// What AI apps drew, which is all they may draw on.
    drawn: api::Mine,
    /// Drawings that are done and go into the project when the user lets go.
    painted: Vec<(Call, Result<api::Painted, String>)>,
    jobs: Vec<Arc<actions::Job>>,
    last_job: u64,
    /// Who was here last, and when.
    last: Option<(String, Instant)>,
    focused: bool,
}

impl Default for Ai {
    fn default() -> Self {
        let (tx, rx) = channel();
        Ai {
            tx,
            rx,
            link: None,
            waiting: Vec::new(),
            steps: Vec::new(),
            drawn: Default::default(),
            painted: Vec::new(),
            jobs: Vec::new(),
            last_job: 0,
            last: None,
            focused: false,
        }
    }
}

impl App {
    /// Opens or closes the door, as the preferences say.
    pub fn switch_ai(&mut self) {
        if !self.prefs.ai {
            self.ai.link = None;
            self.ai.waiting.clear();
            self.ai.painted.clear();
        } else if self.ai.link.is_none() {
            let ctx = self.files.ctx.clone();
            match Link::open(prefs::dir(), self.ai.tx.clone(), move || ctx.request_repaint()) {
                Ok(l) => self.ai.link = Some(l),
                Err(e) => {
                    self.prefs.ai = false;
                    self.error(format!("AI apps cannot connect: {e}"));
                }
            }
        }
    }

    /// Does what AI apps have asked for. Also while the window is hidden.
    pub fn serve_ai(&mut self, ctx: &egui::Context) {
        let Some(link) = &self.ai.link else { return };
        let focused = ctx.input(|i| i.focused);
        if focused && !std::mem::replace(&mut self.ai.focused, focused) {
            let _ = link.announce();
        }
        self.ai.focused = focused;
        while let Ok(c) = self.ai.rx.try_recv() {
            self.ai.waiting.push(c);
        }
        if self.ai.waiting.is_empty() && self.ai.painted.is_empty() {
            return;
        }
        if self.film.is_dragging() {
            return; // what it changes would be gone with the next step
        }
        // Nothing changes under the pen.
        let held = ctx.input(|i| i.pointer.any_down()) || self.canvas.busy();
        if !held {
            for (c, painted) in std::mem::take(&mut self.ai.painted) {
                let r = painted.and_then(|new| self.change_with(&c.client, |p, drawn| api::put(p, new, drawn)));
                c.answer(Answer::Now(r.map(Into::into)));
            }
        }
        let mut later = Vec::new();
        for c in std::mem::take(&mut self.ai.waiting) {
            let looks = kind(&c.tool) == Some(Kind::Looks) || c.tool == "check_tasks";
            if held && !looks {
                later.push(c);
            } else if c.take() {
                self.ai.last = Some((c.client.clone(), Instant::now()));
                self.answer_ai(c);
            }
        }
        self.ai.waiting = later;
        if !self.ai.waiting.is_empty() || !self.ai.painted.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(100));
        }
    }

    fn answer_ai(&mut self, mut c: Call) {
        let args = std::mem::take(&mut c.args);
        match kind(&c.tool) {
            _ if c.tool == "get_project" => {
                let v = self.told_for_ai();
                c.answer(Answer::Now(Ok(v.into())));
            }
            Some(Kind::Looks) => {
                let project = self.project.clone();
                std::thread::spawn(move || {
                    let r = workers().install(|| api::look(&project, &c.tool, args));
                    c.answer(Answer::Now(r));
                });
            }
            Some(_) if c.tool == "draw" => {
                let (project, drawn) = (self.project.clone(), self.ai.drawn.clone());
                self.files.task("Drawing".into(), None, move || {
                    // Not with the threads that the user's own strokes need.
                    let r = workers().install(|| api::paint(&project, args, &drawn));
                    Box::new(move |app| {
                        if app.ai.link.is_some() {
                            app.ai.painted.push((c, r));
                            app.files.ctx.request_repaint();
                        }
                    })
                });
            }
            Some(_) => {
                let files = api::files_in(&c.tool, &args);
                if files.iter().any(|f| self.is_own_file(std::path::Path::new(f))) {
                    return c.answer(Answer::Now(Err("A film cannot be a scene of itself".into())));
                }
                if files.is_empty() {
                    let r = self.change_for_ai(&c.client, &c.tool, args, &HashMap::new());
                    return c.answer(Answer::Now(r.map(Into::into)));
                }
                self.files.task("Importing".into(), None, move || {
                    let read = |f: String| actions::read_media(&f).map(|s| (f, s));
                    let files = files.into_iter().map(read).collect::<Result<HashMap<_, _>, _>>();
                    Box::new(move |app| {
                        let r = files.and_then(|f| app.change_for_ai(&c.client, &c.tool, args, &f));
                        if r.is_ok() {
                            app.prepare_film();
                        }
                        c.answer(Answer::Now(r.map(Into::into)));
                    })
                });
            }
            None => {
                let r = self.act_for_ai(&c.client, &c.tool, args);
                c.answer(r.unwrap_or_else(|e| Answer::Now(Err(e))));
            }
        }
    }

    /// Why nothing can be changed just now, if so.
    fn free_for_ai(&mut self) -> Result<(), String> {
        if self.dialog.as_ref().is_some_and(|d| !matches!(d, Dialog::ConnectAi(_))) {
            return Err("A dialog is open in Anima. Ask the user to close it, then try again.".into());
        }
        if self.film.recording() {
            return Err("The user is recording their voice in Anima. Try again when they are done.".into());
        }
        Ok(())
    }

    fn change_for_ai(
        &mut self,
        client: &str,
        tool: &str,
        args: Value,
        files: &HashMap<String, Source>,
    ) -> Result<Value, String> {
        self.change_with(client, |p, drawn| api::change(p, tool, args, files, drawn))
    }

    fn change_with(
        &mut self,
        client: &str,
        change: impl FnOnce(&mut Project, &mut api::Mine) -> Result<Done, String>,
    ) -> Result<Value, String> {
        self.free_for_ai()?;
        self.commit_float();
        // On a copy: if it goes wrong halfway, nothing has happened.
        let mut p = (*self.project).clone();
        let Done { value, label } = change(&mut p, &mut self.ai.drawn)?;
        self.store_for_ai(client, &label, p);
        Ok(value)
    }

    /// Puts the changed project in place as one step.
    fn store_for_ai(&mut self, client: &str, label: &str, p: Project) {
        if self.player.is_some() {
            self.stop();
        }
        let (shot, layer) = (self.shot().id, self.layer().id);
        self.edit(&format!("{label} ({client})"), |old, c| {
            *old = p;
            // The user stays where they are.
            if let Some(s) = old.shots.iter().position(|s| s.id == shot) {
                c.shot = s;
                c.layer = old.shots[s].find(layer).unwrap_or(c.layer);
            }
        });
        self.ai.steps.extend(self.history.last());
        self.toast(format!("{client}: {label}"));
    }

    /// The project, and what the user has in front of them.
    fn told_for_ai(&self) -> Value {
        let mut v = api::overview(&self.project);
        v["file"] = json!(self.path.as_ref().map(|p| p.display().to_string()));
        v["unsaved_changes"] = json!(self.dirty());
        v["user"] = self.user_for_ai();
        v
    }

    fn user_for_ai(&self) -> Value {
        let (s, l) = (self.shot(), self.layer());
        let mut v = json!({
            "shot": s.name,
            "shot_id": format!("s{}", s.id),
            "layer": l.name,
            "layer_id": format!("l{}", l.id),
            "frame": self.cursor.frame + 1,
        });
        if self.film.on {
            v["is_editing_the_film"] = json!(true);
            v["film_frame"] = json!(self.film.frame + 1);
            v["selected_clips"] = self.film.selected.iter().map(|id| json!(format!("c{id}"))).collect();
        }
        v
    }
}

/// What a tool of the core does. None for those of the app.
fn kind(tool: &str) -> Option<Kind> {
    static ALL: std::sync::LazyLock<HashMap<&str, Kind>> =
        std::sync::LazyLock::new(|| api::tools().iter().map(|t| (t.name, t.kind)).collect());
    ALL.get(tool).copied()
}

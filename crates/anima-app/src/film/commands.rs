//! What the commands of Edit mode do.

use super::{short, Tool};
use crate::app::App;
use crate::commands::{Cmd, Place as Belongs};
use crate::dialogs::Dialog;
use anima_core::comp::Looks;
use anima_core::film::{still_len, Cut, Edge, Linked, Marker, Place, Source, Strip, Title, Track, Trim};
use anima_core::keyed::{Key, Keyed};
use anima_core::{doc::new_id, Shot};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Do {
    Use(Tool),

    Draw,
    Split,
    SplitAll,
    TrimStart,
    TrimEnd,
    Extend,
    EdgeBack,
    EdgeForward,
    Delete,
    RippleDelete,
    Left,
    Right,
    FarLeft,
    FarRight,
    Up,
    Down,
    Speed,
    Reverse,
    Freeze,
    Dissolve,
    ResetZoom,
    Louder,
    Quieter,
    Link,
    Detach,
    Enable,
    Whole,
    Here,
    Match,

    Play,
    Back,
    Halt,
    Forward,
    Loop,
    PrevFrame,
    NextFrame,
    Back5,
    Forward5,
    PrevCut,
    NextCut,
    Start,
    End,
    MarkIn,
    MarkOut,
    MarkClip,
    ClearMarks,
    GoToIn,
    GoToOut,
    Insert,
    Overwrite,
    Append,
    Lift,
    Extract,
    Marker,
    PrevMarker,
    NextMarker,
    NewShot,
    AddMissing,
    Title,
    /// Pastes, and what comes after moves along.
    PasteInsert,
    Import,
    Record,
    AddVideo,
    AddAudio,
    Version,
    Send,
    BreakUp,
    Together,
    AddNew,
    Note,
    Tell,
    /// Scenes are shown with their looks, or without.
    Looks,
    Snap,
    Linked,
    /// The mixer in the place of the timeline.
    Mixer,
    ZoomIn,
    ZoomOut,
    ZoomFit,
}

impl Do {
    pub fn repeats(self) -> bool {
        use Do::*;
        matches!(
            self,
            EdgeBack
                | EdgeForward
                | Left
                | Right
                | FarLeft
                | FarRight
                | Louder
                | Quieter
                | PrevFrame
                | NextFrame
                | Back5
                | Forward5
                | PrevCut
                | NextCut
                | ZoomIn
                | ZoomOut
        )
    }

    /// Playback goes on. Everything else needs the playhead to stand still.
    fn goes_on(self) -> bool {
        use Do::*;
        let film = matches!(self, Play | Back | Halt | Forward | Loop | MarkIn | MarkOut | Marker | Record);
        film || matches!(self, Mixer | Use(_) | Louder | Quieter | Snap | Linked | ZoomIn | ZoomOut | ZoomFit)
    }
}

/// Commands that are of use without seeing the tracks.
fn is_for_mixer(cmd: Cmd) -> bool {
    use Do::*;
    match cmd {
        Cmd::Film(
            Play | Back | Halt | Forward | Loop | PrevFrame | NextFrame | Back5 | Forward5 | PrevCut | NextCut | Start
            | End | MarkIn | MarkOut | ClearMarks | GoToIn | GoToOut | Marker | PrevMarker | NextMarker | Draw | Import
            | AddVideo | AddAudio | Version | Send | Note | Tell | Looks | AddNew | Mixer,
        ) => true,
        Cmd::Film(_) => false,
        _ => !matches!(cmd, Cmd::Copy | Cmd::Cut | Cmd::Paste | Cmd::SelectAll),
    }
}

/// The settings of the dialog for speed and length.
pub struct Speed {
    pub ids: Vec<u64>,
    pub percent: f64,
    pub backwards: bool,
    pub ripple: bool,
    /// Frames of the source that are used, for the length.
    pub span: f64,
}

/// Every value and key multiplied.
fn scaled(k: &Keyed<f32>, by: f32) -> Keyed<f32> {
    let v = |v: f32| (v * by).clamp(0.0, Track::MAX_VOLUME);
    let keys = k.keys().iter().map(|k| Key { value: v(k.value), ..k.clone() }).collect();
    Keyed::with_keys(v(k.value), keys)
}

impl App {
    /// The clip at the playhead: on the track that is worked on if there is
    /// one, or else the topmost.
    fn here(&self) -> Option<u64> {
        let (cut, f) = (self.cut(), self.film.frame);
        let on = |t: Option<&Track>| t?.at(f).map(|s| s.id);
        let above = || cut.video.iter().rev().find_map(|t| on(Some(t)));
        on(cut.video.get(self.film.targets[0]))
            .or_else(above)
            .or_else(|| on(cut.audio.get(self.film.targets[1])))
            .or_else(|| cut.audio.iter().find_map(|t| on(Some(t))))
    }

    /// The selected clips at the playhead, or else the one that is there.
    fn at_head(&self) -> Vec<u64> {
        let (cut, f) = (self.cut(), self.film.frame);
        let list: Vec<u64> =
            cut.picked(&self.film.selected).filter(|(_, s)| s.contains(f)).map(|(_, s)| s.id).collect();
        if list.is_empty() {
            self.here()
                .map_or(Vec::new(), |id| if self.prefs.film.linked { self.cut().linked(&[id]) } else { vec![id] })
        } else {
            list
        }
    }

    /// What commands about clips are for: the selected ones, or the one at the
    /// playhead.
    pub fn subjects(&self) -> Vec<u64> {
        if self.film.selected.is_empty() {
            self.here().map_or(Vec::new(), |id| self.cut().linked(&[id]))
        } else {
            self.film.selected.clone()
        }
    }

    /// One of them, if only one can be meant.
    pub fn subject(&self) -> Option<u64> {
        let cut = self.cut();
        let list = self.subjects();
        let picture = |id: &u64| cut.find(*id).is_some_and(|(at, _)| at.video);
        let at = |id: &u64| cut.strip(*id).is_some_and(|s| s.contains(self.film.frame));
        let best = |f: &dyn Fn(&u64) -> bool| list.iter().copied().find(|id| f(id));
        best(&|id| at(id) && picture(id)).or_else(|| best(&at)).or_else(|| best(&picture)).or(list.first().copied())
    }

    pub fn can_film(&self, d: Do) -> bool {
        let cut = self.cut();
        let some = || !self.subjects().is_empty();
        match d {
            Do::Delete | Do::RippleDelete if self.film.mixer.open => self.film.mixer.effect.is_some(),
            Do::Delete | Do::RippleDelete => {
                !self.film.selected.is_empty() || self.film.gap.is_some() || self.film.joint.is_some()
            }
            Do::Draw => {
                self.subject().and_then(|id| cut.strip(id)).is_some_and(|s| matches!(s.source, Source::Shot(_)))
            }
            Do::Split | Do::TrimStart | Do::TrimEnd | Do::Match | Do::Here => self.here().is_some(),
            Do::Speed | Do::Reverse | Do::Freeze | Do::Enable | Do::Louder | Do::Quieter => some(),
            Do::Left | Do::Right | Do::FarLeft | Do::FarRight | Do::Up | Do::Down => !self.film.selected.is_empty(),
            Do::EdgeBack | Do::EdgeForward => self.film.edge.is_some(),
            Do::Link => self.film.selected.len() > 1 || self.linked_selection(),
            Do::Detach => self.subject().and_then(|id| cut.strip(id)).is_some_and(|s| !s.silent && self.has_sound(s)),
            Do::Whole => {
                let trimmed = |s: &Arc<Strip>| s.can_be_whole() && !s.whole;
                cut.picked(&self.subjects()).any(|(_, s)| trimmed(s))
            }
            Do::ResetZoom => {
                let zoomed = |s: &Arc<Strip>| !anima_core::camera::untouched(&s.view);
                cut.picked(&self.subjects()).any(|(_, s)| zoomed(s))
            }
            Do::ClearMarks | Do::GoToIn | Do::GoToOut => match &self.film.source {
                Some(s) if self.film.on_source => s.marks.is_some(),
                _ => cut.marks.is_some(),
            },
            Do::Insert | Do::Overwrite | Do::Append => self.film.source.is_some() || !self.film.bin.picked.is_empty(),
            Do::PrevMarker | Do::NextMarker => !cut.markers.is_empty(),
            Do::AddMissing => !self.missing_shots().is_empty(),
            Do::Send | Do::Note => !cut.is_empty(),
            Do::BreakUp => self.scenes_among(|s| matches!(s, Source::Linked(l) if !l.extent().pieces.is_empty())),
            Do::Together => self.scenes_among(|s| matches!(s, Source::Part(_))),
            Do::AddNew => self.talks_seen().list.iter().any(|t| !t.new.is_empty()),
            Do::Tell => !self.project.scenes().is_empty(),
            Do::Looks => self.has_looks() || cut.looks != Looks::All,
            Do::PasteInsert => self.film.can_paste(),
            _ => true,
        }
    }

    fn scenes_among(&self, f: impl Fn(&Source) -> bool) -> bool {
        let cut = self.cut();
        let any = cut.picked(&self.subjects()).any(|(_, s)| f(&s.source));
        any
    }

    fn linked_selection(&self) -> bool {
        let cut = self.cut();
        let any = cut.picked(&self.film.selected).any(|(_, s)| s.link.is_some());
        any
    }

    /// Whether a picture clip can be heard.
    pub fn has_sound(&self, s: &Strip) -> bool {
        match &s.source {
            Source::Shot(id) => self.shot_of(*id).is_some_and(|s| !s.sounds.is_empty()),
            Source::Movie(m) => m.sound.is_some(),
            Source::Linked(_) | Source::Part(_) => self.scene_mix(&s.source).is_some_and(|m| !m.is_empty()),
            Source::Sound(_) => true,
            _ => false,
        }
    }

    pub fn is_on_film(&self, d: Do) -> bool {
        match d {
            Do::Use(t) => self.film.tool == t,
            Do::Play => self.film.play.is_some(),
            Do::Loop => self.prefs.film.looped,
            Do::Snap => self.prefs.film.snap,
            Do::Linked => self.prefs.film.linked,
            Do::Record => self.film.recording(),
            Do::Mixer => self.film.mixer.open,
            Do::Looks => self.cut().looks != Looks::None,
            _ => false,
        }
    }

    /// Shots that are nowhere in the film. Not those that a scene has now: the
    /// film shows them as they are there.
    pub fn missing_shots(&self) -> Vec<u64> {
        let cut = self.cut();
        let of = |s: &Arc<Strip>| if let Source::Shot(id) = s.source { Some(id) } else { None };
        let there: HashSet<u64> = cut.video.iter().flat_map(|t| &t.strips).filter_map(of).collect();
        let p = &self.project;
        p.shots.iter().filter(|s| !there.contains(&s.id) && !p.is_given(s)).map(|s| s.id).collect()
    }

    /// Commands that work in both modes but mean something else here. True if
    /// that was all there was to do.
    pub fn run_editing(&mut self, cmd: Cmd, ctx: &egui::Context) -> bool {
        // A drag would go on from the film as it was before the command. Only
        // looking closer or giving up does not get in its way.
        let looks = matches!(cmd, Cmd::Deselect | Cmd::Cancel | Cmd::Film(Do::ZoomIn | Do::ZoomOut | Do::ZoomFit));
        if !looks {
            self.end_drag();
        }
        if self.film.mixer.open {
            match cmd {
                Cmd::Film(Do::Delete | Do::RippleDelete) => {
                    self.delete_effect();
                    return true;
                }
                Cmd::Deselect | Cmd::Cancel if self.film.mixer.picked.is_some() => {
                    (self.film.mixer.picked, self.film.mixer.effect) = (None, None);
                    return true;
                }
                // One should see what is changed.
                _ if !is_for_mixer(cmd) => self.toggle_mixer(),
                // The second time, its name is asked for on the timeline.
                Cmd::Film(Do::Marker) if self.cut().markers.iter().any(|m| m.frame == self.film.frame) => {
                    self.toggle_mixer();
                }
                _ => {}
            }
        }
        match cmd {
            Cmd::Film(d) => self.run_film(d, ctx),
            Cmd::Copy | Cmd::Cut => {
                self.copy_strips(ctx);
                if cmd == Cmd::Cut {
                    let ids = self.film.selected.clone();
                    self.try_cut("Cut", 0, |_, c| _ = c.remove(&ids, false));
                }
            }
            Cmd::Paste => self.paste_strips(false),
            Cmd::SelectAll => {
                let cut = self.cut();
                let free = cut.strips().filter(|(at, _)| !cut.track(*at).locked);
                self.film.select(free.map(|(_, s)| s.id).collect());
            }
            Cmd::Deselect | Cmd::Cancel => {
                if self.drop_drag() {
                    return true;
                }
                self.stop();
                let f = &mut self.film;
                let nothing = f.selected.is_empty() && f.edge.is_none() && f.gap.is_none() && f.joint.is_none();
                f.select(Vec::new());
                if nothing && f.tool != Tool::Select {
                    f.tool = Tool::Select;
                } else if nothing && f.source.is_some() {
                    self.close_source();
                }
            }
            _ => return matches!(cmd.place(), Belongs::Draw | Belongs::Animate | Belongs::Paint),
        }
        true
    }

    fn copy_strips(&mut self, ctx: &egui::Context) {
        let cut = self.cut();
        self.film.clip = cut.picked(&self.film.selected).map(|(at, s)| (at, (**s).clone())).collect();
        if self.film.clip.is_empty() {
            self.toast("Select a clip to copy it");
        } else {
            // Without this the system never says that something is pasted.
            ctx.copy_text("Anima clips".into());
        }
    }

    fn paste_strips(&mut self, insert: bool) {
        let Some(first) = self.film.clip.iter().map(|(_, s)| s.start).min() else { return };
        let mut links: HashMap<u64, u64> = HashMap::new();
        let copy = |(at, s): &(Place, Strip)| {
            let link = s.link.map(|l| *links.entry(l).or_insert_with(new_id));
            (*at, Strip { id: new_id(), link, start: s.start - first + self.film.frame, ..s.clone() })
        };
        let list: Vec<_> = self.film.clip.iter().map(copy).filter(|(_, s)| self.still_there(&s.source)).collect();
        let Some(end) = list.iter().map(|(_, s)| s.end()).max() else {
            return self.toast("What was copied is not in the project any more");
        };
        if self.put_at("Paste", list, insert) {
            self.film.on_source = false;
            self.go_to(end);
        }
    }

    fn still_there(&self, s: &Source) -> bool {
        !matches!(s, Source::Shot(id) if self.project.shot_by_id(*id).is_none())
    }

    pub fn run_film(&mut self, d: Do, ctx: &egui::Context) {
        if !d.goes_on() {
            self.stop_film();
        }
        let frame = self.film.frame;
        let head = self.film_head();
        match d {
            Do::Use(t) => self.film.tool = t,
            Do::PasteInsert => self.paste_strips(true),

            Do::Draw => {
                if let Some(id) = self.subject() {
                    self.draw_on(id, None);
                }
            }
            Do::Split => {
                let ids = self.at_head();
                self.split(Some(ids), frame);
            }
            Do::SplitAll => self.split(None, frame),
            Do::TrimStart | Do::TrimEnd => {
                let Some(id) = self.at_head().first().copied() else { return };
                let cut = self.cut();
                let Some(s) = cut.strip(id) else { return };
                let (edge, by) = match d {
                    Do::TrimStart => (Edge::Start, frame as i64 - s.start as i64),
                    _ => (Edge::End, frame as i64 - s.end() as i64),
                };
                let start = s.start;
                if self.try_cut("Trim", 0, |p, c| _ = c.trim(p, id, edge, by, Trim::Ripple)) && d == Do::TrimStart {
                    self.go_to(start);
                }
            }
            Do::Extend => {
                let Some((id, edge)) = self.film.edge.or_else(|| self.nearest_edge()) else {
                    return self.toast("Click the edge of a clip first");
                };
                self.move_edge(id, edge, |at| frame as i64 - at as i64, Trim::Roll);
            }
            Do::EdgeBack | Do::EdgeForward => {
                let Some((id, edge)) = self.film.edge else { return };
                let by = if d == Do::EdgeForward { 1 } else { -1 };
                self.move_edge(id, edge, |_| by, self.trim_kind(false));
                // Look at what is there now.
                if let Some(s) = self.cut().strip(id) {
                    let at = if edge == Edge::Start { s.start } else { s.end() - 1 };
                    self.film.on_source = false;
                    self.go_to(at);
                }
            }
            Do::Delete | Do::RippleDelete => self.delete(d == Do::RippleDelete),
            Do::Left => self.nudge(-1, 0),
            Do::Right => self.nudge(1, 0),
            Do::FarLeft => self.nudge(-5, 0),
            Do::FarRight => self.nudge(5, 0),
            Do::Up => self.nudge(0, 1),
            Do::Down => self.nudge(0, -1),
            Do::Speed => {
                let (cut, ids) = (self.cut(), self.subjects());
                let Some(s) = ids.iter().find_map(|id| cut.strip(*id)) else { return };
                let used = s.used();
                let span = if s.speed == 0.0 { s.len as f64 } else { used.end - used.start };
                let percent = if s.speed == 0.0 { 100.0 } else { s.speed.abs() * 100.0 };
                let backwards = s.speed < 0.0;
                self.dialog = Some(Dialog::Speed(Speed { ids, percent, backwards, ripple: true, span }));
            }
            Do::Reverse => {
                let (cut, ids) = (self.cut(), self.subjects());
                let list: Vec<(u64, f64)> = cut.picked(&ids).map(|(_, s)| (s.id, s.speed)).collect();
                self.try_cut("Play backwards", 0, |_, c| {
                    for (id, speed) in list.into_iter().filter(|(_, s)| *s != 0.0) {
                        super::drag::only(c, &[id], |c| c.set_speed(&[id], -speed, false));
                    }
                });
            }
            Do::Freeze => {
                let cut = self.cut();
                // A sound cannot stand still.
                let picture = |id: &u64| cut.find(*id).is_some_and(|(at, _)| at.video);
                let Some(id) = self.at_head().into_iter().find(picture) else { return };
                if self.is_held(&[id]) {
                    return;
                }
                let mut made = None;
                self.try_cut("Freeze", 0, |_, c| made = c.freeze(id, frame));
                if let Some(id) = made {
                    self.film.select(vec![id]);
                    self.toast("The picture stands still from here to the end of the clip");
                }
            }
            Do::Dissolve => self.dissolve(),
            Do::ResetZoom => {
                let ids = self.subjects();
                self.edit_strips("Take the punch-in away", 0, &ids, |s| s.view = Default::default());
            }
            Do::Louder | Do::Quieter => {
                // A decibel up or down.
                let by = if d == Do::Louder { 1.122 } else { 1.0 / 1.122 };
                let ids: Vec<u64> = self.subjects();
                self.edit_strips("Volume", 0, &ids, |s| s.volume = scaled(&s.volume, by));
            }
            Do::Link => {
                let cut = self.cut();
                let mut ids = self.film.selected.clone();
                if self.is_held(&ids) {
                    return;
                }
                ids = cut.picked(&ids).filter(|(at, _)| !cut.track(*at).locked).map(|(_, s)| s.id).collect();
                if ids.len() == 1 && cut.strip(ids[0]).is_some_and(|s| s.link.is_none()) {
                    return self.toast("The other one is on a locked track");
                }
                let mut tied = false;
                self.try_cut("Link", 0, |_, c| tied = c.toggle_link(&ids));
                self.toast(if tied { "These clips move together now" } else { "These clips are on their own now" });
            }
            Do::Detach => {
                let Some(id) = self.subject() else { return };
                let mut made = None;
                self.try_cut("Detach sound", 0, |_, c| made = c.detach_sound(id));
                if let Some(sound) = made {
                    self.film.select(vec![id, sound]);
                    self.toast(crate::keys::in_words(
                        "The sound has a clip of its own. Press Alt on the way to trim only one of the two",
                    ));
                }
            }
            Do::Enable => {
                let ids = self.subjects();
                let cut = self.cut();
                let on = !cut.picked(&ids).any(|(at, s)| !cut.track(at).locked && s.on);
                self.edit_strips(if on { "Switch on" } else { "Switch off" }, 0, &ids, |s| s.on = on);
            }
            Do::Whole => {
                let ids = self.subjects();
                self.edit_strips("Follow the length", 0, &ids, |s| {
                    if s.can_be_whole() {
                        (s.whole, s.speed) = (true, 1.0);
                    }
                });
            }
            Do::Here => {
                if let Some(id) = self.here() {
                    self.select_strip(id, false);
                }
            }
            Do::Match => {
                let cut = self.cut();
                let Some(s) = self.at_head().first().and_then(|id| cut.strip(*id)) else { return };
                let n = s.source_frame(frame as i64 - s.start as i64).max(0) as u32;
                self.open_source(s.source.clone(), n);
            }

            Do::Play => match self.film.play.is_some() {
                true => self.stop(),
                false => self.play_film(1.0),
            },
            Do::Back | Do::Forward => {
                let to = if d == Do::Back { -1.0 } else { 1.0 };
                let now = self.film.play.as_ref().map_or(0.0, |p| p.speed);
                let speed = if now * to > 0.0 { (now * 2.0).clamp(-8.0, 8.0) } else { to };
                self.play_film(speed);
            }
            Do::Halt => self.stop(),
            Do::Loop => {
                self.prefs.film.looped = !self.prefs.film.looped;
                let text =
                    if self.prefs.film.looped { "Playback goes round and round" } else { "Playback stops at the end" };
                self.toast(text);
                // What plays has been told where to stop. Now it is different.
                let speed = self.film.play.as_ref().map(|p| p.speed);
                if let Some(speed) = speed.filter(|_| !self.film.recording()) {
                    self.play_film(speed);
                }
            }
            Do::PrevFrame => self.go_to(head.saturating_sub(1)),
            Do::NextFrame => self.go_to(head + 1),
            Do::Back5 => self.go_to(head.saturating_sub(5)),
            Do::Forward5 => self.go_to(head + 5),
            Do::PrevCut | Do::NextCut => {
                let edges = self.stops();
                let to = match d {
                    Do::PrevCut => edges.iter().rev().find(|e| **e < head).or(edges.first()),
                    _ => edges.iter().find(|e| **e > head),
                };
                if let Some(f) = to {
                    self.go_to(*f);
                }
            }
            Do::Start => self.go_to(0),
            Do::End => {
                let last = self.stops().last().copied().unwrap_or(0);
                self.go_to(last);
            }
            Do::MarkIn | Do::MarkOut => {
                let mark = |now: Option<(u32, u32)>, last: u32| match d {
                    Do::MarkIn => (head, now.map_or(last, |m| m.1).max(head)),
                    _ => (now.map_or(0, |m| m.0).min(head), head),
                };
                if let Some(s) = self.film.source.as_mut().filter(|_| self.film.on_source) {
                    s.marks = Some(mark(s.marks, s.cut.len().max(1) - 1));
                    return;
                }
                let label = if d == Do::MarkIn { "Mark in" } else { "Mark out" };
                self.try_cut(label, 0, |_, c| c.marks = Some(mark(c.marks, c.len().max(1) - 1)));
            }
            Do::MarkClip => {
                let (cut, ids) = (self.cut(), self.subjects());
                let list = || cut.picked(&ids).map(|(_, s)| s);
                let (Some(a), Some(b)) = (list().map(|s| s.start).min(), list().map(|s| s.end() - 1).max()) else {
                    return;
                };
                self.try_cut("Mark in and out", 0, |_, c| c.marks = Some((a, b)));
            }
            Do::ClearMarks => match &mut self.film.source {
                Some(s) if self.film.on_source => s.marks = None,
                _ => _ = self.try_cut("Clear marks", 0, |_, c| c.marks = None),
            },
            Do::GoToIn | Do::GoToOut => {
                let marks = match &self.film.source {
                    Some(s) if self.film.on_source => s.marks,
                    _ => self.cut().marks,
                };
                if let Some((a, b)) = marks {
                    self.go_to(if d == Do::GoToIn { a } else { b });
                }
            }
            Do::Insert | Do::Overwrite | Do::Append => self.put_picked(d),
            Do::Lift | Do::Extract => {
                let Some((a, b)) = self.cut().marks else {
                    return self.toast("Mark a part of the film first: in and out");
                };
                let ripple = d == Do::Extract;
                self.try_cut(if ripple { "Take out" } else { "Lift" }, 0, |_, c| {
                    c.remove_range(a..b + 1, ripple);
                    c.marks = None;
                });
                self.film.on_source = false;
                self.go_to(a);
            }
            Do::Marker => {
                self.film.on_source = false;
                let there = self.cut().markers.iter().find(|m| m.frame == frame).map(|m| m.name.clone());
                match there {
                    Some(name) => self.film.view.naming = Some((frame, name, true)),
                    None => self.edit_cut("Marker", 0, |_, c| {
                        c.markers.push(Marker { frame, name: String::new(), tag: 0 });
                        c.markers.sort_by_key(|m| m.frame);
                    }),
                }
            }
            Do::PrevMarker | Do::NextMarker => {
                let cut = self.cut();
                let mut all = cut.markers.iter().map(|m| m.frame);
                let to = match d {
                    Do::PrevMarker => all.rfind(|f| *f < frame),
                    _ => all.find(|f| *f > frame),
                };
                self.film.on_source = false;
                if let Some(f) = to {
                    self.go_to(f);
                }
            }

            Do::NewShot => self.new_shot_here(),
            Do::AddMissing => {
                let strips =
                    self.missing_shots().iter().map(|id| Strip::all_of(&self.project, &Source::Shot(*id))).collect();
                self.append(strips);
            }
            Do::Title => self.new_title(),
            Do::Import => self.pick_media(),
            Do::Record => self.toggle_recording(),
            Do::AddVideo | Do::AddAudio => {
                let video = d == Do::AddVideo;
                self.edit_cut("New track", 0, |_, c| c.add_track(video));
            }
            Do::Version => {
                self.edit("Duplicate edit", |p, _| {
                    p.film_mut();
                    let copy = p.cuts[p.cut].duplicate(p.free_cut_name());
                    p.cuts.push(Arc::new(copy));
                    p.cut = p.cuts.len() - 1;
                });
                let name = self.cut().name.clone();
                self.film.select(Vec::new());
                self.toast(format!("This is “{name}” now. The other one stays as it was"));
            }
            Do::Send => self.send_film(),
            Do::BreakUp => self.break_up(),
            Do::Together => self.put_together(),
            Do::AddNew => self.add_new_parts(None),
            Do::Note => self.write_note(),
            Do::Tell => self.tell_scenes(),
            Do::Looks => self.set_film_looks(match self.cut().looks {
                Looks::None => Looks::All,
                _ => Looks::None,
            }),
            Do::Snap => self.prefs.film.snap = !self.prefs.film.snap,
            Do::Linked => self.prefs.film.linked = !self.prefs.film.linked,
            Do::ZoomIn => self.film.view.zoom_by(1.4, self.film.frame),
            Do::ZoomOut => self.film.view.zoom_by(1.0 / 1.4, self.film.frame),
            Do::ZoomFit => self.film.view.fit = true,
            Do::Mixer => self.toggle_mixer(),
        }
        ctx.request_repaint();
    }

    /// Where Up and Down go: every cut and the marks.
    fn stops(&self) -> Vec<u32> {
        let mut edges = match &self.film.source {
            Some(s) if self.film.on_source => {
                let mut e = vec![0, s.cut.len().max(1) - 1];
                e.extend(s.marks.iter().flat_map(|m| [m.0, m.1]));
                e
            }
            _ => {
                let mut e = self.cut().edges();
                e.push(0);
                e
            }
        };
        edges.sort_unstable();
        edges.dedup();
        edges
    }

    /// How edges are trimmed with the tool in hand. `other` is the key that
    /// switches between leaving a gap and moving the rest along.
    pub fn trim_kind(&self, other: bool) -> Trim {
        match (self.film.tool, other) {
            (Tool::Roll, _) => Trim::Roll,
            (Tool::Ripple, false) | (Tool::Select, true) => Trim::Ripple,
            _ => Trim::Plain,
        }
    }

    fn move_edge(&mut self, id: u64, edge: Edge, by: impl Fn(u32) -> i64, trim: Trim) {
        self.try_cut("Trim", 0, |p, c| {
            let Some(s) = c.strip(id) else { return };
            let by = by(if edge == Edge::Start { s.start } else { s.end() });
            c.trim(p, id, edge, by, trim);
        });
    }

    /// The edge closest to the playhead on the track that is worked on.
    fn nearest_edge(&self) -> Option<(u64, Edge)> {
        let (cut, f) = (self.cut(), self.film.frame);
        let track = cut.video.get(self.film.targets[0])?;
        let all = track.strips.iter().flat_map(|s| [(s.id, Edge::Start, s.start), (s.id, Edge::End, s.end())]);
        all.min_by_key(|e| e.2.abs_diff(f)).map(|e| (e.0, e.1))
    }

    pub fn split(&mut self, ids: Option<Vec<u64>>, frame: u32) {
        let mut made = Vec::new();
        let done = self.try_cut("Cut", 0, |_, c| {
            made = match &ids {
                Some(ids) => super::drag::only(c, ids, |c| c.split_at(Some(ids), frame)),
                None => c.split_at(None, frame),
            }
        });
        if !done {
            return self.toast("Move the playhead into a clip to cut it");
        }
        // What was selected stays selected on both sides of the cut.
        let cut = self.cut();
        let before = |id: &u64| {
            let (at, i) = cut.find(*id)?;
            Some(cut.track(at).strips.get(i.checked_sub(1)?)?.id)
        };
        made.retain(|id| before(id).is_some_and(|id| self.film.selected.contains(&id)));
        self.film.selected.extend(made);
    }

    fn delete(&mut self, ripple: bool) {
        if let Some(id) = self.film.joint.take() {
            return self.edit_strip("Remove dissolve", 0, id, |s| s.dissolve = 0);
        }
        if let Some((at, frame)) = self.film.gap.take() {
            if !self.try_cut("Close gap", 0, |_, c| _ = c.remove_gap(at, frame)) {
                self.toast("Something on another track is in the way");
            }
            return;
        }
        let ids = std::mem::take(&mut self.film.selected);
        let start = self.cut().picked(&ids).map(|(_, s)| s.start).min();
        let label = if ids.len() == 1 { "Delete clip" } else { "Delete clips" };
        if !self.try_cut(label, 0, |_, c| _ = c.remove(&ids, ripple)) {
            self.toast("These clips are on a locked track");
        } else if let (true, Some(f)) = (ripple, start) {
            self.film.on_source = false;
            self.go_to(f);
        }
    }

    fn nudge(&mut self, by: i64, up: i32) {
        let ids = self.film.selected.clone();
        self.try_cut("Move", 0, |_, c| c.shift(&ids, by, (up, -up), false));
    }

    /// Dissolves at the cut that is meant, or takes them away again.
    fn dissolve(&mut self) {
        let (cut, len) = (self.cut(), short(self.project.fps));
        let joined = |t: &Track, i: usize| i > 0 && t.strips[i - 1].end() == t.strips[i].start;
        let picked = &self.film.selected;
        let mut into: Vec<u64> = Vec::new();
        if let Some((id, edge)) = self.film.edge {
            if let Some((at, i)) = cut.find(id) {
                let (t, i) = (cut.track(at), if edge == Edge::Start { i } else { i + 1 });
                into.extend(t.strips.get(i).filter(|_| joined(t, i)).map(|s| s.id));
            }
        } else if picked.len() > 1 {
            let ids: HashSet<u64> = picked.iter().copied().collect();
            for (_, t) in cut.tracks() {
                let both = |i: &usize| ids.contains(&t.strips[*i].id) && ids.contains(&t.strips[*i - 1].id);
                into.extend((1..t.strips.len()).filter(both).filter(|i| joined(t, *i)).map(|i| t.strips[i].id));
            }
        }
        if into.is_empty() {
            // The nearest one of the clip that is selected, or on the track.
            let track = picked.first().and_then(|id| cut.find(*id)).map_or(Place::video(self.film.targets[0]), |f| f.0);
            let t = cut.track(track);
            let near = (1..t.strips.len()).filter(|i| joined(t, *i));
            let near = near.min_by_key(|i| t.strips[*i].start.abs_diff(self.film.frame));
            into.extend(near.map(|i| t.strips[i].id));
        }
        if into.is_empty() {
            return self.toast("There is no cut between two clips here. Fades are at the upper corners of a clip");
        }
        let all = cut.picked(&into).all(|(_, s)| s.dissolve > 0);
        let label = if all { "Remove dissolve" } else { "Dissolve" };
        if self.is_held(&into) {
            return;
        }
        self.edit_strips(label, 0, &into, |s| s.dissolve = if all { 0 } else { len });
        self.film.joint = into.first().copied().filter(|_| !all && into.len() == 1);
    }

    fn put_picked(&mut self, how: Do) {
        let strips = self.picked_strips();
        if strips.is_empty() {
            return self.toast("Select something in the bin on the left first");
        }
        if how == Do::Append {
            return self.append(strips);
        }
        // Marks of the film say where it goes.
        let at = self.cut().marks.map_or(self.film.frame, |m| m.0);
        let insert = how == Do::Insert;
        if let Some(end) = self.put_strips(if insert { "Insert" } else { "Overwrite" }, strips, at, insert) {
            self.film.on_source = false;
            self.go_to(end);
        }
    }

    /// Puts clips after everything else on their track.
    pub fn append(&mut self, strips: Vec<Strip>) {
        let (cut, n) = (self.cut(), strips.len());
        // Pictures and sounds each go to the end of their own track.
        let end = |at: Place| if at.video { &cut.video } else { &cut.audio }.get(at.track).map_or(0, |t| t.end());
        let ends = [end(Place::audio(self.film.targets[1])), end(Place::video(self.film.targets[0]))];
        let Some(end) = self.put_after("Add to the film", strips, ends, false) else { return };
        self.film.on_source = false;
        self.go_to(end.saturating_sub(1));
        if n > 1 {
            self.toast(format!("Added {n} clips at the end"));
        }
    }

    /// The scene that something new at a frame of the film is for: that of the
    /// clip before it, or else of the one after it, or of what lies below. And
    /// the track where that is.
    fn home_at(&self, cut: &Cut, track: usize, at: u32) -> Option<(Arc<Linked>, usize)> {
        let p = &self.project;
        let of = |s: &Arc<Strip>| match &s.source {
            // One of our own may also belong to the film itself.
            Source::Shot(id) => Some(p.shot_by_id(*id).and_then(|s| p.home_of(s)).cloned()),
            s => s.scene().map(|l| Some(l.clone())),
        };
        let strips = &cut.video[track].strips;
        let before = strips.iter().rev().filter(|s| s.start < at).find_map(of);
        let found = before.or_else(|| strips.iter().filter(|s| s.start >= at).find_map(of)).map(|l| Some((l?, track)));
        let below = || cut.video.iter().enumerate().find_map(|(i, t)| Some((of(t.at(at)?)??, i)));
        found.unwrap_or_else(below)
    }

    /// An empty shot in the gap at the playhead, or after the clip there. Next
    /// to a scene it is one for that.
    pub fn new_shot_here(&mut self) {
        let (mut cut, frame) = ((*self.cut()).clone(), self.film.frame);
        let (track, frame) = match self.film.gap {
            Some((at, f)) if at.video => (at.track, f),
            _ => (self.film.targets[0], frame),
        };
        // In the middle of a scene it comes after the shot that is seen there.
        let whole = cut.video[track].at(frame).filter(|s| matches!(s.source, Source::Linked(_))).cloned();
        if let Some(s) = whole {
            let mut apart = cut.clone();
            apart.break_up(&[s.id], self.project.fps);
            if apart.video[track].at(frame).is_some_and(|o| o.end() < s.end()) {
                cut = apart;
            }
        }
        let t = &cut.video[track];
        let usual = self.project.second();
        let (start, len, insert) = match (t.at(frame), t.gap(frame)) {
            (Some(s), _) => (s.end(), usual, true),
            (None, Some(g)) if g.end != u32::MAX => (g.start, g.end - g.start, false),
            (None, g) => (g.map_or(frame, |g| g.start), usual, false),
        };
        if t.locked {
            let text = format!("Track {} is locked", t.name);
            return self.toast(text);
        }
        // In the list of shots it follows the one before it.
        let before = t.strips.iter().rev().filter(|s| s.start < start).find_map(|s| match s.source {
            Source::Shot(id) => self.project.shots.iter().position(|s| s.id == id),
            _ => None,
        });
        let at = before.map_or(self.project.shots.len(), |i| i + 1);
        let home = self.home_at(&cut, track, start);
        let name = home.as_ref().and_then(|(l, i)| self.project.name_for(l, &cut.video[*i], start));
        let mut shot = Shot::empty(name.unwrap_or_else(|| self.project.shot_name_at(at)), len);
        shot.home = home.as_ref().map(|h| h.0.id);
        let strip = Strip::of_shot(&shot, start);
        let (id, name) = (strip.id, shot.name.clone());
        self.edit("New shot", |p, c| {
            p.film_mut();
            p.shots.insert(at, Arc::new(shot));
            if at <= c.shot {
                c.shot += 1;
            }
            cut.place(vec![(Place::video(track), strip)], insert);
            let i = p.cut;
            p.cuts[i] = Arc::new(cut);
        });
        self.film.select(vec![id]);
        self.film.on_source = false;
        self.go_to(start);
        self.toast(match home {
            Some((l, _)) => format!("“{name}” is a new shot for “{}”. Double-click it to draw, then send it", l.name),
            None => format!("“{name}” is {len} frames long and empty. Double-click it to draw"),
        });
    }

    /// Says for which scene shots were drawn, or that they belong to the film.
    pub fn set_home(&mut self, shots: &[u64], home: Option<&Linked>) {
        self.edit("Belongs to", |p, _| {
            for i in 0..p.shots.len() {
                if shots.contains(&p.shots[i].id) {
                    p.shot_mut(i).home = home.map(|l| l.id);
                }
            }
        });
    }

    fn new_title(&mut self) {
        let title = Title { text: "Title".into(), shadow: true, ..Default::default() };
        self.add_title(title);
    }

    /// Puts a title at the playhead, above what is there.
    pub fn add_title(&mut self, title: Title) {
        let (font, style) = anima_core::film::fonts::first_choice();
        let title = Title { font, style, ..title };
        let cut = self.cut();
        let start = self.film.frame;
        let len = still_len(self.project.fps);
        let strip = Strip::new(Source::Title(Arc::new(title)), start, len);
        let track = cut.free_video(&(start..start + len));
        self.film.inspector.type_title = self.put_at("New title", vec![(Place::video(track), strip)], false);
        self.film.on_source = false;
    }
}

//! Editing a [`Cut`]. Strips on locked tracks never change.
//!
//! What moves along when something gets longer or shorter ("ripple") is every
//! strip that starts later, on all tracks. If that would push a track into
//! itself, because a piece of music runs on underneath, that track stays.

use super::{Cut, Place, Source, Strip, Track};
use crate::doc::{new_id, Project, MAX_FRAME};
use crate::keyed::{Between, Keyed};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::Arc;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Edge {
    Start,
    End,
}

/// What happens around a strip that is trimmed.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Trim {
    /// Leaves a gap, or fills one.
    #[default]
    Plain,
    /// Everything after it moves along.
    Ripple,
    /// Moves the cut between two strips.
    Roll,
}

/// New link numbers for the second halves of strips that were cut together.
#[derive(Default)]
pub(super) struct Relink(HashMap<u64, u64>);

impl Relink {
    fn of(&mut self, link: Option<u64>) -> Option<u64> {
        Some(*self.0.entry(link?).or_insert_with(new_id))
    }
}

/// A move from the first frame to the last one stays that when the strip is
/// trimmed.
fn stretch_push<T: Between>(k: &mut Keyed<T>, shift: i64, old: u32, new: u32) {
    let ends = |len: u32| [0, len as i32 - 1];
    let push = old > 1 && new > 1 && k.keys().iter().map(|k| k.frame).eq(ends(old));
    k.shift(-shift as i32);
    if push {
        let (from, to) = (ends(old).map(|f| f - shift as i32), ends(new));
        // In the order that keeps them apart.
        let order = if to[1] > from[0] { [1, 0] } else { [0, 1] };
        order.into_iter().for_each(|i| k.move_key(from[i], to[i]));
    }
}

impl Strip {
    /// Moves the start by some frames. The picture stays where it is in time.
    pub(super) fn move_start(&mut self, by: i64) {
        let old = self.len;
        self.start = (self.start as i64 + by).max(0) as u32;
        self.len = (self.len as i64 - by).max(1) as u32;
        self.from += by as f64 * self.speed;
        self.whole = false;
        stretch_push(&mut self.view, by, old, self.len);
        self.opacity.shift(-by as i32);
        self.volume.shift(-by as i32);
    }

    pub(super) fn move_end(&mut self, by: i64) {
        let old = self.len;
        self.len = (self.len as i64 + by).clamp(1, MAX_FRAME as i64) as u32;
        self.whole = false;
        stretch_push(&mut self.view, 0, old, self.len);
    }

    /// Cuts it in two at `n` frames from its start and returns the rest.
    pub(super) fn split(&mut self, n: u32, links: &mut Relink) -> Strip {
        let mut rest = Strip { id: new_id(), link: links.of(self.link), dissolve: 0, whole: false, ..self.clone() };
        rest.start += n;
        rest.len -= n;
        rest.from = self.position(n as f64);
        rest.shift_keys(-(n as i32));
        rest.fade[0] = 0;
        self.len = n;
        self.whole = false;
        self.fade[1] = 0;
        rest
    }

    /// How far an edge may move because of what there is of the source.
    pub(super) fn room(&self, p: &Project, edge: Edge) -> Range<i64> {
        let mut r = match edge {
            Edge::Start => -(MAX_FRAME as i64)..self.len as i64 - 1,
            Edge::End => 1 - self.len as i64..MAX_FRAME as i64 - self.end().min(MAX_FRAME) as i64,
        };
        let Some(have) = self.available(p).filter(|_| self.speed != 0.0) else { return r };
        // Positions in time where the source begins and ends.
        let at = |v: f64| (v - self.from) / self.speed;
        let (first, last) =
            if self.speed > 0.0 { (at(have.start), at(have.end)) } else { (at(have.end), at(have.start)) };
        match edge {
            Edge::Start => r.start = (first - 1e-3).ceil().min(0.0) as i64,
            Edge::End if !self.holds() => {
                r.end = r.end.min((last - self.len as f64 + 0.999).floor().max(0.0) as i64);
            }
            Edge::End => {}
        }
        r
    }

    /// Changes how fast it runs, and with it how long it is.
    pub(super) fn pace(&mut self, len: u32) {
        let k = self.len as f64 / len as f64;
        let scale = |f: i32| (f as f64 / k).round() as i32;
        fn keys<T: Between>(v: &mut Keyed<T>, scale: impl Fn(i32) -> i32) {
            let moved = v.keys().iter().map(|k| crate::keyed::Key { frame: scale(k.frame), ..k.clone() }).collect();
            *v = Keyed::with_keys(v.value.clone(), moved);
        }
        keys(&mut self.view, scale);
        keys(&mut self.opacity, scale);
        keys(&mut self.volume, scale);
        self.speed *= k;
        self.len = len;
        self.whole = false;
    }

    /// Runs it as `to` says, within the frames there is room for. What does not
    /// fit is cut off, but something is left of it.
    fn run(&mut self, to: Run, room: Range<i64>) {
        let start = (to.start.round() as i64).min(room.end - 1);
        let end = (to.end.round() as i64).max(start.max(room.start) + 1);
        self.pace((end - start).min(MAX_FRAME as i64 * 2) as u32);
        self.speed = to.speed;
        self.from = to.from + (start as f64 - to.start) * to.speed;
        if start < room.start {
            self.move_start(room.start - start);
        }
        self.start = start.max(room.start) as u32;
        let over = self.end() as i64 - room.end;
        if over > 0 {
            self.move_end(-over);
        }
    }
}

/// How a strip runs after its speed was changed. It may begin and end between
/// two frames; its picture and its sound still have to agree then.
struct Run {
    start: f64,
    end: f64,
    /// Position in the source at the start.
    from: f64,
    speed: f64,
}

impl Track {
    /// Takes away everything that lies in a stretch of time.
    pub(super) fn clear(&mut self, r: &Range<u32>, links: &mut Relink) {
        let mut out = Vec::with_capacity(self.strips.len() + 1);
        for mut s in std::mem::take(&mut self.strips) {
            if s.end() <= r.start || s.start >= r.end {
                out.push(s);
                continue;
            }
            let (before, after) = (s.start < r.start, s.end() > r.end);
            let strip = Arc::make_mut(&mut s);
            if before && after {
                let mut rest = strip.split(r.start - strip.start, links);
                rest.move_start(r.end as i64 - rest.start as i64);
                out.push(s);
                out.push(Arc::new(rest));
            } else if before {
                strip.move_end(r.start as i64 - strip.end() as i64);
                out.push(s);
            } else if after {
                strip.move_start(r.end as i64 - strip.start as i64);
                strip.dissolve = 0;
                out.push(s);
            }
        }
        self.strips = out;
    }

    /// Puts a strip on the track, over whatever is there.
    pub(super) fn put(&mut self, strip: Strip, links: &mut Relink) {
        self.clear(&strip.range(), links);
        let i = self.strips.partition_point(|s| s.start < strip.start);
        self.strips.insert(i, Arc::new(strip));
    }

    /// Puts many strips on the track at once.
    pub(super) fn put_all(&mut self, mut list: Vec<Strip>, links: &mut Relink) {
        list.sort_by_key(|s| s.start);
        if list.windows(2).any(|w| w[0].end() > w[1].start) {
            return list.into_iter().for_each(|s| self.put(s, links));
        }
        let mut out = Vec::with_capacity(self.strips.len() + list.len());
        for s in std::mem::take(&mut self.strips) {
            // Those that it lies under, if there are any.
            let from = list.partition_point(|n| n.end() <= s.start);
            let to = from + list[from..].partition_point(|n| n.start < s.end());
            if from == to {
                out.push(s);
                continue;
            }
            let mut one = Track { strips: vec![s], ..Track::new("") };
            list[from..to].iter().for_each(|n| one.clear(&n.range(), links));
            out.append(&mut one.strips);
        }
        out.extend(list.into_iter().map(Arc::new));
        out.sort_by_key(|s| s.start);
        self.strips = out;
    }

    /// Moves everything that starts at `from` or later.
    fn shift(&mut self, from: u32, by: i64) {
        for s in self.strips.iter_mut().filter(|s| s.start >= from) {
            Arc::make_mut(s).start = (s.start as i64 + by).clamp(0, MAX_FRAME as i64) as u32;
        }
    }

    fn neighbours(&self, i: usize) -> (Option<&Arc<Strip>>, Option<&Arc<Strip>>) {
        (i.checked_sub(1).map(|i| &self.strips[i]), self.strips.get(i + 1))
    }
}

impl Cut {
    fn open_tracks(&mut self) -> impl Iterator<Item = &mut Track> {
        self.tracks_mut().filter(|t| !t.locked)
    }

    /// Whether this strip can be changed.
    pub fn is_free(&self, id: u64) -> bool {
        self.find(id).is_some_and(|(at, _)| !self.track(at).locked)
    }

    /// Where on every open track begins what moves along with everything from
    /// `at` on: a sound that comes before its picture, or the other way round,
    /// goes with it, but not what `stays`.
    fn moving(&self, at: u32, stays: &[u64]) -> Vec<(Place, u32)> {
        let open = || self.tracks().filter(|(_, t)| !t.locked);
        let late = |t: &Track| t.strips.partition_point(|s| s.start < at);
        let early = |(place, t): (Place, &Track)| {
            let first = late(t).checked_sub(1).map(|i| &t.strips[i]).filter(|s| s.end() > at && s.link.is_some());
            let goes = |s: &&Arc<Strip>| {
                let of = |o: &Arc<Strip>| o.link == s.link && o.source == s.source;
                let near = |t: &Track| t.strips[late(t)..].iter().take_while(|o| o.start < s.end()).any(of);
                open().any(|(p, t)| p != place && near(t))
            };
            (place, first.filter(|s| !stays.contains(&s.id)).filter(goes).map_or(at, |s| s.start))
        };
        open().map(early).collect()
    }

    /// Makes room of `len` frames at `at`, after what `stays`.
    fn open_gap(&mut self, at: u32, len: u32, stays: &[u64]) {
        for (place, from) in self.moving(at, stays) {
            self.track_mut(place).shift(from, len as i64);
        }
        self.markers.iter_mut().filter(|m| m.frame >= at).for_each(|m| m.frame += len);
    }

    /// Moves everything after a stretch of time up to its start. Where
    /// something runs on into it, the track stays, unless that would part
    /// sounds from their pictures: then what runs on ends sooner. Returns what
    /// was closed, which is less if there is no room.
    fn close_gap(&mut self, r: &Range<u32>) -> Range<u32> {
        let mut len = r.end - r.start;
        let (mut free, mut stuck) = (Vec::new(), Vec::new());
        for (place, from) in self.moving(r.end, &[]) {
            let t = self.track(place);
            let i = t.strips.partition_point(|s| s.start < from);
            let Some(next) = t.strips.get(i).map(|s| s.start) else { continue };
            let end = i.checked_sub(1).map_or(0, |i| t.strips[i].end());
            if end + len <= next { &mut free } else { &mut stuck }.push((place, i));
        }
        let links = |list: &[(Place, usize)]| -> HashSet<u64> {
            list.iter().flat_map(|(at, i)| self.track(*at).strips[*i..].iter().filter_map(|s| s.link)).collect()
        };
        if !stuck.is_empty() {
            let with = links(&free);
            stuck.retain(|t| links(&[*t]).iter().any(|l| with.contains(l)));
            for (at, i) in &stuck {
                let t = self.track(*at);
                // Something is left of every strip.
                let least = i.checked_sub(1).map_or(0, |i| t.strips[i].start + 1);
                len = len.min(t.strips[*i].start - least);
            }
        }
        let r = r.end - len..r.end;
        if len == 0 {
            return r;
        }
        for (at, i) in free.into_iter().chain(stuck) {
            let strips = &mut self.track_mut(at).strips;
            let to = strips[i].start - len;
            if let Some(s) = i.checked_sub(1).map(|i| &mut strips[i]).filter(|s| s.end() > to) {
                let by = to as i64 - s.end() as i64;
                Arc::make_mut(s).move_end(by);
            }
            strips[i..].iter_mut().for_each(|s| Arc::make_mut(s).start -= len);
        }
        // There is one for a frame at most. What is said about the frame that comes
        // up to here counts more than what was said about those that are gone.
        if self.markers.iter().any(|m| m.frame == r.end) {
            self.markers.retain(|m| m.frame < r.start || m.frame >= r.end);
        }
        for m in &mut self.markers {
            m.frame = if m.frame >= r.end { m.frame - len } else { m.frame.min(r.start) };
        }
        self.markers.dedup_by_key(|m| m.frame);
        r
    }

    /// Closes the gap at a frame of a track. False if there is none.
    pub fn remove_gap(&mut self, at: Place, frame: u32) -> bool {
        let t = self.track(at);
        let Some(gap) = t.gap(frame).filter(|g| !t.locked && g.end != u32::MAX) else { return false };
        !self.close_gap(&gap).is_empty()
    }

    /// Cuts strips in two, together with those linked to them. `None` cuts
    /// through all tracks. Returns the second halves.
    pub fn split_at(&mut self, ids: Option<&[u64]>, frame: u32) -> Vec<u64> {
        let ids = ids.map(|i| self.linked(i));
        let mut links = Relink::default();
        let mut made = Vec::new();
        for t in self.open_tracks() {
            let Some(i) = t.strips.iter().position(|s| s.start < frame && s.end() > frame) else { continue };
            if ids.as_ref().is_some_and(|ids| !ids.contains(&t.strips[i].id)) {
                continue;
            }
            let s = Arc::make_mut(&mut t.strips[i]);
            let rest = s.split(frame - s.start, &mut links);
            made.push(rest.id);
            t.strips.insert(i + 1, Arc::new(rest));
        }
        made
    }

    /// Takes strips out and returns them with their tracks.
    pub(super) fn take(&mut self, ids: &[u64]) -> Vec<(Place, Strip)> {
        let places: Vec<Place> = self.tracks().filter(|(_, t)| !t.locked).map(|(p, _)| p).collect();
        let ids: HashSet<u64> = ids.iter().copied().collect();
        let mut out = Vec::new();
        for at in places {
            self.track_mut(at).strips.retain(|s| {
                let go = ids.contains(&s.id);
                if go {
                    out.push((at, (**s).clone()));
                }
                !go
            });
        }
        out
    }

    /// Removes strips. With `ripple` what comes after them closes up.
    pub fn remove(&mut self, ids: &[u64], ripple: bool) -> bool {
        let dissolves = self.dissolves_of(ids);
        let gone = self.take(ids);
        if ripple {
            self.close_after(&gone);
        }
        self.end_dissolves(dissolves);
        !gone.is_empty()
    }

    /// Strips that dissolve from another one, if either of the two is one of
    /// `ids`, and which one that is.
    fn dissolves_of(&self, ids: &[u64]) -> Vec<(u64, Option<u64>)> {
        let ids: HashSet<u64> = ids.iter().copied().collect();
        let of = |(i, s): (usize, &Arc<Strip>), t: &Track| {
            let before = i.checked_sub(1).map(|i| &t.strips[i]).filter(|b| b.end() == s.start).map(|b| b.id);
            let either = ids.contains(&s.id) || before.is_some_and(|b| ids.contains(&b));
            (s.dissolve > 0 && either).then_some((s.id, before))
        };
        self.tracks().flat_map(|(_, t)| t.strips.iter().enumerate().filter_map(move |s| of(s, t))).collect()
    }

    /// A dissolve is one between two strips. It ends when another one gets there
    /// that has nothing to do with it.
    fn end_dissolves(&mut self, list: Vec<(u64, Option<u64>)>) {
        for (id, before) in list {
            let Some((at, i)) = self.find(id) else { continue };
            let strips = &mut self.track_mut(at).strips;
            let next = i.checked_sub(1).map(|i| &strips[i]).filter(|b| b.end() == strips[i].start).map(|b| b.id);
            if next.is_some() && next != before {
                Arc::make_mut(&mut strips[i]).dissolve = 0;
            }
        }
    }

    /// Closes the time that strips took up which are not there any more.
    /// Returns what was closed, from the last to the first.
    fn close_after(&mut self, gone: &[(Place, Strip)]) -> Vec<Range<u32>> {
        let mut spans: Vec<Range<u32>> = gone.iter().map(|(_, s)| s.range()).collect();
        spans.sort_by_key(|r| r.start);
        spans.dedup_by(|b, a| {
            let joins = b.start < a.end;
            if joins {
                a.end = a.end.max(b.end);
            }
            joins
        });
        let mut closed = Vec::new();
        for mut r in spans.into_iter().rev() {
            // Only as far as nothing is left on the tracks they were on.
            let all = r.clone();
            for (at, _) in gone.iter().filter(|(_, s)| s.start < all.end && s.end() > all.start) {
                for s in &self.track(*at).strips {
                    if s.end() <= r.start || s.start >= r.end {
                        continue;
                    }
                    if s.start <= r.start {
                        r.start = s.end().min(r.end);
                    } else {
                        r.end = s.start;
                    }
                }
            }
            closed.push(self.close_gap(&r));
        }
        closed
    }

    /// Removes a stretch of time from all tracks, and closes it with `ripple`.
    pub fn remove_range(&mut self, r: Range<u32>, ripple: bool) {
        let mut links = Relink::default();
        self.open_tracks().for_each(|t| t.clear(&r, &mut links));
        if ripple {
            self.close_gap(&r);
        }
    }

    /// Puts strips on tracks: over what is there, or with `insert` between
    /// it. Tracks that do not exist yet are added.
    pub fn place(&mut self, strips: Vec<(Place, Strip)>, insert: bool) {
        for (at, _) in &strips {
            while at.track >= if at.video { self.video.len() } else { self.audio.len() } {
                self.add_track(at.video);
            }
        }
        let strips: Vec<_> = strips.into_iter().filter(|(at, _)| !self.track(*at).locked).collect();
        let Some(start) = strips.iter().map(|(_, s)| s.start).min() else { return };
        if insert {
            let end = strips.iter().map(|(_, s)| s.end()).max().unwrap_or(start);
            let cuts = |(at, _): &(Place, Strip)| self.track(*at).at(start).filter(|s| s.start < start).map(|s| s.id);
            let through: Vec<u64> = strips.iter().filter_map(cuts).collect();
            self.split_at(Some(&through), start);
            self.open_gap(start, end - start, &[]);
        }
        let mut links = Relink::default();
        let mut tracks: Vec<(Place, Vec<Strip>)> = Vec::new();
        for (at, s) in strips {
            match tracks.iter_mut().find(|t| t.0 == at) {
                Some(t) => t.1.push(s),
                None => tracks.push((at, vec![s])),
            }
        }
        for (at, list) in tracks {
            self.track_mut(at).put_all(list, &mut links);
        }
    }

    /// Moves strips in time and to other tracks. With `insert` they leave no
    /// gap, and what is where they go makes room.
    pub fn shift(&mut self, ids: &[u64], by: i64, tracks: (i32, i32), insert: bool) {
        let dissolves = self.dissolves_of(ids);
        let mut list = self.take(ids);
        let Some(first) = list.iter().map(|(_, s)| s.start).min() else { return };
        let last = list.iter().map(|(_, s)| s.end()).max().unwrap_or(first);
        let by = by.clamp(-(first as i64), (MAX_FRAME - last.min(MAX_FRAME)) as i64);
        let mut to = first as i64 + by;
        if insert {
            for r in self.close_after(&list) {
                // Where it goes has moved as well.
                to -= (to - r.start as i64).clamp(0, (r.end - r.start) as i64);
            }
        }
        self.change_tracks(&mut list, tracks);
        let by = to - first as i64;
        list.iter_mut().for_each(|(_, s)| s.start = (s.start as i64 + by) as u32);
        self.place(list, insert);
        self.end_dissolves(dissolves);
    }

    /// Puts copies of strips where [`Cut::shift`] would move them, from the place
    /// that they have now.
    pub fn put_copies(&mut self, mut list: Vec<(Place, Strip)>, by: i64, tracks: (i32, i32), insert: bool) {
        let Some(first) = list.iter().map(|(_, s)| s.start).min() else { return };
        let last = list.iter().map(|(_, s)| s.end()).max().unwrap_or(first);
        let by = by.clamp(-(first as i64), (MAX_FRAME - last.min(MAX_FRAME)) as i64);
        self.change_tracks(&mut list, tracks);
        list.iter_mut().for_each(|(_, s)| s.start = (s.start as i64 + by) as u32);
        self.place(list, insert);
    }

    /// Takes strips so many tracks further, together or not at all.
    fn change_tracks(&self, list: &mut [(Place, Strip)], tracks: (i32, i32)) {
        for (video, step) in [(true, tracks.0), (false, tracks.1)] {
            let on = || list.iter().filter(|(p, _)| p.video == video).map(|(p, _)| p.track as i32);
            let have = if video { self.video.len() } else { self.audio.len() } as i32;
            let (Some(low), Some(high)) = (on().min(), on().max()) else { continue };
            let step = step.clamp(-low, (have - high).max(0));
            // Nothing goes to a locked track.
            let tracks = if video { &self.video } else { &self.audio };
            let shut = |t: i32| tracks.get((t + step) as usize).is_some_and(|t| t.locked);
            let step = if on().any(shut) { 0 } else { step };
            list.iter_mut()
                .filter(|(p, _)| p.video == video)
                .for_each(|(p, _)| p.track = (p.track as i32 + step) as usize);
        }
    }

    /// Strips to trim together with this one: those linked to it that begin or
    /// end at the same frame.
    fn with_edge(&self, id: u64, edge: Edge) -> Vec<(Place, usize)> {
        let Some(s) = self.strip(id) else { return Vec::new() };
        let of = |s: &Strip| if edge == Edge::Start { s.start } else { s.end() };
        let same = |i: &u64| self.is_free(*i) && self.strip(*i).is_some_and(|o| of(o) == of(s));
        self.linked(&[id]).into_iter().filter(same).filter_map(|i| self.find(i)).collect()
    }

    /// Moves the start or the end of a strip by some frames, as far as that is
    /// possible. Returns how far it was.
    pub fn trim(&mut self, p: &Project, id: u64, edge: Edge, by: i64, trim: Trim) -> i64 {
        if !self.is_free(id) {
            return 0;
        }
        let list = self.with_edge(id, edge);
        let mut room = -(MAX_FRAME as i64)..MAX_FRAME as i64;
        let limit = |a: &mut Range<i64>, b: Range<i64>| *a = a.start.max(b.start)..a.end.min(b.end);
        // The neighbours whose edge moves too.
        let mut others = Vec::new();
        for (at, i) in &list {
            let t = self.track(*at);
            let s = &t.strips[*i];
            limit(&mut room, s.room(p, edge));
            let (before, after) = t.neighbours(*i);
            match edge {
                Edge::Start if trim != Trim::Ripple => match before {
                    Some(b) if trim == Trim::Roll && b.end() == s.start => {
                        limit(&mut room, b.room(p, Edge::End));
                        others.push((*at, i - 1));
                    }
                    b => room.start = room.start.max(b.map_or(0, |b| b.end()) as i64 - s.start as i64),
                },
                Edge::End if trim != Trim::Ripple => match after {
                    Some(a) if trim == Trim::Roll && a.start == s.end() => {
                        limit(&mut room, a.room(p, Edge::Start));
                        others.push((*at, i + 1));
                    }
                    Some(a) => room.end = room.end.min(a.start as i64 - s.end() as i64),
                    None => {}
                },
                _ => {}
            }
        }
        let by = by.clamp(room.start.min(0), room.end.max(0));
        if by == 0 {
            return 0;
        }
        // Of those that begin together one may end first, such as a picture
        // whose sound runs on.
        let end = list.iter().map(|(at, i)| self.track(*at).strips[*i].end()).min().unwrap_or(0);
        let longer = if edge == Edge::End { by } else { -by };
        if trim == Trim::Ripple && longer > 0 {
            let ids: Vec<u64> = list.iter().map(|(at, i)| self.track(*at).strips[*i].id).collect();
            self.open_gap(end, longer as u32, &ids);
        }
        for (at, i) in list {
            let s = Arc::make_mut(&mut self.track_mut(at).strips[i]);
            match edge {
                Edge::End => s.move_end(by),
                Edge::Start => {
                    let start = s.start;
                    s.move_start(by);
                    if trim == Trim::Ripple {
                        s.start = start;
                    }
                }
            }
        }
        for (at, i) in others {
            let s = Arc::make_mut(&mut self.track_mut(at).strips[i]);
            match edge {
                Edge::End => s.move_start(by),
                Edge::Start => s.move_end(by),
            }
        }
        if trim == Trim::Ripple && longer < 0 {
            self.close_gap(&((end as i64 + longer) as u32..end));
        }
        by
    }

    /// Shows another part of the source in the same place. `by` is how far the
    /// contents move to the right.
    pub fn slip(&mut self, p: &Project, ids: &[u64], by: i64) -> i64 {
        let ids = self.linked(ids);
        let mut room = -(MAX_FRAME as f64)..MAX_FRAME as f64;
        let free = self.picked(&ids).filter(|(at, _)| !self.track(*at).locked).map(|(_, s)| s);
        for s in free.filter(|s| s.speed != 0.0) {
            let Some(have) = s.available(p) else { continue };
            let used = s.used();
            // Positions may go from the start of the source to its end.
            let (down, up) = (used.start - have.start, (have.end - used.end).max(0.0));
            let (left, right) = if s.speed > 0.0 { (up, down) } else { (down, up) };
            let k = s.speed.abs();
            room = room.start.max(-left / k)..room.end.min(right.max(0.0) / k);
        }
        let by = by.clamp((room.start - 1e-3).ceil().min(0.0) as i64, (room.end + 1e-3).floor().max(0.0) as i64);
        if by != 0 {
            self.change_all(&ids, |s| {
                s.from -= by as f64 * s.speed;
                s.whole = false;
            });
        }
        by
    }

    /// Moves strips between their neighbours, which make room for them.
    pub fn slide(&mut self, p: &Project, ids: &[u64], by: i64) -> i64 {
        let list: Vec<(Place, usize)> = {
            let ids = self.linked(ids);
            ids.into_iter().filter(|i| self.is_free(*i)).filter_map(|i| self.find(i)).collect()
        };
        let mut room = -(MAX_FRAME as i64)..MAX_FRAME as i64;
        // Next to each other they move as one.
        let all: HashSet<(Place, usize)> = list.iter().copied().collect();
        let goes = |at: Place, i: usize| all.contains(&(at, i));
        for (at, i) in &list {
            let t = self.track(*at);
            let s = &t.strips[*i];
            let (before, after) = t.neighbours(*i);
            let left = match before {
                Some(b) if b.end() == s.start && goes(*at, i - 1) => i64::MIN..i64::MAX,
                Some(b) if b.end() == s.start => b.room(p, Edge::End),
                b => b.map_or(0, |b| b.end()) as i64 - s.start as i64..i64::MAX,
            };
            let right = match after {
                Some(a) if a.start == s.end() && goes(*at, i + 1) => i64::MIN..i64::MAX,
                Some(a) if a.start == s.end() => a.room(p, Edge::Start),
                a => i64::MIN..a.map_or(MAX_FRAME, |a| a.start) as i64 - s.end() as i64,
            };
            room = room.start.max(left.start).max(right.start)..room.end.min(left.end).min(right.end);
        }
        let by = by.clamp(room.start.min(0), room.end.max(0));
        // The neighbours go by where everything was.
        let was: Vec<Range<u32>> = list.iter().map(|(at, i)| self.track(*at).strips[*i].range()).collect();
        for (&(at, i), was) in list.iter().zip(&was).filter(|_| by != 0) {
            let strips = &mut self.track_mut(at).strips;
            if let Some(b) = i.checked_sub(1).filter(|b| !goes(at, *b) && strips[*b].end() == was.start) {
                Arc::make_mut(&mut strips[b]).move_end(by);
            }
            if let Some(a) = strips.get_mut(i + 1).filter(|a| !goes(at, i + 1) && a.start == was.end) {
                Arc::make_mut(a).move_start(by);
            }
            Arc::make_mut(&mut strips[i]).start = (was.start as i64 + by) as u32;
        }
        by
    }

    /// A strip and those linked to it that are on other tracks at the same time:
    /// a picture and its sound. They always run at the same speed.
    fn in_time_with(&self, id: u64) -> Vec<(Place, usize)> {
        let Some((at, i)) = self.find(id) else { return Vec::new() };
        let s = &self.track(at).strips[i];
        let with = |p: Place, o: &Strip| {
            let there = o.start < s.end() && o.end() > s.start;
            p != at && s.link.is_some() && o.link == s.link && there && !self.track(p).locked
        };
        let rest = self.tracks().flat_map(|(p, t)| t.strips.iter().enumerate().map(move |(i, o)| (p, i, o)));
        std::iter::once((at, i)).chain(rest.filter(|(p, _, o)| with(*p, o)).map(|(p, i, _)| (p, i))).collect()
    }

    /// Where a strip may be at most, if those in `list` move together with it.
    fn space(&self, list: &[(Place, usize)], (at, i): (Place, usize)) -> Range<i64> {
        let (before, after) = self.track(at).neighbours(i);
        let before = before.filter(|_| !list.contains(&(at, i - 1)));
        let after = after.filter(|_| !list.contains(&(at, i + 1)));
        before.map_or(0, |b| b.end() as i64)..after.map_or(MAX_FRAME, |a| a.start) as i64
    }

    /// Gives strips other speeds and places, all at once.
    fn rerun(&mut self, list: &[(Place, usize)], to: impl Fn(&Strip) -> Run) {
        let spaces: Vec<Range<i64>> = list.iter().map(|l| self.space(list, *l)).collect();
        for ((at, i), space) in list.iter().zip(spaces) {
            let s = Arc::make_mut(&mut self.track_mut(*at).strips[*i]);
            s.run(to(s), space);
        }
    }

    /// Makes a strip longer or shorter by running it slower or faster. What is
    /// linked to it stays in time with it, also if it begins or ends elsewhere.
    pub fn stretch(&mut self, id: u64, edge: Edge, by: i64) -> i64 {
        if !self.is_free(id) {
            return 0;
        }
        let list = self.in_time_with(id);
        let s = self.strip(id).expect("it is free");
        let of = |s: &Strip| if edge == Edge::Start { s.start } else { s.end() };
        let (old, drawn) = (s.len as f64, of(s));
        // This frame stays where it is.
        let fixed = if edge == Edge::Start { s.end() } else { s.start } as f64;
        // How many times as long it can get.
        let (mut least, mut most) = (0f64, f64::MAX);
        for l in &list {
            let s = &self.track(l.0).strips[l.1];
            least = least.max(1.0 / s.len as f64).max(s.speed.abs() / Strip::MAX_SPEED);
            if of(s) == drawn {
                let space = self.space(&list, *l);
                let end = if edge == Edge::Start { space.start } else { space.end };
                most = most.min((end as f64 - fixed) / (drawn as f64 - fixed));
            }
        }
        let low = ((least - 1.0) * old - 1e-6).ceil().min(0.0) as i64;
        let high = ((most - 1.0) * old + 1e-6).floor().max(0.0) as i64;
        // Outwards is longer.
        let longer = if edge == Edge::Start { -by } else { by }.clamp(low, high);
        if longer != 0 {
            let k = (old + longer as f64) / old;
            let to = |f: u32| fixed + (f as f64 - fixed) * k;
            self.rerun(&list, |s| Run { start: to(s.start), end: to(s.end()), from: s.from, speed: s.speed / k });
        }
        if edge == Edge::Start {
            -longer
        } else {
            longer
        }
    }

    /// Runs strips at a speed; below 0 backwards, 0 stops at their first
    /// frame. They get longer or shorter. With `ripple` the rest moves along,
    /// otherwise the next strip is the limit.
    pub fn set_speed(&mut self, ids: &[u64], speed: f64, ripple: bool) {
        // Those that belong together, by their link or else their own number.
        let mut groups: Vec<Vec<u64>> = Vec::new();
        let mut known: HashMap<u64, usize> = HashMap::new();
        let ids: HashSet<u64> = self.linked(ids).into_iter().collect();
        for (_, s) in self.strips().filter(|(at, s)| ids.contains(&s.id) && !self.track(*at).locked) {
            let n = *known.entry(s.link.unwrap_or(s.id)).or_insert(groups.len());
            groups.resize(groups.len().max(n + 1), Vec::new());
            groups[n].push(s.id);
        }
        for group in groups {
            if group.iter().all(|i| self.strip(*i).is_some_and(|s| s.speed == speed)) {
                continue;
            }
            // How one of them runs that stays where it is.
            let alone = |s: &Strip| {
                let used = s.used();
                // One that stood still goes on from where it was.
                let span = if s.speed == 0.0 { s.len as f64 } else { used.end - used.start };
                let turned = (s.speed < 0.0) != (speed < 0.0);
                let from = if turned { s.position(s.len as f64) } else { s.from };
                Run { start: s.start as f64, end: s.start as f64 + span / speed.abs(), from, speed }
            };
            if speed == 0.0 {
                for id in group {
                    let s = self.strip_mut(id).expect("it was there");
                    (s.from, s.speed, s.whole) = (s.source_frame(0) as f64, 0.0, false);
                }
                continue;
            }
            // The rest goes by the first of them.
            let lead = (**self.strip(group[0]).expect("it was there")).clone();
            let mut with = self.in_time_with(lead.id);
            with.retain(|(at, i)| {
                let s = &self.track(*at).strips[*i];
                s.id == lead.id || s.speed == lead.speed && s.speed != 0.0
            });
            let ids: Vec<u64> = with.iter().map(|(at, i)| self.track(*at).strips[*i].id).collect();
            let end = alone(&lead).end.round().min(MAX_FRAME as f64) as u32;
            let gap = end.max(lead.start + 1).min(lead.end())..lead.end();
            if ripple && end > lead.end() {
                let next = self.space(&with, with[0]).end;
                if end as i64 > next {
                    self.open_gap(lead.end(), end - lead.end(), &group);
                }
            }
            let turned = (lead.speed < 0.0) != (speed < 0.0);
            let k = (lead.speed / speed).abs();
            self.rerun(&with, |s| {
                let run = alone(s);
                // One that begins sooner or later does so by as much of its source.
                let off = if turned { lead.end() as f64 - s.end() as f64 } else { s.start as f64 - lead.start as f64 };
                let off = if s.id == lead.id { 0.0 } else { off * k };
                let start = lead.start as f64 + off;
                Run { start, end: start + run.end - run.start, ..run }
            });
            for id in group.iter().filter(|id| !ids.contains(id)) {
                let place = self.find(*id).expect("it was there");
                self.rerun(&[place], alone);
            }
            if ripple && !gap.is_empty() {
                self.close_gap(&gap);
            }
        }
    }

    /// The picture stands still from `frame` on, to the end of the strip.
    pub fn freeze(&mut self, id: u64, frame: u32) -> Option<u64> {
        let s = self.strip(id).filter(|s| self.is_free(id) && s.contains(frame))?.clone();
        let picture = s.source_frame((frame - s.start) as i64);
        let id = if frame > s.start {
            let (at, i) = self.find(id)?;
            let strips = &mut self.track_mut(at).strips;
            let mut rest = Arc::make_mut(&mut strips[i]).split(frame - s.start, &mut Relink::default());
            rest.link = None;
            let id = rest.id;
            strips.insert(i + 1, Arc::new(rest));
            id
        } else {
            id
        };
        let s = self.strip_mut(id)?;
        (s.from, s.speed, s.whole) = (picture as f64, 0.0, false);
        Some(id)
    }

    /// Gives the sound of a picture a strip of its own. Returns it.
    pub fn detach_sound(&mut self, id: u64) -> Option<u64> {
        self.find(id).filter(|(at, _)| at.video && self.is_free(id))?;
        let s = self.strip_mut(id)?;
        let link = *s.link.get_or_insert_with(new_id);
        let sound = Strip {
            id: new_id(),
            view: Default::default(),
            opacity: Keyed::new(1.0),
            blend: Default::default(),
            silent: false,
            link: Some(link),
            ..s.clone()
        };
        s.silent = true;
        s.volume = Keyed::new(1.0);
        let made = sound.id;
        let track = self.free_audio(&sound.range(), 0);
        self.place(vec![(Place::audio(track), sound)], false);
        Some(made)
    }

    /// Ties strips together, or takes them apart if they are tied.
    pub fn toggle_link(&mut self, ids: &[u64]) -> bool {
        let ids: Vec<u64> = ids.iter().copied().filter(|id| self.is_free(*id)).collect();
        let tied = ids.iter().any(|i| self.strip(*i).is_some_and(|s| s.link.is_some()));
        let link = (!tied).then(new_id);
        let all = if tied { self.linked(&ids) } else { ids };
        for id in all {
            if let Some(s) = self.free_mut(id) {
                s.link = link;
            }
        }
        !tied
    }

    /// Nothing about its shots has changed. It says no if that takes a closer look.
    pub(super) fn is_up_to_date<T>(
        &self,
        p: &Project,
        shots: &HashMap<u64, Arc<crate::Shot>>,
        given: &HashMap<u64, T>,
    ) -> bool {
        self.apart.is_empty()
            && self.strips().all(|(_, s)| match &s.source {
                Source::Part(_) => false,
                Source::Shot(id) if given.contains_key(id) => false,
                _ if !s.whole => true,
                _ => s.whole_in(p, |id| shots.get(&id)).is_none_or(|w| w == (s.from, s.len, s.speed)),
            })
    }

    /// See [`Project::follow_shots`]. Nobody edits anything here, so what is on
    /// a locked track moves along: it has to stay in time with the rest.
    pub(super) fn follow(&mut self, p: &Project) {
        let locked: Vec<bool> = self.tracks_mut().map(|t| std::mem::take(&mut t.locked)).collect();
        self.follow_parts(p);
        // Pictures first: they are what the rest goes by.
        let mut list: Vec<_> = self.strips().filter(|(_, s)| s.whole).collect();
        list.sort_by_key(|(at, s)| (!at.video, s.start));
        let new = |s: &Strip| s.whole_of(p).filter(|w| *w != (s.from, s.len, s.speed));
        let list: Vec<_> = list.into_iter().filter_map(|(_, s)| Some((s.id, new(s)?))).collect();
        let mut late: HashMap<u64, _> = list.iter().copied().collect();
        for (id, _) in &list {
            if !late.contains_key(id) {
                continue;
            }
            // All that end here change at once, or room would be made for each of
            // them: a picture and its sound, or the same shot on another track.
            let end = self.strip(*id).map_or(0, |s| s.end());
            let ends = |s: &Strip| s.end() == end && late.contains_key(&s.id);
            let all: Vec<(Place, u64)> = self.strips().filter(|(_, s)| ends(s)).map(|(at, s)| (at, s.id)).collect();
            let ids: Vec<u64> = all.iter().map(|a| a.1).collect();
            let mut to: Option<u32> = None;
            for (at, id) in all {
                let (_, i) = self.find(id).expect("it is there");
                let s = &self.track(at).strips[i];
                let end = s.start + late[&id].1;
                // A sound whose picture is somewhere else has its room from that.
                let tied = !at.video && s.link.is_some();
                let next = self.track(at).neighbours(i).1.map_or(u32::MAX, |n| n.start);
                if !tied || next < end {
                    to = to.max(Some(end));
                }
            }
            let to = to.unwrap_or(end);
            if to > end {
                self.open_gap(end, to - end, &ids);
            }
            for id in ids {
                let (from, len, speed) = late.remove(&id).expect("it is there");
                let s = self.strip_mut(id).expect("it is there");
                let old = std::mem::replace(&mut s.len, len);
                (s.from, s.speed) = (from, speed);
                stretch_push(&mut s.view, 0, old, len);
            }
            if to < end {
                self.close_gap(&(to..end));
            }
        }
        self.tracks_mut().zip(locked).for_each(|(t, l)| t.locked = l);
    }

    /// Takes a shot that is gone out of the film. The rest stays in place.
    pub fn forget_shot(&mut self, shot: u64) {
        self.tracks_mut().for_each(|t| t.strips.retain(|s| s.source != Source::Shot(shot)));
    }

    /// After a shot was cut in two at `frame`: the later part of its strips
    /// shows the new shot.
    pub fn shot_was_split(&mut self, shot: u64, frame: u32, rest: u64) {
        let ids: Vec<u64> = self.strips().filter(|(_, s)| s.source == Source::Shot(shot)).map(|(_, s)| s.id).collect();
        let mut links = Relink::default();
        for id in ids {
            let Some((at, i)) = self.find(id) else { continue };
            let strips = &mut self.track_mut(at).strips;
            let (whole, speed) = (strips[i].whole, strips[i].speed);
            let n = strips[i].when(if speed < 0.0 { frame as f64 - 1.0 } else { frame as f64 });
            let n = n.map(|n| (n - 1e-4).ceil()).filter(|n| *n > 0.0 && *n < strips[i].len as f64);
            if let Some(n) = n {
                let s = Arc::make_mut(&mut strips[i]);
                let mut tail = s.split(n as u32, &mut links);
                (s.whole, tail.whole) = (whole, whole);
                strips.insert(i + 1, Arc::new(tail));
            }
            // Each part now lies on one side of the cut.
            for s in &mut strips[i..=i + n.is_some() as usize] {
                if s.source_frame(0) >= frame as i64 {
                    let s = Arc::make_mut(s);
                    s.source = Source::Shot(rest);
                    s.from -= frame as f64;
                }
            }
        }
    }
}

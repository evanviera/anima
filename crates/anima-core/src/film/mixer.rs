//! The mixer: how loud everything is, where it goes, and what is done to it on
//! the way.
//!
//! Every track, every group and the film as a whole has a [`Channel`]. A track
//! goes to a group or straight to the master, a group always to the master.
//! Besides, a copy of either can be sent to other groups, for instance to a
//! reverb that several of them share.

use super::{Cut, Place, Track};
use crate::doc::new_id;
use crate::sound::effects::{Effect, Kind};
use std::collections::{HashMap, HashSet};

/// The channel that everything ends in. Tracks and groups have ids of their own.
pub const MASTER: u64 = 0;

/// A copy that goes to a group.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feed {
    pub to: u64,
    /// 1 is all of it.
    pub amount: f32,
}

/// What the mixer does with a track, a group or the whole film.
#[derive(Clone, Debug, PartialEq)]
pub struct Channel {
    pub volume: f32,
    /// From the left, -1, to the right, 1.
    pub pan: f32,
    /// Of a picture track or a group. A sound track is on or off as a whole.
    pub mute: bool,
    /// The same goes for this.
    pub solo: bool,
    /// The group it goes to, if it does not go straight to the master.
    pub to: Option<u64>,
    pub sends: Vec<Feed>,
    /// In the order in which the sound goes through them.
    pub effects: Vec<Effect>,
}

impl Default for Channel {
    fn default() -> Channel {
        Channel { volume: 1.0, pan: 0.0, mute: false, solo: false, to: None, sends: Vec::new(), effects: Vec::new() }
    }
}

impl Channel {
    /// How loud it is on the left and on the right.
    pub fn gain(&self) -> [f32; 2] {
        // One side gets quieter, and the other one stays as it is.
        let side = |away: f32| (away.clamp(0.0, 1.0) * std::f32::consts::FRAC_PI_2).cos();
        let side = |away: f32| if away >= 1.0 { 0.0 } else { side(away) };
        [self.volume * side(self.pan), self.volume * side(-self.pan)]
    }

    pub fn effect(&self, id: u64) -> Option<&Effect> {
        self.effects.iter().find(|e| e.id == id)
    }
    pub fn effect_mut(&mut self, id: u64) -> Option<&mut Effect> {
        self.effects.iter_mut().find(|e| e.id == id)
    }

    /// Adds an effect at the end. A limiter there stays the last one.
    pub fn insert(&mut self, e: Effect) {
        let last = e.kind != Kind::Limiter && self.effects.last().is_some_and(|e| e.kind == Kind::Limiter);
        self.effects.insert(self.effects.len() - last as usize, e);
    }

    /// How much of it goes to a group besides.
    pub fn sent_to(&self, group: u64) -> Option<f32> {
        self.sends.iter().find(|s| s.to == group).map(|s| s.amount)
    }

    /// Sends some of it to a group, or nothing any more.
    pub fn send(&mut self, group: u64, amount: Option<f32>) {
        let at = self.sends.iter().position(|s| s.to == group);
        match (at, amount) {
            (Some(i), Some(amount)) => self.sends[i].amount = amount,
            (Some(i), None) => _ = self.sends.remove(i),
            (None, Some(amount)) => self.sends.push(Feed { to: group, amount }),
            (None, None) => {}
        }
    }
}

/// Several tracks that are mixed as one.
#[derive(Clone, Debug, PartialEq)]
pub struct Group {
    pub id: u64,
    /// The groups of a scene go into those of the film that are called the same.
    pub name: String,
    pub channel: Channel,
}

impl Group {
    /// Whether two names mean the same group.
    pub fn is_same(a: &str, b: &str) -> bool {
        a.trim().to_lowercase() == b.trim().to_lowercase()
    }
}

/// More groups than anybody needs.
pub const MAX_GROUPS: usize = 100;

/// More effects than anybody needs: in one channel, and in all of them together.
pub const MAX_EFFECTS: usize = 64;
pub const MAX_ALL_EFFECTS: usize = 500;

/// What most films are made of.
pub const USUAL_GROUPS: [&str; 3] = ["Dialogue", "Music", "Effects"];

impl Cut {
    pub fn group(&self, id: u64) -> Option<&Group> {
        self.groups.iter().find(|g| g.id == id)
    }

    /// The group with this name. Large and small letters are the same.
    pub fn group_called(&self, name: &str) -> Option<&Group> {
        self.groups.iter().find(|g| Group::is_same(&g.name, name))
    }

    /// Whether a channel can have one more effect.
    pub fn has_room(&self, channel: u64) -> bool {
        let groups = self.groups.iter().map(|g| &g.channel);
        let all = self.tracks().map(|(_, t)| &t.sound).chain(groups).chain([&self.master]);
        let there = self.channel(channel).map_or(0, |c| c.effects.len());
        there < MAX_EFFECTS && all.map(|c| c.effects.len()).sum::<usize>() < MAX_ALL_EFFECTS
    }

    /// Where the track with this id is.
    pub fn place_of(&self, track: u64) -> Option<Place> {
        self.tracks().find(|(_, t)| t.id == track).map(|(at, _)| at)
    }

    pub fn channel(&self, id: u64) -> Option<&Channel> {
        match id {
            MASTER => Some(&self.master),
            _ => self.group(id).map(|g| &g.channel).or_else(|| Some(&self.track(self.place_of(id)?).sound)),
        }
    }

    pub fn channel_mut(&mut self, id: u64) -> Option<&mut Channel> {
        if id == MASTER {
            return Some(&mut self.master);
        }
        if let Some(i) = self.groups.iter().position(|g| g.id == id) {
            return Some(&mut self.groups[i].channel);
        }
        let at = self.place_of(id)?;
        Some(&mut self.track_mut(at).sound)
    }

    /// What a channel is called.
    pub fn channel_name(&self, id: u64) -> Option<&str> {
        match id {
            MASTER => Some("Master"),
            _ => self.group(id).map(|g| &*g.name).or_else(|| Some(&self.track(self.place_of(id)?).name)),
        }
    }

    pub fn is_muted(&self, id: u64) -> bool {
        match self.place_of(id) {
            Some(at) if !at.video => !self.track(at).on,
            _ => self.channel(id).is_some_and(|c| c.mute),
        }
    }

    pub fn set_muted(&mut self, id: u64, mute: bool) {
        match self.place_of(id) {
            Some(at) if !at.video => self.track_mut(at).on = !mute,
            _ => self.channel_mut(id).into_iter().for_each(|c| c.mute = mute),
        }
    }

    pub fn is_solo(&self, id: u64) -> bool {
        match self.place_of(id) {
            Some(at) if !at.video => self.track(at).solo,
            _ => self.channel(id).is_some_and(|c| c.solo),
        }
    }

    pub fn set_solo(&mut self, id: u64, solo: bool) {
        match self.place_of(id) {
            Some(at) if !at.video => self.track_mut(at).solo = solo,
            _ => self.channel_mut(id).into_iter().for_each(|c| c.solo = solo),
        }
    }

    /// Whether anything is done to the sound that films could not do before
    /// there was a mixer.
    pub fn is_mixed(&self) -> bool {
        let plain = |t: &Track, video: bool| {
            let usual = Channel { volume: if video { 1.0 } else { t.sound.volume }, ..Channel::default() };
            t.sound == usual
        };
        let tracks = self.tracks().all(|(at, t)| plain(t, at.video));
        !tracks || !self.groups.is_empty() || self.master != Channel::default()
    }

    /// Adds a group. If there is one with this name, it gets a number.
    pub fn add_group(&mut self, name: &str) -> u64 {
        let names = std::iter::once(name.to_owned()).chain((2..).map(|i| format!("{name} {i}")));
        let name = names.into_iter().find(|n| self.group_called(n).is_none()).unwrap_or_default();
        let id = new_id();
        self.groups.push(Group { id, name, channel: Channel::default() });
        id
    }

    /// Adds a group with nothing but a reverb in it, to be sent to.
    pub fn add_reverb(&mut self) -> u64 {
        let id = self.add_group("Reverb");
        let mut reverb = Effect::new(Kind::Reverb);
        reverb.set("mix", 100.0);
        self.channel_mut(id).into_iter().for_each(|c| c.effects.push(reverb.clone()));
        id
    }

    /// Takes a group away. What went there goes to the master.
    pub fn remove_group(&mut self, id: u64) {
        self.groups.retain(|g| g.id != id);
        self.forget_channel(id);
    }

    /// Takes a track away, with everything on it.
    pub fn remove_track(&mut self, at: Place) {
        let gone = (if at.video { &mut self.video } else { &mut self.audio }).remove(at.track);
        self.forget_channel(gone.id);
    }

    /// New ids for the mixer of a copy. `ids` are the new ones of its tracks.
    pub(super) fn renew_mixer(&mut self, mut ids: HashMap<u64, u64>) {
        for g in &mut self.groups {
            ids.insert(std::mem::replace(&mut g.id, new_id()), g.id);
        }
        let new = |id: &u64| ids.get(id).copied();
        self.each_channel(|c| {
            c.to = c.to.as_ref().and_then(new);
            c.sends = c.sends.iter().filter_map(|s| Some(Feed { to: new(&s.to)?, ..*s })).collect();
            c.effects = c.effects.iter().map(Effect::copy).collect();
            c.effects.iter_mut().for_each(|e| e.listens = e.listens.as_ref().and_then(new));
        });
    }

    /// Nothing goes to a channel any more or listens to it.
    fn forget_channel(&mut self, id: u64) {
        self.each_channel(|c| {
            c.to = c.to.filter(|to| *to != id);
            c.sends.retain(|s| s.to != id);
            c.effects.iter_mut().for_each(|e| e.listens = e.listens.filter(|l| *l != id));
        });
    }

    pub(super) fn each_channel(&mut self, mut f: impl FnMut(&mut Channel)) {
        self.video.iter_mut().chain(&mut self.audio).for_each(|t| f(&mut t.sound));
        self.groups.iter_mut().for_each(|g| f(&mut g.channel));
        f(&mut self.master);
    }

    /// Whether a copy of a channel can go to a group. Sound that went round in
    /// circles would get louder and louder, so what a group gets from another one
    /// does not go any further.
    pub fn can_send(&self, from: u64, to: u64) -> bool {
        let Some(target) = self.group(to).filter(|_| from != to && from != MASTER) else { return false };
        let gets = |id: u64| self.groups.iter().any(|g| g.channel.sent_to(id).is_some());
        // It has all of it already.
        let there = self.place_of(from).is_some() && self.channel(from).is_some_and(|c| c.to == Some(to));
        !there && (self.group(from).is_none() || target.channel.sends.is_empty() && !gets(from))
    }

    /// Whether it could go to a group that is yet to be made.
    pub fn can_send_on(&self, from: u64) -> bool {
        from != MASTER && !self.groups.iter().any(|g| g.channel.sent_to(from).is_some())
    }

    /// Groups for speech, music and effects, a reverb that they can share, and a
    /// limiter at the end so that nothing is ever too loud. What is there
    /// already stays.
    pub fn set_up_groups(&mut self) {
        for name in USUAL_GROUPS {
            if self.group_called(name).is_none() && self.groups.len() < MAX_GROUPS {
                self.add_group(name);
            }
        }
        if self.group_called("Reverb").is_none() && self.groups.len() < MAX_GROUPS {
            self.add_reverb();
        }
        if !self.master.effects.iter().any(|e| e.kind == Kind::Limiter) && self.has_room(MASTER) {
            self.master.effects.push(Effect::new(Kind::Limiter));
        }
    }
}

/// What is heard, going by what is muted and soloed. A channel that is soloed is
/// heard together with all that goes into it, wherever it goes.
pub struct Passes {
    silent: HashSet<u64>,
    /// Those that are soloed, or that get something from one that is, and those
    /// that feed one. Nothing if there is no solo.
    solo: Option<(HashSet<u64>, HashSet<u64>)>,
}

impl Passes {
    /// Whether what comes out of a channel goes to another one.
    pub fn from(&self, a: u64, b: u64) -> bool {
        let solo = self.solo.as_ref().is_none_or(|(after, before)| after.contains(&a) || before.contains(&b));
        solo && !self.silent.contains(&a)
    }

    /// Whether anything of a channel is heard.
    pub fn is_heard(&self, id: u64) -> bool {
        let solo = self.solo.as_ref().is_none_or(|(after, before)| after.contains(&id) || before.contains(&id));
        id == MASTER || solo && !self.silent.contains(&id)
    }
}

impl Cut {
    pub fn passes(&self) -> Passes {
        // Pictures have a solo of their own.
        let seen: HashSet<u64> = self.active(true).map(|t| t.id).collect();
        let hidden = |t: &&Track| t.sound.mute || !seen.contains(&t.id);
        let silent = self.video.iter().filter(hidden).map(|t| t.id);
        let silent = silent.chain(self.audio.iter().filter(|t| !t.on).map(|t| t.id));
        let silent = silent.chain(self.groups.iter().filter(|g| g.channel.mute).map(|g| g.id)).collect();
        let picked = self.tracks().map(|(_, t)| t.id).chain(self.groups.iter().map(|g| g.id));
        let picked: HashSet<u64> = picked.filter(|id| self.is_solo(*id)).collect();
        if picked.is_empty() {
            return Passes { silent, solo: None };
        }
        let (mut after, mut before) = (picked.clone(), picked.clone());
        for (_, t) in self.tracks() {
            if picked.contains(&t.id) || t.sound.to.is_some_and(|g| picked.contains(&g)) {
                after.insert(t.id);
                after.extend(t.sound.to.into_iter().chain(t.sound.sends.iter().map(|s| s.to)));
                after.extend(self.groups_of_scenes(t));
            }
        }
        for g in &self.groups {
            let sends = || g.channel.sends.iter().map(|s| s.to);
            // What a group gets from another one does not go any further.
            if after.contains(&g.id) {
                after.extend(sends());
            }
            if sends().any(|to| picked.contains(&to)) {
                before.insert(g.id);
            }
        }
        for (_, t) in self.tracks() {
            let sends = t.sound.sends.iter().map(|s| s.to).chain(t.sound.to).chain(self.groups_of_scenes(t));
            if { sends }.any(|to| before.contains(&to)) {
                before.insert(t.id);
            }
        }
        Passes { silent, solo: Some((after, before)) }
    }

    /// The groups that scenes on a track go into, because theirs are called the
    /// same.
    fn groups_of_scenes(&self, t: &Track) -> HashSet<u64> {
        let mut seen = HashSet::new();
        let scenes = t.strips.iter().filter_map(|s| s.source.scene());
        let scenes = scenes.filter(|l| seen.insert(l.id)).filter_map(|l| l.loaded());
        let names =
            |cut: &Cut| cut.groups.iter().filter_map(|g| Some(self.group_called(&g.name)?.id)).collect::<Vec<_>>();
        scenes.flat_map(|l| names(&l.cut)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_come_and_go() {
        let mut c = Cut::new("a");
        assert!(!c.is_mixed());
        c.audio[0].sound.volume = 0.5;
        assert!(!c.is_mixed(), "that was always possible");
        c.set_up_groups();
        c.set_up_groups();
        let names: Vec<&str> = c.groups.iter().map(|g| &*g.name).collect();
        assert_eq!((names, c.master.effects.len()), (vec!["Dialogue", "Music", "Effects", "Reverb"], 1));
        assert!(c.is_mixed());
        let [speech, music, _, reverb] = c.groups.iter().map(|g| g.id).collect::<Vec<_>>()[..] else { panic!() };
        assert_eq!((c.group_called(" dialogue ").unwrap().id, c.add_group("Music") != music), (speech, true));
        assert_eq!(c.groups[4].name, "Music 2");
        let track = c.audio[0].id;
        let t = c.channel_mut(track).unwrap();
        t.to = Some(speech);
        t.send(reverb, Some(0.3));
        t.send(reverb, Some(0.4));
        t.effects.push(Effect { listens: Some(speech), ..Effect::new(Kind::Compressor) });
        assert_eq!((t.sent_to(reverb), t.sends.len()), (Some(0.4), 1));
        c.remove_group(speech);
        let t = c.channel(track).unwrap();
        assert_eq!((t.to, t.effects[0].listens, t.sent_to(reverb)), (None, None, Some(0.4)));
        c.remove_group(reverb);
        assert!(c.channel(track).unwrap().sends.is_empty() && c.channel(reverb).is_none());
    }

    #[test]
    fn there_is_never_more_than_can_be_kept() {
        let mut c = Cut::new("a");
        while c.groups.len() < MAX_GROUPS - 1 {
            c.add_group("x");
        }
        c.set_up_groups();
        assert_eq!(c.groups.len(), MAX_GROUPS);
        // Up to so many effects in one place, and in all of them together.
        let many = |n: usize| vec![Effect::new(Kind::Limiter); n];
        c.master.effects = many(MAX_EFFECTS - 1);
        assert!(c.has_room(MASTER));
        c.master.effects = many(MAX_EFFECTS);
        assert!(!c.has_room(MASTER) && c.has_room(c.audio[0].id));
        let left = MAX_ALL_EFFECTS - MAX_EFFECTS;
        c.groups.iter_mut().for_each(|g| g.channel.effects.clear());
        for i in 0..left {
            assert!(c.has_room(c.audio[0].id), "{i}");
            c.groups[i / MAX_EFFECTS].channel.effects.extend(many(1));
        }
        assert!(!c.has_room(c.audio[0].id));
    }

    #[test]
    fn nothing_goes_round_in_circles() {
        let mut c = Cut::new("a");
        let [a, b, d] = ["a", "b", "d"].map(|n| c.add_group(n));
        let track = c.audio[0].id;
        assert!(c.can_send(track, a) && c.can_send(a, b) && !c.can_send(a, a) && !c.can_send(MASTER, a));
        c.channel_mut(a).unwrap().send(b, Some(1.0));
        assert!(!c.can_send(b, a) && !c.can_send(b, d), "it would go on from there");
        assert!(!c.can_send(d, a) && c.can_send(d, b) && c.can_send(track, a));
        c.channel_mut(track).unwrap().to = Some(a);
        assert!(!c.can_send(track, a) && c.can_send(track, b), "it goes there anyway");
    }

    #[test]
    fn versions_have_channels_of_their_own() {
        let mut c = Cut::new("a");
        c.add_track(false);
        let voice = c.audio[0].id;
        let duck = Effect { listens: Some(voice), ..Effect::new(Kind::Compressor) };
        c.audio[1].sound.effects.push(duck);
        let d = c.duplicate("b");
        assert_ne!(d.audio[0].id, voice);
        assert_eq!(d.audio[1].sound.effects[0].listens, Some(d.audio[0].id));
        c.remove_track(Place::audio(0));
        assert_eq!(c.audio[0].sound.effects[0].listens, None);
    }

    #[test]
    fn a_solo_brings_along_what_belongs_to_it() {
        let mut c = Cut::new("a");
        c.add_track(false);
        let [speech, music, reverb] = ["Dialogue", "Music", "Reverb"].map(|n| c.add_group(n));
        let (voice, song, picture) = (c.audio[0].id, c.audio[1].id, c.video[0].id);
        c.audio[0].sound =
            Channel { to: Some(speech), sends: vec![Feed { to: reverb, amount: 0.3 }], ..Default::default() };
        c.audio[1].sound.to = Some(music);
        c.audio[1].sound.send(reverb, Some(0.2));
        let ways = [(voice, speech), (voice, reverb), (song, music), (song, reverb), (picture, MASTER)];
        let ways = [&ways[..], &[(speech, MASTER), (music, MASTER), (reverb, MASTER)]].concat();
        let open = |c: &Cut| -> Vec<bool> {
            let p = c.passes();
            ways.iter().map(|(a, b)| p.from(*a, *b)).collect()
        };
        let (y, n) = (true, false);
        assert_eq!(open(&c), [y; 8]);
        c.set_solo(voice, true);
        assert_eq!(open(&c), [y, y, n, n, n, y, n, y], "with its reverb, but not that of others");
        assert!(!c.passes().is_heard(picture) && !c.passes().is_heard(song) && c.passes().is_heard(speech));
        c.set_solo(voice, false);
        c.set_solo(speech, true);
        assert_eq!(open(&c), [y, y, n, n, n, y, n, y]);
        c.set_solo(speech, false);
        c.set_solo(reverb, true);
        assert_eq!(open(&c), [n, y, n, y, n, n, n, y], "the reverb alone");
        c.set_solo(reverb, false);
        c.set_solo(picture, true);
        assert_eq!(open(&c), [n, n, n, n, y, n, n, n]);
        assert!(!c.video[0].solo && c.video[0].sound.solo, "the pictures stay");
        c.set_solo(picture, false);
        c.set_muted(music, true);
        c.set_muted(voice, true);
        assert_eq!(open(&c), [n, n, y, y, y, y, n, y]);
        assert!(!c.audio[0].on && c.is_muted(voice) && c.is_muted(music) && !c.is_muted(song));
    }

    #[test]
    fn panning_turns_one_side_down() {
        let of = |pan: f32| Channel { pan, ..Channel::default() }.gain();
        assert_eq!((of(0.0), of(1.0), of(-1.0)), ([1.0; 2], [0.0, 1.0], [1.0, 0.0]));
        assert!(of(0.5)[1] == 1.0 && (of(0.5)[0] - 0.707).abs() < 0.001);
    }
}

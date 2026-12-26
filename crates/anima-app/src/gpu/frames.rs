//! Finished frames, kept for playing them again.
//!
//! They are as large as the canvas is on screen, so showing one costs next to
//! nothing, however many layers it is made of. They are found by what they are
//! made of: after a change only the frames that look different are made anew.

use eframe::wgpu;
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

/// When nothing was played for this long, the memory is given back.
const REST: Duration = Duration::from_secs(60);

/// What the app knows about the frames.
#[derive(Default)]
pub struct Kept {
    keys: HashSet<u64>,
    /// There is no room for more in this session.
    pub full: bool,
    /// Seconds that a new frame takes.
    pub cost: f32,
}

impl Kept {
    pub fn has(&self, key: u64) -> bool {
        self.keys.contains(&key)
    }
}

pub struct Frame {
    pub view: wgpu::TextureView,
    pub bind: wgpu::BindGroup,
    size: (u32, u32),
    used: u64,
}

pub struct Frames {
    all: HashMap<u64, Frame>,
    /// To be used again.
    spare: Vec<Frame>,
    budget: usize,
    /// Counts up. What was not used since `began` may go.
    clock: u64,
    began: u64,
    session: u64,
    last: Option<Instant>,
    /// When the last new frame was begun.
    timer: Option<Instant>,
    pub kept: Arc<Mutex<Kept>>,
}

fn bytes(size: (u32, u32)) -> usize {
    size.0 as usize * size.1 as usize * 4
}

impl Frames {
    pub fn new(budget: usize) -> Frames {
        Frames {
            all: HashMap::new(),
            spare: Vec::new(),
            budget,
            clock: 0,
            began: 0,
            session: 0,
            last: None,
            timer: None,
            kept: Default::default(),
        }
    }

    pub fn begin(&mut self, session: u64) {
        self.clock += 1;
        self.last = Some(Instant::now());
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        if session != self.session {
            (self.session, self.began, kept.full) = (session, self.clock, false);
        }
        if let Some(t) = self.timer.take() {
            let took = t.elapsed().as_secs_f32();
            kept.cost += (took - kept.cost) * if kept.cost == 0.0 { 1.0 } else { 0.3 };
        }
    }

    /// Nothing is played at the moment.
    pub fn rest(&mut self) {
        self.timer = None;
        if self.last.is_some_and(|l| l.elapsed() > REST) {
            self.last = None;
            self.all.clear();
            self.spare.clear();
            self.kept.lock().unwrap_or_else(PoisonError::into_inner).keys.clear();
        }
    }

    pub fn has(&self, key: u64) -> bool {
        self.all.contains_key(&key)
    }

    pub fn get(&self, key: u64) -> Option<&Frame> {
        self.all.get(&key)
    }

    pub fn touch(&mut self, key: u64) -> bool {
        let f = self.all.get_mut(&key);
        f.map(|f| f.used = self.clock).is_some()
    }

    /// A new frame is about to be made.
    pub fn time(&mut self) {
        self.timer = Some(Instant::now());
    }

    /// Makes room for a frame. False if there is none.
    pub fn add(
        &mut self,
        key: u64,
        size: (u32, u32),
        new: impl FnOnce() -> (wgpu::TextureView, wgpu::BindGroup),
    ) -> bool {
        let mut kept = self.kept.lock().unwrap_or_else(PoisonError::into_inner);
        self.spare.retain(|f| f.size == size);
        loop {
            let used: usize = self.all.values().chain(&self.spare).map(|f| bytes(f.size)).sum();
            if used + bytes(size) <= self.budget || !self.spare.is_empty() {
                break;
            }
            let old = self.all.iter().filter(|(_, f)| f.used < self.began).min_by_key(|(_, f)| f.used);
            let Some(old) = old.map(|(k, _)| *k) else {
                kept.full = true;
                return false;
            };
            kept.keys.remove(&old);
            self.spare.extend(self.all.remove(&old).filter(|f| f.size == size));
        }
        let mut frame = self.spare.pop().unwrap_or_else(|| {
            let (view, bind) = new();
            Frame { view, bind, size, used: 0 }
        });
        frame.used = self.clock;
        self.all.insert(key, frame);
        kept.keys.insert(key);
        true
    }
}

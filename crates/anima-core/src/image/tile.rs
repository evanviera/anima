//! The pixels of a tile, and where they are kept.
//!
//! A 4K drawing full of paint is 33 MB, and a shot has hundreds of them, but
//! only a few are looked at in any moment. So the pixels of all others are kept
//! packed, which is also how they are in a file: opening a project does not
//! unpack it, and saving one does not pack again what has not changed. New
//! ones are packed quickly at first and get small when they are saved, see
//! [`pack`].
//!
//! [`Tile::px`] unpacks what is asked for. When more than a set amount of
//! memory is in use for unpacked tiles, a thread puts away the ones that were
//! not used for the longest time.
//!
//! The scenes that a film is linked to are read from their files piece by piece:
//! the tiles of those are on a [`Shelf`] until somebody looks at them.

use super::pack::{self, RAW};
use super::{tile_rect, Px, TILE_LEN, TILE_US};
use crate::geom::IRect;
use std::cell::RefCell;
use std::path::Path;
use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError, Weak};
use std::time::Instant;

/// Pixels along the edge of a cell of a [`Digest`], and cells along a tile.
pub const CELL: usize = 8;
pub const SMALL: usize = TILE_US / CELL;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);
pub(super) fn next_id() -> u64 {
    NEXT_ID.fetch_add(1, Relaxed)
}

/// What is known about a tile without looking at its pixels.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Look {
    Blank,
    /// All pixels are the same.
    Solid(Px),
    /// There is nothing to see through.
    Opaque,
    Mixed,
}

impl Look {
    fn of(px: &[Px]) -> Look {
        // Whole rows at a time, which computers are quick at.
        let rows = |odd: &dyn Fn(&[Px]) -> u8| px.chunks_exact(TILE_US).all(|row| odd(row) == 0);
        let first = u32::from_ne_bytes(px[0]);
        if px.chunks_exact(TILE_US).all(|r| r.iter().fold(0, |o, p| o | (u32::from_ne_bytes(*p) ^ first)) == 0) {
            return if px[0][3] == 0 { Look::Blank } else { Look::Solid(px[0]) };
        }
        match px[0][3] {
            255 if rows(&|r| r.iter().fold(0, |o, p| o | !p[3])) => Look::Opaque,
            0 if rows(&|r| r.iter().fold(0, |o, p| o | p[3])) => Look::Blank,
            _ => Look::Mixed,
        }
    }
}

/// A small version of a tile, for thumbnails.
pub struct Digest {
    /// The average of each cell of [`CELL`] by [`CELL`] pixels.
    pub small: [Px; SMALL * SMALL],
    /// Where there is paint, within the tile.
    pub bounds: IRect,
}

impl Digest {
    fn of(px: &[Px]) -> Digest {
        let mut small = [[0; 4]; SMALL * SMALL];
        let mut bounds = IRect::new(0, 0, 0, 0);
        for (y, rows) in px.chunks_exact(TILE_US * CELL).enumerate() {
            let mut sums = [[0u16; 4]; SMALL];
            for (i, row) in rows.chunks_exact(TILE_US).enumerate() {
                for (sum, cell) in sums.iter_mut().zip(row.as_chunks::<CELL>().0) {
                    cell.iter().for_each(|p| (0..4).for_each(|c| sum[c] += p[c] as u16));
                }
                let (a, b) = (row.iter().position(|p| p[3] != 0), row.iter().rposition(|p| p[3] != 0));
                if let (Some(a), Some(b)) = (a, b) {
                    let y = (y * CELL + i) as i32;
                    bounds = bounds.union(&IRect::new(a as i32, y, b as i32 + 1, y + 1));
                }
            }
            let n = (CELL * CELL) as u16;
            for (to, sum) in small[y * SMALL..].iter_mut().zip(sums) {
                *to = sum.map(|v| ((v + n / 2) / n) as u8);
                // Not even the thinnest line gets lost.
                to[3] = to[3].max((sum[3] > 0) as u8);
            }
        }
        Digest { small, bounds }
    }

    /// Whether there is paint in any of the cells that an area touches.
    pub fn has_paint(&self, r: IRect) -> bool {
        let r = r.intersect(&self.bounds);
        if r.is_empty() {
            return false;
        }
        let (x0, x1) = (r.x0 as usize / CELL, (r.x1 as usize - 1) / CELL);
        let rows = self.small.chunks_exact(SMALL).take((r.y1 as usize - 1) / CELL + 1).skip(r.y0 as usize / CELL);
        rows.into_iter().any(|row| row[x0..=x1].iter().any(|p| p[3] > 0))
    }
}

/// The pixels of a tile, for as long as somebody needs them.
#[derive(Clone)]
pub struct Pixels(Arc<Vec<Px>>);

impl std::ops::Deref for Pixels {
    type Target = [Px];
    fn deref(&self) -> &[Px] {
        &self.0
    }
}

/// A file with packed tiles that are read when they are looked at. Nobody may
/// change it as long as it is in use.
pub struct Shelf {
    file: std::fs::File,
    len: u64,
}

impl Shelf {
    pub fn open(path: &Path) -> std::io::Result<Shelf> {
        let file = std::fs::File::open(path)?;
        let len = file.metadata()?.len();
        Ok(Shelf { file, len })
    }

    /// Bytes in the file.
    pub fn len(&self) -> u64 {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Several threads can read at the same time.
    pub fn read(&self, mut at: u64, len: usize) -> std::io::Result<Vec<u8>> {
        if at.checked_add(len as u64).is_none_or(|end| end > self.len) {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        let mut out = vec![0; len];
        let mut rest = &mut out[..];
        while !rest.is_empty() {
            #[cfg(unix)]
            let n = std::os::unix::fs::FileExt::read_at(&self.file, rest, at);
            #[cfg(windows)]
            let n = std::os::windows::fs::FileExt::seek_read(&self.file, rest, at);
            match n {
                Ok(0) => return Err(std::io::ErrorKind::UnexpectedEof.into()),
                Ok(n) => {
                    rest = &mut rest[n..];
                    at += n as u64;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }
}

/// Where a tile is on a shelf.
struct Spot {
    shelf: Arc<Shelf>,
    at: u64,
    len: u32,
}

impl Spot {
    /// What is not there, or is damaged, is blank. The program goes on.
    fn read(&self) -> Arc<[u8]> {
        match self.shelf.read(self.at, self.len as usize) {
            Ok(bytes) => bytes.into(),
            Err(e) => {
                static SAID: OnceLock<()> = OnceLock::new();
                SAID.get_or_init(|| eprintln!("Part of a drawing could not be read: {e}"));
                pack::solid([0; 4])
            }
        }
    }
}

pub struct Tile {
    id: u64,
    /// Found out when somebody wants to know, if it is on a shelf.
    look: OnceLock<Look>,
    digest: OnceLock<Box<Digest>>,
    /// None if the look says it all.
    store: Option<Arc<Store>>,
}

impl Tile {
    /// `px` must hold exactly `TILE_LEN` pixels.
    pub fn new(px: Vec<Px>) -> Self {
        assert_eq!(px.len(), TILE_LEN);
        let look = Look::of(&px);
        let store = matches!(look, Look::Opaque | Look::Mixed).then(|| Store::new(Some(px), None));
        Self::with_look(look, store)
    }

    fn with_look(look: Look, store: Option<Arc<Store>>) -> Self {
        Self { id: next_id(), look: look.into(), digest: OnceLock::new(), store }
    }

    pub fn solid(color: Px) -> Self {
        let look = if color[3] == 0 { Look::Blank } else { Look::Solid(color) };
        Self::with_look(look, None)
    }

    /// One that stays in a file of version 11 or newer until it is needed.
    pub fn on_shelf(shelf: Arc<Shelf>, at: u64, len: u32) -> Self {
        let store = Store::of(Kept::default(), Some(Spot { shelf, at, len }));
        Self { id: next_id(), look: OnceLock::new(), digest: OnceLock::new(), store: Some(store) }
    }

    /// From what [`Tile::packed`] or [`Tile::small`] has made. None if it is
    /// damaged.
    pub fn unpack(bytes: &[u8]) -> Option<Self> {
        Self::from_packed(bytes.into())
    }

    /// From a file older than version 11.
    pub fn unpack_old(bytes: &[u8]) -> Option<Self> {
        Self::from_packed(pack::old(bytes))
    }

    fn from_packed(packed: Arc<[u8]>) -> Option<Self> {
        let look = scratch(&packed, Look::of)?;
        let store = matches!(look, Look::Opaque | Look::Mixed).then(|| Store::new(None, Some(packed)));
        Some(Self::with_look(look, store))
    }

    /// Unique per tile content for the lifetime of the process.
    pub fn id(&self) -> u64 {
        self.id
    }
    pub fn look(&self) -> Look {
        *self.look.get_or_init(|| self.with(Look::of))
    }
    pub fn is_blank(&self) -> bool {
        self.look() == Look::Blank
    }
    /// Whether nothing of what is below can be seen.
    pub fn is_opaque(&self) -> bool {
        matches!(self.look(), Look::Opaque | Look::Solid([_, _, _, 255]))
    }

    /// The one that all pixels have, if there is one.
    pub fn color(&self) -> Option<Px> {
        match self.look() {
            Look::Solid(p) => Some(p),
            Look::Blank => Some([0; 4]),
            _ => None,
        }
    }

    fn plain(&self) -> Px {
        self.color().unwrap_or_default()
    }

    pub fn px(&self) -> Pixels {
        match &self.store {
            Some(s) => s.px(),
            None => Pixels(Arc::new(vec![self.plain(); TILE_LEN])),
        }
    }

    /// One pixel.
    pub fn get(&self, i: usize) -> Px {
        self.store.as_ref().map_or_else(|| self.plain(), |s| s.px()[i])
    }

    /// Looks at the pixels without keeping them around for others.
    pub fn with<T>(&self, f: impl FnOnce(&[Px]) -> T) -> T {
        let Some(s) = &self.store else { return f(&vec![self.plain(); TILE_LEN]) };
        let raw = s.kept().raw.clone();
        match raw {
            Some(raw) => f(&raw),
            None => s.look_at(f),
        }
    }

    pub fn digest(&self) -> &Digest {
        self.digest.get_or_init(|| {
            Box::new(if self.store.is_some() {
                self.with(Digest::of)
            } else {
                let bounds = if self.is_blank() { IRect::new(0, 0, 0, 0) } else { tile_rect((0, 0)) };
                Digest { small: [self.plain(); SMALL * SMALL], bounds }
            })
        })
    }

    /// Where there is paint, within the tile.
    pub fn bounds(&self) -> IRect {
        match self.look() {
            Look::Blank => IRect::new(0, 0, 0, 0),
            Look::Solid(_) | Look::Opaque => tile_rect((0, 0)),
            Look::Mixed => self.digest().bounds,
        }
    }

    /// The pixels as they are in memory, which takes hardly any time.
    pub fn packed(&self) -> Arc<[u8]> {
        self.store.as_ref().map_or_else(|| pack::solid(self.plain()), |s| s.packed())
    }

    /// The pixels as they are in a file. Takes a moment the first time.
    pub fn small(&self) -> Arc<[u8]> {
        self.store.as_ref().map_or_else(|| pack::solid(self.plain()), |s| s.small())
    }

    pub fn same_pixels(&self, o: &Tile) -> bool {
        self.id == o.id || (self.look() == o.look() && (self.store.is_none() || self.px()[..] == o.px()[..]))
    }

    /// Bytes that it needs when it is in use.
    pub fn byte_size(&self) -> usize {
        if self.store.is_some() {
            RAW
        } else {
            size_of::<Tile>()
        }
    }
}

/// Unpacks into memory that is used again and again. None if it is damaged.
fn scratch<T>(packed: &[u8], f: impl FnOnce(&[Px]) -> T) -> Option<T> {
    thread_local!(static ROOM: RefCell<Vec<Px>> = const { RefCell::new(Vec::new()) });
    ROOM.with_borrow_mut(|px| {
        px.resize(TILE_LEN, [0; 4]);
        pack::unpack(packed, px)?;
        Some(f(px))
    })
}

/// Has at least one of the two, unless it is on a shelf.
#[derive(Default)]
struct Kept {
    raw: Option<Pixels>,
    packed: Option<Arc<[u8]>>,
}

struct Store {
    kept: Mutex<Kept>,
    spot: Option<Spot>,
    /// When it was used last, see [`now`].
    used: AtomicU32,
}

impl Store {
    fn new(raw: Option<Vec<Px>>, packed: Option<Arc<[u8]>>) -> Arc<Store> {
        let counted = raw.is_some();
        let s = Store::of(Kept { raw: raw.map(|r| Pixels(Arc::new(r))), packed }, None);
        if counted {
            Attic::note(&s);
        }
        s
    }

    fn of(kept: Kept, spot: Option<Spot>) -> Arc<Store> {
        Arc::new(Store { kept: Mutex::new(kept), spot, used: AtomicU32::new(now()) })
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn px(self: &Arc<Store>) -> Pixels {
        self.used.store(now(), Relaxed);
        let mut kept = self.kept();
        if let Some(raw) = &kept.raw {
            return raw.clone();
        }
        let mut px = vec![[0; 4]; TILE_LEN];
        let packed = kept.packed.clone().unwrap_or_else(|| self.spot().read());
        if pack::unpack(&packed, &mut px).is_none() {
            debug_assert!(self.spot.is_some(), "it was fine before");
            px.fill([0; 4]);
        }
        let raw = Pixels(Arc::new(px));
        kept.raw = Some(raw.clone());
        drop(kept);
        Attic::note(self);
        raw
    }

    fn spot(&self) -> &Spot {
        self.spot.as_ref().expect("a tile always has its pixels")
    }

    /// Unpacks them only for this.
    fn look_at<T>(&self, f: impl FnOnce(&[Px]) -> T) -> T {
        let packed = self.packed();
        let mut f = Some(f);
        let mut look = |px: &[Px]| (f.take().expect("once"))(px);
        match scratch(&packed, &mut look) {
            Some(seen) => seen,
            None => {
                debug_assert!(self.spot.is_some(), "it was fine before");
                look(&vec![[0; 4]; TILE_LEN])
            }
        }
    }

    /// What is on a shelf is not kept here as well.
    fn packed(&self) -> Arc<[u8]> {
        let raw = {
            let kept = self.kept();
            if let Some(p) = &kept.packed {
                return p.clone();
            }
            if let Some(spot) = &self.spot {
                drop(kept);
                return spot.read();
            }
            kept.raw.clone().expect("a tile always has its pixels")
        };
        // Nobody has to wait for the pixels meanwhile.
        let packed = pack::quick(&raw);
        self.kept().packed.get_or_insert(packed).clone()
    }

    fn small(&self) -> Arc<[u8]> {
        let (raw, packed) = {
            let kept = self.kept();
            (kept.raw.clone(), kept.packed.clone())
        };
        let small = match (raw, packed) {
            (_, Some(p)) if pack::is_small(&p) => return p,
            _ if self.spot.is_some() => self.look_at(pack::small),
            (Some(raw), _) => pack::small(&raw),
            (None, p) => {
                let p = p.expect("a tile always has its pixels");
                scratch(&p, pack::small).expect("it was fine before")
            }
        };
        self.kept().packed = Some(small.clone());
        small
    }

    fn put_away(&self) {
        if self.spot.is_none() {
            self.packed();
        }
        if self.kept().raw.take().is_some() {
            ATTIC.raw.fetch_sub(RAW, Relaxed);
        }
    }
}

impl Drop for Store {
    fn drop(&mut self) {
        if self.kept.get_mut().unwrap_or_else(PoisonError::into_inner).raw.is_some() {
            ATTIC.raw.fetch_sub(RAW, Relaxed);
        }
    }
}

/// Milliseconds since the first tile. Weeks fit into it.
fn now() -> u32 {
    static START: LazyLock<Instant> = LazyLock::new(Instant::now);
    START.elapsed().as_millis() as u32
}

/// Puts tiles away.
struct Attic {
    /// Bytes in unpacked tiles, and how many there may be.
    raw: AtomicUsize,
    limit: AtomicUsize,
    /// Everything that is unpacked, and things that no longer are or are gone.
    all: Mutex<Vec<Weak<Store>>>,
    wake: Condvar,
}

static ATTIC: Attic = Attic {
    raw: AtomicUsize::new(0),
    limit: AtomicUsize::new(2 << 30),
    all: Mutex::new(Vec::new()),
    wake: Condvar::new(),
};

impl Attic {
    /// Has to be told about everything that gets unpacked.
    fn note(s: &Arc<Store>) {
        let raw = ATTIC.raw.fetch_add(RAW, Relaxed) + RAW;
        let mut all = ATTIC.all.lock().unwrap_or_else(PoisonError::into_inner);
        all.push(Arc::downgrade(s));
        // Now and then the ones that are gone have to go.
        if all.len() == all.capacity() {
            all.retain(|s| s.strong_count() > 0);
            let more = all.len() + 4096;
            all.reserve(more);
        }
        let limit = ATTIC.limit.load(Relaxed);
        if raw > limit {
            static THREAD: OnceLock<()> = OnceLock::new();
            THREAD.get_or_init(|| {
                let run = || loop {
                    ATTIC.tidy();
                    let all = ATTIC.all.lock().unwrap_or_else(PoisonError::into_inner);
                    drop(ATTIC.wake.wait_while(all, |_| ATTIC.raw.load(Relaxed) <= ATTIC.limit.load(Relaxed)));
                };
                _ = std::thread::Builder::new().name("attic".into()).spawn(run);
            });
            ATTIC.wake.notify_one();
        }
        drop(all);
        if raw > limit * 2 && s.spot.is_none() {
            // One thread cannot keep up with whoever makes so many.
            s.packed();
        }
    }

    /// Makes room until a quarter of it is free.
    fn tidy(&self) {
        let limit = self.limit.load(Relaxed);
        let mut all: Vec<Arc<Store>> = {
            let list = std::mem::take(&mut *self.all.lock().unwrap_or_else(PoisonError::into_inner));
            list.into_iter().filter_map(|s| s.upgrade()).collect()
        };
        all.sort_by_cached_key(|s| std::cmp::Reverse(s.used.load(Relaxed)));
        while self.raw.load(Relaxed) > limit - limit / 4 {
            let Some(s) = all.pop() else { break };
            s.put_away();
        }
        let rest = all.iter().map(Arc::downgrade);
        self.all.lock().unwrap_or_else(PoisonError::into_inner).extend(rest);
    }
}

/// How much memory may be used for pixels that are ready for use.
pub fn set_raw_limit(bytes: usize) {
    ATTIC.limit.store(bytes.max(64 * RAW), Relaxed);
}

/// Bytes of pixels that are ready for use.
pub fn usage() -> usize {
    ATTIC.raw.load(Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(seed: u32) -> Vec<Px> {
        let mut v = seed | 1;
        let mut next = || {
            v = v.wrapping_mul(0x0019_660D).wrapping_add(0x3C6E_F35F);
            (v >> 24) as u8
        };
        (0..TILE_LEN).map(|_| [next(), next(), next(), next() | 1]).collect()
    }

    #[test]
    fn looks_are_recognised() {
        let look = |f: &dyn Fn(usize) -> Px| Tile::new((0..TILE_LEN).map(f).collect()).look();
        assert_eq!(look(&|_| [0; 4]), Look::Blank);
        assert_eq!(look(&|_| [9, 8, 7, 200]), Look::Solid([9, 8, 7, 200]));
        assert_eq!(look(&|i| [(i == TILE_LEN - 1) as u8, 0, 0, 255]), Look::Opaque);
        assert_eq!(look(&|i| [0, 0, 0, 255 - (i == TILE_LEN - 1) as u8]), Look::Mixed);
        assert_eq!(look(&|i| [0, 0, 0, (i == TILE_LEN - 1) as u8]), Look::Mixed);
        assert_eq!(look(&|i| [0, 0, 0, (i == 0) as u8]), Look::Mixed);
        assert!(Tile::solid([1, 1, 1, 255]).is_opaque() && !Tile::solid([1, 1, 1, 254]).is_opaque());
        assert!(Tile::solid([0; 4]).is_blank());
    }

    #[test]
    fn packing_keeps_every_pixel() {
        let px = noise(5);
        let t = Tile::new(px.clone());
        let packed = t.packed();
        let store = t.store.as_ref().unwrap();
        store.put_away();
        assert!(store.kept().raw.is_none());
        assert!(t.with(|p| p == px) && store.kept().raw.is_none(), "this does not unpack it for others");
        assert!(t.px()[..] == px[..] && store.kept().raw.is_some());
        assert_eq!(t.get(77), px[77]);
        let back = Tile::unpack(&packed).unwrap();
        assert!(back.same_pixels(&t) && back.id() != t.id());
        assert!(Tile::unpack(&packed[..packed.len() / 2]).is_none());
        assert_eq!(Tile::unpack(&Tile::solid([1, 2, 3, 4]).packed()).unwrap().look(), Look::Solid([1, 2, 3, 4]));
    }

    #[test]
    fn a_saved_tile_stays_small() {
        let px: Vec<Px> = (0..TILE_LEN).map(|i| [(i % 128) as u8, (i / 128) as u8, 9, 255]).collect();
        let t = Tile::new(px.clone());
        t.store.as_ref().unwrap().put_away();
        let (quick, small) = (t.packed(), t.small());
        assert!(small.len() < quick.len() / 2);
        assert!(Arc::ptr_eq(&t.packed(), &small) && Arc::ptr_eq(&t.small(), &small), "packed once, kept once");
        assert!(t.with(|p| p == px) && t.px()[..] == px[..]);
        t.store.as_ref().unwrap().put_away();
        assert!(Arc::ptr_eq(&t.small(), &small));
        assert!(Tile::unpack(&small).unwrap().same_pixels(&t));
        let old = lz4_flex::block::compress(px.as_flattened());
        assert!(Tile::unpack_old(&old).unwrap().same_pixels(&t));
    }

    #[test]
    fn tiles_on_a_shelf_are_read_when_somebody_looks() {
        let path = std::env::temp_dir().join(format!("anima-shelf-{}", std::process::id()));
        let (px, plain) = (noise(9), Tile::solid([5, 6, 7, 255]));
        let (one, two) = (Tile::new(px.clone()).small(), plain.small());
        std::fs::write(&path, [&one[..], &two[..], b"nonsense"].concat()).unwrap();
        let shelf = Arc::new(Shelf::open(&path).unwrap());
        let at = |at: usize, len: usize| Tile::on_shelf(shelf.clone(), at as u64, len as u32);
        let t = at(0, one.len());
        let store = t.store.as_ref().unwrap();
        assert!(t.look.get().is_none());
        assert_eq!((t.look(), t.get(77)), (Look::Mixed, px[77]));
        assert!(store.kept().raw.is_some() && store.kept().packed.is_none());
        store.put_away();
        assert!(store.kept().raw.is_none() && store.kept().packed.is_none(), "it is still on the shelf");
        assert!(t.px()[..] == px[..] && t.with(|p| p == px) && t.same_pixels(&Tile::new(px)));
        assert!(Tile::unpack(&t.small()).unwrap().same_pixels(&t));
        let t = at(one.len(), two.len());
        assert_eq!((t.color(), t.is_opaque(), t.bounds()), (Some([5, 6, 7, 255]), true, tile_rect((0, 0))));
        assert!(t.same_pixels(&plain) && plain.same_pixels(&t) && t.px()[..] == plain.px()[..]);
        // What is damaged or gone is blank and does no harm.
        for t in [at(one.len() + two.len(), 8), at(1 << 40, 100), at(one.len(), 1 << 30)] {
            assert!(t.is_blank() && t.px().iter().all(|p| *p == [0; 4]) && t.bounds().is_empty());
        }
        std::fs::remove_file(&path).unwrap();
        assert_eq!(at(0, one.len()).look(), Look::Mixed, "it stays open");
    }

    #[test]
    fn digests_average_and_know_where_the_paint_is() {
        let mut px = vec![[0; 4]; TILE_LEN];
        for y in 10..20 {
            px[y * TILE_US + 30..y * TILE_US + 50].fill([100, 0, 0, 200]);
        }
        let t = Tile::new(px);
        assert_eq!(t.bounds(), IRect::new(30, 10, 50, 20));
        let d = t.digest();
        assert_eq!(d.small[SMALL + 4], [75, 0, 0, 150], "six of eight rows");
        assert_eq!(d.small[SMALL + 3], [19, 0, 0, 38], "and two of eight columns");
        assert_eq!(d.small[0], [0; 4]);
        assert_eq!(Tile::solid([4, 4, 4, 8]).digest().small[7], [4, 4, 4, 8]);
    }

    #[test]
    fn what_is_not_used_is_put_away() {
        // An attic of its own would be nicer, but there is one for all.
        let old: Vec<Tile> = (0..200).map(|i| Tile::new(noise(i))).collect();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let new: Vec<Tile> = (0..20).map(|i| Tile::new(noise(1000 + i))).collect();
        let before = ATTIC.limit.swap(120 * RAW, Relaxed);
        ATTIC.tidy();
        let ready = |t: &Tile| t.store.as_ref().unwrap().kept().raw.is_some();
        assert!(old.iter().filter(|t| ready(t)).count() < 120);
        ATTIC.limit.store(before, Relaxed);
        assert!(old.iter().enumerate().all(|(i, t)| t.px()[..] == noise(i as u32)[..]));
        assert!(new.iter().enumerate().all(|(i, t)| t.px()[..] == noise(1000 + i as u32)[..]));
    }
}

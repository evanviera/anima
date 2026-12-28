//! Unpacks LZMA and LZMA2, as 7z archives use them.
//!
//! What comes out goes on in pieces, so that no more than the window has to be
//! in memory.

use std::io::{self, Read};

/// The number of bits a chance is kept with, and one half of it.
const BITS: u32 = 11;
const EVEN: u16 = 1 << (BITS - 1);
const STATES: usize = 12;
/// Lengths from this one on share the slots of their distances.
const LEN_STATES: usize = 4;

pub(super) enum Method<'a> {
    Lzma(&'a [u8]),
    Lzma2(&'a [u8]),
}

fn broken() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

/// Unpacks `size` bytes from `from` and hands them on in order.
pub(super) fn unpack(
    method: Method,
    from: impl Read,
    size: u64,
    sink: &mut dyn FnMut(&[u8]) -> io::Result<()>,
) -> io::Result<()> {
    let mut source = Source { from, buf: vec![0; 1 << 16], at: 0, end: 0 };
    match method {
        Method::Lzma(props) => {
            let (first, dict) = props.split_first().ok_or_else(broken)?;
            let dict = u32::from_le_bytes(dict.try_into().map_err(|_| broken())?);
            let mut out = Window::new(dict as u64, size, sink);
            let mut state = State::new(*first)?;
            let mut range = Range::new(&mut source)?;
            state.run(&mut range, &mut out, size)?;
            out.flush()
        }
        Method::Lzma2(props) => {
            let &[dict] = props else { return Err(broken()) };
            let dict = match dict {
                0..40 => (2 | (dict as u64 & 1)) << (dict / 2 + 11),
                40 => u32::MAX as u64,
                _ => return Err(broken()),
            };
            let mut out = Window::new(dict, size, sink);
            lzma2(&mut source, &mut out, size)?;
            out.flush()
        }
    }
}

/// Chunks, each packed or as it is, until a zero.
fn lzma2<R: Read>(source: &mut Source<R>, out: &mut Window, size: u64) -> io::Result<()> {
    let mut state: Option<State> = None;
    let mut done = 0;
    while done < size {
        let control = source.next()?;
        if control == 0 {
            break;
        }
        let word = |s: &mut Source<R>| Ok::<u64, io::Error>((s.next()? as u64) << 8 | s.next()? as u64);
        if control < 0x80 {
            if control > 2 {
                return Err(broken());
            }
            if control == 1 {
                out.restart();
            }
            let n = word(source)? + 1;
            if n > size - done {
                return Err(broken());
            }
            for _ in 0..n {
                out.put(source.next()?)?;
            }
            done += n;
            continue;
        }
        let n = ((control as u64 & 0x1F) << 16) + word(source)? + 1;
        word(source)?;
        let reset = control >> 5 & 3;
        if reset == 3 {
            out.restart();
        }
        if reset >= 2 {
            state = Some(State::new(source.next()?)?);
        }
        let state = state.as_mut().ok_or_else(broken)?;
        if reset == 1 {
            state.reset();
        }
        if n > size - done {
            return Err(broken());
        }
        let mut range = Range::new(source)?;
        state.run(&mut range, out, n)?;
        done += n;
    }
    (done == size).then_some(()).ok_or_else(broken)
}

struct Source<R> {
    from: R,
    buf: Vec<u8>,
    at: usize,
    end: usize,
}

impl<R: Read> Source<R> {
    fn next(&mut self) -> io::Result<u8> {
        if self.at == self.end {
            (self.at, self.end) = (0, self.from.read(&mut self.buf)?);
            if self.end == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        self.at += 1;
        Ok(self.buf[self.at - 1])
    }
}

/// The last of what was unpacked. It only gets as big as there is data.
struct Window<'a> {
    buf: Vec<u8>,
    size: usize,
    at: usize,
    /// What was handed on.
    sent: usize,
    /// How much came since it was last emptied.
    total: u64,
    sink: &'a mut dyn FnMut(&[u8]) -> io::Result<()>,
}

impl<'a> Window<'a> {
    fn new(dict: u64, size: u64, sink: &'a mut dyn FnMut(&[u8]) -> io::Result<()>) -> Self {
        let size = dict.max(1 << 16).min(size).clamp(1, 1 << 31) as usize;
        Window { buf: Vec::new(), size, at: 0, sent: 0, total: 0, sink }
    }

    fn restart(&mut self) {
        self.total = 0;
    }

    fn put(&mut self, b: u8) -> io::Result<()> {
        if self.at < self.buf.len() {
            self.buf[self.at] = b;
        } else {
            self.buf.push(b);
        }
        self.at += 1;
        self.total += 1;
        if self.at == self.size {
            self.flush()?;
            (self.at, self.sent) = (0, 0);
        }
        Ok(())
    }

    /// The byte `back` places back, 1 being the last one.
    fn back(&self, back: usize) -> u8 {
        let i = if back <= self.at { self.at - back } else { self.at + self.size - back };
        self.buf.get(i).copied().unwrap_or(0)
    }

    fn flush(&mut self) -> io::Result<()> {
        (self.sink)(&self.buf[self.sent..self.at])?;
        self.sent = self.at;
        Ok(())
    }
}

/// Reads single yes or no by how likely each is.
struct Range<'a, R> {
    source: &'a mut Source<R>,
    range: u32,
    code: u32,
}

impl<'a, R: Read> Range<'a, R> {
    fn new(source: &'a mut Source<R>) -> io::Result<Self> {
        source.next()?;
        let mut code = 0;
        for _ in 0..4 {
            code = code << 8 | source.next()? as u32;
        }
        Ok(Range { source, range: u32::MAX, code })
    }

    fn fill(&mut self) -> io::Result<()> {
        if self.range < 1 << 24 {
            self.range <<= 8;
            self.code = self.code << 8 | self.source.next()? as u32;
        }
        Ok(())
    }

    fn bit(&mut self, chance: &mut u16) -> io::Result<usize> {
        let bound = (self.range >> BITS) * *chance as u32;
        let bit = if self.code < bound {
            self.range = bound;
            *chance += ((1 << BITS) - *chance) >> 5;
            0
        } else {
            self.range -= bound;
            self.code -= bound;
            *chance -= *chance >> 5;
            1
        };
        self.fill()?;
        Ok(bit)
    }

    /// Bits that are as likely as not.
    fn plain(&mut self, n: u32) -> io::Result<u32> {
        let mut out = 0;
        for _ in 0..n {
            self.range >>= 1;
            let bit = (self.code >= self.range) as u32;
            self.code -= self.range * bit;
            self.fill()?;
            out = out << 1 | bit;
        }
        Ok(out)
    }

    /// `n` bits, the highest first.
    fn tree(&mut self, chances: &mut [u16], n: u32) -> io::Result<usize> {
        let mut m = 1;
        for _ in 0..n {
            m = m << 1 | self.bit(&mut chances[m])?;
        }
        Ok(m - (1 << n))
    }

    /// `n` bits, the lowest first.
    fn tree_back(&mut self, chances: &mut [u16], n: u32) -> io::Result<usize> {
        let (mut m, mut out) = (1, 0);
        for i in 0..n {
            let bit = self.bit(&mut chances[m])?;
            m = m << 1 | bit;
            out |= bit << i;
        }
        Ok(out)
    }
}

/// How long a match is.
struct Length {
    choice: [u16; 2],
    low: [[u16; 8]; 16],
    mid: [[u16; 8]; 16],
    high: [u16; 256],
}

impl Length {
    fn new() -> Self {
        Length { choice: [EVEN; 2], low: [[EVEN; 8]; 16], mid: [[EVEN; 8]; 16], high: [EVEN; 256] }
    }

    fn read<R: Read>(&mut self, range: &mut Range<R>, place: usize) -> io::Result<usize> {
        if range.bit(&mut self.choice[0])? == 0 {
            return range.tree(&mut self.low[place], 3);
        }
        if range.bit(&mut self.choice[1])? == 0 {
            return Ok(8 + range.tree(&mut self.mid[place], 3)?);
        }
        Ok(16 + range.tree(&mut self.high, 8)?)
    }
}

struct State {
    lc: u32,
    lp: u32,
    pb: u32,
    state: usize,
    reps: [u32; 4],
    literal: Vec<u16>,
    is_match: [[u16; 16]; STATES],
    is_rep: [u16; STATES],
    is_rep0: [u16; STATES],
    is_rep1: [u16; STATES],
    is_rep2: [u16; STATES],
    is_long: [[u16; 16]; STATES],
    slots: [[u16; 64]; LEN_STATES],
    far: [u16; 128],
    align: [u16; 16],
    len: Length,
    rep_len: Length,
}

impl State {
    fn new(props: u8) -> io::Result<Self> {
        let (lc, lp, pb) = (props as u32 % 9, props as u32 / 9 % 5, props as u32 / 45);
        if pb > 4 {
            return Err(broken());
        }
        Ok(State {
            lc,
            lp,
            pb,
            state: 0,
            reps: [0; 4],
            literal: vec![EVEN; 0x300 << (lc + lp)],
            is_match: [[EVEN; 16]; STATES],
            is_rep: [EVEN; STATES],
            is_rep0: [EVEN; STATES],
            is_rep1: [EVEN; STATES],
            is_rep2: [EVEN; STATES],
            is_long: [[EVEN; 16]; STATES],
            slots: [[EVEN; 64]; LEN_STATES],
            far: [EVEN; 128],
            align: [EVEN; 16],
            len: Length::new(),
            rep_len: Length::new(),
        })
    }

    fn reset(&mut self) {
        // The numbers are those it was made from.
        let props = (self.pb * 5 + self.lp) * 9 + self.lc;
        if let Ok(new) = State::new(props as u8) {
            *self = new;
        }
    }

    /// Unpacks `size` bytes more.
    fn run<R: Read>(&mut self, range: &mut Range<R>, out: &mut Window, size: u64) -> io::Result<()> {
        let mut left = size;
        while left > 0 {
            let place = out.total as usize & ((1 << self.pb) - 1);
            let state = self.state;
            if range.bit(&mut self.is_match[state][place])? == 0 {
                self.literal(range, out)?;
                left -= 1;
                continue;
            }
            let len = if range.bit(&mut self.is_rep[state])? == 0 {
                self.reps.rotate_right(1);
                let len = self.len.read(range, place)?;
                self.state = if state < 7 { 7 } else { 10 };
                self.reps[0] = self.distance(range, len)?;
                len + 2
            } else {
                let last = range.bit(&mut self.is_rep0[state])? == 0;
                if last && range.bit(&mut self.is_long[state][place])? == 0 {
                    self.state = if state < 7 { 9 } else { 11 };
                    1
                } else {
                    if !last {
                        self.old_distance(range)?;
                    }
                    self.state = if state < 7 { 8 } else { 11 };
                    self.rep_len.read(range, place)? + 2
                }
            };
            let far = self.reps[0] as usize + 1;
            // The end mark is a distance no window has.
            if far as u64 > out.total || far > out.size || len as u64 > left {
                return Err(broken());
            }
            for _ in 0..len {
                out.put(out.back(far))?;
            }
            left -= len as u64;
        }
        Ok(())
    }

    fn literal<R: Read>(&mut self, range: &mut Range<R>, out: &mut Window) -> io::Result<()> {
        let last = if out.total > 0 { out.back(1) as usize } else { 0 };
        let low = out.total as usize & ((1 << self.lp) - 1);
        let set = (low << self.lc) + (last >> (8 - self.lc));
        let chances = &mut self.literal[0x300 * set..0x300 * (set + 1)];
        let mut m = 1;
        if self.state >= 7 {
            // After a match it is unlike the byte that would have followed.
            let mut like = out.back(self.reps[0] as usize + 1) as usize;
            while m < 0x100 {
                let expected = like >> 7 & 1;
                like <<= 1;
                let bit = range.bit(&mut chances[((1 + expected) << 8) + m])?;
                m = m << 1 | bit;
                if expected != bit {
                    break;
                }
            }
        }
        while m < 0x100 {
            m = m << 1 | range.bit(&mut chances[m])?;
        }
        self.state = match self.state {
            0..4 => 0,
            s @ 4..10 => s - 3,
            s => s - 6,
        };
        out.put(m as u8)
    }

    fn distance<R: Read>(&mut self, range: &mut Range<R>, len: usize) -> io::Result<u32> {
        let slot = range.tree(&mut self.slots[len.min(LEN_STATES - 1)], 6)? as u32;
        if slot < 4 {
            return Ok(slot);
        }
        let bits = slot / 2 - 1;
        let base = (2 | (slot & 1)) << bits;
        if slot < 14 {
            let from = (base - slot) as usize;
            return Ok(base + range.tree_back(&mut self.far[from..], bits)? as u32);
        }
        let high = range.plain(bits - 4)? << 4;
        Ok(base.wrapping_add(high).wrapping_add(range.tree_back(&mut self.align, 4)? as u32))
    }

    /// One of the last distances once more, but not the very last. It moves to
    /// the front.
    fn old_distance<R: Read>(&mut self, range: &mut Range<R>) -> io::Result<()> {
        let i = if range.bit(&mut self.is_rep1[self.state])? == 0 {
            1
        } else if range.bit(&mut self.is_rep2[self.state])? == 0 {
            2
        } else {
            3
        };
        self.reps[..=i].rotate_right(1);
        Ok(())
    }
}

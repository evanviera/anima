//! Reads 7z archives, which is what a `.sbpz` is.
//!
//! Storyboard Pro packs its list of files with LZMA and puts the files
//! themselves in as they are, each on its own, so that any one can be read
//! without the others. Archives that were packed again by another program can
//! have many files in one long stream of LZMA2; those are read in one go.
//! Numbers in the list take one to nine bytes; the first says how many follow.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use rayon::prelude::*;

use super::lzma::{unpack, Method};
use super::SbError;

pub(super) const MAGIC: [u8; 6] = [0x37, 0x7A, 0xBC, 0xAF, 0x27, 0x1C];
/// The list of files is never let grow beyond this.
const MAX_LIST: u64 = 1 << 28;
/// Nor is any file in it.
const MAX_FILE: u64 = 1 << 30;
/// Files of a long stream are handed on together once there are this many
/// bytes of them.
const BATCH: usize = 1 << 26;

pub(super) struct Archive {
    path: PathBuf,
    streams: Vec<Stream>,
    /// Those with something in them, in the order of the streams.
    pub files: Vec<Entry>,
}

/// One packed stream and the files in it.
struct Stream {
    /// Where in the archive it is.
    at: u64,
    packed: u64,
    size: u64,
    coder: Coder,
}

#[derive(Clone)]
enum Coder {
    Copy,
    Lzma(Vec<u8>),
    Lzma2(Vec<u8>),
    /// With a password.
    Secret,
    Unknown,
}

pub(super) struct Entry {
    pub name: String,
    stream: usize,
    /// Where in its stream it begins.
    at: u64,
    pub size: u64,
}

fn broken() -> SbError {
    SbError::Broken
}

impl Archive {
    pub(super) fn open(path: &Path) -> Result<Archive, SbError> {
        let mut file = File::open(path)?;
        let mut head = [0; 32];
        file.read_exact(&mut head).map_err(|_| broken())?;
        if head[..6] != MAGIC {
            return Err(SbError::NotOne);
        }
        let number = |at: usize| head[at..at + 8].iter().rev().fold(0, |n, b| n << 8 | *b as u64);
        let (at, size) = (number(12), number(20));
        let whole = file.metadata()?.len();
        let list = at.checked_add(32).filter(|at| at.checked_add(size).is_some_and(|end| end <= whole));
        let at = list.filter(|_| size <= MAX_LIST).ok_or_else(broken)?;
        let mut list = vec![0; size as usize];
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(&mut list)?;

        // The list can be packed itself, more than once even.
        for _ in 0..4 {
            let mut r = List(&list);
            match r.byte()? {
                1 => {
                    let mut out = Archive { path: path.into(), streams: Vec::new(), files: Vec::new() };
                    out.read_list(r, whole)?;
                    return Ok(out);
                }
                0x17 => {
                    let packed = r.streams(whole)?;
                    let stream = packed.streams.first().filter(|s| s.size <= MAX_LIST).ok_or_else(broken)?;
                    let mut raw = Vec::new();
                    stream.read(&file, &mut |part| {
                        raw.extend_from_slice(part);
                        Ok(())
                    })?;
                    list = raw;
                }
                _ => return Err(broken()),
            }
        }
        Err(broken())
    }

    fn read_list(&mut self, mut r: List, whole: u64) -> Result<(), SbError> {
        let mut sizes: Vec<Vec<u64>> = Vec::new();
        loop {
            match r.byte()? {
                0 => return Ok(()),
                // Notes about the archive.
                2 => {
                    while r.byte()? != 0 {
                        r.sized()?;
                    }
                }
                4 => {
                    let all = r.streams(whole)?;
                    (self.streams, sizes) = (all.streams, all.files);
                }
                5 => self.files = r.files(&sizes)?,
                _ => return Err(broken()),
            }
        }
    }

    /// The contents of some files, one or several at a time.
    pub(super) fn read(&self, wanted: &[usize], each: &(dyn Fn(usize, Vec<u8>) + Sync)) -> Result<(), SbError> {
        let mut by_stream: Vec<Vec<usize>> = vec![Vec::new(); self.streams.len()];
        for i in wanted {
            if let Some(f) = self.files.get(*i).filter(|f| f.size <= MAX_FILE) {
                by_stream[f.stream].push(*i);
            }
        }
        by_stream.par_iter_mut().enumerate().filter(|(_, list)| !list.is_empty()).try_for_each(|(s, list)| {
            list.sort_unstable();
            list.dedup();
            self.read_stream(&self.streams[s], list, each)
        })
    }

    fn read_stream(
        &self,
        stream: &Stream,
        list: &[usize],
        each: &(dyn Fn(usize, Vec<u8>) + Sync),
    ) -> Result<(), SbError> {
        let mut file = File::open(&self.path)?;
        if let Coder::Copy = stream.coder {
            for i in list {
                let f = &self.files[*i];
                file.seek(SeekFrom::Start(stream.at + f.at))?;
                let mut data = Vec::new();
                (&file).take(f.size).read_to_end(&mut data)?;
                each(*i, data);
            }
            return Ok(());
        }
        let mut rest = list.iter().peekable();
        let mut batch: Vec<(usize, Vec<u8>)> = Vec::new();
        let (mut pos, mut held) = (0u64, 0);
        let mut current = Vec::new();
        stream
            .read(&file, &mut |mut part| {
                while let (Some(i), false) = (rest.peek(), part.is_empty()) {
                    let f = &self.files[**i];
                    // Up to where it begins, then up to where it ends.
                    let goal = if pos < f.at { f.at } else { f.at + f.size };
                    let (now, later) = part.split_at(part.len().min((goal - pos) as usize));
                    if pos >= f.at {
                        current.extend_from_slice(now);
                    }
                    pos += now.len() as u64;
                    part = later;
                    if pos == f.at + f.size {
                        held += current.len();
                        batch.push((**i, std::mem::take(&mut current)));
                        rest.next();
                    }
                    if held >= BATCH || rest.peek().is_none() {
                        held = 0;
                        std::mem::take(&mut batch).into_par_iter().for_each(|(i, data)| each(i, data));
                    }
                }
                // Nothing after the last file is of interest.
                if rest.peek().is_none() {
                    return Err(io::ErrorKind::Interrupted.into());
                }
                Ok(())
            })
            .or_else(|e| if rest.peek().is_none() { Ok(()) } else { Err(e) })
    }
}

impl Stream {
    fn read(&self, mut file: &File, sink: &mut dyn FnMut(&[u8]) -> io::Result<()>) -> Result<(), SbError> {
        file.seek(SeekFrom::Start(self.at))?;
        let from = file.take(self.packed);
        let method = match &self.coder {
            Coder::Copy => {
                let mut from = from;
                let mut buf = vec![0; 1 << 16];
                loop {
                    let n = from.read(&mut buf)?;
                    if n == 0 {
                        return Ok(());
                    }
                    sink(&buf[..n])?;
                }
            }
            Coder::Lzma(props) => Method::Lzma(props),
            Coder::Lzma2(props) => Method::Lzma2(props),
            Coder::Secret => return Err(SbError::Secret),
            Coder::Unknown => return Err(SbError::Packing),
        };
        unpack(method, from, self.size, sink).map_err(|_| broken())
    }
}

struct Streams {
    streams: Vec<Stream>,
    /// For each stream the sizes of its files.
    files: Vec<Vec<u64>>,
}

/// Goes through the list of an archive.
struct List<'a>(&'a [u8]);

impl<'a> List<'a> {
    fn take(&mut self, n: u64) -> Result<&'a [u8], SbError> {
        let (head, rest) = usize::try_from(n).ok().and_then(|n| self.0.split_at_checked(n)).ok_or_else(broken)?;
        self.0 = rest;
        Ok(head)
    }

    fn byte(&mut self) -> Result<u8, SbError> {
        Ok(self.take(1)?[0])
    }

    fn number(&mut self) -> Result<u64, SbError> {
        let first = self.byte()?;
        let more = first.leading_ones();
        let low = self.take(more as u64)?.iter().rev().fold(0, |n, b| n << 8 | *b as u64);
        let high = if more < 7 { (first as u64 & (0x7F >> more)) << (8 * more) } else { 0 };
        Ok(low | high)
    }

    /// How many things follow. They take some room each.
    fn count(&mut self) -> Result<usize, SbError> {
        let n = self.number()?;
        if n > self.0.len() as u64 {
            return Err(broken());
        }
        Ok(n as usize)
    }

    fn numbers(&mut self, n: usize) -> Result<Vec<u64>, SbError> {
        (0..n).map(|_| self.number()).collect()
    }

    fn sized(&mut self) -> Result<List<'a>, SbError> {
        let n = self.number()?;
        Ok(List(self.take(n)?))
    }

    fn expect(&mut self, what: u8) -> Result<(), SbError> {
        (self.byte()? == what).then_some(()).ok_or_else(broken)
    }

    /// One bit for each of `n`, the highest first.
    fn bits(&mut self, n: usize) -> Result<Vec<bool>, SbError> {
        let bytes = self.take(n.div_ceil(8) as u64)?;
        Ok((0..n).map(|i| bytes[i / 8] >> (7 - i % 8) & 1 == 1).collect())
    }

    /// Checksums of `n` things: a file that is damaged shows when it is read.
    fn checksums(&mut self, n: usize) -> Result<Vec<bool>, SbError> {
        let known = if self.byte()? == 0 { self.bits(n)? } else { vec![true; n] };
        self.take(4 * known.iter().filter(|k| **k).count() as u64)?;
        Ok(known)
    }

    fn streams(&mut self, whole: u64) -> Result<Streams, SbError> {
        let mut out = Streams { streams: Vec::new(), files: Vec::new() };
        let mut packed: Vec<(u64, u64)> = Vec::new();
        let mut summed: Vec<bool> = Vec::new();
        let mut tag = self.byte()?;
        if tag == 6 {
            let mut at = self.number()?.checked_add(32).ok_or_else(broken)?;
            let n = self.count()?;
            loop {
                match self.byte()? {
                    0 => break,
                    9 => {
                        for size in self.numbers(n)? {
                            packed.push((at, size));
                            at = at.checked_add(size).filter(|end| *end <= whole).ok_or_else(broken)?;
                        }
                    }
                    0x0A => drop(self.checksums(n)?),
                    _ => return Err(broken()),
                }
            }
            tag = self.byte()?;
        }
        if tag == 7 {
            self.expect(0x0B)?;
            let n = self.count()?;
            self.expect(0)?;
            let coders = (0..n).map(|_| self.coder()).collect::<Result<Vec<_>, _>>()?;
            self.expect(0x0C)?;
            let mut first = 0;
            for (coder, ins, outs) in coders {
                let size = *self.numbers(outs)?.last().ok_or_else(broken)?;
                let (at, packed) = *packed.get(first).ok_or_else(broken)?;
                first += ins;
                if matches!(coder, Coder::Copy) && size != packed {
                    return Err(broken());
                }
                out.streams.push(Stream { at, packed, size, coder });
            }
            summed = vec![false; n];
            loop {
                match self.byte()? {
                    0 => break,
                    0x0A => summed = self.checksums(n)?,
                    _ => return Err(broken()),
                }
            }
            tag = self.byte()?;
        }
        let mut counts = vec![1; out.streams.len()];
        out.files = out.streams.iter().map(|s| vec![s.size]).collect();
        if tag == 8 {
            tag = self.byte()?;
            if tag == 0x0D {
                for n in &mut counts {
                    *n = self.count()?;
                }
                tag = self.byte()?;
            }
            // The last size of a stream is what is left of it.
            for ((n, stream), files) in counts.iter().zip(&out.streams).zip(&mut out.files) {
                files.clear();
                if *n > 1 && tag != 9 {
                    return Err(broken());
                }
                let mut left = stream.size;
                for _ in 1..*n {
                    let size = self.number()?;
                    left = left.checked_sub(size).ok_or_else(broken)?;
                    files.push(size);
                }
                if *n > 0 {
                    files.push(left);
                }
            }
            if tag == 9 {
                tag = self.byte()?;
            }
            while tag != 0 {
                if tag != 0x0A {
                    return Err(broken());
                }
                let new = counts.iter().zip(&summed).filter(|(n, summed)| **n != 1 || !**summed);
                self.checksums(new.map(|(n, _)| *n).sum())?;
                tag = self.byte()?;
            }
            tag = self.byte()?;
        }
        (tag == 0).then_some(out).ok_or_else(broken)
    }

    /// How a stream is packed, from how many packed ones it is made and how
    /// many sizes are given for it. More than one step is not understood.
    fn coder(&mut self) -> Result<(Coder, usize, usize), SbError> {
        let n = self.count()?;
        let mut coder = Coder::Unknown;
        let (mut ins, mut outs, mut secret) = (0usize, 0usize, false);
        for _ in 0..n {
            let flags = self.byte()?;
            let id = self.take(flags as u64 & 15)?;
            let (i, o) = if flags & 0x10 != 0 { (self.count()?, self.count()?) } else { (1, 1) };
            (ins, outs) = (ins + i, outs + o);
            let props = if flags & 0x20 != 0 { self.sized()?.0 } else { &[] };
            secret |= id == [6, 0xF1, 7, 1];
            coder = match id {
                [0] => Coder::Copy,
                [3, 1, 1] => Coder::Lzma(props.to_vec()),
                [0x21] => Coder::Lzma2(props.to_vec()),
                _ => Coder::Unknown,
            };
        }
        let joints = outs.checked_sub(1).ok_or_else(broken)?;
        self.numbers(2 * joints)?;
        let packed = ins.checked_sub(joints).ok_or_else(broken)?;
        if packed > 1 {
            self.numbers(packed)?;
        }
        if secret {
            coder = Coder::Secret;
        } else if n != 1 {
            coder = Coder::Unknown;
        }
        Ok((coder, packed, outs))
    }

    /// The files that have something in them.
    fn files(&mut self, sizes: &[Vec<u64>]) -> Result<Vec<Entry>, SbError> {
        let n = self.count()?;
        let mut names = Vec::new();
        let mut empty = vec![false; n];
        loop {
            let tag = self.byte()?;
            if tag == 0 {
                break;
            }
            let mut body = self.sized()?;
            match tag {
                0x0E => empty = body.bits(n)?,
                0x11 => {
                    body.expect(0)?;
                    let units: Vec<u16> = body.0.chunks_exact(2).map(|b| u16::from_le_bytes([b[0], b[1]])).collect();
                    names = units.split(|u| *u == 0).take(n).map(String::from_utf16_lossy).collect();
                }
                _ => {}
            }
        }
        let mut places = sizes.iter().enumerate().flat_map(|(stream, sizes)| {
            sizes.iter().scan(0, move |at, size| {
                let entry = (stream, *at, *size);
                *at += size;
                Some(entry)
            })
        });
        let named = names.into_iter().zip(empty).filter(|(_, empty)| !empty);
        Ok(named
            .map_while(|(name, _)| {
                let (stream, at, size) = places.next()?;
                Some(Entry { name: name.replace('\\', "/"), stream, at, size })
            })
            .collect())
    }
}

//! What an `.m4a`, `.mp4` or `.mov` file says about which part of its sound is
//! meant to be heard. Encoders put some silence before it, which has to be left
//! out, or it all comes a little too late.

use std::io::{Read, Seek, SeekFrom};

/// More than this is no list of what is in a file.
const LARGEST: u64 = 1 << 28;

/// The next box in some bytes: what it is, what is in it, and what comes after.
fn next(bytes: &[u8]) -> Option<([u8; 4], &[u8], &[u8])> {
    let kind = bytes.get(4..8)?.try_into().ok()?;
    let (head, len) = match number(bytes, 0, 4)? {
        0 => (8, bytes.len()),
        1 => (16, usize::try_from(number(bytes, 8, 8)?).ok()?),
        n => (8, n as usize),
    };
    Some((kind, bytes.get(head..len)?, &bytes[len..]))
}

fn number(bytes: &[u8], at: usize, len: usize) -> Option<u64> {
    let part = bytes.get(at..at.checked_add(len)?)?;
    Some(part.iter().fold(0, |n, b| n << 8 | *b as u64))
}

/// All boxes of a kind.
fn all<'a>(mut bytes: &'a [u8], kind: &'static [u8; 4]) -> impl Iterator<Item = &'a [u8]> {
    std::iter::from_fn(move || {
        while let Some((k, inside, rest)) = next(bytes) {
            bytes = rest;
            if k == *kind {
                return Some(inside);
            }
        }
        None
    })
}

fn find<'a>(bytes: &'a [u8], path: &[&'static [u8; 4]]) -> Option<&'a [u8]> {
    path.iter().try_fold(bytes, |b, kind| all(b, kind).next())
}

/// The list of what is in the file, which may be at its end.
fn moov(file: &mut (impl Read + Seek + ?Sized)) -> Option<Vec<u8>> {
    let end = file.seek(SeekFrom::End(0)).ok()?;
    let mut at = 0;
    while at + 8 <= end {
        file.seek(SeekFrom::Start(at)).ok()?;
        let mut head = [0; 16];
        let n = 16.min(end - at) as usize;
        file.read_exact(&mut head[..n]).ok()?;
        let (start, len) = match number(&head, 0, 4)? {
            0 => (8, end - at),
            1 => (16, number(&head, 8, 8)?),
            n => (8, n),
        };
        if len < start {
            return None;
        }
        if &head[4..8] == b"moov" {
            let len = (len - start).min(end - at - start);
            let mut out = Vec::new();
            file.seek(SeekFrom::Start(at + start)).ok()?;
            file.take(len.min(LARGEST)).read_to_end(&mut out).ok()?;
            return Some(out);
        }
        at = at.checked_add(len)?;
    }
    None
}

/// Where the sound begins in what is recorded of it, in seconds.
pub fn sound_begins(file: &mut (impl Read + Seek + ?Sized)) -> Option<f64> {
    let moov = moov(file)?;
    let is_sound = |t: &&[u8]| find(t, &[b"mdia", b"hdlr"]).is_some_and(|h| h.get(8..12) == Some(b"soun"));
    let track = all(&moov, b"trak").find(is_sound)?;
    let (times, edits) = (find(track, &[b"mdia", b"mdhd"])?, find(track, &[b"edts", b"elst"])?);
    // Both come with short or long numbers.
    let rate = number(times, if times.first()? == &1 { 20 } else { 12 }, 4).filter(|r| *r > 0)?;
    let (size, at, len) = if edits.first()? == &1 { (20, 8, 8) } else { (12, 4, 4) };
    let nothing = u64::MAX >> (64 - 8 * len);
    let count = number(edits, 4, 4)?.min(edits.len() as u64) as usize;
    let begins = |i: usize| number(edits, 8 + i * size + at, len);
    let first = (0..count).map_while(begins).find(|b| *b != nothing)?;
    Some(first as f64 / rate as f64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn a_box(kind: &[u8; 4], inside: &[&[u8]]) -> Vec<u8> {
        let inside = inside.concat();
        [&(inside.len() as u32 + 8).to_be_bytes()[..], kind, &inside].concat()
    }
    /// A track with an edit that starts at `from`, in 48000ths of a second.
    fn track(kind: &[u8; 4], from: i32) -> Vec<u8> {
        let times = [&[0; 12][..], &48_000u32.to_be_bytes(), &[0; 8]].concat();
        let media = a_box(b"mdia", &[&a_box(b"mdhd", &[&times]), &a_box(b"hdlr", &[&[0; 8], kind, &[0; 12]])]);
        let mut edits = vec![0, 0, 0, 0, 0, 0, 0, 2];
        for start in [-1, from] {
            edits.extend([&[0, 0, 0, 9][..], &start.to_be_bytes(), &[0, 1, 0, 0]].concat());
        }
        a_box(b"trak", &[&a_box(b"edts", &[&a_box(b"elst", &[&edits])]), &media])
    }

    #[test]
    fn a_file_says_where_its_sound_begins() {
        let moov = a_box(b"moov", &[&track(b"vide", 7), &track(b"soun", 1024)]);
        let file = [a_box(b"ftyp", &[b"M4A "]), a_box(b"mdat", &[&[5; 99]]), moov].concat();
        assert_eq!(sound_begins(&mut Cursor::new(&file)), Some(1024.0 / 48_000.0));
        // Files of other kinds and damaged ones say nothing, and do no harm.
        assert_eq!(sound_begins(&mut Cursor::new(b"RIFF0000WAVEfmt 0000")), None);
        for i in 0..file.len() {
            sound_begins(&mut Cursor::new(&file[..i]));
            for v in [0, 1, 255] {
                let mut bad = file.clone();
                bad[i] = v;
                sound_begins(&mut Cursor::new(&bad));
            }
        }
    }
}

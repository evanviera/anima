//! Lists that are too long to take up memory all the time, such as the sound of
//! a whole film.

use bytemuck::Pod;
use memmap2::Mmap;
use std::fs::File;
use std::io::{Read, Seek, Write};
use std::marker::PhantomData;
use std::ops::Deref;

/// From this many bytes on a list lives in a file.
const LARGE: usize = 4 << 20;

/// A list that nobody changes any more. A long one is kept in a file without a
/// name, which is gone with it. The system reads what is needed, and can forget
/// it again when memory is short.
pub enum Big<T> {
    Memory(Vec<T>),
    /// The file is closed after the memory that shows it is gone.
    File(Mmap, File, PhantomData<T>),
}

impl<T: Pod> Big<T> {
    pub fn new(list: Vec<T>) -> Big<T> {
        let mut all = Growing::default();
        all.add(&list);
        // It is there already if no file could be made.
        all.end()
    }
}

/// A long list while it is made, bit by bit. It goes to its file on the way, so
/// that never all of it is in memory.
pub struct Growing<T> {
    list: Vec<T>,
    file: Option<File>,
    len: usize,
    /// The disk is, so the rest stays in memory.
    full: bool,
}

impl<T> Default for Growing<T> {
    fn default() -> Self {
        Growing { list: Vec::new(), file: None, len: 0, full: false }
    }
}

impl<T: Pod> Growing<T> {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn add(&mut self, items: &[T]) {
        self.len += items.len();
        self.list.extend_from_slice(items);
        if self.list.len() * size_of::<T>() >= LARGE && !self.full {
            self.put_down();
        }
    }

    /// Moves what is in memory to the file. If that does not work, it stays.
    fn put_down(&mut self) {
        let file = match self.file.take() {
            Some(f) => Ok(f),
            None => tempfile::tempfile(),
        };
        let Ok(mut file) = file else {
            self.full = true;
            return;
        };
        let in_file = self.len > self.list.len();
        self.full = file.write_all(bytemuck::cast_slice(&self.list)).is_err();
        if !self.full {
            self.list.clear();
        }
        self.file = (in_file || !self.full).then_some(file);
    }

    pub fn end(mut self) -> Big<T> {
        if self.file.is_some() && !self.full {
            self.put_down();
        }
        let Some(mut file) = self.file else {
            self.list.shrink_to_fit();
            return Big::Memory(self.list);
        };
        // SAFETY: the file has no name, so nobody else can change it or make it
        // shorter while it is seen as memory.
        let map = unsafe { Mmap::map(&file) };
        match map {
            Ok(map) if self.list.is_empty() && map.len() == self.len * size_of::<T>() => {
                Big::File(map, file, PhantomData)
            }
            // The disk is full: the first part is in the file, and the rest here.
            _ => {
                let mut bytes = vec![0; (self.len - self.list.len()) * size_of::<T>()];
                let _ = file.rewind().and_then(|()| file.read_exact(&mut bytes));
                let mut all: Vec<T> = bytemuck::pod_collect_to_vec(&bytes);
                all.append(&mut self.list);
                Big::Memory(all)
            }
        }
    }
}

impl<T: Pod> Deref for Big<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        match self {
            Big::Memory(list) => list,
            Big::File(map, ..) => bytemuck::cast_slice(map),
        }
    }
}

impl<T> Default for Big<T> {
    fn default() -> Self {
        Big::Memory(Vec::new())
    }
}

impl<T> std::fmt::Debug for Big<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Big::Memory(list) => write!(f, "{} in memory", list.len()),
            Big::File(map, ..) => write!(f, "{} bytes in a file", map.len()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_lists_are_the_same_in_a_file() {
        let list: Vec<[i16; 2]> = (0..LARGE as i64 / 4 + 5).map(|i| [i as i16, !(i as i16)]).collect();
        let short = Big::new(list[..9].to_vec());
        assert!(matches!(short, Big::Memory(_)) && *short == list[..9]);
        let long = Big::new(list.clone());
        assert!(matches!(long, Big::File(..)) && *long == list[..]);
        assert!(Big::<[i16; 2]>::default().is_empty() && Big::new(Vec::<[i16; 2]>::new()).is_empty());
        // Bit by bit, and never much of it in memory.
        let mut all = Growing::default();
        for part in list.chunks(70_001) {
            all.add(part);
            assert!(all.list.len() * 4 < LARGE + 70_001 * 4);
        }
        assert_eq!(all.len(), list.len());
        assert!(*all.end() == list[..]);
    }
}

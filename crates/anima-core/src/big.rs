//! Lists that are too long to take up memory all the time, such as the sound of
//! a whole film.

use bytemuck::Pod;
use memmap2::Mmap;
use std::fs::File;
use std::io::Write;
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
    pub fn new(mut list: Vec<T>) -> Big<T> {
        let bytes: &[u8] = bytemuck::cast_slice(&list);
        if bytes.len() >= LARGE {
            if let Ok((map, file)) = in_file(bytes) {
                return Big::File(map, file, PhantomData);
            }
        }
        list.shrink_to_fit();
        Big::Memory(list)
    }
}

fn in_file(bytes: &[u8]) -> std::io::Result<(Mmap, File)> {
    let mut file = tempfile::tempfile()?;
    file.write_all(bytes)?;
    // SAFETY: the file has no name, so nobody else can change it or make it
    // shorter while it is seen as memory.
    let map = unsafe { Mmap::map(&file) }?;
    Ok((map, file))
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
    }
}

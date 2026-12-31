//! The fonts that are installed on this computer, for titles.

use harfrust::font::{attribute::Style, Font};
use harfrust::font::{Blob, TableFunction};
use harfrust::Tag;
use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, LazyLock, Mutex, OnceLock};

/// One style of a font family.
#[derive(Clone, Debug, PartialEq)]
pub struct Face {
    pub family: String,
    /// "Bold Italic", for instance.
    pub style: String,
    weight: f32,
    italic: bool,
    path: PathBuf,
    index: u32,
    /// One of the styles of a variable font.
    instance: Option<u32>,
}

/// Families that make a good first title, best first.
const LIKED: [&str; 7] =
    ["Helvetica Neue", "Avenir Next", "Segoe UI", "Inter", "Arial", "DejaVu Sans", "Liberation Sans"];

static ALL: OnceLock<Vec<Face>> = OnceLock::new();

/// All of them, by family and weight. Takes a moment the first time.
pub fn all() -> &'static [Face] {
    ALL.get_or_init(|| {
        let mut files = Vec::new();
        folders().iter().for_each(|d| list(d, 0, &mut files));
        // On threads of its own. One of those that draw pictures would do others
        // of them while it waits, and those with a title would wait for it.
        let next = AtomicUsize::new(0);
        let some = || {
            let more = std::iter::from_fn(|| {
                let i = next.fetch_add(1, Ordering::Relaxed);
                Some((i, faces(files.get(i)?)))
            });
            more.collect::<Vec<_>>()
        };
        let mut read: Vec<(usize, Vec<Face>)> = std::thread::scope(|s| {
            let count = std::thread::available_parallelism().map_or(4, |n| n.get()).clamp(1, 8);
            let threads: Vec<_> = (0..count).map(|_| s.spawn(some)).collect();
            threads.into_iter().flat_map(|t| t.join().unwrap_or_default()).collect()
        });
        read.sort_by_key(|r| r.0);
        let mut out: Vec<Face> = read.into_iter().flat_map(|r| r.1).collect();
        // Those that start with a dot are for the system itself.
        out.retain(|f| !f.family.is_empty() && !f.family.starts_with('.'));
        let key = |f: &Face| (f.family.to_lowercase(), f.italic, f.weight as i32, f.style.clone());
        out.sort_by_cached_key(key);
        out.dedup_by(|a, b| a.family == b.family && a.style == b.style);
        out
    })
}

/// The same if they are known already.
pub fn known() -> Option<&'static [Face]> {
    ALL.get().map(|v| &v[..])
}

/// Family and style to begin with.
pub fn first_choice() -> (String, String) {
    let all = all();
    let family = LIKED.iter().find(|n| all.iter().any(|f| f.family == **n));
    family
        .map(|n| (n.to_string(), nearest(all, n, "Bold").map_or(String::new(), |f| f.style.clone())))
        .unwrap_or_default()
}

fn folders() -> Vec<PathBuf> {
    let var = |n: &str| std::env::var_os(n).map(PathBuf::from).filter(|p| p.is_absolute());
    let home = var("HOME");
    let at_home = |p: &str| home.as_ref().map(|h| h.join(p));
    let mut out: Vec<Option<PathBuf>> = Vec::new();
    if cfg!(target_os = "macos") {
        out.extend(["/System/Library/Fonts", "/Library/Fonts"].map(|p| Some(p.into())));
        out.push(at_home("Library/Fonts"));
    } else if cfg!(target_os = "windows") {
        out.push(Some(var("WINDIR").unwrap_or_else(|| "C:\\Windows".into()).join("Fonts")));
        out.push(var("LOCALAPPDATA").map(|p| p.join("Microsoft\\Windows\\Fonts")));
    } else {
        out.extend(["/usr/share/fonts", "/usr/local/share/fonts"].map(|p| Some(p.into())));
        out.extend([at_home(".local/share/fonts"), at_home(".fonts")]);
    }
    out.into_iter().flatten().collect()
}

fn list(dir: &Path, depth: u32, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let path = e.path();
        let font =
            path.extension().is_some_and(|x| ["ttf", "otf", "ttc", "otc"].iter().any(|k| x.eq_ignore_ascii_case(k)));
        if font {
            out.push(path);
        } else if depth < 5 && path.is_dir() {
            list(&path, depth + 1, out);
        }
    }
}

/// What a font file says about itself, without reading all of it: some are
/// larger than a hundred megabytes.
fn faces(path: &Path) -> Vec<Face> {
    let read = || -> Option<Vec<Face>> {
        let mut f = std::fs::File::open(path).ok()?;
        let mut part = |at: u64, len: usize| -> Option<Vec<u8>> {
            f.seek(SeekFrom::Start(at)).ok()?;
            let mut v = Vec::new();
            (&mut f).take(len as u64).read_to_end(&mut v).ok()?;
            (v.len() == len).then_some(v)
        };
        let u32_at = |v: &[u8], i: usize| v.get(i..i + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()));
        let head = part(0, 12)?;
        let starts: Vec<u32> = if &head[..4] == b"ttcf" {
            let n = u32_at(&head, 8)?.min(64) as usize;
            let list = part(12, n * 4)?;
            (0..n).filter_map(|i| u32_at(&list, i * 4)).collect()
        } else {
            vec![0]
        };
        let mut out = Vec::new();
        for (index, start) in starts.into_iter().enumerate() {
            let head = part(start as u64, 12)?;
            let n = u16::from_be_bytes([head[4], head[5]]).min(200) as usize;
            let list = part(start as u64 + 12, n * 16)?;
            let mut tables: HashMap<[u8; 4], Vec<u8>> = HashMap::new();
            for t in list.chunks_exact(16) {
                let tag: [u8; 4] = t[..4].try_into().unwrap();
                if [b"name", b"OS/2", b"head", b"post", b"fvar", b"maxp"].contains(&&tag) {
                    let len = (u32_at(t, 12)? as usize).min(1 << 20);
                    tables.extend(part(u32_at(t, 8)? as u64, len).map(|v| (tag, v)));
                }
            }
            out.extend(describe(tables, path, index as u32));
        }
        Some(out)
    };
    read().unwrap_or_default()
}

fn describe(tables: HashMap<[u8; 4], Vec<u8>>, path: &Path, index: u32) -> Vec<Face> {
    let get = move |tag: Tag| tables.get(&tag.to_be_bytes()).map(|v| Blob::from(v.clone()));
    let Some(font) = Font::new(TableFunction::new(Arc::new(get)), 0) else { return Vec::new() };
    let names = font.names();
    let name = |id: u16| -> Option<String> {
        let n = names.get(id.into())?.english_or_first()?;
        Some(n.name().chars().filter(|c| !c.is_control()).collect::<String>().trim().to_owned())
    };
    let family = name(16).or_else(|| name(1)).unwrap_or_default();
    let a = font.default_attributes();
    let face = Face {
        family,
        style: name(17).or_else(|| name(2)).unwrap_or_else(|| "Regular".into()),
        weight: a.weight.value(),
        italic: a.style != Style::Normal,
        path: path.to_owned(),
        index,
        instance: None,
    };
    let mut out: Vec<Face> = Vec::new();
    for i in font.named_instances().iter().take(200) {
        let Some(style) = name(i.subfamily_name().to_u16()).filter(|s| !s.is_empty()) else { continue };
        let a = harfrust::font::attribute::Attributes::from_named_instance(&font, i.index());
        out.push(Face { style, weight: a.weight.value(), instance: Some(i.index()), ..face.clone() });
    }
    if out.is_empty() {
        out.push(face);
    }
    out
}

/// The face with this style, or the one that is most like it.
fn nearest<'a>(all: &'a [Face], family: &str, style: &str) -> Option<&'a Face> {
    let of = || all.iter().filter(|f| f.family == family);
    if let Some(f) = of().find(|f| f.style.eq_ignore_ascii_case(style)) {
        return Some(f);
    }
    let low = style.to_lowercase();
    let italic = low.contains("italic") || low.contains("oblique");
    let weight = match &low {
        s if s.contains("black") || s.contains("heavy") => 900.0,
        s if s.contains("bold") => 700.0,
        s if s.contains("light") || s.contains("thin") => 300.0,
        _ => 400.0,
    };
    of().min_by_key(|f| ((f.weight - weight).abs() as i32, f.italic != italic))
}

/// The font that is always there, and those for signs it does not have.
fn built_in() -> &'static [Font] {
    static FONTS: LazyLock<Vec<Font>> = LazyLock::new(|| {
        use epaint_default_fonts as f;
        [f::UBUNTU_LIGHT, f::HACK_REGULAR].into_iter().filter_map(|b| Font::new(b, 0)).collect()
    });
    &FONTS
}

/// Families with the signs of many languages, which most systems have some of.
const WIDE: [&str; 14] = [
    "Hiragino Sans",
    "PingFang SC",
    "Apple SD Gothic Neo",
    "Arial Unicode MS",
    "Apple Symbols",
    "Yu Gothic",
    "Microsoft YaHei",
    "Malgun Gothic",
    "Segoe UI",
    "Segoe UI Symbol",
    "Noto Sans CJK JP",
    "Noto Sans",
    "IPAPGothic",
    "DejaVu Sans",
];

/// An installed font. The ones used last stay open.
fn open(family: &str, style: &str) -> Option<Font> {
    static OPEN: LazyLock<Mutex<Vec<((String, String), Option<Font>)>>> = LazyLock::new(Default::default);
    let key = (family.to_owned(), style.to_owned());
    // Before anybody has to wait for the list of open ones.
    let all = all();
    let mut open = OPEN.lock().unwrap();
    if let Some(o) = open.iter().find(|o| o.0 == key) {
        return o.1.clone();
    }
    let load = |f: &Face| -> Option<Font> {
        let font = Font::new(std::fs::read(&f.path).ok()?, f.index)?;
        Some(match f.instance {
            Some(i) => font.instance_builder().named_instance(i).build(),
            None => font,
        })
    };
    if open.len() >= 32 {
        open.remove(0);
    }
    let font = nearest(all, family, style).and_then(load);
    open.push((key, font.clone()));
    font
}

/// The font with this name, then others for signs in the text that it does not
/// have. Never empty.
pub(super) fn chain(family: &str, style: &str, text: &str) -> Vec<Font> {
    let mut out = Vec::new();
    if !family.is_empty() {
        out.extend(open(family, style));
    }
    out.extend(built_in().iter().cloned());
    let has = |f: &Font, c: char| f.charmap().map_unicode(c).is_some();
    let mut missing: Vec<char> = text.chars().filter(|c| !c.is_control() && !out.iter().any(|f| has(f, *c))).collect();
    for family in WIDE {
        if missing.is_empty() {
            break;
        }
        if let Some(f) = open(family, style).filter(|f| missing.iter().any(|c| has(f, *c))) {
            missing.retain(|c| !has(&f, *c));
            out.push(f);
        }
    }
    out
}

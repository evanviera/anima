//! Every file here is made by the test itself.

use super::archive::Archive;
use super::*;
use crate::image::Px;
use std::io::Write;
use std::path::PathBuf;

const RED: [u8; 4] = [255, 0, 0, 255];
const BLUE: [u8; 4] = [0, 0, 255, 255];
const GREEN: [u8; 4] = [0, 200, 0, 255];

// ----------------------------------------------------------------- drawings

fn cat(parts: &[&[u8]]) -> Vec<u8> {
    parts.concat()
}

fn chunk(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    cat(&[tag, &(body.len() as u32).to_le_bytes(), body])
}

fn doubles(v: &[f64]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}

fn floats(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// A fill on one side of a stroke, written out.
fn fill(colour: u64, place: [f64; 6]) -> Vec<u8> {
    let c = cat(&[&[1], &doubles(&place), &colour.to_le_bytes(), &[0], &u64::MAX.to_le_bytes()]);
    cat(&[&[1, 0, 0], &chunk(b"TGCO", &c)])
}

/// Number `n` of what was written out before, or no fill at all.
fn known(n: u32) -> Vec<u8> {
    cat(&[&[0], &n.to_le_bytes()])
}

fn points(list: &[(bool, f32, f32)]) -> Vec<u8> {
    let mut bits = vec![0; list.len().div_ceil(8)];
    for (i, _) in list.iter().enumerate().filter(|(_, p)| p.0) {
        bits[i / 8] |= 1 << (i % 8);
    }
    let at: Vec<f32> = list.iter().flat_map(|p| [p.1, p.2]).collect();
    cat(&[&[1], &chunk(b"TGBP", &cat(&[&(list.len() as u32).to_le_bytes(), &bits, &floats(&at)]))])
}

fn stroke(style: &[u8], curve: &[u8], more: &[u8]) -> Vec<u8> {
    chunk(b"TGVS", &cat(&[&chunk(b"TGSD", style), curve, more]))
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Vec<u8> {
    points(&[(true, x, y), (true, x + w, y), (true, x + w, y + h), (true, x, y + h), (true, x, y)])
}

fn shape(colour: u64, x: f32, y: f32, w: f32, h: f32) -> Vec<u8> {
    let side = fill(colour, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    stroke(&cat(&[&[0], &side, &known(0)]), &rect(x, y, w, h), &[])
}

fn art(groups: &[&[Vec<u8>]]) -> Vec<u8> {
    let mut out = cat(&[&[0, 1], &(groups.len() as u32).to_le_bytes()]);
    for g in groups {
        out.extend([0; 4]);
        out.extend(chunk(b"TGLY", &cat(&[&[0, 0], &(g.len() as u32).to_le_bytes(), &g.concat()])));
    }
    out.push(0);
    out
}

fn palette(colours: &[(u64, &[u8; 4], Vec<u8>)]) -> Vec<u8> {
    let mut out = (colours.len() as u32).to_le_bytes().to_vec();
    for (id, tag, body) in colours {
        let name = cat(&[&1u32.to_le_bytes(), &[b'x', 0], &id.to_le_bytes()]);
        out.extend(cat(&[&0x79u16.to_le_bytes(), &[0; 4], &chunk(tag, body), &chunk(b"TCID", &name)]));
    }
    out
}

fn colours() -> Vec<u8> {
    palette(&[(1, b"TCSC", RED.into()), (2, b"TCSC", BLUE.into()), (3, b"TCSC", GREEN.into())])
}

/// A drawing with these pieces, packed or not, and what comes after them.
fn tvg(pieces: &[(&[u8; 4], Vec<u8>)], pack: bool, after: &[u8]) -> Vec<u8> {
    let mut body = cat(&[b"TVCI", b"UNCO", &3u32.to_le_bytes(), b"abc"]);
    for (tag, piece) in pieces {
        if pack {
            let mut z = flate2::write::ZlibEncoder::new(Vec::new(), Default::default());
            z.write_all(piece).unwrap();
            let z = cat(&[&(piece.len() as u32).to_le_bytes(), &z.finish().unwrap()]);
            body.extend(cat(&[*tag, b"ZLIB", &(z.len() as u32).to_le_bytes(), &z]));
        } else {
            body.extend(cat(&[*tag, b"UNCO", &(piece.len() as u32).to_le_bytes(), piece]));
        }
    }
    cat(&[b"OTVGfull", &[0; 12], &chunk(b"CERT", &[9; 5]), &chunk(b"UNCO", &body), after])
}

/// One rectangle, in units of drawings around the middle of the picture.
fn drawing(colour: u64, x: f32, y: f32, w: f32, h: f32) -> Vec<u8> {
    tvg(&[(b"tCAA", art(&[&[shape(colour, x, y, w, h)]])), (b"TPAL", colours())], true, &[])
}

/// As the part with the bitmaps writes things down.
fn piece(tag: &[u8; 4], body: &[u8]) -> Vec<u8> {
    let len = (body.len() as u32).to_le_bytes();
    let given = (0..4).fold(0, |m, i| m | ((len[i] != 0) as u8) << i);
    let len: Vec<u8> = len.into_iter().filter(|b| *b != 0).collect();
    cat(&[tag, &[given], &len, body])
}

fn area(a: [i32; 4]) -> Vec<u8> {
    let part: Vec<u8> = a.iter().flat_map(|v| v.to_le_bytes()).collect();
    piece(b"TBBH", &cat(&[&piece(b"TBBD", &[32]), &piece(b"TBBC", &part), &piece(b"TBBA", &part)]))
}

/// A drawing of a bitmap layer with one tile, moved by a matrix.
fn bitmap(at: [i32; 4], colour: Px, per_unit: f64, moved: Option<[f64; 6]>) -> Vec<u8> {
    let [r, g, b, a] = colour;
    let tile = image::RgbaImage::from_pixel(at[2] as u32, at[3] as u32, image::Rgba([g, r, a, b]));
    let mut png = Vec::new();
    tile.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let tile = cat(&[&[1], &area(at), &1u32.to_le_bytes(), &(png.len() as u64).to_le_bytes(), &png]);
    let list = cat(&[&area(at), &256u32.to_le_bytes(), &[0], &piece(b"TBBM", &tile), &[1]]);
    let board = piece(b"TBBB", &cat(&[&2u32.to_le_bytes(), &piece(b"TBTB", &list)]));
    let matrix = moved.map_or(vec![1], |m| cat(&[&[0], &doubles(&m)]));
    let layer = cat(&[
        &piece(b"TGBR", &per_unit.to_le_bytes()),
        &piece(b"TGBM", &matrix),
        &piece(b"TGBB", &cat(&[&[1], &board])),
    ]);
    let node = cat(&[&1u32.to_le_bytes(), &4u32.to_le_bytes(), &[1], &piece(b"TGBL", &layer)]);
    let all = piece(b"TGBG", &cat(&[&[1], &1u32.to_le_bytes(), &piece(b"TGND", &node)]));
    let lab = cat(&[b"TLAB", b"UNCO", &(all.len() as u64).to_le_bytes(), &all]);
    let table = cat(&[&1u32.to_le_bytes(), b"tCAA", &[0; 4], &2u32.to_le_bytes(), b"TLAB", &[0; 8]]);
    let after = cat(&[b"TTOC", &table, b"UNCO", &(lab.len() as u64).to_le_bytes(), &lab]);
    tvg(&[(b"tCAA", vec![0, 0, 0])], false, &after)
}

/// Two units of a drawing are a pixel, and its middle is that of the picture.
fn half() -> Affine {
    Affine([0.5, 0.0, 0.0, -0.5, 50.0, 50.0])
}

fn painted(data: &[u8]) -> Image {
    let (image, cut) = paint::paint(&tvg::read(data).unwrap(), &half(), IRect::new(0, 0, 100, 100));
    assert!(!cut);
    image
}

fn near(a: Px, b: Px) -> bool {
    (0..4).all(|c| a[c].abs_diff(b[c]) <= 2)
}

#[test]
fn shapes_are_filled_and_edges_are_soft() {
    for pack in [false, true] {
        // The second shape names the fill of the first, on its other side.
        let hole = stroke(&cat(&[&[0], &known(0), &known(1)]), &rect(-20.0, -20.0, 40.0, 40.0), &[]);
        let ring = [shape(1, -40.0, -40.0, 80.0, 81.0), hole];
        let data = tvg(&[(b"TPAL", colours()), (b"tCAA", art(&[&ring]))], pack, &[]);
        let image = painted(&data);
        assert_eq!(image.get(35, 50), RED);
        assert_eq!(image.get(50, 50), [0; 4]);
        assert_eq!(image.get(20, 50), [0; 4]);
        // Its upper edge is in the middle of a pixel.
        assert!(near(image.get(35, 29), [128, 0, 0, 128]), "{:?}", image.get(35, 29));
    }
}

#[test]
fn neighbours_leave_no_gap_and_art_is_drawn_in_its_order() {
    // Two of one colour share an edge in the middle of a pixel.
    let two = [shape(1, -40.0, -40.0, 41.0, 80.0), shape(1, 1.0, -40.0, 39.0, 80.0)];
    let over = [shape(2, -10.0, -10.0, 20.0, 20.0)];
    let data = tvg(&[(b"tLAA", art(&[&over])), (b"tCAA", art(&[&two])), (b"TPAL", colours())], true, &[]);
    let image = painted(&data);
    assert_eq!(image.get(50, 35), RED, "no seam");
    assert_eq!(image.get(50, 50), BLUE, "lines are over colour");
}

#[test]
fn curves_are_round() {
    // A circle of four curves with a radius of 60 units.
    let k = 60.0 * 0.552_284_8;
    let r = 60.0;
    let mut list = vec![(true, r, 0.0)];
    for (x, y) in [(1.0, 0.0), (0.0, 1.0), (-1.0, 0.0), (0.0, -1.0f32)] {
        let (nx, ny) = (-y, x);
        list.push((false, x * r + nx * k, y * r + ny * k));
        list.push((false, nx * r + x * k, ny * r + y * k));
        list.push((true, nx * r, ny * r));
    }
    let side = fill(1, [1.0, 0.0, 0.0, 1.0, 0.0, 0.0]);
    let circle = stroke(&cat(&[&[0], &side, &known(0)]), &points(&list), &[]);
    let image = painted(&tvg(&[(b"tCAA", art(&[&[circle]])), (b"TPAL", colours())], true, &[]));
    let sum: f64 = (0..100).flat_map(|y| (0..100).map(move |x| (x, y))).map(|(x, y)| image.get(x, y)[3] as f64).sum();
    let want = std::f64::consts::PI * 30.0 * 30.0;
    // Drawn with straight lines that keep within a twentieth of a pixel.
    assert!((sum / 255.0 - want).abs() < 6.0, "{} instead of {want}", sum / 255.0);
}

#[test]
fn pencil_lines_have_their_thickness() {
    let style = cat(&[&[4], &20f32.to_le_bytes(), &2u64.to_le_bytes(), &known(0), &known(0)]);
    let line = points(&[(true, -40.0, 0.0), (true, 40.0, 0.0)]);
    // Even at first, then half as thick from the middle on.
    let side = |w: f32| floats(&[w, 0.0, w, 0.0, w]);
    let knot = |at: f32, w: f32| cat(&[&at.to_le_bytes(), &side(w), &side(w)]);
    let list = cat(&[&3u32.to_le_bytes(), &knot(0.0, 20.0), &knot(0.5, 20.0), &knot(1.0, 0.0)]);
    let ends = cat(&[&0f32.to_le_bytes(), &[0; 8], &1f32.to_le_bytes()]);
    let profile = chunk(b"tGTB", &cat(&[&[1], &7i32.to_le_bytes(), &[0, 0], &list, &[0; 5], &ends]));
    for (more, thin) in [(vec![], false), (profile, true)] {
        let data = tvg(&[(b"tLAA", art(&[&[stroke(&style, &line, &more)]])), (b"TPAL", colours())], true, &[]);
        let image = painted(&data);
        assert_eq!(image.get(40, 50), BLUE);
        assert_eq!(image.get(40, 10), [0; 4]);
        // Round at its start.
        assert!(image.get(27, 50)[3] > 200 || thin);
        let high = |x: i32| (0..100).map(|y| image.get(x, y)[3] as f64 / 255.0).sum::<f64>();
        if thin {
            assert!(high(66) < high(40) * 0.6, "{} {}", high(66), high(40));
        } else {
            assert!((high(40) - 10.0).abs() < 0.3 && (high(66) - 10.0).abs() < 0.3, "{}", high(40));
        }
    }
}

#[test]
fn gradients_and_pictures_fill_shapes() {
    let stops = |list: &[(f64, [u8; 4])]| {
        let list: Vec<Vec<u8>> = list.iter().map(|(at, c)| cat(&[&at.to_le_bytes(), c])).collect();
        cat(&[&(list.len() as u32).to_le_bytes(), &list.concat()])
    };
    // The first row of a picture is the topmost.
    let rows = cat(&[&RED, &BLUE, &GREEN, &[255, 255, 255, 102]]);
    let head = cat(&[&[0; 5], &2u32.to_le_bytes(), &2u32.to_le_bytes(), &32u16.to_le_bytes(), &[0; 4]]);
    let inks = palette(&[(5, b"TCGC", stops(&[(0.0, RED), (1.0, BLUE)])), (6, b"TCTC", cat(&[&head, &rows]))]);
    let with = |id: u64, place: [f64; 6]| {
        let style = cat(&[&[0], &fill(id, place), &known(0)]);
        let one = stroke(&style, &rect(-80.0, -80.0, 160.0, 160.0), &[]);
        painted(&tvg(&[(b"tCAA", art(&[&[one]])), (b"TPAL", inks.clone())], true, &[]))
    };
    let image = with(6, [160.0, 0.0, 0.0, 160.0, -80.0, -80.0]);
    assert!(near(image.get(15, 15), RED) && near(image.get(85, 15), BLUE), "{:?}", image.get(15, 15));
    assert!(near(image.get(15, 85), GREEN));
    // White that is only partly there, and not brighter than that.
    assert!(near(image.get(85, 85), [102; 4]), "{:?}", image.get(85, 85));
    let image = with(5, [160.0, 0.0, 0.0, 160.0, -80.0, -80.0]);
    let (a, b) = (image.get(20, 50), image.get(80, 50));
    assert!(a != b && a[3] == 255 && b[3] == 255, "{a:?} {b:?}");
}

#[test]
fn bitmaps_are_put_where_they_belong() {
    // One pixel of the bitmap is one of the picture, and its y goes down.
    let data = bitmap([10, -30, 20, 10], [255, 0, 0, 255], 0.5, None);
    let image = painted(&data);
    assert_eq!(image.get(60, 20), RED);
    assert_eq!(image.get(79, 29), RED);
    for (x, y) in [(59, 20), (60, 19), (80, 29), (79, 30)] {
        assert_eq!(image.get(x, y), [0; 4], "{x} {y}");
    }
    let moved = bitmap([10, -30, 20, 10], [0, 0, 255, 255], 0.5, Some([1.0, 0.0, 5.0, 0.0, 1.0, 7.0]));
    let image = painted(&moved);
    assert_eq!(image.get(65, 27), BLUE);
    assert_eq!(image.get(64, 27), [0; 4]);
}

#[test]
fn damaged_drawings_are_refused_without_a_panic() {
    let style = cat(&[&[4], &20f32.to_le_bytes(), &2u64.to_le_bytes(), &known(0), &known(0)]);
    let line = stroke(&style, &points(&[(true, -40.0, 0.0), (true, 40.0, 0.0)]), &[]);
    let good = tvg(&[(b"tCAA", art(&[&[shape(1, 0.0, 0.0, 9.0, 9.0), line]])), (b"TPAL", colours())], false, &[]);
    for data in [good, bitmap([0, 0, 4, 4], [9, 9, 9, 255], 1.0, None)] {
        for n in 0..data.len() {
            if let Ok(d) = tvg::read(&data[..n]) {
                paint::paint(&d, &half(), IRect::new(0, 0, 100, 100));
            }
            for v in [0, 1, 0x7F, 0xFF] {
                let mut bad = data.clone();
                bad[n] = v;
                if let Ok(d) = tvg::read(&bad) {
                    paint::paint(&d, &half(), IRect::new(0, 0, 100, 100));
                }
            }
        }
    }
}

// ----------------------------------------------------------------- archives

/// 24 times `… sheep jump over … fences, `, packed by another program.
fn sheep() -> Vec<u8> {
    (0..24).flat_map(|i| format!("{i} sheep jump over {} fences, ", i * i % 7).into_bytes()).collect()
}

const SHEEP: &str = "0018080ae6e9b2c9b1a31ab6945506e85114e638756cb05e400eb3ca41b838c539f5e3a0140b1b8f2e41f98de6dca\
    2680f66207189c7ec4c9f5f0f54c5d155410868091dced5fb93d4b240c414654c6036cc2a5924b9e3e91b974bb816a14b2d678ae33f999a8a46\
    6d570ccf88fce00ec9c7fff19d4cf8";
const SHEEP_2: &str = "e002ad00715d0018080ae6e9b2c9b1a31ab6945506e85114e638756cb05e400eb3ca41b838c539f5e3a0140b1b8f2e4\
    1f98de6dca2680f66207189c7ec4c9f5f0f54c5d155410868091dced5fb93d4b240c414654c6036cc2a5924b9e3e91b974bb816a14b2d678ae3\
    3f999a8a466d570ccf88fcb609130000";

fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text.bytes().filter_map(|b| (b as char).to_digit(16)).map(|d| d as u8).collect();
    digits.chunks_exact(2).map(|d| d[0] << 4 | d[1]).collect()
}

/// A stream of an archive: how it is packed, its bytes, and its files.
struct Packed<'a> {
    coder: &'a [u8],
    data: Vec<u8>,
    files: Vec<(&'a str, u64)>,
}

fn number(v: u64) -> Vec<u8> {
    if v < 0x80 {
        return vec![v as u8];
    }
    cat(&[&[0xFF], &v.to_le_bytes()])
}

fn seven(streams: &[Packed]) -> Vec<u8> {
    let all = |f: &dyn Fn(&Packed) -> Vec<u8>| streams.iter().flat_map(f).collect::<Vec<u8>>();
    let n = number(streams.len() as u64);
    let size = |s: &Packed| s.files.iter().map(|f| f.1).sum::<u64>();
    let pack = cat(&[&[6, 0], &n, &[9], &all(&|s| number(s.data.len() as u64)), &[0]]);
    let folders = cat(&[&[7, 0x0B], &n, &[0], &all(&|s| s.coder.to_vec()), &[0x0C], &all(&|s| number(size(s))), &[0]]);
    let inner = all(&|s| s.files[..s.files.len() - 1].iter().flat_map(|f| number(f.1)).collect());
    let parts = cat(&[&[8, 0x0D], &all(&|s| number(s.files.len() as u64)), &[9], &inner, &[0]]);
    let names =
        all(&|s| s.files.iter().flat_map(|f| f.0.encode_utf16().chain([0])).flat_map(u16::to_le_bytes).collect());
    // The first entry is the folder, which has nothing in it.
    let names = cat(&[&[0], b"d\0i\0r\0\0\0", &names]);
    let count = 1 + streams.iter().map(|s| s.files.len()).sum::<usize>();
    let mut empty = vec![0; count.div_ceil(8)];
    empty[0] = 0x80;
    let entries = cat(&[&number(names.len() as u64), &names, &[0x0E], &number(empty.len() as u64), &empty]);
    let files = cat(&[&[5], &number(count as u64), &[0x11], &entries, &[0]]);
    let list = cat(&[&[1, 4], &pack, &folders, &parts, &[0], &files, &[0]]);
    let data = all(&|s| s.data.clone());
    let head = cat(&[&(data.len() as u64).to_le_bytes(), &(list.len() as u64).to_le_bytes(), &[0; 4]]);
    cat(&[&archive::MAGIC, &[0, 4], &[0; 4], &head, &data, &list])
}

const COPY: &[u8] = &[1, 1, 0];

/// A folder of its own for a test, gone when it is over.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Folder {
        let path = std::env::temp_dir().join(format!("anima-board-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&path).unwrap();
        Folder(path)
    }
    fn put(&self, name: &str, data: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, data).unwrap();
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).ok();
    }
}

fn contents(path: &Path) -> Result<BTreeMap<String, Vec<u8>>, SbError> {
    let archive = Archive::open(path)?;
    let out = Mutex::new(BTreeMap::new());
    let all: Vec<usize> = (0..archive.files.len()).collect();
    archive.read(&all, &|i, data| {
        out.lock().unwrap().insert(archive.files[i].name.clone(), data);
    })?;
    Ok(out.into_inner().unwrap())
}

#[test]
fn archives_of_every_kind_are_unpacked() {
    let dir = Folder::new("kinds");
    let lzma = cat(&[&[1, 0x23, 3, 1, 1, 5, 0x5D], &(1u32 << 16).to_le_bytes()]);
    let split = |files: [&'static str; 3]| vec![(files[0], 100), (files[1], 0), (files[2], 586)];
    // The second kind begins with a part that is not packed.
    let plain = cat(&[&[1, 0, 4], b"hello", &hex(SHEEP_2)]);
    let data = seven(&[
        Packed { coder: COPY, data: b"as it is".into(), files: vec![("dir/a", 8)] },
        Packed { coder: &lzma, data: hex(SHEEP), files: split(["dir/b", "dir/c", "dir/d"]) },
        Packed { coder: &[1, 0x21, 0x21, 1, 8], data: plain, files: vec![("dir/e", 5), ("dir/f", 686)] },
    ]);
    let got = contents(&dir.put("all.7z", &data)).unwrap();
    assert_eq!(got["dir/a"], b"as it is");
    assert_eq!(got["dir/b"], sheep()[..100]);
    assert_eq!(got["dir/c"], b"");
    assert_eq!(got["dir/d"], sheep()[100..]);
    assert_eq!(got["dir/e"], b"hello");
    assert_eq!(got["dir/f"], sheep());

    // Cut off or changed anywhere, it is an error or another text, no more.
    for n in 0..data.len() {
        contents(&dir.put("cut.7z", &data[..n])).unwrap_err();
        for v in [0, 1, 0x7F, 0xFF] {
            let mut bad = data.clone();
            bad[n] = v;
            let _ = contents(&dir.put("bad.7z", &bad));
        }
    }
    let secret = [1, 0x24, 6, 0xF1, 7, 1, 1, 0];
    let locked = seven(&[Packed { coder: &secret, data: vec![0; 16], files: vec![("x", 16)] }]);
    assert!(matches!(contents(&dir.put("locked.7z", &locked)), Err(SbError::Secret)));
    let strange = seven(&[Packed { coder: &[1, 3, 4, 1, 8], data: vec![0; 16], files: vec![("x", 16)] }]);
    assert!(matches!(contents(&dir.put("strange.7z", &strange)), Err(SbError::Packing)));
}

// ------------------------------------------------------------------- boards

/// A module of a scene. `more` are its values, `off` whether it is disabled.
fn module(kind: &str, name: &str, more: &str, off: bool) -> String {
    let off = if off { r#"<options><disabled val="true"/></options>"# } else { "" };
    format!(r#"<module type="{kind}" name="{name}"><attrs>{more}</attrs>{off}</module>"#)
}

fn scene(id: &str, columns: &str, modules: &str, links: &[(&str, &str)], metas: &str) -> String {
    let links: String = links.iter().map(|(a, by)| format!(r#"<link in="{a}" out="{by}"/>"#)).collect();
    format!(
        r#"<scene id="{id}"><columns>{columns}</columns><rootgroup><nodeslist>{modules}</nodeslist>
        <linkedlist>{links}</linkedlist></rootgroup><metas>{metas}</metas></scene>"#
    )
}

/// A column that shows other scenes one after another: their ids and lengths.
fn follow(list: &[(&str, u32)]) -> String {
    let mut at = 0;
    let seqs = list.iter().map(|(id, len)| {
        at += len;
        format!(r#"<warpSeq exposures="{}-{at}" id="{id}" start="1" end="{len}"/>"#, at + 1 - len)
    });
    format!(r#"<column type="0" name="seq">{}</column>"#, seqs.collect::<String>())
}

/// The layers of a panel, the topmost first: name, drawing and more values.
fn panel(id: &str, layers: &[(&str, &str, &str)], more: (&str, &str), links: &[(&str, &str)]) -> String {
    let mut columns = more.0.to_owned();
    let mut modules = more.1.to_owned();
    for (i, (name, drawing, values)) in layers.iter().enumerate() {
        columns +=
            &format!(r#"<column type="0" name="c{i}"><elementSeq exposures="1-99" val="{drawing}" id="7"/></column>"#);
        let values = format!(r#"<drawing><element col="c{i}"/></drawing>{values}"#);
        modules += &module("READ", name, &values, false);
    }
    scene(id, &columns, &modules, links, "")
}

fn keys(name: &str, list: &[(u32, f64)]) -> String {
    let list: String = list
        .iter()
        .map(|(x, y)| format!(r#"<pt constSeg="false" x="{x}" y="{y}" lx="{x}" ly="{y}" rx="{x}" ry="{y}"/>"#))
        .collect();
    format!(r#"<column type="3" name="{name}"><points>{list}</points></column>"#)
}

fn named(name: &str) -> String {
    format!(r#"<meta type="sceneInfo"><sceneInfo name="{name}"/></meta>"#)
}

/// 100 by 75 pixels, where a drawing has 50 units to a pixel and the board one
/// for 3.125 of them.
fn project(scenes: &[String]) -> String {
    format!(
        r#"<?xml version="1.0"?><project><elements><element id="7" elementName="D" elementFolder="D"
        rootFolder="elements"/></elements><options><framerate val="12"/><resolution size="100,75"/>
        <metrics numberOfUnitsX="24" numberOfUnitsY="24" unitAspectRatioX="4" unitAspectRatioY="3"/></options>
        <timeline><scene id="top"/></timeline><scenes>{}</scenes></project>"#,
        scenes.concat()
    )
}

fn imported(name: &str, board: &str, drawings: &[(&str, Vec<u8>)]) -> Result<Import, SbError> {
    let dir = Folder::new(name);
    for (n, data) in drawings {
        dir.put(&format!("elements/D/D-{n}.tvg"), data);
    }
    open(&dir.put("My film.sboard", board.as_bytes()), &Progress::default())
}

fn seen(shot: &Shot, frame: u32, at: (i32, i32)) -> Px {
    let area = IRect::new(at.0, at.1, at.0 + 1, at.1 + 1);
    crate::render::flatten(&crate::render::steps(&shot.layers, frame, &[], &|_| None), area, None)[0]
}

fn drawings() -> Vec<(&'static str, Vec<u8>)> {
    vec![
        ("red", drawing(1, -500.0, -500.0, 1000.0, 1000.0)),
        ("blue", drawing(2, 0.0, 0.0, 1000.0, 1000.0)),
        ("green", drawing(3, -250.0, -250.0, 500.0, 500.0)),
    ]
}

#[test]
fn scenes_become_shots_and_panels_follow_each_other() {
    let board = project(&[
        scene("top", &follow(&[("s1", 10), ("s2", 4)]), "", &[], ""),
        scene("s1", &follow(&[("p1", 4), ("p2", 6)]), "", &[], &named("1 &amp; 2")),
        scene("s2", &follow(&[("p3", 4)]), "", &[], &named("3")),
        panel("p1", &[("Ink", "blue", ""), ("Paper", "red", "")], ("", ""), &[]),
        panel("p2", &[("Paper", "red", r#"<opacity val="50"/>"#)], ("", ""), &[]),
        panel("p3", &[("Lost", "gone", ""), ("Paper", "red", "")], ("", ""), &[]),
    ]);
    let got = imported("panels", &board, &drawings()).unwrap();
    let p = &got.project;
    assert_eq!((p.width, p.height, p.fps, p.name.as_str()), (100, 75, 12.0, "My film"));
    let names: Vec<&str> = p.shots.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(names, ["1 & 2", "3"]);
    assert_eq!((p.shots[0].len(), p.shots[1].len()), (10, 4));
    let shot = &p.shots[0];
    let layers: Vec<&str> = shot.layers.iter().map(|l| l.name.as_str()).collect();
    assert_eq!(layers, ["Paper", "Ink"], "from the bottom up");
    // One drawing that is held, and another that is only there at first.
    assert_eq!(shot.layers[0].instances.len(), 1);
    assert_eq!(seen(shot, 0, (45, 40)), RED);
    assert_eq!(seen(shot, 3, (55, 30)), BLUE);
    assert!(near(seen(shot, 4, (55, 30)), [128, 0, 0, 128]), "{:?}", seen(shot, 4, (55, 30)));
    // Ten pixels to each side of the middle, and no more.
    assert_eq!(seen(shot, 0, (39, 40)), [0; 4]);
    assert_eq!(seen(shot, 0, (40, 40)), RED);
    let lost = got.notes.iter().any(|n| n.contains("could not be read") && n.contains("3 (1)"));
    assert!(lost, "{:?}", got.notes);
}

#[test]
fn groups_keep_their_place_and_the_order_of_their_links() {
    let group = module("PEG", "Group", r#"<position><x val="1"/></position>"#, false);
    let top = module("READ", "Top", r#"<drawing><element col="c9"/></drawing>"#, true);
    let extra = r#"<column type="0" name="c9"><elementSeq exposures="1-9" val="blue" id="7"/></column>"#;
    // In the list the lower one of the group comes first, and both come after
    // what is below the group.
    let layers = [("Below", "red", ""), ("Second", "red", ""), ("First", "green", "")];
    let board = project(&[
        scene("top", &follow(&[("s", 5)]), "", &[], ""),
        scene("s", &follow(&[("p", 5)]), "", &[], &named("1")),
        panel("p", &layers, (extra, &format!("{top}{group}")), &[("First", "Group"), ("Second", "Group")]),
    ]);
    let got = imported("groups", &board, &drawings()).unwrap();
    let shot = &got.project.shots[0];
    let list: Vec<_> = shot.layers.iter().map(|l| (l.name.as_str(), l.depth, l.folder, l.visible)).collect();
    let want = [
        ("Below", 0, false, true),
        ("Second", 1, false, true),
        ("First", 1, false, true),
        ("Group", 0, true, true),
        ("Top", 0, false, false),
    ];
    assert_eq!(list, want);
    // The group is moved to the right: one unit of the board across is 3750 /
    // 24 * 4 / 3 of a drawing, which is 4.17 pixels.
    assert_eq!(seen(shot, 0, (56, 37)), GREEN);
    assert_eq!(seen(shot, 0, (62, 30)), RED);
    assert_eq!(seen(shot, 0, (66, 30)), [0; 4]);
}

#[test]
fn layers_and_cameras_move() {
    // Straight across, 24 units in eight frames; it eases in at the end.
    let path = |handle: &str| {
        format!(
            r#"<column type="2" name="path"><path3D><points><pt val="0,0,0" lockedInTime="1"/>
            <pt val="6,0,0" lockedInTime="5"/><pt val="12,0,0" lockedInTime="9"/></points></path3D><velocity><points>
            <pt x="1" y="0" lx="1" ly="0" rx="1" ry="0"/><pt x="5" y="0.3" lx="5" ly="0.3" rx="5" ry="0.3"/>
            <pt x="9" y="1" {handle} rx="9" ry="1"/></points></velocity></column>"#
        )
    };
    let peg = r#"<position><attr3dpath col="path"/></position><scale><separate val="false"/><xy val="1"/></scale>"#;
    let camera = module("CAMERA", "Camera", "", false) + &module("PEG", "Camera-Peg", peg, false);
    let turn = r#"<rotation><anglez col="turn"/></rotation>"#;
    let board = |handle: &str| {
        project(&[
            scene("top", &follow(&[("s", 9)]), "", &[], ""),
            scene("s", &(follow(&[("p", 9)]) + &path(handle)), &camera, &[("Camera", "Camera-Peg")], &named("1")),
            panel("p", &[("Wheel", "red", turn)], (&keys("turn", &[(1, 0.0), (9, 80.0)]), ""), &[]),
        ])
    };
    let got = imported("moves", &board(r#"lx="9" ly="1""#), &drawings()).unwrap();
    let shot = &got.project.shots[0];
    let x = |f| shot.camera.at(f).x;
    // The keys are reached in time, whatever the other curve says.
    let unit = 100.0 / 24.0;
    for (frame, units) in [(0, 0.0), (2, 3.0), (4, 6.0), (6, 9.0), (8, 12.0)] {
        assert!((x(frame) - units * unit).abs() < 0.3, "{frame}: {} {}", x(frame), units * unit);
    }
    let turned = shot.layers[0].motion.curve(Channel::Turn);
    let turns = [turned.at(0.0), turned.at(4.0), turned.at(8.0)];
    assert!(turns.iter().zip([0.0, -40.0, -80.0]).all(|(a, b)| (a - b).abs() < 0.1), "{turns:?}");
    assert_eq!(shot.layers[0].instances.len(), 1, "one drawing that turns");
    // With a handle it is further on the way than without.
    let eased = imported("eases", &board(r#"lx="5" ly="1""#), &drawings()).unwrap();
    assert!(eased.project.shots[0].camera.at(6).x > x(6) + 2.0);
}

#[test]
fn eased_paths_start_and_stop_gently() {
    let peg = r#"<position><attr3dpath col="path"/></position>"#;
    let camera = module("CAMERA", "Camera", "", false) + &module("PEG", "Camera-Peg", peg, false);
    // How far the camera is on its way in some frames, from 0 to 1.
    let gone = |first: &str, last: &str, frames: [i32; 4]| {
        let path = format!(
            r#"<column type="2" name="path"><path3D><points><pt val="0,0,0" lockedInTime="1"/>
            <pt val="12,0,0" lockedInTime="62"/></points></path3D><velocity><points>
            <pt x="1" y="0" constSeg="false" {first}/><pt x="62" y="1" constSeg="false" {last}/></points></velocity></column>"#
        );
        let board = project(&[
            scene("top", &follow(&[("s", 62)]), "", &[], ""),
            scene("s", &(follow(&[("p", 62)]) + &path), &camera, &[("Camera", "Camera-Peg")], &named("1")),
            panel("p", &[("Wheel", "red", "")], ("", ""), &[]),
        ]);
        let got = imported("eased", &board, &drawings()).unwrap();
        let camera = &got.project.shots[0].camera;
        frames.map(|f| (camera.at(f).x - camera.at(0).x) as f64 / (camera.at(61).x - camera.at(0).x) as f64)
    };
    let near = |a: [f64; 4], b: [f64; 4]| assert!((0..4).all(|i| (a[i] - b[i]).abs() < 0.003), "{a:?} {b:?}");
    let (none, stop) = (r#"easeIn="0,0" easeOut="0,180""#, r#"easeIn="0,0" easeOut="24,180""#);
    near(gone(none, none, [0, 15, 30, 61]), [0.0, 0.2459, 0.4918, 1.0]);
    near(gone(none, stop, [0, 37, 48, 61]), [0.0, 0.8222, 0.9718, 1.0]);
    // The same the other way round, and what points away from the path is nothing.
    let start = r#"easeIn="24,0" easeOut="9,180""#;
    near(gone(start, r#"easeIn="62,0" easeOut="0,180""#, [0, 13, 24, 61]), [0.0, 0.0282, 0.1778, 1.0]);
    // More than there is time for: half for each.
    near(gone(r#"easeIn="80,0""#, r#"easeOut="80,180""#, [0, 15, 46, 61]), [0.0, 0.0595, 0.9405, 1.0]);
}

#[test]
fn dissolves_and_captions_are_kept() {
    let cuts = r#"<column type="0" name="seq"><warpSeq exposures="1-10" id="a" start="1" end="10"/>
        <transitionSeq exposures="7-10" type="Wipe"/><warpSeq exposures="7-20" id="b" start="1" end="14"/></column>"#;
    let titles = r#"<scenePanelInfoFieldList><field id="f1" name="Dialogue"/></scenePanelInfoFieldList>"#;
    let text = "&lt;html&gt;&lt;body&gt;&lt;p&gt;Look &lt;b&gt;there&lt;/b&gt;!&lt;/p&gt;&lt;/body&gt;&lt;/html&gt;";
    let caption = format!(r#"<meta><infoFields><field id="f1" value="{text}"/></infoFields></meta>"#);
    let layer = r#"<column type="0" name="c"><elementSeq exposures="1-99" val="red" id="7"/></column>"#;
    let read = module("READ", "A", r#"<drawing><element col="c"/></drawing>"#, false);
    let board = project(&[
        scene("top", cuts, "", &[], ""),
        scene("a", &follow(&[("p", 10)]), "", &[], &named("1")),
        scene("b", &follow(&[("p", 14)]), "", &[], &named("2")),
        scene("p", layer, &read, &[], &caption),
    ])
    .replace("<options>", &format!("<metas><meta>{titles}</meta></metas><options>"));
    let got = imported("cuts", &board, &drawings()).unwrap();
    let mut p = got.project;
    let cut = p.film_mut();
    let strips: Vec<_> = cut.video[0].strips.iter().map(|s| (s.start, s.len, s.from, s.dissolve)).collect();
    assert_eq!(strips, [(0, 8, 0.0, 0), (8, 12, 2.0, 4)]);
    let markers: Vec<_> = cut.markers.iter().map(|m| (m.frame, m.name.as_str())).collect();
    assert_eq!(markers, [(0, "Dialogue: Look there!"), (6, "Dialogue: Look there!")]);
    assert!(got.notes.iter().any(|n| n.contains("Wipe")), "{:?}", got.notes);
}

#[test]
fn packed_projects_open_like_folders() {
    let board = project(&[
        scene("top", &follow(&[("s", 5)]), "", &[], ""),
        scene("s", &follow(&[("p", 5)]), "", &[], &named("1")),
        panel("p", &[("A", "red", "")], ("", ""), &[]),
    ]);
    let red = drawing(1, -500.0, -500.0, 1000.0, 1000.0);
    let dir = Folder::new("packed");
    let pack = |name: &'static str, data: &[u8]| Packed {
        coder: COPY,
        data: data.into(),
        files: vec![(name, data.len() as u64)],
    };
    // An older version of the board is in there as well.
    let packed = seven(&[
        pack("Film/Film 9.sboard", b"<project/>"),
        pack("Film/Film.sboard", board.as_bytes()),
        pack("Film/elements/D/D-red.tvg", &red),
    ]);
    let file = dir.put("Film.sbpz", &packed);
    dir.put("Film/Film.sboard", board.as_bytes());
    dir.put("Film/elements/D/D-red.tvg", &red);
    let folder = dir.0.join("Film");
    assert!(is_folder(&folder) && !is_folder(&dir.0));
    let progress = Progress::default();
    for path in [&file, &folder, &folder.join("Film.sboard")] {
        let got = open(path, &progress).unwrap();
        assert_eq!(got.project.name, "Film");
        assert_eq!(seen(&got.project.shots[0], 0, (50, 37)), RED);
        assert!(got.notes.is_empty(), "{:?}", got.notes);
    }
    progress.cancel.store(true, Ordering::Relaxed);
    assert!(matches!(open(&file, &progress), Err(SbError::Cancelled)));
    let other = dir.put("other.sbpz", b"just a text that is longer than the head of an archive");
    assert!(matches!(open(&other, &Progress::default()), Err(SbError::NotOne)));
}

#[test]
fn odd_boards_do_no_harm() {
    // Pegs in a ring, a scene inside of itself, times that go backwards.
    let ring = module("PEG", "A", "", false) + &module("PEG", "B", "", false);
    let odd = project(&[
        scene("top", &follow(&[("s", 5), ("top", 3), ("none", 2)]), "", &[], ""),
        scene("s", &follow(&[("s", 5), ("p", 9)]), "", &[], ""),
        panel("p", &[("L", "red", ""), ("M", "red", "")], ("", &ring), &[("A", "B"), ("B", "A"), ("L", "A")]),
    ]);
    let got = imported("odd", &odd, &drawings()).unwrap();
    assert_eq!(got.project.shots[0].name, "1");
    assert!(matches!(imported("none", &project(&[scene("top", "", "", &[], "")]), &[]), Err(SbError::Empty)));
    assert!(matches!(imported("page", "<html></html>", &[]), Err(SbError::NotOne)));
    assert!(matches!(imported("text", "nothing at all", &[]), Err(SbError::Broken)));
    // Cut off anywhere.
    for n in (0..odd.len()).step_by(7).filter(|n| odd.is_char_boundary(*n)) {
        let _ = imported("cut", &odd[..n], &[]);
    }
    // Numbers beyond all reason.
    for (from, to) in [
        ("100,75", "4000000000,4000000000"),
        ("100,75", "0,0"),
        (r#"framerate val="12""#, r#"framerate val="-1e300""#),
        (r#"numberOfUnitsX="24""#, r#"numberOfUnitsX="1e-300""#),
        (r#"exposures="1-99""#, r#"exposures="1-4294967295""#),
        (r#"exposures="1-5" id="s""#, r#"exposures="1-4294967295" id="s""#),
    ] {
        assert!(odd.contains(from), "{from}");
        let _ = imported("huge", &odd.replace(from, to), &drawings());
    }
}

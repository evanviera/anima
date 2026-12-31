//! Pictures and movies in and out.

use crate::color::unpremultiply;
use crate::comp;
use crate::doc::{Instance, Layer, Project};
use crate::film;
use crate::geom::IRect;
use crate::image::{Image, Px};
use crate::sound::{Bits, Mix, Stem};
use image::ImageEncoder;
use rayon::prelude::*;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;

/// Shared with the UI thread while an export runs in the background.
#[derive(Default)]
pub struct Progress {
    pub done: AtomicU32,
    pub total: AtomicU32,
    pub cancel: AtomicBool,
}

impl Progress {
    pub(crate) fn step(&self) -> Result<(), String> {
        self.done.fetch_add(1, Ordering::Relaxed);
        if self.cancel.load(Ordering::Relaxed) {
            Err("Export cancelled".into())
        } else {
            Ok(())
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Range {
    Shot(usize),
    /// All shots in their order.
    Project,
    /// The film as it was edited, or the part of it between its marks.
    Film,
}

/// A picture to export: a frame of a shot, or one of the film.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Still {
    Shot(usize, u32),
    Film(u32),
}

/// Every picture in playback order.
fn frames(p: &Project, range: Range) -> Vec<Still> {
    let shots = match range {
        Range::Shot(i) => i..i + 1,
        Range::Project => 0..p.shots.len(),
        Range::Film => return p.film().range().map(Still::Film).collect(),
    };
    shots.flat_map(|s| p.shots[s].range().map(move |f| Still::Shot(s, f))).collect()
}

/// Straight-alpha bytes of one frame.
pub fn frame_rgba(p: &Project, still: Still, background: bool) -> Vec<u8> {
    let mut px = match still {
        Still::Shot(shot, frame) => comp::final_px(p, &p.shots[shot], frame, background),
        Still::Film(frame) => film::final_px(p, &p.film(), frame, background),
    };
    px.iter_mut().for_each(|p| *p = unpremultiply(*p));
    px.into_flattened()
}

/// Lets go of the movies in the film when an export is over.
pub(crate) struct Movies<'a>(pub &'a Project);

impl Drop for Movies<'_> {
    fn drop(&mut self) {
        self.0.movies().iter().for_each(|m| m.close());
        self.0.loaded_scenes().iter().for_each(|l| l.project.movies().iter().for_each(|m| m.close()));
    }
}

/// How many frames to work out side by side. Looks need a lot of memory for
/// each of them, and use all processors for one frame anyway.
pub(crate) fn at_once(p: &Project, range: Range, most: usize) -> usize {
    let mut plain = p.shots.iter().all(|s| comp::is_plain(p, s));
    if plain && range != Range::Film {
        return most;
    }
    plain &= p.loaded_scenes().iter().all(|l| l.project.shots.iter().all(|s| comp::is_plain(&l.project, s)));
    let frame = p.width as usize * p.height as usize * 16;
    most.min(((1usize << 30) / (frame * if plain { 4 } else { 8 })).clamp(1, 8))
}

pub fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) -> Result<(), String> {
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let f = std::io::BufWriter::new(std::fs::File::create(path).map_err(|e| err(&e))?);
    PngEncoder::new_with_quality(f, CompressionType::Fast, FilterType::Adaptive)
        .write_image(rgba, w, h, image::ExtendedColorType::Rgba8)
        .map_err(|e| err(&e))
}

/// A single picture, and nothing after it.
pub fn export_only(p: &Project, still: Still, background: bool, path: &Path) -> Result<(), String> {
    let _movies = Movies(p);
    export_frame(p, still, background, path)
}

fn export_frame(p: &Project, still: Still, background: bool, path: &Path) -> Result<(), String> {
    write_png(path, p.width, p.height, &frame_rgba(p, still, background))
}

/// Writes `prefix.0001.png`, `prefix.0002.png`, ... into `dir`.
pub fn export_sequence(
    p: &Project,
    range: Range,
    background: bool,
    dir: &Path,
    prefix: &str,
    progress: &Progress,
) -> Result<(), String> {
    let list = frames(p, range);
    progress.total.store(list.len() as u32, Ordering::Relaxed);
    let list: Vec<_> = list.into_iter().enumerate().collect();
    let _movies = Movies(p);
    for chunk in list.chunks(at_once(p, range, list.len()).max(1)) {
        chunk.par_iter().try_for_each(|(i, still)| {
            let path = dir.join(format!("{prefix}.{:04}.png", i + 1));
            export_frame(p, *still, background, &path)?;
            progress.step()
        })?;
    }
    Ok(())
}

pub fn export_gif(p: &Project, range: Range, path: &Path, progress: &Progress) -> Result<(), String> {
    use image::codecs::gif::{GifEncoder, Repeat};
    let list = frames(p, range);
    progress.total.store(list.len() as u32, Ordering::Relaxed);
    // What was there before stays until all of the new one is.
    let part = Temporary(path.with_extension("part.gif"));
    let f = std::fs::File::create(&part.0).map_err(|e| e.to_string())?;
    let mut enc = GifEncoder::new_with_speed(std::io::BufWriter::new(f), 10);
    enc.set_repeat(Repeat::Infinite).map_err(|e| e.to_string())?;
    let _movies = Movies(p);
    for (i, still) in list.into_iter().enumerate() {
        let delay = image::Delay::from_numer_denom_ms(gif_delay(i, p.fps) * 10, 1);
        let buf = image::RgbaImage::from_raw(p.width, p.height, frame_rgba(p, still, true)).unwrap();
        enc.encode_frame(image::Frame::from_parts(buf, 0, 0, delay)).map_err(|e| e.to_string())?;
        progress.step()?;
    }
    drop(enc);
    std::fs::rename(&part.0, path).map_err(|e| format!("{}: {e}", path.display()))
}

/// How long a frame of a GIF stays, in hundredths of a second. They are not all
/// the same, or it would run too fast. Many programs do not believe in less
/// than two.
fn gif_delay(frame: usize, fps: f32) -> u32 {
    let at = |i: usize| (i as f64 * 100.0 / fps as f64).round() as u32;
    (at(frame + 1) - at(frame)).max(2)
}

/// Where to look for ffmpeg. Programs started from the macOS Finder do not get
/// the PATH of the shell, so the folders of the package managers are listed.
const FFMPEG: &[&str] = if cfg!(target_os = "macos") {
    &["ffmpeg", "/opt/homebrew/bin/ffmpeg", "/usr/local/bin/ffmpeg", "/opt/local/bin/ffmpeg"]
} else {
    &["ffmpeg"]
};

fn find_program<'a>(places: &[&'a str]) -> Option<&'a str> {
    places.iter().copied().find(|name| {
        let mut cmd = program(name);
        cmd.arg("-version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        cmd.status().is_ok_and(|s| s.success())
    })
}

/// A program to start, without a window of its own on Windows.
pub fn program(name: &str) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(name);
    #[cfg(windows)]
    std::os::windows::process::CommandExt::creation_flags(&mut cmd, 0x0800_0000);
    cmd
}

/// How to start ffmpeg. Remembered once it was found.
pub fn ffmpeg() -> Result<&'static str, String> {
    static FOUND: std::sync::OnceLock<&str> = std::sync::OnceLock::new();
    if let Some(f) = FOUND.get() {
        return Ok(f);
    }
    let f = find_program(FFMPEG).ok_or("ffmpeg is not installed")?;
    Ok(FOUND.get_or_init(|| f))
}

/// True if ffmpeg is installed.
pub fn has_ffmpeg() -> bool {
    ffmpeg().is_ok()
}

/// Writes colours down the way players expect them of HD movies.
const HD: &str = "scale=out_color_matrix=bt709:out_range=tv";

/// How the pictures of a movie are stored.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Codec {
    H264,
    /// For editing, opaque.
    ProRes,
    /// For editing, with see-through parts.
    ProResAlpha,
}

/// A movie to be written.
pub(crate) struct Recording<'a> {
    pub path: &'a Path,
    pub size: (u32, u32),
    pub fps: f32,
    pub codec: Codec,
    /// A wave file.
    pub sound: Option<&'a Path>,
    /// Pictures to work on at the same time.
    pub at_once: usize,
}

impl Recording<'_> {
    /// Writes `count` pictures. They are made ahead in parallel, and fed to
    /// ffmpeg in order.
    pub fn write(&self, count: u32, frame: impl Fn(u32) -> Vec<u8> + Sync, progress: &Progress) -> Result<(), String> {
        let mut cmd = program(ffmpeg()?);
        cmd.args(["-y", "-loglevel", "error", "-f", "rawvideo", "-pix_fmt", "rgba"]);
        cmd.args(["-s", &format!("{}x{}", self.size.0, self.size.1), "-r", &self.fps.to_string(), "-i", "-"]);
        if let Some(wav) = self.sound {
            cmd.arg("-i").arg(wav).args(["-map", "0:v", "-map", "1:a"]);
            let aac = &["-c:a", "aac", "-b:a", "256k"][..];
            cmd.args(if self.codec == Codec::H264 { aac } else { &["-c:a", "pcm_s16le"][..] });
        }
        match self.codec {
            Codec::H264 => {
                // H.264 needs even dimensions.
                cmd.args(["-vf", &format!("pad=ceil(iw/2)*2:ceil(ih/2)*2,{HD}"), "-c:v", "libx264", "-crf", "16"]);
                cmd.args(["-pix_fmt", "yuv420p", "-movflags", "+faststart"]);
            }
            Codec::ProRes => {
                cmd.args(["-vf", HD, "-c:v", "prores_ks", "-profile:v", "3", "-pix_fmt", "yuv422p10le"]);
            }
            Codec::ProResAlpha => {
                cmd.args(["-vf", HD, "-c:v", "prores_ks", "-profile:v", "4444", "-pix_fmt", "yuva444p10le"]);
            }
        }
        cmd.args(["-colorspace", "bt709", "-color_primaries", "bt709", "-color_trc", "bt709", "-color_range", "tv"]);
        cmd.arg(self.path).stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::piped());
        let mut child = cmd.spawn().map_err(|e| format!("Could not start ffmpeg: {e}"))?;
        let mut pipe = child.stdin.take().expect("it is piped");
        let mut fed = Ok(());
        let step = self.at_once.max(1) as u32;
        'feed: for first in (0..count).step_by(step as usize) {
            let ready: Vec<_> = (first..count.min(first + step)).into_par_iter().map(&frame).collect();
            for px in ready {
                if pipe.write_all(&px).is_err() {
                    break 'feed; // ffmpeg stopped; its own message says why
                }
                fed = progress.step();
                if fed.is_err() {
                    break 'feed;
                }
            }
        }
        drop(pipe);
        if fed.is_err() {
            // It would write the rest of the sound first.
            let _ = child.kill();
        }
        let out = child.wait_with_output().map_err(|e| e.to_string())?;
        fed?;
        if out.status.success() {
            Ok(())
        } else {
            Err(format!("ffmpeg: {}", String::from_utf8_lossy(&out.stderr).trim()))
        }
    }
}

/// Says which sounds are not in something that was made of `mix`.
pub(crate) fn without(mix: &Mix) -> Vec<String> {
    mix.lost()
        .into_iter()
        .map(|name| format!("The sound “{name}” is missing in it. Its file was not found or cannot be read."))
        .collect()
}

/// What is heard in a range, and at how many seconds of it that begins.
fn sound_of(p: &Project, range: Range) -> (Mix, f64) {
    let when = |frame: u32| frame as f64 / p.fps as f64;
    match range {
        Range::Shot(i) => {
            let film = p.film();
            let place = film.first_of(p.shots[i].id).map(|s| &**s);
            (Mix::shot(p, i, place), when(p.shots[i].range().start))
        }
        Range::Project => (Mix::project(p, true, None), 0.0),
        Range::Film => (Mix::film(p, &p.film()), when(p.film().range().start)),
    }
}

/// Steps of the progress for a second of sound.
const STEPS: f64 = 10.0;

/// Counts the seconds that are done, on top of what was done before.
fn listening(progress: &Progress, steps: f64) -> impl FnMut(f64) -> std::io::Result<()> + '_ {
    let mut told = 0;
    move |seconds| {
        let now = (seconds * steps) as u32;
        progress.done.fetch_add(now.saturating_sub(told), Ordering::Relaxed);
        told = now;
        match progress.cancel.load(Ordering::Relaxed) {
            true => Err(std::io::Error::other("cancelled")),
            false => Ok(()),
        }
    }
}

/// The same without counting them.
pub(crate) fn watching(progress: &Progress) -> impl FnMut(f64) -> std::io::Result<()> + '_ {
    listening(progress, 0.0)
}

/// What to say about something that did not work.
fn trouble(path: &Path, progress: &Progress, e: std::io::Error) -> String {
    match progress.cancel.load(Ordering::Relaxed) {
        true => "Export cancelled".into(),
        false => format!("{}: {e}", path.display()),
    }
}

fn no_sound(mix: &Mix) -> Result<(), String> {
    if mix.is_empty() {
        return Err("There is no sound in it".into());
    }
    Ok(())
}

/// Only the sound, as a wave file.
pub fn export_sound(
    p: &Project,
    range: Range,
    path: &Path,
    bits: Bits,
    progress: &Progress,
) -> Result<Vec<String>, String> {
    let (mix, from) = sound_of(p, range);
    no_sound(&mix)?;
    let seconds = frames(p, range).len() as f64 / p.fps as f64;
    progress.total.store((seconds * STEPS) as u32, Ordering::Relaxed);
    // Somebody may have a file that is called like this.
    let numbered = std::iter::once("part.wav".to_owned()).chain((2..).map(|n| format!("part {n}.wav")));
    let part = numbered.map(|e| path.with_extension(e)).find(|p| !p.exists()).expect("one of them is free");
    let part = Temporary(part);
    let said = |e| trouble(path, progress, e);
    mix.write(&part.0, from, seconds, bits, &mut listening(progress, STEPS)).map_err(said)?;
    std::fs::rename(&part.0, path).map_err(said)?;
    Ok(without(&mix))
}

/// The sound in a new folder within `dir`: the mix, and every group on its own.
/// Returns where that is, and what somebody has to know about it.
pub fn export_groups(
    p: &Project,
    range: Range,
    dir: &Path,
    name: &str,
    bits: Bits,
    progress: &Progress,
) -> Result<(PathBuf, Vec<String>), String> {
    let (mix, from) = sound_of(p, range);
    no_sound(&mix)?;
    let seconds = frames(p, range).len() as f64 / p.fps as f64;
    progress.total.store(steps_of_groups(seconds), Ordering::Relaxed);
    // Never into something that is there already.
    let numbered = (2..).map(|n| dir.join(format!("{name} sound {n}")));
    let folder = std::iter::once(dir.join(format!("{name} sound"))).chain(numbered).find(|f| !f.exists());
    let folder = folder.expect("one of them is free");
    let r = write_groups(&mix, from, seconds, &folder, name, bits, progress);
    if r.is_err() {
        // It was made just now, and nothing in it is whole.
        let _ = std::fs::remove_dir_all(&folder);
    }
    r.map(|()| (folder, without(&mix)))
}

/// How much [`write_groups`] adds to the progress.
pub(crate) fn steps_of_groups(seconds: f64) -> u32 {
    2 * (seconds * STEPS) as u32
}

/// Writes the mix and every group into a folder, which is made if necessary.
pub(crate) fn write_groups(
    mix: &Mix,
    from: f64,
    seconds: f64,
    folder: &Path,
    name: &str,
    bits: Bits,
    progress: &Progress,
) -> Result<(), String> {
    let said = |e| trouble(folder, progress, e);
    std::fs::create_dir_all(folder).map_err(said)?;
    let mut taken = std::collections::HashSet::new();
    let mut place = |what: &str| {
        let what = film::xml::file_name(what);
        let numbered = (2..).map(|n| format!("{what} {n}"));
        let free = std::iter::once(what.clone()).chain(numbered).find(|n| taken.insert(n.to_lowercase()));
        folder.join(format!("{name} - {}.wav", free.expect("one of them is free")))
    };
    mix.write(&place("Mix"), from, seconds, bits, &mut listening(progress, STEPS)).map_err(said)?;
    let stem = |name: Option<String>| Stem { path: place(name.as_deref().unwrap_or("Everything else")), name };
    let stems: Vec<Stem> = mix.stems().into_iter().map(stem).collect();
    mix.write_stems(&stems, from, seconds, bits, &mut listening(progress, STEPS)).map_err(said)
}

/// H.264 `.mp4` or ProRes 4444 `.mov`, chosen by the file extension. Returns
/// what somebody has to know about it.
pub fn export_movie(p: &Project, range: Range, path: &Path, progress: &Progress) -> Result<Vec<String>, String> {
    let list = frames(p, range);
    let mov = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mov"));
    // The sound goes through a temporary file next to the movie.
    let (mix, from) = sound_of(p, range);
    let sound = (!mix.is_empty()).then(|| Temporary(path.with_extension("sound.tmp.wav")));
    let seconds = list.len() as f64 / p.fps as f64;
    // It is much faster than the pictures, a second of it about as one of them.
    let steps = if sound.is_some() { seconds as u32 } else { 0 };
    progress.total.store(list.len() as u32 + steps, Ordering::Relaxed);
    if let Some(wav) = &sound {
        let mut told = listening(progress, 1.0);
        let said = |e| match progress.cancel.load(Ordering::Relaxed) {
            true => "Export cancelled".into(),
            false => format!("Sound: {e}"),
        };
        mix.write(&wav.0, from, seconds, Bits::Sixteen, &mut told).map_err(said)?;
    }
    // What was there before stays until all of the new one is.
    let part = Temporary(path.with_extension(if mov { "part.mov" } else { "part.mp4" }));
    let _movies = Movies(p);
    // Only a single shot can be laid over something else. A film is a film.
    let background = !mov || range == Range::Film;
    let codec = match (mov, range) {
        (false, _) => Codec::H264,
        (true, Range::Film) => Codec::ProRes,
        (true, _) => Codec::ProResAlpha,
    };
    Recording {
        path: &part.0,
        size: (p.width, p.height),
        fps: p.fps,
        codec,
        sound: sound.as_ref().map(|s| &*s.0),
        at_once: at_once(p, range, 8),
    }
    .write(list.len() as u32, |i| frame_rgba(p, list[i as usize], background), progress)?;
    std::fs::rename(&part.0, path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(without(&mix))
}

/// A file that is deleted when it is no longer needed.
struct Temporary(PathBuf);

impl Drop for Temporary {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Reads the bytes of a picture file of any kind that is supported.
pub(crate) fn decode(bytes: &[u8]) -> Result<image::DynamicImage, String> {
    let reader = image::ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format();
    reader.map_err(|e| e.to_string())?.decode().map_err(|e| e.to_string())
}

/// Only the pixels of a picture, in rows.
pub fn read_pixels(path: &Path) -> Result<Vec<Px>, String> {
    let pic = decode(&std::fs::read(path).map_err(|e| e.to_string())?)?;
    Ok(pic.to_rgba8().pixels().map(|p| crate::color::premultiply(p.0)).collect())
}

/// Reads a picture, centred on the canvas. It keeps its size, so that a
/// camera can travel over a large background, unless it does not even fit on
/// the `sheet`, the whole area that can be painted on.
pub fn import_picture(path: &Path, canvas: IRect, sheet: IRect) -> Result<Image, String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let pic = decode(&std::fs::read(path).map_err(|e| err(&e))?).map_err(|e| err(&e))?;
    let pic = fitted(pic, sheet.width() as u32, sheet.height() as u32).to_rgba8();
    let px: Vec<Px> = pic.pixels().map(|p| crate::color::premultiply(p.0)).collect();
    Ok(centred(pic.width() as i32, pic.height() as i32, &px, canvas))
}

/// Smaller if it is larger than this.
fn fitted(pic: image::DynamicImage, w: u32, h: u32) -> image::DynamicImage {
    match pic.width() > w || pic.height() > h {
        true => pic.resize(w, h, image::imageops::FilterType::CatmullRom),
        false => pic,
    }
}

fn centred(w: i32, h: i32, px: &[Px], canvas: IRect) -> Image {
    let (x, y) = ((canvas.width() - w) / 2, (canvas.height() - h) / 2);
    Image::from_pixels(IRect::new(x, y, x + w, y + h), px)
}

/// Pixels from elsewhere as a drawing, placed like [`import_picture`] does it.
pub fn place_picture(w: usize, h: usize, px: Vec<Px>, canvas: IRect, sheet: IRect) -> Image {
    let Some(pic) = image::RgbaImage::from_raw(w as u32, h as u32, px.into_flattened()) else { return Image::new() };
    let pic = fitted(pic.into(), sheet.width() as u32, sheet.height() as u32).to_rgba8();
    let px: Vec<Px> = pic.pixels().map(|p| p.0).collect();
    centred(pic.width() as i32, pic.height() as i32, &px, canvas)
}

/// A picture as rows of pixels, not larger than `most` on either side.
pub fn read_picture(path: &Path, most: u32) -> Result<(usize, usize, Vec<Px>), String> {
    let err = |e: &dyn std::fmt::Display| format!("{}: {e}", path.display());
    let pic = decode(&std::fs::read(path).map_err(|e| err(&e))?).map_err(|e| err(&e))?;
    let pic = fitted(pic, most, most).to_rgba8();
    let px = pic.pixels().map(|p| crate::color::premultiply(p.0)).collect();
    Ok((pic.width() as usize, pic.height() as usize, px))
}

/// Imports pictures as one layer, one drawing per file, in natural order.
pub fn import_sequence(paths: &[PathBuf], canvas: IRect, sheet: IRect, start: u32) -> Result<Layer, String> {
    let mut paths = paths.to_vec();
    paths.sort_by_key(|p| natural_key(&p.file_name().unwrap_or_default().to_string_lossy()));
    let images = paths.par_iter().map(|p| import_picture(p, canvas, sheet)).collect::<Result<Vec<_>, _>>()?;
    if images.is_empty() {
        return Err("No pictures selected".into());
    }
    let stem = paths[0].file_stem().unwrap_or_default().to_string_lossy();
    let name = stem.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches(['.', '_', '-', ' ']);
    let name = if name.is_empty() || images.len() == 1 { &stem } else { name };
    Ok(Layer::with_instances(name, start, images.into_iter().map(|i| Instance::new(Arc::new(i), 1)).collect()))
}

/// Sort key that puts `a2` before `a10`.
pub fn natural_key(s: &str) -> Vec<(u64, String)> {
    let mut out = Vec::new();
    let mut chars = s.chars().peekable();
    while chars.peek().is_some() {
        let mut text = String::new();
        while let Some(c) = chars.next_if(|c| !c.is_ascii_digit()) {
            text.extend(c.to_lowercase());
        }
        let mut n = 0u64;
        while let Some(c) = chars.next_if(|c| c.is_ascii_digit()) {
            n = n.saturating_mul(10).saturating_add(c as u64 - 48);
        }
        out.push((0, text));
        out.push((n, String::new()));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[cfg(unix)]
    fn programs_are_found_outside_the_path() {
        assert_eq!(find_program(&["anima-no-such-program", "/nowhere/ffmpeg"]), None);
        assert_eq!(find_program(&["/nowhere/ffmpeg", "/usr/bin/true"]), Some("/usr/bin/true"));
    }

    #[test]
    fn pasted_pictures_lie_in_the_middle_and_fit() {
        let (canvas, sheet) = (IRect::from_size(100, 60), IRect::new(-50, -30, 150, 90));
        let red = |n: usize| vec![[255, 0, 0, 255]; n];
        let small = place_picture(20, 10, red(200), canvas, sheet);
        assert_eq!(small.content_bounds(), IRect::new(40, 25, 60, 35));
        let large = place_picture(400, 120, red(48_000), canvas, sheet);
        assert_eq!(large.content_bounds(), IRect::new(-50, 0, 150, 60));
    }

    #[test]
    fn a_gif_takes_as_long_as_the_film() {
        for fps in [8.0, 12.0, 23.976, 24.0, 25.0, 30.0, 50.0] {
            let n = (fps * 10.0f32).round() as usize;
            let all: Vec<u32> = (0..n).map(|i| gif_delay(i, fps)).collect();
            assert!(all.iter().sum::<u32>().abs_diff(1000) <= 1, "{fps}: {}", all.iter().sum::<u32>());
            let (least, most) = (all.iter().min().unwrap(), all.iter().max().unwrap());
            assert!(most - least <= 1 && *least >= 2, "{fps}: {least} {most}");
        }
        assert_eq!(gif_delay(3, 60.0), 2);
    }

    #[test]
    fn an_export_can_be_cancelled_at_any_time() {
        use crate::sound::{Audio, Clip, Sound};
        if !has_ffmpeg() {
            return;
        }
        let mut p = Project::new("a", 16, 16, 24.0);
        p.sounds =
            vec![Sound::new(Arc::new(Clip::from_audio("a", Audio::new(48_000, vec![[9000; 2]; 48_000 * 60]))), 0)];
        std::sync::Arc::make_mut(&mut p.shots[0]).set_len(24 * 60);
        let dir = std::env::temp_dir().join(format!("anima-cancel-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let progress = Progress::default();
        progress.cancel.store(true, Ordering::Relaxed);
        let path = dir.join("a.mp4");
        assert_eq!(export_movie(&p, Range::Project, &path, &progress), Err("Export cancelled".into()));
        // While the sound was written, not after it.
        assert_eq!(progress.done.load(Ordering::Relaxed), 0);
        assert_eq!(progress.total.load(Ordering::Relaxed), 24 * 60 + 60);
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing is left of it");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["a10.png", "a2.png", "A1.png", "b1.png"];
        v.sort_by_key(|s| natural_key(s));
        assert_eq!(v, ["A1.png", "a2.png", "a10.png", "b1.png"]);
    }

    #[test]
    fn movies_have_the_sound_in_the_right_place() {
        use crate::sound::{Clip, Sound};
        if !has_ffmpeg() {
            return;
        }
        // Half a second of a loud tone, from the middle of a one second shot.
        let rate = 48_000u32;
        let mut wav = Vec::new();
        wav.extend(b"RIFF");
        wav.extend((36 + rate).to_le_bytes());
        wav.extend(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend(rate.to_le_bytes());
        wav.extend((rate * 2).to_le_bytes());
        wav.extend(b"\x02\0\x10\0data");
        wav.extend(rate.to_le_bytes());
        wav.extend((0..rate / 2).flat_map(|i| (((i as f32 * 0.06).sin() * 20_000.0) as i16).to_le_bytes()));
        let mut p = Project::new("p", 64, 48, 24.0);
        let s = p.shot_mut(0);
        s.layers = vec![Arc::new(Layer::with_instances("a", 0, vec![Instance::blank(24)]))];
        s.sounds.push(Sound::new(Arc::new(Clip::new("tone.wav", wav)), 12));

        let dir = std::env::temp_dir().join(format!("anima-movie-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["a.mp4", "a.mov"] {
            let path = dir.join(name);
            assert!(export_movie(&p, Range::Shot(0), &path, &Progress::default()).unwrap().is_empty());
            let clip = Clip::read(&path).unwrap();
            let loud = |from, to| clip.audio().peak(from, to).map_or(0.0, |p| p.1);
            assert!((clip.audio().seconds() - 1.0).abs() < 0.06, "{name}: {}", clip.audio().seconds());
            assert!(loud(0.0, 0.45) < 0.02 && loud(0.55, 0.95) > 0.5, "{name}");
        }
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2, "nothing is left behind");
        // It is made without a sound that is gone, but not in silence.
        p.shot_mut(0).sounds.push(Sound::new(Arc::new(Clip::at(&dir.join("gone.wav"))), 0));
        let notes = export_movie(&p, Range::Shot(0), &dir.join("a.mp4"), &Progress::default()).unwrap();
        assert!(notes.len() == 1 && notes[0].contains("gone.wav"), "{notes:?}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn sequence_round_trip() {
        let dir = std::env::temp_dir().join(format!("anima-seq-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut p = Project::new("p", 40, 30, 24.0);
        let img = Image::from_pixels(IRect::new(5, 5, 15, 15), &[[200, 100, 50, 255]; 100]);
        p.shot_mut(0).layer_mut(0).instances = vec![Instance::new(Arc::new(img), 2), Instance::blank(1)];
        let progress = Progress::default();
        export_sequence(&p, Range::Project, false, &dir, "x", &progress).unwrap();
        assert_eq!(progress.done.load(Ordering::Relaxed), 3);
        let files: Vec<_> = (1..=3).map(|i| dir.join(format!("x.{i:04}.png"))).collect();
        let l = import_sequence(&files, p.canvas(), p.sheet(), 4).unwrap();
        assert_eq!((l.name.as_str(), l.start, l.instances.len()), ("x", 4, 3));
        assert_eq!(l.instances[1].image.get(7, 7), [200, 100, 50, 255]);
        assert!(l.instances[2].image.is_blank());
        export_gif(&p, Range::Shot(0), &dir.join("x.gif"), &Progress::default()).unwrap();
        let gif = std::fs::read(dir.join("x.gif")).unwrap();
        assert!(gif.len() > 100);
        // One that is cancelled leaves what was there before.
        let stopped = Progress::default();
        stopped.cancel.store(true, Ordering::Relaxed);
        assert!(export_gif(&p, Range::Shot(0), &dir.join("x.gif"), &stopped).is_err());
        assert_eq!(std::fs::read(dir.join("x.gif")).unwrap(), gif);
        assert!(!dir.join("x.part.gif").exists());
        progress.cancel.store(true, Ordering::Relaxed);
        assert!(export_sequence(&p, Range::Project, true, &dir, "y", &progress).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

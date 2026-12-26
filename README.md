# Anima

A 2D animation program for people who draw every frame. Pixel brushes, layers of drawings on a timeline, and shots that make up a film, in the tradition of TVPaint.

![Anima](docs/screenshot.png)

- **Pixel brushes** with pressure, tilt, texture, dual brushes and scattering. **Photoshop `.abr` brushes** import directly.
- **Shots and layers.** A project is a row of shots. Each shot has its own layers, and each layer is a row of drawings that you can hold, split, reorder, loop and copy.
- **Light table**, folders, clipping, all the Photoshop blend modes, selections, transform, and a fill that closes gaps in the line.
- **Imports** TVPaint projects and Photoshop files as real layers.
- **Exports** PNG sequences and GIF, and MP4 and ProRes 4444 if [ffmpeg](https://ffmpeg.org) is installed.
- One program file for Windows, macOS and Linux. Nothing to install besides it.

## Get it running

**Ready-made builds:** open the latest run of the *Build* workflow under *Actions* and download the one for your system at the bottom of the page (you have to be signed in to GitHub). The builds are not signed, so the system asks before the first start:

- **macOS** (Intel and Apple Silicon): unzip, move Anima to *Applications* and open it. When macOS refuses, click *Done*, then go to *System Settings › Privacy & Security*, scroll down and click *Open Anyway*.
- **Windows:** click *More info*, then *Run anyway*.
- **Linux:** unpack and run `anima`.

**From source:** install [Rust](https://rustup.rs) 1.95 or newer, then:

```bash
cargo run --release
```

The first build takes a few minutes; after that it is seconds. There are no other dependencies on Windows and macOS. On Linux you need a C compiler (`build-essential` or your system's equivalent), working Vulkan or OpenGL drivers, and a desktop portal or `zenity` for the file dialogs.

## The basics

| | |
|---|---|
| Draw / erase | `B` / `E`, or erase with the right mouse button |
| New drawing, duplicate, split | `N` `D` `K` |
| Hold longer / shorter | `=` / `-`, or drag the edge of a drawing |
| Step through frames / drawings | `←` `→` / `,` `.` |
| Play | `Enter` |
| Light table | `O` |
| Pan, zoom, rotate the paper | `Space` + drag, wheel, `R` + drag |
| Split the layer / the shot at the playhead | `Shift+K` / `Ctrl+Shift+K` |
| Everything else | `F1` |

- **Auto new** adds a drawing when you paint on an empty frame.
- **Auto split** splits a hold when you paint in the middle of it, so the frames before stay as they were. With it off you change the drawing for as long as it is held.
- What a layer does **before its first and after its last drawing** (nothing, hold, repeat, ping-pong) is in the layer's right-click menu.
- Unsaved work is kept in a recovery file every three minutes and offered after a crash.

Pressure and tilt come from Windows Ink, macOS tablet events or XInput2. On Linux Anima runs through X11 for this reason, also under Wayland; `ANIMA_WAYLAND=1` turns that off, at the price of pen pressure.

## Importing

Open files with *File › Open*, drop them on the window, or name them on the command line. If something could not be carried over, Anima tells you what and where.

### TVPaint (`.tvpp`, `.tvp`)

Clips become shots, with their layers, drawings, exposures, pre and post behaviours, blend modes, opacity, visibility, colour groups and in/out marks.

The format is not published. This importer was worked out from one TVPaint project, so files from other versions may hold surprises. Not imported yet: sound, camera moves, layer locks and stencils, and pictures or movies that the project only links to.

### Photoshop (`.psd`, `.psb`)

Layers, folders, clipping, blend modes, opacity, locks, masks and solid colour layers, in 8, 16 and 32 bit; RGB, grey, indexed, CMYK and Lab. Opened on its own, a file becomes a new project. Into an open project it comes as a folder in the current shot.

Everything is converted to 8-bit RGB and masks are applied to the paint. Text and shapes come in as pixels. Adjustment layers and layer effects are left out.

### Photoshop brushes (`.abr`)

Sampled and round tips, with size, spacing, angle, scattering, texture, dual brush, transfer and colour dynamics. Imported sets stay in the brush list.

## For developers

```
crates/anima-core   documents, brush engine, compositing, file formats. No UI, no GPU.
crates/anima-app    the program: canvas, timeline, GPU compositor, tablet input
```

Paint lives in 128-pixel tiles that are shared until they change. Undo steps, held drawings and saved files therefore only cost what is different, and only tiles that changed are sent to the graphics card.

```bash
cargo test --workspace
```

`ANIMA_STATS=1` prints how long frames take, `RUST_LOG=info` prints more about everything, and `ANIMA_HOME` moves the settings folder.

`cargo run --release -p anima-core --example tvpinfo -- FILE` (or `psdinfo`) shows what an importer makes of a file.

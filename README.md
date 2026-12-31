# Anima

A 2D animation program for people who draw every frame. Pixel brushes, layers of drawings on a timeline, and shots that make up a film, in the tradition of TVPaint.

![Anima](docs/screenshot.png)

- **Pixel brushes** with pressure, tilt, texture, dual brushes and scattering. **Photoshop `.abr` brushes** import directly. There is a set for storyboards.
- **[Perspective guides](#perspective-guides)** that you put on your drawing by its corners and edges, or that fit themselves to it. Your lines go along them.
- **[Draw and hold](#draw-and-hold):** hold the pen still at the end of a rough line, circle or box, and it becomes a clean one, as clean as you like. **[Push](#pushing-lines)** a line that is not quite right into place.
- **[Pencil](#pencil)** with any of your brushes and hard edges only, and **[gradients](#gradients)** that you can still change after you have drawn them.
- **[Lasso fill](#lasso-fill):** draw around an area and see it fill while the pen moves, with colour that varies like clouds, brush strokes, facets or any pattern.
- **[Blending](#blending):** a stroke from one colour of your picture to another one leaves a clean gradient between the two, with any brush.
- **[Paint mode](#painting):** a large canvas with the layers of the shot and no timeline, for backgrounds and design. With [adjustments and filters](#adjustments-and-filters), a wand, distort and warp, and a picture to look at beside it.
- **Shots and layers.** A project is a row of shots. Each shot has its own layers, and each layer is a row of drawings that you can hold, split, reorder, loop and copy, on several layers at once if you like.
- **In-betweening:** mark keys, breakdowns and in-betweens. A light table with a strength for each neighbour, for all drawings or keys only, also across cuts. Shift and trace. Flipping with a key and the pen.
- **Colour layers:** dab a colour on each area and it fills up to the lines, across gaps, and follows the drawings that come after.
- **Layer motion:** move, scale, turn and fade whole layers with keys, or [record a move](#recording-a-move) with the pen while the shot plays. Refine the curves in a graph that works like Blender's, and turn the result into drawings when you want to go on by hand.
- **Camera** for each shot: drag the frame to pan, a corner to zoom, next to a corner to turn, with keys and easing. Paint past the edge of the frame as far as the camera goes.
- **Compositor** with nodes: glow, blur, tone and rim light, shadows, colour, grain, paper and more, for groups such as background and characters. Several selected shots get the same look at once. A tap on `Y` shows the result right on the drawing, and you can paint on under it.
- **Editor:** cut the film right in the app. Every clip is the shot itself, so what you draw is in the film at once. Tracks, trims, dissolves, punch-ins, titles, music, movies and your own voice.
- **Sound** under the layers of a shot or the whole project, with its waveform, heard while you play and scrub, and exported with the movie.
- **Your keys:** every key can be changed, kept in presets and shared as a file. There are layouts in the style of TVPaint and Storyboard Pro, and the key files of TVPaint, Storyboard Pro and Blender can be imported.
- Folders, clipping, all the Photoshop blend modes, selections, shapes, smudge, transform, distort and warp of one or many drawings, brushes made from your own drawings, and a fill that closes gaps in the line.
- **Imports** TVPaint and Storyboard Pro projects and Photoshop files as real layers.
- **Exports** PNG sequences and GIF, and MP4 and ProRes 4444 if [ffmpeg](https://ffmpeg.org) is installed.
- **AI apps** such as Claude can help with everything around the drawing, if you turn that on: setting up shots, finding what is left to do, laying out an animatic.
- One program file for Windows, macOS and Linux. Nothing to install besides it.

## Get it running

**macOS releases** (Intel and Apple Silicon) are signed and checked by Apple: download the disk image from *Releases*, open it and drag Anima to *Applications*.

**Builds for every system:** start the *Build* workflow under *Actions* with *Run workflow*, and download the one for your system at the bottom of the page of its run (you have to be signed in to GitHub). These are not signed, so the system asks before the first start:

- **macOS** (Intel and Apple Silicon): unzip, move Anima to *Applications* and open it. When macOS refuses, click *Done*, then go to *System Settings › Privacy & Security*, scroll down and click *Open Anyway*.
- **Windows:** click *More info*, then *Run anyway*.
- **Linux:** unpack and run `anima`.

**From source:** install [Rust](https://rustup.rs) 1.95 or newer, then:

```bash
cargo run --release
```

The first build takes a few minutes; after that it is seconds. There are no other dependencies on Windows and macOS. On Linux you need a C compiler (`build-essential` or your system's equivalent), working Vulkan or OpenGL drivers, and a desktop portal or `zenity` for the file dialogs.

**Making a release:** releases are for macOS, and are built on a Mac. Raise `version` in `Cargo.toml`, say what is new in `release-notes.md`, commit and push that, then:

```bash
scripts/release-macos.sh
```

It tests and builds Anima for both kinds of Mac, signs it, has Apple check it, tries out the update and publishes the release. `--draft` leaves it as a draft for you to look at. It needs [rustup](https://rustup.rs), `gh`, and a *Developer ID Application* certificate in the keychain. For the Apple account and the file with the update key it asks once; `--check` does only that.

Without a Mac, the workflow *Release for macOS* under *Actions* does the same on GitHub's. It publishes from `main` only; on other branches, or with *Leave a draft, publish nothing* ticked, it leaves a draft. It reads the repository secrets `APPLE_CERTIFICATE` (the `.p12` file of the certificate as base64), `APPLE_CERTIFICATE_PASSWORD`, `APPLE_ID`, `APPLE_PASSWORD` (an app-specific password), `APPLE_TEAM_ID` and `KEYCHAIN_PASSWORD` (any random text). `scripts/add-signing-secrets.sh`, run on the Mac that has the certificate, asks for what it needs and puts them all there.

**Updates:** once a day Anima asks GitHub whether there is a newer release, and offers it at the top right of the window. *Look for updates…* in the *Help* menu, on a Mac also in the *Anima* menu at the top of the screen, does so at once, and has the switch to turn it off. Nothing about you or your work is sent. The new version loads while you go on working and takes the place of the old one when you quit. On macOS this happens in the app; other systems are not part of the releases yet.

A release describes its update in `update.json`. The app takes that file only with a signature by the update key of Anima, the download only if it is the file that is described there, and the new app only if Apple's tools say that it comes from the same developer. The private half of the key is in the repository secret `ANIMA_UPDATE_KEY`. `scripts/make-update-key.sh` makes it once, keeps it in a file of your choice and puts it there. The public half is in `crates/anima-app/src/update-key.txt`; a release stops if the two do not belong together. **Keep a backup of the file:** every copy of Anima trusts the key it was built with and no other, so without it nobody gets updates any more. `anima update` in a terminal does the same without a window, and `ANIMA_UPDATES=<address>` looks somewhere else, to try things out.

## The basics

| | |
|---|---|
| Draw / erase | `B` / `E`, or erase with the right mouse button |
| Pencil / gradient | `T` / `Shift+F` |
| Lasso fill | `Shift+L` |
| Blend two colours / paint normally again | `F9` / `F2` |
| Size of the brush | `[` `]`, `Shift` + wheel, or hold `C` and drag |
| New drawing, duplicate, split | `N` `D` `K` |
| Hold longer / shorter | `=` / `-`, or drag the [handles](#timing) of a drawing |
| Step through frames / drawings / keys | `←` `→` / `,` `.` / `Shift+,` `Shift+.` |
| Flip | tap `Z`, or hold it and move the pen |
| Play the shot / the drawings around this one | `P` / `W` |
| Repeat the last action, also on several selected drawings | `Enter` |
| Clear the drawing, the selected area or the selected drawings | `Delete` |
| Mark as key, breakdown, in-between, to fix | `1` `2` `3` `4` |
| Light table, shift and trace | `O`, `Q` |
| Pan, zoom, rotate the paper | `Space` + drag, wheel, `R` + drag |
| Show everything / only what is selected | `Home` / `Shift+Home` |
| Another colour around the canvas / the one before | `Space+F` / `Space+Shift+F` |
| Push lines into place | `Shift+U` |
| Perspective: tool / show the guide / draw along it | `Shift+P` / `Ctrl+;` / `Ctrl+Shift+;` |
| Split the layer / the shot at the playhead | `Shift+K` / `Ctrl+Shift+K` |
| Camera tool / camera key / look through the camera | `Shift+C` / `Shift+D` / `Shift+T` |
| Layer motion tool / key / graph | `Shift+M` / `Shift+A` / `Shift+F6` |
| Record a move of the camera or of layers with the pen | `Shift+W` |
| Compositor | `Shift+G` |
| Final picture over the drawing | hold `Y`, or tap it to keep it on |
| Go to the next mode: Animate, Paint, Edit | `Shift+Tab` |
| Look up and change keys | `F1` |

These are the keys of Anima's own layout. For another one press `F1` and choose *TVPaint style* or *Storyboard Pro style*, or drop your own key file on the window. More on this under [Your keys](#your-keys).

- **Auto new** adds a drawing when you paint on an empty frame.
- **Auto split** splits a hold when you paint in the middle of it, so the frames before stay as they were. With it off you change the drawing for as long as it is held.
- What a layer does **after its last drawing** (nothing, hold, repeat, ping-pong) is chosen with the small button right behind that drawing. What it does before the first one is in the layer's right-click menu.
- **Shift and trace** moves the drawings on the light table, never the drawings themselves. `Shift+Q` switches between shifted and in place.
- **Colour layers** are in the layer's right-click menu. Marks count from the drawing they are painted on until the next marks. *Carry to the next drawings* moves them along with the areas.
- A **sound** that is imported into an empty shot sets the length of the shot, so you can hear all of it before the first drawing.
- **The colour around the canvas** is black, white, blue or one of four greys. Hold `Space` and tap `F` until it is right, or choose it under *View › Colour around the canvas*. The paper keeps its own colour.
- **While you pick a colour**, a ring around the pointer shows it, and below it the one you had.
- **Fill** (`G`): keep the pen down after the click and drag to the right to fill more, to the left to fill less.
- The **colour picker** comes as a square with a hue bar, a triangle or a square in a hue ring, a colour wheel, or sliders. Right-click it, or use the small triangle next to the recent colours or *Brush › Colour picker*, to choose.
- Unsaved work is kept in a recovery file every three minutes and offered after a crash.

Pressure and tilt come from Windows Ink, macOS tablet events or XInput2. On Linux Anima runs through X11 for this reason, also under Wayland; `ANIMA_WAYLAND=1` turns that off, at the price of pen pressure.

## Getting around

Hold these keys and drag with the pen or the mouse, no matter what is under it:

| | Timelines, graph, compositor | Canvas |
|---|---|---|
| `Alt` + drag | move around | pick a colour |
| `Shift+Alt` + drag | zoom | move around |
| `Ctrl+Alt` + drag | zoom | zoom |
| `Ctrl+Shift+Alt` + drag | | rotate the paper |

- **`Home` shows all of what the pointer is over:** the whole shot in the timeline, all keys in the graph, all nodes, the whole film or the paper. `Shift+Home` or `.` on the number pad shows only what is selected there.
- Drag the **ends of the scroll bar** under a timeline to zoom, its middle to move.
- The middle mouse button moves around as well, and zooms with `Ctrl`. The wheel moves the timeline up and down, sideways with `Shift`, and zooms it with `Ctrl`.
- What `Alt` does to a drag, such as copying drawings or keys, still works: press it once the drag has begun.

`F1`, *Mouse and pen* has choices for each of these.

## Timing

| | |
|---|---|
| Type the exposure of the drawing or the selected ones | `Shift+E` |
| Select all drawings of the layer | `Ctrl+Shift+A` |
| Repeat drawings: loop, back and forth or random | `Ctrl+Shift+R` |
| Stretch drawings to a length | `Ctrl+Shift+T` |
| Duplicate the structure of a layer | `Ctrl+Shift+D` |
| Paste over what is there | `Ctrl+Shift+V` |
| Cut / copy the selection to a new layer | `Ctrl+Shift+X` / `Ctrl+Shift+C` |

- **Duplicate structure** makes an empty layer with the same timing, for shadows, colour or clean-up. It *follows* the original: whatever you do to the timing there happens here as well, and each drawing stays with its counterpart. A chain by the name shows this; a click on it lets go. *Timing* in the layer's right-click menu has the other choices: a locked timing, or one that can be changed freely.
- **Match timing** and **Follow timing**, in the same menu, are for layers that exist already.
- While a layer is locked or follows, painting on it never splits or adds drawings. Pasted drawings go into the ones that are there.
- **Each drawing has two handles** in the timeline, on the selected layers and the one under the pointer. The **lower** one, at its end, holds the drawing longer or shorter and moves the later ones along, as dragging its edge does. The **upper** one, at its beginning, goes over the drawings before it and moves nothing else; the other way, the drawing before is held longer. What you went over is back when you drag back before letting go. Zoom in if the drawings are too narrow for handles.
- **Dragging drawings** moves later ones along. Hold `Shift` while you drag to drop them over what is there instead. *Timing › Paste and drop over what is there* makes that the usual way.
- **Join identical neighbours** makes one long drawing of several that look the same.

## Layer presets

New layers can arrive with their name, colour label, group, blend mode and the rest already set. `Layer > New layer from a preset` or a right-click on the **+** above the layers lists them; `Edit layer presets…` opens the window to change them, and `Save this layer as a preset…` starts from a layer you have.

* In a name, `#` counts up: `Rough #` gives Rough 1, Rough 2; `CU_##_line` gives CU_01_line, CU_02_line.
* A preset can be a layer for drawings, a colour layer for the lines of the current layer, or a folder.
* Each one can have a key. One of them can be what every new layer is made with.

## Your keys

`F1` or *Help › Keyboard shortcuts* opens the list of all commands. Search for a command, or choose *Find by pressing a key* to see what a key does. The **+** adds a key and a click on a key takes it away. If another command had it, Anima says so and can undo it.

- **Presets.** *Anima*, *TVPaint style* and *Storyboard Pro style* come with the program and stay as they are. As soon as you change a key, a preset of your own is made. You can have as many as you like, and duplicate, rename and delete them. *Changed by you* lists what is different, and each command has a way back.
- **Export…** saves a preset as an `.animakeys` file for another computer or for other people. What belongs to your own project, the keys of layer presets, stays out of it.
- **Import…**, or dropping the file on the window, makes a new preset and leaves the others alone. Besides Anima's own files it reads those of
  - **TVPaint** (`.cfg`): the keys of functions that Anima has take over.
  - **Storyboard Pro** (`.xml`): these files hold only what you have changed there, so the rest comes from *Storyboard Pro style*.
  - **Blender** (`.py`, from *Export Key Configuration*): getting around with mouse and pen, the graph and the nodes. The rest stays as it was.

  A list shows what Anima has nothing for, and which commands have no key any more.

## Several commands on one key

Under `Help > Keyboard shortcuts`, *Several on one key*, **New set of commands** puts several commands on one key. They run in order and are undone in one step. For example *New layer: Rough*, *New layer: Clean*, *New layer: Colour*, *Layer below* sets up a character with a single key. TVPaint keyboard files with several functions on a key are read the same way.

## Rough lines

Sketch in blue or red, ink in black, all on one layer if you like. The eraser has a **Rough lines** button that says which lines are rough: everything but black, or one colour.

| | |
|---|---|
| Hold or tap `0` | Look at the drawing without its rough lines |
| `Shift+B` | An eraser that only takes rough lines |
| `Ctrl+Alt+B` | Clear the rough lines of this drawing or of all selected ones, inside the selection if there is one |

Black lines stay whole where a rough line ran underneath, without a coloured fringe.

## Painting

Anima has three modes, at the top right of the window: **Animate** for drawing on the timeline, **Paint** for painting and designing, and **Edit** for [the film](#editing-the-film). `Shift+Tab` goes from one to the next.

Paint shows the same shot with the same layers, only without the timeline. What you paint is in the shot at once, and there is nothing to convert or to flatten.

- **You see the whole canvas,** not what the camera shows. It is as large as what lies on the layers, so all of a wide background is there to paint on, however little of it is in the shot at a time. A thin outline shows the frame of the camera. Paint ends at the edge of the canvas; move or scale a layer past it, or import a larger picture, and the canvas grows.
- **The panels are docked** at the right: *Colour*, *Reference*, *Brushes* and *Layers*. Click on a title to open or close one, and drag the edge between two of them. The arrows at the top put all of them away.
- **A new layer is there for the whole shot.** Layers with several drawings show how many there are, and you paint on the one at the playhead.
- **Folders open and close on their own here.** A background of twenty layers can stay a single closed folder in the timeline.
- **The keys are those of Photoshop** where Animate has others: `Ctrl+J` copies the layer or what is selected to a new one, `Ctrl+U`, `Ctrl+L`, `Ctrl+M` and `Ctrl+B` open the adjustments. All of them can be changed under `F1`.

### Adjustments and filters

The *Image* menu has hue and saturation, brightness and contrast, levels, curves, colour balance, gradient map, invert, desaturate and [replace colours](#replacing-colours). The *Filter* menu has soft, directional, zoom and lens blur, sharpen and noise.

You see the change on the canvas while you make it. It stays inside the selection if there is one, and once you press **OK** it is part of the painting. Each can go for the drawing you see or for all drawings of the layer. `Ctrl+Alt+F` does the last filter again.

### Selecting

- **The wand** (`W`) selects what has the same colour. Drag after the click to find more or less. It can look at one layer or at all of them, at the connected area or everywhere.
- `Ctrl` + click on the **picture of a layer** selects what is painted on it.
- *Select* also has **Feather** (`Shift+F6`), **Grow**, **Shrink** and **Select again** (`Ctrl+Shift+D`).
- In all of these, `Shift` adds and `Alt` subtracts.

### Distort and warp

The transform tool (`V`) has three ways, in Animate as well. **Free** moves, scales and turns. **Distort** pulls each corner on its own, for a sign on a wall in perspective; `Ctrl` + drag on a corner does the same. **Warp** bends the drawing like a sheet of rubber: drag anywhere on it.

### Pictures from elsewhere

- **Paste** a picture that you copied in another app, and it gets a layer of its own.
- **Reference** shows pictures to look at while you paint: open them, paste them or drop them on the panel. Click in one to pick its colours, and zoom with the wheel. They are not part of the project. Anima remembers the ones that are files.

### Brushes that vary the colour

*Colour variation* in the brush settings scatters hue, saturation and brightness, or makes the colour purer or greyer, with any brush. It can also go over to the background colour: at random, over the length of the stroke, or with the pressure of the pen. *Within a stroke* gives every mark of the tip a colour of its own; without it, each stroke has one. Pick a colour first: black, white and grey have no hue to vary.

## Perspective guides

![A guide with two vanishing points, and lines that go along it](docs/perspective.png)

Every shot can have a guide of its own, with one, two or three vanishing points, isometric or as squares. It is never part of the picture.

1. **Take the perspective tool** (`Shift+P`) and click where a corner is, for example the nearest corner of a house.
2. **Pull the arms of the corner along the edges** that you have drawn. The vanishing points follow, however far away they are. Drag the horizon up or down.
3. **Draw.** With the magnet on, strokes of the brush and the line tool go along the guide. A small cross under the pen shows the directions, and the one that you begin to go is taken.

- **Match the drawing** does it the other way around: trace a few edges of what is there already, two for each direction, and the guide fits to them.
- **Vanishing points outside of the window** are arrows at its edge. Drag these like the points themselves.
- With `Alt`, an arm or a point **turns the whole scene**, so that the other directions come along as they would in a real place. The dots at the ends of the horizon tilt it.
- **A stroke that turns is no line**, and stays as you draw it: circles, curves and scribbles work with the magnet on. For a straight line that goes its own way, hold `Ctrl` as you begin.
- **Rectangles and ellipses** of the shape tool can lie on the floor or stand on one of the sides. Choose which beside the options of the tool.
- `Ctrl+;` hides the guide, `Ctrl+Shift+;` turns the magnet on and off. Strength, spacing, and *More*, which gives the guide to other shots, are in the options of the tool.

## Draw and hold

Draw a rough line, arc, circle, triangle or box with any brush, and **keep the pen still at the end** for a moment. It becomes a clean one, with your brush and the pressure of your hand.

- **Slide while you hold** to choose how clean it gets. Further away from where you held, it goes back towards the line you drew; closer, it gets cleaner. So a circle can keep some of your hand.
- **`Alt` turns it**, around its middle or the other end of the line. **`Shift+Alt` changes its size.** On a Mac, `Alt` is the *Option* key. Let go of the key to go back to sliding.
- **`Shift`** makes shapes even: circles, squares, lines in steps of 15°.
- **After you lift the pen**, a small bar at the top has what else it could be, such as a circle instead of an ellipse, or a rectangle instead of a triangle, and the same slider for how clean it is. *Edit points* shows points to move. *As drawn* gives you your own stroke back.
- Lines and boxes go along the [perspective guide](#perspective-guides) if they nearly do so already.
- `Esc` while you hold takes the stroke back.

How long you have to hold is in the *Brush settings*, and so is the switch to turn it off. Airbrushes never do it, because they are held still to spray.

## Pencil

The pencil (`T`) draws with the same brushes as the brush tool, but every pixel is either painted or not. There are no soft edges and nothing half see-through, so areas fill right up to the line. It keeps a brush, size and settings of its own.

## Gradients

Take the gradient tool (`Shift+F`) and drag from where it begins to where it ends. It fills the layer, or only what is selected.

- **It stays open for changes.** Drag either end, or choose another kind and other colours in the options, and see it at once. It is done when you press `Enter` or `Esc` or go on with something else. Undo takes it away in one step.
- **Five kinds:** linear, radial, angle, reflected and diamond.
- **Click the colours** in the options of the tool to edit them. Click below the strip for another colour, drag one to move it, and drag it away to remove it. Each has its own opacity, and the small marks between two of them say where they meet. Keep the ones you like as presets.
- Two colours can be the ones you paint with, so a gradient follows your palette. One of the presets goes from your colour to nothing, for shadows and skies.
- `Shift` keeps to steps of 15°. Smooth steps and a little noise keep large areas free of bands; both can be turned off.

## Lasso fill

Take the lasso fill (`Shift+L`) and draw around an area. It fills with your colour while the pen moves, and is done when you lift it. The right mouse button cuts an area out. It does not matter if you go past the beginning or around twice: nothing is left open.

- **The colour can vary.** Choose a texture in the options: *Even* gives each area a slightly different colour, and *Clouds*, *Wash*, *Strokes*, *Streaks*, *Facets* and *Grain* vary it within the area. *Pattern* takes any pattern of your brushes, also those that came with Photoshop brushes.
- **Colour jitter** says how much: in hue, saturation and brightness, and how far it goes over to the background colour. *Size* is that of the texture. Black, white and grey have no hue or saturation to vary, so they only change in brightness.
- **It can move.** Each area and each drawing gets a texture of its own, so the colour lives when you play the shot. Turn off *New for each area and drawing* and it stays in place on the canvas; areas next to each other then fit together.
- `Enter` fills the same area again, also on several selected drawings.
- *Smoothing* calms the outline. *Hard edges* and the mode work as with the other tools, and the fill keeps to a selection. On colour layers it is always even.

## Blending

Choose *Blend* as the mode of the brush, the pencil, the line or the lasso fill (`F9`; `F2` goes back to normal painting). The stroke then takes its colours from the picture and not from the palette: it goes from the colour where you press down to the one where you lift the pen.

- **Only these two colours count.** What lies between them is painted over. All of the stroke changes while you draw, so move the pen until it looks right.
- **Every brush keeps its texture, opacity and pressure,** and all of them give a clean gradient, also bristles, scattered tips and brushes made from drawings.
- The gradient follows the stroke, around curves as well. In a lasso fill it goes straight from where you began to where the pen is, and the texture and colour jitter vary it.
- **Where there is no paint, the stroke fades to nothing.** So a stroke from the inside of an area to the outside softens its edge, and paint that is in the way fades with it.
- *Look at all layers* takes the colours from everything you see. Turn it off to take them only from the layer you paint on. The paint goes on the current layer in both cases, so a blend can have a layer of its own.
- The colour is that of a small spot under the pen, so grainy paint gives its overall colour.

[Smudge](#the-basics) (`S`) is something else: it drags the paint along that is there.

## Pushing lines

With the push tool (`Shift+U`), drag a line to where it should be. Its size and strength are in its options, and with a pen, pressure counts as well. It can go over the same place again and again, and the lines stay sharp.

It moves the lines of **all selected layers** together, so rough, ink and colour stay on top of each other. If something is selected on the canvas, only that moves. For a quick change press `Shift+U`, push, and go back to your brush with `B`.

## Palettes

Below the colour picker are your palettes. They belong to you, not to the project, and are there wherever you work.

- **+** puts the current colour into the palette. Drag colours to sort them. Right-click one to name, replace or remove it.
- **The menu** has your other palettes, and makes new ones, also from the colours of the current drawing.
- **Import** reads palettes of Procreate (`.swatches`), Photoshop and Illustrator (`.ase`, `.aco`, `.act`), GIMP and Krita (`.gpl`) and lists of colour codes (`.hex`). From a picture it takes the main colours. You can also drop these palettes on the window. **Export** writes them for Procreate, Photoshop and Illustrator, or GIMP and Krita.

## Replacing colours

*Replace colours…* (`Ctrl+Alt+R`), in the *Edit* menu and while painting in *Image*, lists the colours of a drawing, a layer or a whole shot. Give any number of them a new colour or remove them, see it on the canvas right away, then press **Replace**. This also works on the marks of colour layers. `Enter` does the same again on other drawings.

## Several layers at once

`Ctrl` + click on a layer adds it to the selection, `Shift` + click selects all up to it, and so do `Shift+Up` and `Shift+Down`. `Ctrl+Alt+A` selects all layers. The brighter outline marks the current one, which you paint on.

From then on commands go for all of them: new, duplicated, split and deleted drawings, exposures and everything else about timing, marks, clearing, moving and transforming, copy and paste, opacity, blend mode, visibility, locks, labels, groups, folders and merging. Locked layers are left alone.

- `Shift` + click on a drawing of another layer selects the block in between, over all layers from here to there. Drag the block to move it in time, and press `Alt` on the way for a copy.
- Edges of drawings that lie at the same frame are dragged together.
- With a folder selected, the transform tool moves everything in it.
- What was copied from several layers goes back onto as many selected layers, or onto new ones if only one is selected.

## New shots

The plus at the end of the strip adds a shot after the one you are on.

- **It has the same layers, and brings the background along:** every layer with one drawing that is held for the whole shot. This is a copy, so painting on it leaves the other shot as it was. A background that moves stays where it was seen last. All other layers are empty. There is always one to draw on: if every layer is held, the current one starts empty.
- **It is one second long.** The out mark in the timeline says so. Drag it to change that, or just go on drawing: when the drawings go past it, it moves along.
- **Numbers:** a shot between 010 and 020 is 015, and a copy gets a number of its own. Shots that are there already keep theirs.
- **In the film** it comes right after the shot it follows, and so do copies. If the track is locked, the film stays as it is.
- **The light table goes on across the cut:** before the first drawing you see how the shot before ends, and after the last one how the next shot begins, on the layer of the same name. Both cameras count, so what matches here matches in the film. *Across cuts* in the settings of the light table turns it off.

## Several shots at once

`Ctrl` + click on a shot adds it to the selection, `Shift` + click selects all up to it. *Select all shots* is in the right-click menu. The current shot, which you see and draw on, always belongs to them.

- **The same look for all of them:** choose a look in the [compositor](#compositor), and every selected shot has it. If the current shot has the right one already, press **Use in all selected shots**. *Look* in the right-click menu does the same without the compositor, and also for selected clips in the editor.
- Drag them to another place together, duplicate or delete them.
- They can share a [perspective guide](#perspective-guides), too.

Each of these is one step to undo.

## Camera

Every shot has a camera. Until you move it, it shows the whole paper, and nothing is different.

With the camera tool, drag inside the frame to pan, a corner to zoom and just outside a corner to turn. The first key is set with `Shift+D` or in the camera row of the timeline; from then on every change sets one. Drag the keys in that row to move them; easing and the rest are in their right-click menu.

While the camera tool is in hand, the **graph** (`Shift+F6`) shows the camera: position, zoom and turn, each with a curve and keys of its own. They are bent like those of [layers](#layer-motion).

**How dark it is outside of the frame** is set with the *Outside* slider in the corner of the canvas, or beside the options of the camera tool. All the way up it is black, and nothing out there can be seen. Double-click for the usual.

The camera can also be [moved by hand](#recording-a-move) while the shot plays.

Layers go on past the frame, more than four times as far as it is wide. In HD that is 8192 pixels across, in 4K up to 16384 if your graphics card can do that. When the camera zooms out or moves off the paper, paint, fill, select and transform out there like anywhere else. To see all of a large background at once, go to [Paint](#painting). What the camera does not see is darker, or has a tint of the [colour around the canvas](#the-basics) if you chose one, and what is not painted has the colour of the paper. Pictures larger than the frame keep their full size.

## Layer motion

![A layer that moves, with its path, keys and curves](docs/motion.png)

Whole layers and folders can move by themselves, without a new drawing for every frame.

1. **Choose the layer motion tool** (`Shift+M`). Drag the layer to move it, a handle to scale it and next to the box to turn it. `Shift` keeps to the proportions, one direction or steps of 15°, and `Alt` scales from the opposite side. Without keys this counts for the whole shot.
2. **Set the first key** with `Shift+A` or the diamond at the top. From then on every change sets a key at the frame you are on. The path of the layer is on the canvas, with its keys, which can be dragged there too.
3. **Refine it in the graph** (`Shift+F6`) under the timeline. Every value has a curve: position, scale, rotation and opacity. Drag keys, double-click a curve to add one, drag a box around several. The bar above the curves makes them *Constant*, *Linear* or *Bezier*. With *Bezier*, drag the ends of the handles to bend the curve: the longer a handle, the stronger it pulls. `Shift` keeps to one direction, and `Alt`, pressed on the way, bends only one side of a key. The bar also has the key in hand in numbers, with the length and height of its handles. The keys are those of Blender, listed below.
4. **Turn it into drawings** when you want to go on by hand. *Motion › Turn motion into drawings…* makes real drawings where the layer moves, on ones, twos or as you like. The moving layer can stay below, hidden. You never have to do this: moving layers play and export as they are.

- Drag the **pivot** with `Ctrl` to turn and scale around another point. It snaps to the corners, the edges and the middle.
- The keys of the selected layers have a **row in the timeline**. Drag them, press `Alt` on the way to copy them, or right-click for the easing. A layer that is moved in time takes its keys along.
- You can **draw on a layer that has moved**. The strokes land where you see them. *Motion › Show layers without motion* puts everything back to where it was drawn for a while.
- Drawings and motion go together: a walk cycle on repeat that crosses the picture needs one key at each end.
- What moves a **folder** moves everything in it, on top of how the layers in it move. Colour layers follow their lines.
- *Copy motion* and *Paste motion* give one layer the motion of another.

### Recording a move

Move the camera or a layer by hand while the shot plays, with the timing of your hand.

1. Go to the frame where the move begins and take the layer motion or the camera tool.
2. Press **Record** (`Shift+W`), then drag. The shot plays from the moment the pen touches the canvas until you lift it or the shot is over. Drag inside to move, a corner to scale or zoom, just outside of a corner to turn.
3. The move is there as a few Bezier keys, which you can bend in the graph like any others.

- **Smoothing** takes the trembling out. It can still be changed after the take, for as long as you do nothing else.
- For difficult moves, let the shot play at **half speed or slower** while you record. It plays at full speed afterwards.
- Everything else plays along, also what you recorded before. So you can record a move first and then turn the layer in a second take.
- Several selected layers are recorded together. `Esc` throws a take away, and the keys around a take stay as they are.

### In the graph

While the pointer is over it:

| | |
|---|---|
| How it goes on to the next key: constant, linear, Bezier, or ready-made like bounce and spring | `T` |
| Kind of handles: automatic, aligned, free, vector, flat | `V` |
| What comes before the first and after the last key | `Shift+E` |
| Move, scale, duplicate keys | `G` `S` `Shift+D` |
| Add a key at the playhead, delete | `I`, `X` |
| Select all, none, the others, with a box | `A`, `Alt+A`, `Ctrl+I`, `B` |
| Select all up to the playhead / from there on | `[` / `]` |
| Hide curves, hide the others, show all | `H` `Shift+H` `Alt+H` |

While keys are moved or scaled, `X` or `Y` keeps to one direction and a number sets the exact amount. A click or `Enter` keeps it, the right button or `Esc` puts it back.

**After the last key** a curve can hold its value, go on straight, repeat, repeat and add up (for a walk that keeps going), or go back and forth. The same goes for the time before the first key. The graph and the path on the canvas show how it goes on in a paler line.

## Compositor

![The compositor beside the canvas](docs/compositor.png)

1. **Put layers into groups** in the layer's right-click menu: BG, Mid, FG, Character or your own. Groups belong to the project. *Layer › Groups* has their names, colours and how much they **follow the camera**: below 100 % a group slides slower, as if it were far away.
2. **Open the compositor** and make a **look** for the shot. It starts with the paper and one branch for each group. Several shots can share a look, and one that fits by its groups works in all of them. To give it to [several shots at once](#several-shots-at-once), select them first. A shot can also take a copy of its own.
3. **Start from a preset** if you like: *Cinema*, *Night*, *Golden hour*, *Silent film*, *Home movie*, *Comic* and others. Each is a few ordinary nodes in a frame, on top of what is there, to change or take apart.
4. **Add nodes** with `Shift+A` and type to search. Drop one on a link to put it in between.

| | |
|---|---|
| In and out | Layers, Picture, Colour, Noise, Shape, Output |
| Combine | Mix, Mask |
| Colour | Adjust, Levels, Curves, Colour balance, Gradient map, Flat colour, Select colour, Replace colour, Colour table (LUT) |
| Light | Tone and highlight, Rim light, Cast shadow, Glow, Glare, Light rays, Light wrap, Haze, Lamps |
| Blur and focus | Blur, Lens blur, Focus, Sharpen |
| Camera and lens | Lens, Colour fringes, Vignette, Camera shake, Letterbox |
| Film and style | Film grain, Simple grain, Old film, Old screen, Halftone, Posterise, Painterly, Outline |
| Time | Motion blur, Echo, Hold frames |
| Shape and place | Transform, Grow / shrink, Distort, Corner pin, Displace |

The keys are those of Blender: `X` deletes, `M` mutes, `G` moves, `Shift+D` duplicates, `Ctrl+J` puts a frame around nodes, `Home` shows all. Double-click a link for a bend. The eye on a node, or `Ctrl+Shift` + click, shows the picture at that point. The diamond next to a value sets a key, and keys show up in the timeline.

**Help is where you point.** Hold the pointer over a node, a socket or a value to read what it is for. A yellow **!** on a node says that it changes nothing where it stands. Point at it to read why, and what to do about it.

**Paper and paint are kept apart.** Outline, Rim light, Cast shadow and others that go by an edge see only what is painted, and the paper gives no light. Nodes for the picture as a whole, such as Vignette or Halftone, reach the paper as well.

**Outline** follows the outer shape of a character, all that is painted, or the shapes in a finished picture. For the first two, put it right after the Layers node of the character.

**Masks** show where something is painted. A photo or a gradient, with nothing see-through in it, goes by brightness instead: white is all of the effect, black is none.

**Film grain** has fifteen stocks: 35 mm, 16 mm and 8 mm film, slides, black and white, and digital cameras. The grain is new in every frame, coarser on smaller film, and strongest where that stock has it.

**Lamps** makes bright parts brighter than white. They look the same, but glow, stars, rays and lens blur after it treat them as real light. Set *From brightness* of those above 100 %, and white shirts and paper stay out of it.

**Places can be dragged on the canvas.** With the final picture on, select a node that has a place, such as Corner pin, Light rays or Vignette, and move its points.

**Node groups** make one node out of several. Select them and press `Ctrl+G`; `Tab` goes in and out. Each shot that uses the group can set its values in its own way, while a change inside goes to all of them. A group can be kept for all your projects. `Ctrl+Alt+G` takes it apart.

**A look for the whole film:** switch from *Shot* to *Film* at the top. This look goes on top of every shot, with or without one of its own, which makes it the place for the grade, the grain and the bars. Movies and linked scenes in the edit are left as they are: scenes bring their own looks. In the editor you can [turn all looks off](#the-final-look-while-you-edit). *Look › Save for all projects* puts any look among the presets.

**The final picture** shows camera and look in place, on top of the drawing. It is worked out in the background and kept for each frame, so drawing does not wait for it. If you paint while it is on, the stroke lies on top as plain paint until the picture has caught up. Export uses the same calculation in full size.

## Editing the film

![The editor with four shots, a title and music](docs/editor.png)

Switch between *Animate* and *Edit* at the top right or with `Shift+Tab`. The first time, all shots are laid out in order with their sounds. There is nothing to render: a clip shows its shot as it is right now, with camera and compositor.

- **Double-click a clip** to draw on that shot at that frame. `Shift+Tab` brings you back to the same place. While you draw, you see and hear the sound that the film has there.
- **A clip that was never trimmed stands for the whole shot.** When the shot gets longer or shorter, so does the clip, and what comes after moves along. Once you trim it, your cut stays, and the timeline of the shot shows in blue which frames the film uses. The others are dimmed, but nothing is deleted. *Whole shot* on the right goes back.
- **Playing in *Animate* keeps to the edit:** a shot plays from its in to its out, and *Play all* leaves out shots that the film does not use. Turn off *As edited* beside *Play all* to play everything there is.
- **A clip can be longer than its shot:** it holds the last drawing.
- **Several edits:** the menu at the right of the timeline duplicates, renames and switches between versions of the film.

The tools and keys are those of Premiere, and all of them can be changed under `F1`:

| | |
|---|---|
| Select, select all after, ripple, roll, stretch | `V` `A` `B` `N` `R` |
| Razor, slip, slide, punch in | `C` `Y` `U` `P` |
| Play backwards, stop, forwards; faster if pressed again | `J` `K` `L` |
| Mark in and out; lift and take out what is between | `I` `O`; `;` `'` |
| Insert or overwrite with what is chosen on the left | `,` `.` |
| Split at the playhead, on all tracks | `Ctrl+K`, `Ctrl+Shift+K` |
| Trim the start or the end to the playhead, closing the gap | `Q` `W` |
| Dissolve at the cut, title, marker | `Ctrl+D`, `Ctrl+T`, `M` |
| New empty shot here | `Ctrl+Shift+N` |
| Record your voice | `Shift+R` |
| Mixer instead of the timeline, and back | `G` |

Drag clips to move them and their edges to trim. With `Ctrl` the rest makes room or closes up; with `Alt`, pressed on the way, a move makes a copy and a trim takes only one of two linked clips. `Escape` puts back what you are dragging.

**Punch in:** take the tool and draw a frame on the picture. The clip zooms to it; with a frame for the start and one for the end it becomes a slow push. This belongs to the clip and leaves the camera of the shot alone.

**Movies, sounds and other projects** stay where they are on your disk. Movies need [ffmpeg](https://ffmpeg.org). Stills and voice recordings are stored in the project.

**Export** in this mode writes the film as it was cut. *Send to Premiere / Resolve* writes a folder with a movie for each shot, the sounds and an XML file that puts everything in place. Shots go over whole, so they can still be trimmed there. Cuts, tracks, dissolves, opacity, volume and markers stay what they are; fades, punch-ins, titles and other speeds become part of the picture. If you have used the mixer, the finished sound is in there as well, see below.

### Mixing the sound

![The mixer with five tracks in three groups, a reverb and the master](docs/mixer.png)

`G`, or the button with the faders at the right of the timeline, shows the mixer in place of the timeline. Every track has a channel there, and so do tracks of pictures if something on them can be heard. Click a channel to see all of its settings on the right.

- **Fader, pan, `M` and `S`:** on a sound track, mute and solo are the same as the buttons in the timeline. On a track of pictures they are only for its sound. A double click puts a fader back, `Shift` makes small steps, and you can type a number below it. For pan, type *Left 30* or *R 20* in the settings of the channel. A solo silences everything else, the sound of pictures too.
- **Groups:** several tracks can go to one group, so all of the music has one fader, and one effect works on all voices. *Set up the usual groups* makes Dialogue, Music, Effects, a reverb and a limiter in one go. Which track goes where is up to you: click *Master* above its pan.
- **Sends:** a track can go to a group *as well*, as loud as you like. This is how several tracks share one reverb, and sound as if they were in the same room.
- **Master:** everything ends there. *Peaks* lights up if it was too loud somewhere; a click puts it out. Below its effects you see how loud the film is in LUFS, which is what broadcasters and video sites ask for, and *Measure the whole film* on the right does so without playing it. If there is an in and an out, it measures what is between them, as that is what gets exported.

Each channel can have effects. All of them have presets, so you rarely need the knobs. `Alt`+click turns one off to compare, `Delete` takes away the chosen one, and a right click moves it or copies it to another channel.

| | |
|---|---|
| EQ | Takes away or adds lows, mids and highs. Drag the points on the curve |
| Compressor | Brings loud and quiet closer together. With *Reacts to* it turns down the music while somebody speaks |
| Limiter | Nothing gets louder than you say, usually the last thing on the master |
| Reverb | From a small room to a cathedral |
| Delay | Echoes |

**Export** sounds the same as playback. *Export…* also writes only the *Sound* as a WAV file, 16 or 24 bit, and on request every group in a file of its own. *Send to Premiere / Resolve* leaves the clips as they are, without pan, groups and effects, and puts the mix and the groups next to them in the folder *Mix*.

**Scenes** of a film of many projects bring their mix along: a group of the scene goes into that of the film with the same name, with its effects. What has no match goes through the track that the clip is on. The master of a scene is only for the scene.

A film sounds as it always did until you use its mixer. After that, Anima before version 0.16 cannot open the project any more, and says so.

### The final look while you edit

`Shift+Y`, the button at the end of the row under the picture, or *View › Final look* turns the look of the whole film off and on again: of your own shots, of [linked scenes](#a-film-of-many-projects), and the look for the whole film on top. What is left is what is drawn, the way the camera sees it. That is quicker to play and to cut, and good for grading the film somewhere else.

- **Only a part of it:** with nothing selected, *Looks* on the right can also leave out just the look for the whole film, like a grade or grain, and keep those of the shots. A selected clip has the same choice for itself.
- **An export looks like what you see,** also what you send to Premiere or Resolve. The export window tells you if something is turned off.
- It is part of the edit, so it is saved, and undo brings it back. The final picture in *Animate* (`Y`) has nothing to do with it.

### A film of many projects

If each scene of your film is a project of its own, make one more project for the film and link the scenes to it. In *Edit*, choose *Import…* and take as many `.anima` files as you like, or drop them on the window. They are under *Scenes* on the left; *Add new* puts all of them into the film, by name.

- **Nothing is copied into the film.** It only remembers where the scenes are, so it stays small and opens fast.
- **When somebody saves a scene, the film shows it** within a few seconds. A clip that was never trimmed gets longer or shorter with its scene, and what comes after moves along. Undo does not bring back an old version of a scene.
- **The film never changes the file of a scene.** You can cut, trim, punch in, dissolve and set the volume as with any other clip. To work on a scene itself, right-click it and choose *Open the scene itself…*.
- **A scene is one clip** at first, with the pictures and sounds of its own edit. If its film has an in and an out, the clip begins and ends there. Lines show where its shots change.
- **Scenes with another size or frame rate** are fitted in. Anima tells you when you import one.
- **Scenes can have scenes in them,** for a reel of its own for example.
- **Scenes come with their final look,** which you can [turn off](#the-final-look-while-you-edit) together with that of your own shots. The files of the scenes are not changed. If somebody has it turned off while working on a scene, the film still shows that scene as it was made.

#### Working on the shots of a scene

*Clip › Break up into its shots* (`Ctrl+B`) turns a scene in the film into one clip for each of its shots. Now you can trim them, move them, leave some out or put another scene in between. The clips still show the scene: what is drawn there shows up here.

- **When the scene changes, the clips follow.** Those you never trimmed get longer or shorter with their shots. Those you did trim stay as they are.
- **New shots in the scene** are not put into your cut without asking. The scene says *1 new shot*, and *Add* puts it where it is in the scene.
- *Clip › Put back as one clip* makes one clip of it again, cut the way the scene is.

#### New shots for a scene

If the film needs a shot that no scene has, make it right there. *Film › New empty shot here* (`Ctrl+Shift+N`) puts an empty one after the clip at the playhead, or into the gap there, and double-clicking it lets you draw. Next to a scene, or in the middle of one, the new shot is one for that scene, with a number that fits between those around it.

- **It belongs to the film until the scene has it.** *Belongs to* on the right says which scene gets it, or that it stays a shot of the film.
- *File › Send to the scenes…* sends it along with your cut. An empty shot can be sent too, to say that one is needed there.
- **When the scene has taken it, it is one of its shots.** Your clip shows it as it is there, with the final look of that scene, and follows what is drawn on it from then on. What you drew stays in your project as a copy.
- Scenes with another size or frame rate get it made to fit.

#### Notes

*Clip › Note about this shot…* (`Shift+N`) lets you write what should be different, and draw on the picture to show it. The picture itself is locked, so nobody draws on a scene by accident. A note stays with its drawing, wherever the shot goes, and is in no export.

It works in any project: notes about its own shots are seen over the canvas while you draw, until you tick them off. *View › Notes…* lists them. Notes about something that is not in the film any more are at the end of the list on the right.

#### Sending it back to the scenes

*File › Send to the scenes…* tells the people who draw the scenes what you did: which shots are longer, shorter, moved, left out or new, and your notes. For every scene you see what will be sent, and you can add a few words.

- **The scene itself is not touched.** What you send is a small file next to it, `SC010 from Feature.animacut`. Sending again replaces it. If you change your cut back to that of the scene, *Send to the scenes…* takes away what nobody has taken yet.
- **Who draws the scene decides.** When the scene is open, Anima says at the top that there is something. *Take it* adds a new version of the scene's film, cut as in yours. The version from before stays, all drawings stay, and it is one step to undo. If there are new shots, you see what they look like before you take them. *Ask something…* sends a question back.
- **You see the answer** in the film, as soon as they have saved the scene: *Taken*, or what they want to know.
- Both can go on working meanwhile. If the scene has changed since you sent the cut, what is new there stays in.
- A scene that is still one clip in the film is in its shots after you have sent a new cut of it. Otherwise it would change once they take it.

This works well in a shared folder such as Google Drive. The film plays from its own copy of each scene, so nobody is kept from saving, and it goes on when you are offline. A scene that is only half synced is not taken: the last good version stays until the new one is complete. The copies are in the settings folder and take as much room as the scenes themselves; those that were not needed for 45 days are deleted.

If a scene was moved, right-click it and choose *Find the file…*; others in the same folder are found with it. When everything moves together, as on somebody else's computer, Anima finds the scenes by itself.

An export first gets the newest version of every scene. If one of them cannot be shown at all, Anima says so and exports nothing, rather than a film with a hole in it.

## Resizing a project

*File › Resize project…* gives a project another picture size, larger or smaller. You choose the size of the frame, in pixels, in percent or from the usual ones, and **everything goes along**: also drawings that are larger than the frame, camera moves, layer motion, guides and the effects in the compositor. Nothing is cut off.

- **Sharp** is made for drawings: lines and edges stay crisp when they get larger, while soft shading stays soft. **Smooth** is better for photos and painted backgrounds. **Hard pixels** keeps pixel art as it is.
- Pencil lines stay hard when they get larger, with every method but *Smooth*.
- If the new frame has **another shape**, such as upright for phones, choose whether all of the picture shows or it fills the frame.
- **Only change the frame** leaves drawings as large as they are, with more or less room around them.

It is one step to undo.

## Big projects

Anima is made for 4K drawings on many layers. It adapts to how much memory your computer has:

- **Drawings are kept packed.** Only what you worked with last is unpacked, up to a quarter of the memory. A shot with 757 drawings in 4K on 44 layers takes 0.7 GB instead of 3.7 GB.
- **Playback gets smooth after the first round.** Finished frames stay on the graphics card until something in them changes. Heavy shots can be slower the first time through.
- **Files are small.** Drawings are packed more tightly in a saved project, without any loss, and what looks the same is only stored once.
- **Autosave only writes what is new**, so it does not get slower as the project grows.
- **A long film can be many projects:** see [A film of many projects](#a-film-of-many-projects). Of a scene that is linked, only the drawings that are on screen are read.
- **Layers that cannot be seen cost nothing:** hidden ones, and those covered by solid paint.

To save memory, set the canvas no larger than you need, and close other programs that use the graphics card.

## AI apps

Anima has a built-in [MCP](https://modelcontextprotocol.io) server. With it an AI app such as Claude can work in the project you have open. It is off until you turn it on under *Help*, *Connect AI apps…*. The dialog then adds Anima to the Claude app, and has the command for Claude Code and the settings for other apps.

Things to ask for:

- "Set up twelve shots from this list, each with Ink, Colour and BG layers."
- "Which drawings are still marked *To fix*?"
- "Lay out the storyboard in this folder as an animatic to the music, two seconds a panel, with a dissolve at the end."
- "Look at shot 4. Does the timing of the jump feel right?"
- "Clean up the rough in shot 2 on a new layer, with thin black lines."
- "Let the cloud layer drift slowly to the left over the whole shot."
- "Export the film, and every shot as a PNG sequence."

It can look at frames, set up and change shots, layers, timing and marks, move layers with keys, draw, work on the edit, import, export and save.

- You see at the bottom of the picture what it does, and **each change is one step that you can undo**. It can only undo its own last one.
- **It draws only on layers of its own.** It follows a rough well, so clean-up, corrections and notes are what to ask for. Poses it has to make up tend to be stiff, even with a model sheet. A drawing that you change becomes yours, and it leaves it alone from then on. The same goes for all its drawings once the project has been opened again.
- Nothing changes while your pen is down. You can go on drawing in the meantime.
- It cannot close a project with unsaved work. It replaces a file only when it says so explicitly, and it is told to ask you before that.
- It reaches Anima on this computer only. But an AI app gets to see what it asks for, pictures of your frames too, and usually sends that to the company that runs it.

## Importing

Open files with *File › Open*, drop them on the window, or name them on the command line. If something could not be carried over, Anima tells you what and where.

### TVPaint (`.tvpp`, `.tvp`)

Clips become shots, with their layers, drawings, exposures, pre and post behaviours, blend modes, opacity, visibility, colour groups and in/out marks.

The format is not published. This importer was worked out from one TVPaint project, so files from other versions may hold surprises. The sound track is not part of these files; Anima takes it from where it was, or from next to the project. Not imported yet: camera moves, layer locks and stencils, and pictures or movies that the project only links to.

### Storyboard Pro (`.sbpz`, `.sboard`)

Choose *File › Import › Import Storyboard Pro project…*, or drop the packed project (`.sbpz`) or the folder of one that is not packed on the window. Scenes become shots. The panels of a scene follow each other in it with their lengths, and layers of the same name in one panel after another become one layer. Groups become folders. Camera moves, layer moves and opacity come along with their keys, dissolves too, and the texts below the panels become markers in the film.

Storyboard Pro draws with curves and Anima with pixels, so every drawing is painted once, at the size it has in the picture. A layer that grows during a move is painted at its largest, to stay sharp. If you want to work at a higher resolution, set it in Storyboard Pro before you import; making the project larger afterwards works on the pixels.

The format is not published. This importer was worked out from real projects and compared with the small pictures that Storyboard Pro keeps of every panel, but other versions may hold surprises. Text layers are left out, and other transitions than cuts become dissolves. Anima lists what it could not carry over.

### Photoshop (`.psd`, `.psb`)

Layers, folders, clipping, blend modes, opacity, locks, masks and solid colour layers, in 8, 16 and 32 bit; RGB, grey, indexed, CMYK and Lab. Opened on its own, a file becomes a new project. Into an open project it comes as a folder in the current shot.

Everything is converted to 8-bit RGB and masks are applied to the paint. Text and shapes come in as pixels. Adjustment layers and layer effects are left out.

### Keys (`.animakeys`, `.cfg`, `.xml`, `.py`)

From Anima, TVPaint, Storyboard Pro and Blender. See [Your keys](#your-keys).

### Sound

WAV, AIFF, FLAC, MP3, OGG and AAC, also from MP4 and MOV files. The file stays where it is on your disk, and the project remembers its place. You can move the whole folder of a project, with its sounds next to it or below it. If a sound or a movie is not found, Anima says so; right-click it and choose *Find the file…*, which finds others in the same folder as well.

Voice recordings are part of the project, and so are sounds that were added before version 0.11. *Move out to a file…* in the menu of such a sound makes it a file of its own and the project smaller.

### Photoshop brushes (`.abr`)

Sampled and round tips, with size, spacing, angle, scattering, texture, dual brush, transfer, colour dynamics, pose and paint mode. Bristle and erodible tips get a fixed tip of the same shape. Imported sets stay in the brush list; point at the name of one to see what is different from Photoshop. [How each setting compares](docs/photoshop-brushes.md).

## For developers

```
crates/anima-core   documents, brush engine, compositing, camera and nodes, file formats. No UI, no GPU.
crates/anima-app    the program: canvas, timeline, GPU compositor, tablet input, sound output
```

Paint lives in 128-pixel tiles that are shared until they change. Undo steps, held drawings and saved files therefore only cost what is different, and only tiles that changed are sent to the graphics card.

```bash
cargo test --workspace
```

`anima mcp` is what AI apps start. It speaks MCP over its input and output and passes each action on to the open window, over a connection on this computer with a password that changes every time. What the actions do is in `anima-core/src/api`, the rest in `anima-app/src/ai`.

`ANIMA_STATS=1` prints how long frames take, `RUST_LOG=info` prints more about everything, and `ANIMA_HOME` moves the settings folder.

To see how fast it is, make a heavy project (4K, 44 layers, 757 drawings) and run the same command again to measure what the engine needs for it. The second one measures the canvas, and `bench` everything else one by one:

```bash
cargo run --release -p anima-core --example heavy -- heavy.anima
```

```bash
ANIMA_HEAVY=$PWD/heavy.anima cargo test --release -p anima-app heavy -- --ignored --nocapture
```

```bash
cargo run --release -p anima-core --example bench
```

`tools` measures what each drawing tool needs for one frame, over lines that are there already. Name a tool to try only that one, and `HD` or `4K`:

```bash
cargo run --release -p anima-core --example tools -- smudge 4K
```

`cargo run --release -p anima-core --example tvpinfo -- FILE` (or `psdinfo`) shows what an importer makes of a file.

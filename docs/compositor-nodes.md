# Compositor nodes: what we have, and why

Compared with Blender 5.2 (read from the program itself: its 88 compositor nodes and the 17 ready-made effects that ship with it), and with what After Effects and Nuke artists reach for every day.

The rule for what gets in: it makes a hand-drawn shot look better, and it can be used without knowing how it works. Things for footage and 3D renders stay out.

## Where we stood

**Strong already:** what drawn animation needs and Blender has no node for. Tone and highlight, Rim light, Cast shadow, Light wrap, Replace colour, the wobble in Distort.

**Thin:**

- **Lens.** One node with three effects in it. Darker corners were always black, round and in the middle. Fringes were always red and blue, from the middle.
- **Light.** Glow only. No streaks, no lens reflections, no rays.
- **Focus.** A picture was in focus or not. Nothing in between, and a mask only faded the sharp picture into the blurred one, which looks like a double exposure.
- **Masks.** Every effect has a mask socket, but the only way to fill it was to draw a layer.
- **Basics** that everybody looks for: levels, sharpen.

Everything listed below is done.

## 1. Camera, lens and light

| Node | What it is for | Counterpart |
|---|---|---|
| **Focus** (new) | Tilt-shift, or sharp in a circle, or by a depth picture. The blur really grows, and what is near lies softly over what is sharp | Blender Defocus, AE Camera Lens Blur |
| **Lens blur** (more) | 7 and 8 blades, mirror lens rings, hearts, stars; rounded blades, oval discs, bright rims | Blender Bokeh Image |
| **Glare** (new) | Stars, the wide blue streak of anamorphic lenses, reflections inside the lens | Blender Glare, AE Optical Flares |
| **Light rays** (new) | Rays from the sun, a window or a lamp, with a shimmer | Blender Sun Beams, AE CC Light Rays |
| **Glow** (more) | The red halo that lights have on film | Nuke and Resolve halation |
| **Colour fringes** (new) | From the middle or to one side, hard or smooth | Blender Chromatic Aberration |
| **Vignette** (new) | Any colour, place and shape, any blend mode | Blender Vignette |
| **Camera shake** (new) | Hand-held, an impact, film in the gate; on ones or twos, with motion blur | AE Wiggle |
| **Letterbox** (new) | Bars for a wider picture, which can close and open; round corners | AE and Nuke guides |
| **Lamps** (new) | Makes bright parts brighter than white, so that a lamp counts as light and white paper as paper | What floating-point renders have by themselves |
| **Shape** (new) | An oval or a rectangle with a soft edge, for every mask socket | Blender Ellipse and Box Mask |
| **Levels** (new) | Black point, white point, middle | AE Levels, Nuke Grade |
| **Sharpen** (new) | Crisp lines, and clarity for painted backgrounds | Blender Unsharp Mask, Tune Image |

## 2. Stylise

| Node | What it is for | Counterpart |
|---|---|---|
| **Halftone** | Screentone dots and lines, by brightness | Photoshop Color Halftone |
| **Outline** | A line around a character, outside, inside or on both sides, or along the shapes in a finished picture | AE Stroke, Blender Freestyle |
| **Painterly** | Turns photos and 3D renders into brushwork, to go with drawn characters | Blender Kuwahara |
| **Posterise** | Few steps of brightness, with soft or hard edges | Blender Posterize |
| **Film grain** | Fifteen stocks, from 65 mm to a camcorder. Each has its own size, clumps, colours and place in shadows and lights | Blender Sensor Noise and Film Grain, AE Add Grain |
| **Old film** | Dust, scratches, flicker and gate weave | AE Bad Film |
| **Old screen** | Scan lines, a shifted picture, a bent tube | AE Bad TV |
| **Haze** | Fog that takes contrast and colour from what is far away, in one node | Nuke DepthFog |

## 3. Time and space

| Node | What it is for | Counterpart |
|---|---|---|
| **Motion blur** | From camera and layer moves, which we know exactly and need not guess | Blender Vector Blur |
| **Echo** | Trails of the frames before | AE Echo |
| **Hold frames** | A branch on twos or threes, or shifted in time | AE Posterize Time, Blender Retime |
| **Corner pin** | A picture on a wall, a screen or a page | Blender Corner Pin |
| **Displace** | Bends one picture by the brightness of another | Blender Displace |

## 4. The compositor itself

- **Node groups.** Several nodes as one, to use again in other shots. Each use has values of its own for what the group shows on the outside. Groups can be in groups, and can be kept for all projects.
- **Presets.** Twelve sets of ordinary nodes, such as *Night*, *Dream*, *Silent film* and *Cinema*, to drop in and take apart. Own looks can be saved beside them.
- **A look for the whole film,** on top of those of the shots, for the grade, the grain and the bars.
- **LUTs** (`.cube` and Hald pictures), to match what an editor or colourist uses. Those for log footage do not fit drawings.
- **Points on the canvas** for places and sizes, instead of numbers only.
- **Paper apart from paint.** The paper covers the whole frame, so that an outline or a rim light would find no edge, and everything white would glow. Nodes that go by what is painted or by what gives light get the picture without it, and it goes back under the result. New looks have the paper in a node of its own.
- **Help in place.** Nodes, sockets and values say what they are for when pointed at. A node that changes nothing where it stands has a sign that says why.
- **Light brighter than white.** Only the *Lamps* node makes it, so that older projects look as before. Colour nodes, moves and grain pass it on. Print, paint and screens do not. What is seen in the end keeps its hue: a yellow lamp stays yellow.

## What we leave out

Keying and spill, tracking and stabilising, denoising, cryptomatte, normals and colour space conversion: for footage and 3D renders. Separate and combine channels, maths and vectors: exactly the technical side that people should not need here.

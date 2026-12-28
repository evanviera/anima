# Brushes: Anima and Photoshop

What a Photoshop brush can do, whether Anima does it, and what happens to it when you import an `.abr` file.

**How this was checked.** Against real `.abr` files, among them ones with Adobe's own bristle, erodible and airbrush tips; against the settings that two other independent readers of the format know; and by drawing every brush before and after. Not against Photoshop itself: nothing here compares strokes with strokes that Photoshop painted. Where that matters, it is under [Not certain](#not-certain).

*Fixed* marks what was missing or wrong up to 0.9.0.

## Setting by setting

| In Photoshop | In Anima | |
| --- | --- | --- |
| **Brush tip shape** | | |
| Sampled tip, round tip, hardness, size, angle, roundness | Yes | |
| Flip X, Flip Y | Yes. Now also in the settings | |
| Spacing up to 1000% | Yes. The slider ended earlier | *Fixed* |
| Bristle tips | A fixed tip with the shape, density and thickness of the bristles. They do not bend or splay | *Fixed*: were plain round tips |
| Erodible tips | A fixed tip: point, flat, round, square, triangle, or the worn shape that is saved in the file. It does not wear down | *Fixed*: were plain round tips |
| Airbrush tips | A soft round tip. No spatter, and no cone that follows the tilt | In part |
| **Shape dynamics** | | |
| Size, angle and roundness: control, jitter, minimum | Yes. Roundness is now in the settings too | |
| Flip X and Y jitter | Yes. Now also in the settings | |
| Tilt scale | No | Missing |
| Brush projection | No | Missing |
| **Scattering** | | |
| Scatter, both axes, count, count jitter, and their controls | Yes. The controls and the count jitter are now in the settings | |
| **Texture** | | |
| Pattern, scale, invert, brightness, contrast, depth, texture each tip, minimum depth, depth jitter | Yes. All of it is now in the settings, with any pattern of an imported brush | |
| Modes | All | |
| Height and Linear Height | By Photoshop's formula. Before, a depth of a few percent did next to nothing, and that is what Adobe's charcoals use | *Fixed* |
| **Dual brush** | | |
| Tip, size, spacing, scatter, both axes, count, mode | Yes. All of it is now in the settings | |
| Flip | Yes | *Fixed* |
| **Colour dynamics** | | |
| Foreground/background: control and jitter | Yes. The control (fade, pressure, tilt…) is now in the settings | |
| Hue, saturation and brightness jitter | Yes | |
| Purity | Yes. Now in the settings. A grey stays grey, and no longer turns red | *Fixed* |
| Apply per tip | Yes: *Within a stroke* | |
| **Transfer** | | |
| Opacity and flow: control, jitter, minimum | Yes | |
| The buttons that let pressure control size or opacity | Yes. They no longer throw away the jitter and the minimum | *Fixed* |
| Wetness and mix | No, see mixer brush | Missing |
| **Brush pose** | | |
| Pressure, tilt, rotation, and overriding the pen | Yes. Before, a brush made for 9% pressure painted at full strength with a mouse | *Fixed* |
| **The rest** | | |
| Noise | Yes. It stays on the canvas like grain, and is no longer dragged into streaks | *Fixed* |
| Wet edges | Yes | |
| Build-up (airbrush) | Yes: *Keep spraying while resting* | |
| Smoothing | Yes. Off in the file is now off here | *Fixed* |
| Protect texture | No | Missing |
| **Saved with the tool** | | |
| Opacity, flow | Yes. Opacity now goes on last, over the texture, the dual brush and the wet edges | *Fixed* |
| Paint mode (Multiply, Screen…) | Yes: *Mixes as* | *Fixed* |
| Dissolve, Behind, Clear | No, paints normally | Missing |
| Pencil | Yes, with hard edges | *Fixed* |
| Mixer brush, smudge tool | Comes in as a brush that paints | Missing |
| **Files** | | |
| `.abr` of all versions, folders, patterns in the file | Yes | |
| Tool presets (`.tpl`) | No | Missing |
| Stylus wheel | The setting is kept, but does nothing | Missing |

When a brush of an imported set works in another way than in Photoshop, Anima says so: point at the name of the set in the brush list.

## Why colour dynamics seemed to be missing

They were there, and came along on import, but were hard to notice:

- The thumbnails in the brush list were all white. Brushes that vary the colour are now shown in colour.
- Half of it was not in the settings: what the background colour follows, and purity.
- With black, white or grey, hue and saturation jitter do nothing. Black starts with neither, in Photoshop as well. Pick a colour, or use brightness or the background colour.

## What changes for brushes that you have

- **Imported sets** are read anew each time that Anima starts, so they get all of this by themselves.
- **Presets that you saved** from an imported brush keep what they were saved with. Where one uses *Height* or *Linear Height*, it now says *Soft Height* and paints as before. Pick the other in the settings, or import the brush again.
- Brushes with an opacity below 100% *and* a texture, a second tip or wet edges look a little different, since the opacity now goes on last.

## Not certain

Adobe does not document these, and they cannot be told from the files. A stroke from Photoshop next to one from Anima would settle each:

- how exactly a soft round tip falls off
- the spacing of tips that are much longer than wide
- how far 100% scatter reaches
- how depth acts in the texture modes other than Height and Linear Height
- how wide and how dark wet edges are
- the curve of the texture's brightness and contrast

No file with colour dynamics switched on was at hand. Their import is tested with settings made for the test, by the names that the format uses.

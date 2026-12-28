For macOS 11 or newer, on Apple Silicon and Intel. Signed, and checked by Apple. If you have 0.2.0 or newer, Anima offers this version by itself. Otherwise open the disk image and drag Anima to Applications.

**Blend** is a new mode for the brush, the pencil, the line and the lasso fill (`F9`; `F2` goes back to normal painting). Press down on one colour of your picture and lift the pen on another one, and the stroke is a clean gradient between the two.

- All of the stroke changes while you draw. What lies between the two colours does not count and is painted over.
- Every brush keeps its texture, opacity and pressure, and bristles give a clean gradient as well.
- Where there is no paint, the stroke fades to nothing, and paint that is under it on the same layer fades with it.
- The colours come from everything you see. Turn *Look at all layers* off to take them only from the current layer.

Repeating a lasso fill with `Enter` while several layers are selected fills only on the current one now.

## If you come from 0.9

**Project files are much smaller**, and not a pixel is different. A project of 114 MB takes 34 MB now. How much it is for yours depends on the drawings: airbrush shrinks the most, dense paint the least.

- Saving is about twice as fast. The first save of an older project packs everything once, in the background, and takes longer.
- What looks the same in several drawings is only stored once.
- Projects also need less memory after opening.

**Sounds stay where they are on your disk** instead of being copied into the project. The same goes for the sound of movies.

- Move a project together with its sounds and movies, and Anima finds them again.
- If something is missing, Anima says so when you open the project. Right-click it and choose *Find the file…*; others in the same folder are found with it.
- Voice recordings and sounds that are in your projects already stay in there. *Move out to a file…* takes them out, and so does importing the original again.
- If the same file lies next to the project, Anima uses that one from now on. So keep it.

**Projects saved with 0.11 or newer cannot be opened by older versions**, which will say so. Your older projects open as before.

**Lasso fill** (`Shift+L`): draw around an area and it fills with your colour while the pen moves. The colour can vary over the area, in the way of clouds, strokes, grain or any pattern of your brushes, and with every drawing. The right button cuts out. With the TVPaint keys it is `H`.

**Brushes come closer to Photoshop's.** Imported sets pick this up by themselves at the next start.

- *Colour variation* in the brush settings has all of the colour dynamics.
- Textures with Height and Linear Height work as in Photoshop, and bristle and erodible tips get a tip of their shape.
- After an import you can see which brushes differ from Photoshop, and how.
- Brushes with an opacity below 100 % and a texture, a second tip or wet edges can look slightly different than before. Your own presets with Height textures keep their old look, now named *Soft Height*.

For macOS 11 or newer, on Apple Silicon and Intel. Signed, and checked by Apple. If you have 0.2.0 or newer, Anima offers this version by itself. Otherwise open the disk image and drag Anima to Applications.

**A thorough check of *Edit* and the mixer.** This version repairs what turned up, and is much quicker with long films.

**Fixed while cutting**

- Taking what a film sent you a second time added its clips again. And a shot that was added to a scene meanwhile could be left out without a word.
- Deleting and closing the gap could take away the wrong marker. Linked clips stay together when you change their speed or length.
- Copies stay on the tracks they came from, and off locked ones.
- A time, a volume or a number that you type goes to the clip or channel it was meant for, also if you click somewhere else to finish.
- `Escape` puts back marks and markers that you are dragging. `Alt`, pressed while trimming, takes only one of two linked clips.
- Long films fit in the timeline as a whole.

**Fixed in the sound**

- A film that began muted stayed silent when you turned the sound on.
- No more clicks while scrubbing, and clips that dissolve do not fade as well.
- All channels of files with more than two are heard, such as speech in the middle.
- What you add while the film plays is played too.
- In the mixer, bands of the EQ that are off stay off, and a track cannot reach the same group twice. You can type *Left 30* for pan and *2 s* for a time.

**Fixed in exports**

- GIFs run as fast as the film. Most of them were too fast.
- Cancelling works at once, also while the sound is written.
- *Send to Premiere / Resolve* switches off the tracks that a solo silences, and does not cut off a sound that several clips use.

**Quicker**

- Moving, copying, undoing and changing volumes with thousands of clips takes a fraction of the time.
- The small copies of movies are made two at a time, the one you look at first, and scenes share them.
- Long sounds and movies need much less memory while they are read.

Your projects stay as they are, and go back and forth between this version and 0.16.0.

## If you come from 0.15

**A mixer for the film.** `G` in *Edit*, or the button with the faders at the right of the timeline, shows it in place of the timeline.

- **Every track has a channel** with fader, pan, mute, solo, a meter and its effects. So do tracks of pictures if something on them can be heard. Until now the sound of shots and movies had no volume of its own.
- **Groups:** one fader and one set of effects for all of the music, or for all voices. *Set up the usual groups* makes Dialogue, Music, Effects, a reverb and a limiter in one go.
- **Sends:** several tracks can share one reverb.
- **Master:** everything ends there. It shows if something is too loud, and how loud the film is in LUFS, which is what broadcasters and video sites ask for.

**Five effects, with presets:** EQ, compressor, limiter, reverb and delay. The compressor can also turn the music down while somebody speaks: take the preset *Music under speech*.

**Only the sound:** *Export…* writes it as a WAV file, on request with every group in a file of its own. *Send to Premiere / Resolve* leaves your clips as they are and adds the finished mix and the groups in a folder.

**In a film of many projects,** the groups of a scene go into those of the film with the same name, with their effects.

**Also new**

- A solo silences everything else now. Before, the sound of shots and movies could still be heard.
- AI apps can see how the film is mixed.

Films sound as before until you use the mixer. Once you do, older versions cannot open that project. For all others nothing changes.

## If you come from 0.14

**New shots for a scene, made in the film.** If the film needs a shot that no scene has, make it right there and send it to the scene.

- *Film › New empty shot here* (`Ctrl+Shift+N`) next to a scene, or in the middle of one, makes a shot for that scene, with a number that fits between those around it. Double-click it to draw. *Belongs to* on the right says which scene gets it, or that it stays a shot of the film.
- *File › Send to the scenes…* sends it along with your cut and your notes. An empty shot can be sent too, to say that one is needed there.
- Whoever draws the scene sees what the new shots look like. *Take it* adds them to the scene, where they belong. Nothing that is drawn there is changed.
- Once the scene is saved, your clip shows the shot as it is there and follows what is drawn on it from then on. What you drew stays in your project as a copy.
- Scenes with another size or frame rate get the shots made to fit.

**Better with scenes that are broken up**

- A scene that is still one clip in the film is in its shots after you have sent a new cut of it. Before, the film could change once the scene had taken that cut.
- Clips keep to the right shot in more cases: when a shot is in the scene's film several times, when two clips of it follow each other, and at other speeds.
- A copy of a whole film folder uses its own scenes, sounds and movies now. Before, it went on using those of the folder it was copied from, as long as that was still there.

Films with new shots for a scene cannot be opened by older versions, and neither can what they send. For all others nothing changes.

## If you come from 0.13

**Work on the shots of a scene, and send it back.** In a film that is made of many projects, a scene does not have to stay one clip any more.

- *Clip › Break up into its shots* (`Ctrl+B`) makes one clip of each shot. Trim them, move them or leave some out. They go on showing what is drawn in the scene. *Put back as one clip* makes one of them again.
- Clips that you never trimmed get longer or shorter with their shots. Shots that are new in the scene are offered to you, and only come into your cut if you add them.
- *File › Send to the scenes…* tells whoever draws a scene how you cut it. For every scene you see what will be sent, and you can add a few words.
- The scene itself is not touched: what you send is a small file next to it. When the scene is open, Anima says at the top that there is something. *Take it* adds a new version of the scene's film, cut as in yours. The version from before and all drawings stay. *Ask something…* sends a question back.
- In the film you see whether they took it, once they have saved the scene. If you change your mind, *Send to the scenes…* takes back what nobody has taken yet.

**Notes about a shot** (`Shift+N` in *Edit*): write what should be different, and draw over the picture to show it. The picture itself is locked. A note stays with its drawing and is in no export. While drawing, notes are seen over the canvas until you tick them off, and *View › Notes…* lists them.

**The final look on and off** (`Shift+Y` in *Edit*, or the button under the picture): shows the film without any looks, both your own shots and linked scenes, to cut faster or to grade it elsewhere. On the right you can also leave out only the look for the whole film, or choose for a single clip. An export looks like what you see, also in Premiere and Resolve, and the scenes themselves stay as they are.

**Better in long films**

- The timeline is quicker with many clips, and long sounds take up much less memory.
- Dissolves and splits within one movie play and export faster.
- When a shot gets longer or shorter, clips on locked tracks move along, so that everything stays in time. A lock keeps you from changing clips by hand.

**Fixed in the editor**

- Dragging a clip to a new track and back again could make Anima quit.
- Sounds stay in time with their pictures when you trim, delete or change the speed and close the gap, also where a sound begins before its picture or goes on after it.
- The sound of `.m4a` files came a fiftieth of a second too late.
- Exporting a movie or GIF over an older one keeps the old file until the new one is complete, also if you cancel.
- In films sent to Premiere and Resolve: fades of shots without extra frames, files with the same name, and movies that are shorter than their clip.
- A voice recording is kept when the microphone is unplugged on the way, and when you close Anima or open another project meanwhile.
- If you go on working while another project is being opened, Anima asks before that work is gone. An import that is still going on does not end up in the other project.
- Nothing changes clips on a locked track any more, neither commands nor the panel on the right.
- What is imported during a drag, and what you do with a key during a drag, is not lost when you let go.
- Turning the loop on or off counts at once, also while the film plays.

Projects with notes, films with scenes that are broken up or with a final look that is turned off, and scenes that have answered a film cannot be opened by older versions. For all others nothing changes.

## If you come from 0.12

**A film can be made of many projects.** If every scene is an `.anima` file of its own, make one more project for the film, switch to *Edit* and import the scenes there. They are only linked: nothing is copied into the film, and when somebody saves a scene, the film shows the new version a few seconds later.

- *Add new* on the left puts all scenes into the film, by name. Each is one clip with its pictures and sounds, which you cut, trim, punch in and mix like any other clip.
- A clip that was never trimmed gets longer or shorter with its scene, and what comes after moves along.
- The film never changes the file of a scene. To work on one, right-click it and choose *Open the scene itself…*.
- Made for shared folders such as Google Drive: the film plays from its own copy of each scene, also when you are offline, and waits until a new version has arrived completely.
- An export gets the newest version of every scene first.
- Dropping an `.anima` file on the window in *Edit* links it now. In *Animate* it is opened, as before.
- Projects with linked scenes cannot be opened by older versions. All others can still be opened by 0.11 and 0.12.

**No more faint line around drawings** on coloured paper. It was there in previews, and in exports of shots with a camera move.

## If you come from 0.11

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

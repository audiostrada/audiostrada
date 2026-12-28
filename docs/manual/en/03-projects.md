# Projects

## What a project holds

A project is a folder that contains:

- the `.strada` file, which describes the song;
- an `Audio` folder: recordings and imported files are copied there;
- a `Models` folder: amp captures and impulse responses;
- a `Versions` folder: earlier saves;
- a cache of waveform pictures, rebuilt when missing.

File › New, Open, Save ([[Ctrl+S]]) and *Save as*. AudioStrada also saves on its own; after a
crash, it offers to recover the unsaved work at the next start, saying how long ago it was
saved: *Recover* opens it, *Discard* deletes it, and closing the window keeps it for the next
time.

## Templates

A template is a project ready to work in: its tracks, effects, routing, inputs, colours, tempo and
settings, with nothing recorded.

- File › *New project from a template…* lists AudioStrada's (band recording, vocals over a backing
  track, mastering) and yours. *Start every new project from it* makes the chosen one the start of
  every new project, tab and session; choose *Empty project* or untick it to go back.
- File › *Save as a template…* keeps the open project under a name. Recordings, MIDI, automation,
  markers and mix snapshots stay out of it. Saving under a name that exists replaces it. The files
  of the effects (amp captures, impulses) are copied with it.
- Select tracks, then Track › *Save the selected tracks as a template…* to keep only these: their
  effects, sends, routing, inputs and colours. A bus is saved with the tracks it holds.
- Track › Add › *Add tracks from a template…* adds them to any project, below the selected track.
  The buses they use are those of the project with the same names; the missing ones are added,
  with their effects.

## Undo and versions

Everything can be undone ([[Ctrl+Z]]) and redone ([[Ctrl+Shift+Z]] or [[Ctrl+Y]]), as many steps
back as the session holds.

Each save keeps the file it replaces in the project's `Versions` folder (the last 30). File ›
*Project versions…* lists them, with their age, number of tracks and length: click one, then
*Restore* (or double-click it). Restoring is a single step that [[Ctrl+Z]] takes back.

## Importing audio

File › Import audio ([[Ctrl+I]]) or drop files on the timeline. Each file gets its own track,
named after it: the quickest way to bring in a set of stems. A stereo file makes a stereo track.

AudioStrada reads WAV, AIFF, CAF, FLAC, ALAC, MP3, MP2, AAC (`.m4a`, `.aac`), Ogg Vorbis, and the
audio of MP4, MOV, MKV and WebM files.

A file keeps its own sample rate: at another one than the audio interface's, it is converted while
playing and the original is kept, so changing the interface's rate later loses nothing. A message
says so after the import. For the first audio of a project, it offers to switch the interface to
the rate of most of that audio, counted in duration (as much at the interface's rate, it stays).
If the interface refuses the rate, AudioStrada tries its half, then goes back to the one before.
The rate is the same for every project. With JACK and WASAPI it is set outside AudioStrada, so
nothing is offered. The Inspector shows the rate of a clip's file.

The **Browser** ([[Alt+3]]) lists the audio files of your folders, with a filter. With *Play on
select* ticked, selecting a file plays it. Drag a file onto the timeline, or double-click it to
add it on a new track.

![The browser](img/browser.webp)

## Keeping everything together

- File › *Collect media into the project folder* copies the files the project uses from
  elsewhere (audio, amp captures, impulses) into it, so that the folder holds everything.
- File › *Archive project…* packs the project with all its files into one `.tar.gz` file, to
  send or keep, without changing the project.

## Projects of other DAWs

File › Import › *Open a project of another DAW…* (or *Open project*, choosing the file) reads a
DAWproject (`.dawproject`, written by Bitwig Studio, Studio One, Cubase and others) or a Reaper
project (`.rpp`). AudioStrada writes it as a project of its own, in a new folder next to the
file, and opens it: tracks and folders (as buses), audio and MIDI clips, fades, volume, pan,
mute, solo, sends, volume and pan automation, tempo, time signature and markers.

- Plugins come back when they are installed here. Their settings come with them from a
  DAWproject; from Reaper they start on their defaults.
- The other DAW's own effects (its EQ, its reverb…) are left out, except the EQ, compressor,
  gate and limiter of a DAWproject, which become Strada-EQ, Strada-Comp, Strada-Gate and
  Strada-Limit. A message lists what was left out.

File › Export › *Export as DAWproject…* writes the project for another DAW, its audio files and
the plugins' settings inside. AudioStrada's own effects stay out: no other DAW has them.

## MIDI files

File › *Import MIDI file* ([[Ctrl+Alt+I]]) puts the file at the playhead on the selected
instrument track, all its parts in one clip; with no instrument track selected, it creates a
track per part. A MIDI file dropped on the timeline lands the same way, where it is dropped.
File › *Export MIDI file* writes the selected track, or all of them.

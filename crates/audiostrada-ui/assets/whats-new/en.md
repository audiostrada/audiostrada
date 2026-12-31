## 1.1.0

- Templates of projects and of tracks: start from one of AudioStrada's or your own, with its tracks, effects, routing and inputs.
- Timeline: tempo and time signature changes have a lane of their own.
- Hardware insert: external gear on a track, a bus or the master, its delay measured and compensated, exports in real time.
- Mixer: the separate outputs of a plugin (drum machine, sampler) each get a strip of their own.
- Transport: MIDI clock and timecode, sent to other devices or followed, and Ableton Link.
- Control surfaces with motorized faders, through Mackie Control (experimental).
- Express Mix: tracks and buses are arranged by dragging, and buses renamed.
- Adding tracks can give them effects, sends and an output; importing offers the sample rate of the files when the audio interface runs at another.
- Plugins load several at a time, and exports and Express Mix no longer freeze the window while theirs load.
- Menus open above every window, plugins included. Dialogs show at once at their size, and plugin windows open where they were left.
- Windows: when the graphics fail to start, AudioStrada falls back on DirectX 12, with a setting in Preferences.
- Linux and macOS: floating windows no longer go behind the main one while a clip's editor is open. They come back in the same order when the main window does, and the keyboard goes to the right one.
- Linux: a plugin's window takes the keyboard when it opens, and full screen can also be left on a screen without a top bar. The .deb and .rpm packages bring the libraries AudioStrada needs to start.
- macOS: quitting always asks about unsaved work, Cmd+S works again right after a file dialog, the transport's keys work from the windows of Audio Units, and a panel detached on a second screen goes full screen too.
- A click made while the computer is busy no longer lands in another window, such as the detached mixer.
- Keyboard: shortcuts can be changed in Preferences again, Escape closes the right window, and the digits work on AZERTY keyboards.
- Stretched clips: held notes keep their level and their pitch, where some dropped now and then. Projects with stretched clips may sound a little different.
- View › Follow the playhead can be turned off, and Ctrl-drag copies clips.
- Many fixes in edits, freezes, exports, recording, DAWproject, MIDI devices and effects when the sample rate changes.

## 1.0.2

- Linux: Preferences › Audio can start the JACK server with your own command line, and stops it when AudioStrada quits.
- Strada-Channel: wider ranges, from 30 Hz to 5 kHz for the low mid, 300 Hz to 16 kHz for the high mid, up to 5 kHz for the high pass and down to 50 Hz for the low pass.
- Strada-Channel: the gate gets a lookahead that keeps the attack of each hit, high and low pass filters on its detection (a tom no longer opens on the snare) and a listen switch.
- Closing the mixer's or the piano roll's own window hides it; View shows it again, or puts it back in the main window.
- Editors in full screen have a close button, and the note editor always keeps its last clip.
- Transport: changing the tempo or the time signature keeps the tempo changes further in the song.
- Dialogs follow the interface scale, and scroll when the screen is too short.
- Detached panels, editors and dialogs also draw at most one frame per screen refresh.

## 1.0.1

- Interface: much lighter on the processor and the graphics card. Moving the mouse draws at most one frame per screen refresh, and the window rests once the song is stopped and silent, even with armed instrument tracks.
- No crash report any more on a system without fonts.

## 1.0.0

- AudioStrada 1.0: the first public release.
- Windows: the program and its installer are signed.

## 0.3.1

- Effects: settings and presets change without clicks, and automation steps land on time.
- Express Mix: a power button in the mixer switches the whole Express Mix off and back on, in one undo step, saved with the project; exports follow it.
- Express Mix opens again with what was chosen for each track (included or not, instrument, steps ticked and their amounts); a track added since is marked New and left out until you switch it on.
- Express Mix: an effect it added and that you changed by hand stays as you set it; Before is the song without any Express Mix, one applied earlier included; the sends follow the ambience chosen.
- Express Mix: a broad cut where voices and brass sound nasal, high passes closer to the usual practice on voices, snare, guitars, overheads, strings and brass, and a gentler one on the hi-hat.
- Strada-Verb: no more folded tones in Vintage, 80s and Shimmer.
- Reaper import: VST2 and VST3 plugins keep their settings, looping items play round and round, and VST3 plugins are found on Windows (DAWproject too).
- Mixer: the space buses line up with the other strips.

## 0.3.0

- Keyboard instruments: Strada-Tines, Strada-Reed and Strada-EP80 electric pianos, Strada-Tonewheel organ with the Strada-Rotary effect, Strada-FM Keys, Strada-Mallets, Strada-808 bass and Strada-Grain.
- Other DAWs: DAWproject import and export, Reaper project import. Plugins keep their names, even while not installed.
- MIDI files are imported onto the selected instrument track, or dropped on the timeline.
- Help › Check for updates.
- Effects re-voiced on measured references: compressor characters, channel strip EQs, Tube EQ, Tape, Drive, Chorus, Phaser, Flanger, Rotary, Verb, MB-Comp and Max.
- Playback keeps decoded audio in memory: no more gaps when the system is short of memory, and a warning when a project exceeds the budget.
- Express Mix recognizes keyboard tracks and keeps a stereo pair named L/R centered.
- File dialogs open where that kind of file was last picked.
- Plugins installed while AudioStrada runs are found without restarting it.
- Dialogs open in windows of their own; editors, the browser and plugin windows stay above the detached panels, the last one clicked in front.
- A window covering an open menu steps aside until the menu closes; a detached panel minimized docks back into the main window.
- macOS: floating windows hide with the main window and show in full screen; clicking a plugin's slot brings its window to the front again.
- Linux: AudioStrada no longer comes back in front of another application.
- Windows: the installer shows AudioStrada's logo; the plugin sandbox no longer stalls while a plugin shows its own dialog.

## 0.2.1

- The AppImage installs itself: at its first start, AudioStrada offers to put it in your programs and the applications menu, with no administrator password, and to open `.strada` files with it. Preferences › General installs or uninstalls it later.
- The AppImage now updates itself like the Windows and macOS versions: *Download and install* replaces it with the new version and AudioStrada starts again.
- A month before your license's updates end, AudioStrada tells you so and, if your system installs new versions by itself (package repository, Flathub, Snap Store), gives the command that keeps the installed version.
- macOS: floating windows and plugin windows now hide while the main window is minimized, and come back with it.
- Windows: the installer now requires Windows 10 or later.

## 0.2.0

- Updates install from AudioStrada: click *Version … available*, then *Download and install*. On Windows and macOS, AudioStrada downloads the installer, checks it, and starts it.
- On Linux, the .deb and .rpm packages add AudioStrada's package repository: new versions then come with your system's updates (`sudo apt upgrade`, `sudo dnf upgrade`).
- This window, What's new, shows what changed after each update. It opens again from the Help menu.
- Help › Manual opens the manual on the web site.
- Entering a license now closes the License window and confirms it, with its plan, its holder and the updates it includes.
- Without a license, test versions now run in evaluation mode, like the final version: after 20 minutes, the sound drops out for a moment every 10 minutes. A license removes the dropouts.
- The AppImage now shows AudioStrada's name, description and icon in software centers.

## 0.1.0

The first preview, for testers: recording, editing, mixing, automation, the built-in effects and instruments, and CLAP, VST3 and LV2 plugins.

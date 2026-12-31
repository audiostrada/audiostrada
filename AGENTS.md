# AudioStrada: notes for coding agents

AudioStrada is a digital audio workstation for Linux, Windows and macOS, written in Rust, under
the GPL 3.0 or later. Read `README.md` for what it does, `docs/building.md` for system packages,
and `CONTRIBUTING.md` for the contribution rules. This file adds what an agent needs to work on
the code without breaking it.

## Workspace

| Crate | Role |
|---|---|
| `audiostrada-core` | Project model (`model.rs`), edits (`edit.rs`), routing, undo history, file format and migrations (`file.rs`, `legacy.rs`), temporary folders (`scratch.rs`) |
| `audiostrada-engine` | Real-time graph (`graph.rs`), compiled schedule with delay compensation (`schedule.rs`), transport, recording (`record.rs`), input taps (`tap.rs`), the project player (`project.rs`), nodes (`nodes/`) |
| `audiostrada-io` | Audio backends: PipeWire, JACK, ALSA, WASAPI, ASIO, CoreAudio, and a `dummy` one for tests |
| `audiostrada-dsp` | Built-in effects and instruments; `EFFECTS` and `EffectInfo` in `lib.rs` describe them |
| `audiostrada-media` | Decoding, encoding, resampling, peak files |
| `audiostrada-mp3` | MP3 encoder helper binary; the LGPL encoder (`shine-rs`) is linked here only |
| `audiostrada-midi` | MIDI devices, clips, files |
| `audiostrada-plugins` | CLAP, VST3 and LV2 hosting, each plugin in a sandboxed process |
| `audiostrada-editors` | Look and effect editors shared with the AudioStrada plugins: `theme.rs`, `widgets.rs`, `i18n.rs`, `controls.rs` (`EditorParams`), `frame.rs` (`FrameHost`, presets bar, A/B, Match), `presets.rs`, the editors of the built-in effects |
| `audiostrada-ui` | egui interface: `lib.rs` (the application, its commands in `commands.rs`), `document.rs` and `document/` (the open project), `actions.rs`, `keymap.rs`, `layout.rs`, `timeline/`, `mixer.rs` and `mixer/`, `prepare_window/` (Express Mix), the instruments' and Channel's editors |
| `audiostrada-license` | Licenses of the official builds |
| `audiostrada-rt` | Real-time safety tooling: channels, logger, allocation checks |
| `audiostrada-app` | The `audiostrada` binary and its command line |
| `audiostrada-test-plugin` | A minimal CLAP plugin built for the tests |

The toolchain is pinned in `rust-toolchain.toml`. Edition 2024, `rustfmt` at 100 columns.

## Build, check, test

- `cargo fmt --all`, then `cargo clippy --workspace --all-targets` with no warning (CI runs it
  with `-D warnings`).
- **Run the tests only with `scripts/test.sh`, never with a bare `cargo test`.** The suite is
  heavy (the interface tests run the whole application headless, thousands of frames each),
  and a bare run froze a developer's computer until it had to be restarted. The script runs it
  at the lowest priority, within half the processor and memory (a systemd scope on Linux), with
  `AUDIOSTRADA_NO_REALTIME=1`. Arguments go to `cargo test`:
  `scripts/test.sh -p audiostrada-engine sidechain`. Test the crates you touched first, the
  workspace (`scripts/test.sh`) once before committing, in the background. Release builds too
  stay throttled: `scripts/build.sh` (a release build of `audiostrada` by default), never
  while the tests run. CI keeps a plain `cargo test`: its machines have no one to disturb, and
  the code itself keeps renders and tests off real time.
- `scripts/coverage.py -p audiostrada-core` measures what the tests run (through
  `scripts/test.sh`, in `target/cov`, some 15 GB to delete afterwards); `--show <part of a path>`
  prints the lines missed. Windows' tests are skipped without `AUDIOSTRADA_TEST_X11_KEYS` and a
  display.
- **Light sweeps by default.** The interface tests that click everywhere (`test_sweep::script`)
  click three times sparser, and the level tests check every fourth factory sound, unless
  `AUDIOSTRADA_SWEEP=full` is set, as in CI. Set it after changing an editor's layout or a
  factory sound. Split a long test into several (`_0`, `_1`...) so that they run side by side.
- **Real time only for live audio.** A thread promoted with `audiostrada_rt::thread` runs before
  anything else on the machine, the desktop included. Only the live engine's adaptive worker
  pool, the audio backends and the plugin hosts' audio threads are promoted; renders (exports,
  tests) never are. `forbid_realtime()` or `AUDIOSTRADA_NO_REALTIME` turns promotion off, and
  a document under `cfg(test)` has no worker threads.
- **No render makes the interface wait for its plugins**: some take seconds each to load. A
  render (export, Express Mix, matched bypass) starts from `KeptRender::loading`, polled until
  `loaded()`, then `OfflineRender::ready`; a render made again keeps the same plugins. A
  project's own plugins load several at a time during `ProjectPlayer::sync`. A plugin whose
  place changes keeps its instance (`Plugins::set_aside`): loaded again, it would lose what its
  window changed since the last save.
- CI builds and tests on Linux, Windows and macOS. Code under `cfg(windows)` or
  `cfg(target_os = "macos")` is only checked there: read the APIs you call from the crate
  sources in `~/.cargo/registry` rather than from memory.
- `cargo deny check` runs in CI (`deny.toml`): new dependencies need a GPL-compatible license.
  Never link LGPL code statically into the main binary; the MP3 encoder runs as the separate
  `audiostrada-mp3` process for this reason, and ships next to `audiostrada` in every package.

## Rules of the code

**Audio thread.** `Processor::process` and everything it calls must not allocate, lock, log
with `tracing` or make system calls. Exchange data through `audiostrada_rt::channel` (lock-free
rings), hand objects back for freeing through the engine's garbage queue, log with
`audiostrada_rt::RtLogger`. Debug builds report allocations inside `rt_section`.

**Project model and files.** New fields of `Project`, `Track` and the like take
`#[serde(default)]` (often with `skip_serializing_if`) so that older files still load. A change
that old files cannot express bumps `file::VERSION` and adds a step to `file::migrate`. Data of
optional modules goes in `Project.extensions`, which every build keeps as it is.

**Edits and undo.** Project changes go through `doc.history_mut().edit(label, |p| ...)` (one
undo step, label translated with `tr`), `edit_merged` for a continuous gesture, or
`modify_unrecorded` for settings that are not undo steps. Put the logic in
`audiostrada-core/src/edit.rs` (or `routing.rs`) and test it there.

**Engine latency.** Effects declare their latency (`Effect::latency`, and
`audiostrada_dsp::declared_latency` when it depends on parameters); the scheduler aligns every
path with delay lines. What is played live (armed tracks, tracks always hearing their input) is
never delayed by other tracks: their players are delayed instead. Input monitors are
`set_unaligned`, live tracks `set_live`.

**Commands.** Every user command is an `Action` in `actions.rs` (category and English name),
run in `AudioStradaApp::run`, listed in the menus and the command palette, and swept by
`every_command_runs_without_a_panic`. A new default shortcut goes in a preset table of
`keymap.rs` and bumps its `VERSION` (and `upgrade` if old keymaps should receive it). A new
panel is a `Pane` in `layout.rs`, added to old saved layouts in `layout::load`.

**Interface texts.** Every visible string is an English key passed to `tr("...")` or
`trf!("... {name}", name = value)`, with its French translation in
`crates/audiostrada-ui/assets/i18n/fr/*.txt`: the English line, the French line, a blank line.
`every_text_has_its_french` lists what is missing. Write plain, sentence-case texts that name
things the way users do, without jargon; French uses the same terms as the existing
translations (Piste, Prise, Écoute, Mode prise…).

**Effects.** A built-in effect has its `INFO` (parameters with stable ids, ranges, defaults) in
`EFFECTS`, a factory in `create`, an editor in the interface, factory presets, and a section in
the manual (`<!-- effect:id -->` in `docs/manual/{en,fr}`, after
`node docs/manual/build.mjs --effects`). Parameter ids are stored in projects: never rename one.

**Measurements.** The plugins and hardware AudioStrada's models are measured or fitted against
are never named in this repository: not in code, comments, commit messages or files; models
take AudioStrada's own names (British Warm, Opto…). They, their fingerprints and how to measure
them (`audiostrada measure`, `measure-report`, `measure-presets`) live in the private
repository `audiostrada-measurements`, a clone of its own beside this one. Naming a plugin
elsewhere (the plugin catalog, a hosting quirk) stays fine.

**Comments.** Few and short, in English: one or two lines saying why, not what. Documentation
comments on public items and modules, in the same plain style. No emojis, no em dashes.

## Tests

- Unit tests sit next to the code (`#[cfg(test)] mod tests`). Engine tests render through
  `EngineProcessor::render` with `ChannelBuffers`; see `project.rs` (`fixture`, `render`).
- `crates/audiostrada-ui/src/app_tests.rs` drives the whole application headless on the dummy
  backend (`Harness::new`, `with_song`, `frame`, `act`); `test_sweep.rs` scripts a user trying
  every control. Add to them when you add a command, a panel or a window.
- Tests never touch the user's files: `config_dir()` points to a temporary folder under
  `cfg(test)`, file dialogs are cancelled, the network is not reached. Temporary files go in
  `audiostrada_core::scratch::dir(name)`, under one folder per process that the next run sweeps;
  never write directly into the system's temporary folder. Plugins are found with
  `Database::of_folder`: a scan of the system's folders would load every plugin of the machine
  in the process of the tests, and one of them can crash it.
- Test names are sentences saying what must hold
  (`takes_land_where_the_delayed_playback_was_heard`).
- **The acceptance suite** ([scripts/uitest](scripts/uitest/README.md)) uses a real AudioStrada
  with the mouse and the keyboard, as a user does. A new feature, command, panel or window comes
  with its scenario, written from its section of the manual, and a bug found by hand with the
  scenario that shows it. It takes the mouse and the keyboard for minutes: run it only when the
  user agrees, `python scripts/uitest/run.py <words>` for what you changed, everything before a
  release. `AUDIOSTRADA_PROBE=1` turns on what it sees with, `probe.rs`.

## Looking at the interface

- `AUDIOSTRADA_GRAPHICS_FAIL=crash` or `error` makes the main window fail to open unless it is
  drawn with DirectX 12, `crash-all` or `error-all` always: to try the fallback of `graphics.rs`
  on Windows (with `--profile`, so that your own preferences keep their choice).
- `AUDIOSTRADA_SCREENSHOT=out.ppm audiostrada project.strada` saves the main window after a few
  frames and quits. Combine with `XDG_CONFIG_HOME=<folder>` to start from a configuration of
  your own instead of the user's (a `Dummy` audio backend leaves the user's sound card alone;
  set `XDG_DATA_HOME`, `XDG_STATE_HOME` and `XDG_CACHE_HOME` too, or its autosaves land in the
  user's recovery folder and its log replaces theirs),
  and with `AUDIOSTRADA_SCREENSHOT_FRAME=<n>` and `--control` to set the window up through MCP
  before the shot. `AUDIOSTRADA_SCREENSHOT_ACTION=<Action>` runs a command first (its name in
  `actions.rs`, such as `Preferences`); `AUDIOSTRADA_SCREENSHOT_WINDOW=1` draws the other windows
  inside the main one and saves only the menu or window on top; `AUDIOSTRADA_SCREENSHOT_CLICK=x,y`
  clicks there (in points) half a second before the shot, to open a menu.
- `AUDIOSTRADA_SCREENSHOT_SYNTH=1 audiostrada` opens Strada-Synth's window (a window of its own,
  which the screenshot above does not show) on the sound named by
  `AUDIOSTRADA_SCREENSHOT_SOUND` and holds a chord, for a capture of that window from outside;
  `AUDIOSTRADA_SCREENSHOT_VIEW=oscillators`, `filter`, `modulation`, `effects` or `macros`
  chooses the view, `AUDIOSTRADA_SCREENSHOT_EXPERT=1` shows the expert controls.
- `AUDIOSTRADA_SCREENSHOT_DRUMS=out.ppm audiostrada` opens Strada-Drums inside the main window
  (viewports embedded), on the kit `AUDIOSTRADA_SCREENSHOT_SOUND`, the tab
  `AUDIOSTRADA_SCREENSHOT_VIEW` (`pad`, `pattern`, `effects`) and, in a new pattern, the rhythm
  `AUDIOSTRADA_SCREENSHOT_RHYTHM`; it saves the editor and quits (`AUDIOSTRADA_SCREENSHOT_FULL`
  for the whole window).
- `AUDIOSTRADA_SCREENSHOT_EFFECT=out.ppm audiostrada --control PORT project.strada` waits for
  the built-in effect `AUDIOSTRADA_SCREENSHOT_ID` to be added (through MCP, with its preset) to
  the track `AUDIOSTRADA_SCREENSHOT_TRACK` (`master` for the master), opens its editor inside
  the main window at the size its window would have, saves the editor alone a few seconds
  later and quits. Give the main
  window room for it (`AUDIOSTRADA_WINDOW_SIZE=1600x1400`); play the song for moving meters.
- `AUDIOSTRADA_RECORD=<file or fifo>` records the window as PPM frames for ffmpeg
  (`-f image2pipe -c:v ppm`), from `AUDIOSTRADA_RECORD_AFTER` seconds for
  `AUDIOSTRADA_RECORD_SECONDS`, cropped to `AUDIOSTRADA_RECORD_RECT=x,y,w,h` or to the window on
  top with `AUDIOSTRADA_SCREENSHOT_WINDOW`. `AUDIOSTRADA_RECORD_SCRIPT=<file.json>` plays timed
  gestures (`to`, `dur`, `down`, `up`, `click`, `double`, `mods`) and commands (`action`), and
  draws a mouse cursor; see `video_capture.rs`.
- `audiostrada --control PORT` lets `audiostrada mcp --connect PORT` drive a running window
  through the Model Context Protocol (`crates/audiostrada-ui/src/control.rs` lists the tools).
- `cargo run -p audiostrada-midi --example mackie_controller` is a Mackie Control surface without
  the hardware, on virtual MIDI ports (Linux, macOS): it plays the moves typed and prints its
  faders, lights and display (`mackie.rs` in `audiostrada-midi`, `surface.rs` in the interface).
- `AUDIOSTRADA_FRAME_STATS=1` prints every second the main window's frames, the time spent
  building them (in all, by panel) and what asked for them (`file:line` of the repaint request;
  egui's `context.rs` is input).
- `audiostrada help` lists the command line (render, compare, latency, devices, plugin scan).

## Windowing: floating windows

AudioStrada opens windows besides the main one: detached panels (mixer, piano roll, rack),
effect editors, the effect browser, Express Mix, every dialog (`dialog::Dialog`: About,
Preferences, Export, confirmations…), and plugin windows (built-in, third-party in process, and
third-party in a sandboxed plugin host, which is another process). They must behave the same
on every system, as Reaper's floating windows do.

### Expected behavior, on every system

- A floating window stays visible until it is closed. It never goes behind the main window.
- A detached panel never covers a window put over it, on whatever screen. For example, the
  mixer maximized on a second screen, clicked, does not hide the browser or a plugin window
  placed over it.
- The last window opened or clicked (an editor, a plugin, Express Mix, a dialog) is in front
  of the other floating windows, whatever screen it is on.
- Floating windows move freely from one screen to another.
- AudioStrada shows as one application in the taskbar, the Dock and Alt+Tab: floating
  windows have no entry of their own.
- Minimizing the main window hides the floating windows; restoring it brings them back.
- Minimizing a detached panel docks it back into the main window. Closing the mixer's or the
  piano roll's window hides it (View docks them back); closing another panel's docks it back.
- A window opens centered on the window it was opened from, so on that window's screen. It
  then opens where it was last left, if that is still on a screen.
- Opening a window that is already open, or clicking its effect in the mixer, brings it to
  the front. It must never get lost behind another window with no way to get it back.
- Menus are above every window, plugin windows included. Where they cannot have windows of
  their own (Wayland itself), a floating window over an open menu steps aside, behind the window
  showing it, until the menu closes.
- Floating windows never cover AudioStrada's system dialogs (file choosers, messages).
- When another application is in front, floating windows do not cover it.
- The transport's shortcuts (Space, R, Home…) work in every window: panels, editors, dialogs,
  Express Mix, and plugin windows in or out of process.

Test any windowing change with two screens and the mixer detached and maximized on the
second one. Open the browser and a third-party plugin from the mixer, move them over it,
click the mixer, then open them again. Open Preferences over a plugin window, open a menu
under a plugin window, minimize the main window, minimize the mixer.

The acceptance suite plays much of this on the real windows, the plugin's being that of
`audiostrada-test-plugin` in the sandbox: `python scripts/uitest/run.py windows: floating:`. It
does not see what is brief (a flash, a slide) nor how a window looks.

When driving the real windows from a script (`SetCursorPos`, `mouse_event`), move the mouse
a few pixels before clicking: egui-winit drops a click whose window has had no cursor
position since the pointer left it, so a teleported cursor clicks into nothing and looks like
a frozen window. `GetGUIThreadInfo` (capture, active, focus windows of AudioStrada's UI
thread) and `WindowFromPoint` tell where input really goes.

### Never break the other systems

Windowing code differs on each system and each part sits behind `cfg`. A change for one
system must not alter the others. The Linux behavior (X11, and Wayland run in X11 mode) and
the macOS behavior were tuned by hand; keep them unless they are tested on those systems.
Windowing changes have broken another system almost every time, so:

- **Windowing is wider than it looks**: viewports and their builders (`floating_builder`,
  `editor_window`, `detached_windows`), window levels, ownership, focus, positions and sizes
  (the fit of an editor to its content), and redraw scheduling (`request_repaint`,
  `animate`, the refresh rates in `lib.rs`).
- **Gate by system.** A fix for a bug seen on one system changes only that system: behind
  `cfg(...)` or `cfg!(...)`, the other branch keeping exactly what was there. Prefer `cfg!` in
  shared code so that every branch compiles on every system.
- **Shared changes only when tested everywhere.** Changing what every system does needs a test
  on Linux, Windows and macOS (the two-screen scenario above). Without that, gate it.
- **Say what was tested.** Before proposing a windowing change, list which systems it reaches;
  after it, tell the user which ones were tried and which still need trying.

### Shared code

- `floating_builder` ([lib.rs](crates/audiostrada-ui/src/lib.rs)) builds every floating
  viewport, with its `Floating` kind (`Panel`, `Editor`, `Browser`, `Dialog`).
- Dialogs are immediate viewports without decorations, moved by their title band, sized to
  their content ([dialog.rs](crates/audiostrada-ui/src/dialog.rs)). A modal one dims the
  window it comes from and takes its clicks. Drawn inside the main window (tests,
  screenshots: `embed_viewports`), they stay egui windows and modals as before.
- A dialog stays hidden until its window has the height of its content (`SETTLING` passes at
  most), then shows at its place: shown at once, it was seen shrinking.
- The system's windows are found by their titles, which are therefore unique: `floating_builder`
  numbers a second window wanting the same one ("Bass: Strada-EQ (2)", `windowing::give_title`).
  Read a window's title with `windowing::title_of`, never from egui.
- egui's `input_for` and `input_mut_for` open again a window closed during the pass, empty and
  taking the focus: a list closed in a dialog is, before the main window's pass ends. Read what
  is known of another window in `i.raw.viewports`, as `windowing::outer_area` does.
- System file dialogs are made by `dialogs::file_dialog()`, never `rfd::FileDialog::new()`: on
  Windows and Linux they belong to the window they are asked from (`dialogs::start` notes it).
  On Linux the main window has `_AUDIOSTRADA_DIALOG` meanwhile: plugin windows go down to the
  normal level, under the dialog. On macOS they have no parent (they would
  become sheets) and are above every window anyway.
- [windowing.rs](crates/audiostrada-ui/src/windowing.rs) notes, at the end of every
  viewport's pass, the menus it shows (its `Foreground` areas while a popup is open) on the
  desktop, in the system's units, where menus have no windows of their own. `stepping_aside`
  holds the rule, tested everywhere.
- A detached panel minimized while the main window is not goes back in. The main window's
  pass looks (`dock_minimized_panels`): eframe no longer runs a minimized viewport's callback,
  so its own pass never sees it. egui may not have seen the minimize either (on macOS it never
  follows that state while running): Windows and macOS ask the system, `own_windows` and
  `keep_windows_above` returning the minimized panels. Under X11 only `follow_main` tells it:
  egui, late, had the mixer minimized as it came back with the main window, and docked it.

### Menus in windows of their own

On Windows, on macOS and on Linux under X11 or XWayland, nothing steps aside for menus: each
menu, submenu or tooltip of a menu is shown in a small window over it
([menu_windows.rs](crates/audiostrada-ui/src/menu_windows.rs)). egui still runs the menu inside
its window; the small one shows a copy of what it drew and sends the pointer back.
`menu_windows::enabled` says where.

- These windows never take the focus, and close when their owner loses it. They are titled
  `MENU_TITLE` and a number, which tells them from the floating windows.
- **Linux:** override-redirect windows, transparent under a compositor (shadow, round corners).
  Off on Wayland itself (`x11_windows` off), where a window cannot be placed. Tried on GNOME
  Shell 50 only.
- **Windows:** opaque, with the round corners of Windows 11. `place_menu_windows` puts them at
  their place in pixels, on top of the topmost band, with `WS_EX_NOACTIVATE`, and
  answer `MA_NOACTIVATE` to clicks (`menu_proc`): the style alone let them take the focus from
  their owner, which closed the menu under the press. A click in another window closes the
  menu too. A new one is made hidden, placed and cloaked (`DWMWA_CLOAK`), shown, drawn, then
  uncloaked (`MenuWindows::place`): winit shows a window before giving it its place, and
  eframe draws a hidden one only ten times a second. The window showing the menu takes these
  steps in its own passes, some 15 to 45 ms in all: waiting for the main window's took 250.
  Tried on Windows 11, two screens. Not tried yet: screens of different scales, Windows 10.
- **macOS:** transparent, at the pop-up menu level, dressed once before they first draw
  (`dress_menu_window`). winit's windows all accept the keyboard, so `canBecomeKeyWindow` is
  replaced to refuse it for these; the system then sends them no moves of the pointer without a
  tracking area. In full screen it moves windows opened at the top of the screen down, so
  `constrainFrameRect:toScreen:` leaves these where they are put. Tried by the acceptance suite,
  in full screen and on a second screen of another scale. What came before, windows stepping
  aside, sleeps under it (see macOS below): take macOS out of `menu_windows::enabled` to go back
  to it, and out of the code once these menus have been lived with.
- Captures (`AUDIOSTRADA_SCREENSHOT*`, `AUDIOSTRADA_RECORD*`) keep the menus in their window.

### Windows

- **AudioStrada's own windows** (winit viewports) are all owned by the main window, set with
  `SetWindowLongPtrW(GWLP_HWNDPARENT)` in `own_windows`
  ([window.rs](crates/audiostrada-plugins/src/window.rs)), called at every frame from
  `keep_windows_above` ([lib.rs](crates/audiostrada-ui/src/lib.rs)). Windows then keeps them
  above it, hides them while it is minimized, and keeps them out of the taskbar.
- **The topmost band:** while AudioStrada (main window, one of its windows, or a plugin window
  of its own or of a plugin host) is in front, every floating window but the panels is
  topmost, so a panel clicked never covers them, and the last one activated is in front of
  the others. Windows entering the band are put there from the back to the front, keeping
  their order. With one of AudioStrada's system dialogs or another application in front, they
  leave the band once and stand just behind that window (only out of the band behind a shell
  window). Panels are never topmost. egui's window level stays `Normal` on Windows: winit
  rewrites the extended style on state changes, and `own_windows` puts back what it took.
- **Taskbar and Alt+Tab:** `floating_builder` sets `with_taskbar(false)` and no minimize box,
  except for panels, which dock back when minimized. winit also gives every window
  `WS_EX_APPWINDOW`, which puts even owned windows in Alt+Tab, and sets it again whenever a
  window's state changes. `own_windows` therefore removes it at every frame.
- **Maximized panels:** Windows shows the panels again when the main window comes back from
  minimized, but a maximized one came back at its normal size; `keep_maximized` maximizes it
  again, the window in front keeping the focus.
- **Window positions:** a position given to `ViewportBuilder` must not change from one frame
  to the next, or egui moves the window. `floating_builder` and dialogs compute it once.
- **Opening:** winit shows a window at Windows' own place and size, then moves it.
  `floating_builder` therefore keeps it hidden during its first pass, and a dialog until its
  height fits its content (`SETTLING` passes at most). Maximizing shows a window at its normal
  size first: a panel is cloaked meanwhile (`open_panels`).
- **Sandboxed plugin windows** live in the plugin host process. Never make them owned by, or
  children of, a window of AudioStrada's process: Windows would then share input between the
  two processes, and a busy plugin host would freeze AudioStrada. `HostWindow::follow` keeps
  them in place instead, as the topmost band above:
  - topmost while one of AudioStrada's winit windows, or a plugin window, is in front;
  - just behind one of AudioStrada's system dialogs in front;
  - left under another application when that one is in front;
  - hidden while the main window is minimized.

  These windows use the tool window style, to stay out of the taskbar and Alt+Tab. Windows
  refuses the foreground to a background process, so AudioStrada calls `allow_foreground`
  before `OpenGui` and `RaiseGui`, and the host then takes it: `raise` does, and so must
  `HostWindow::new`. Only shown, the first window of a process floated, but every later one
  (a plugin closed and opened again) stayed under AudioStrada's, its z-order changes ignored.
  `follow` checks the window's real topmost style rather than trusting what it last set (a
  plugin can take it off), and tries again twice a second at most when it is refused.
  Opening a plugin may select its track: the views following the selection must not give the
  focus back to another window then (`window-opened-selects`).
- **Plugin windows in AudioStrada's process** (sandbox off) are owned by the main window and
  in the topmost band with the other floating windows.
- **Redraws:** a window redrawn nonstop holds back the main window's redraws (its clicks kept
  for later, the timeline frozen). Editors that move on their own call `animate`, which
  redraws at the main window's rate on Windows; `raw_input_hook` avoids the same with lent keys.
- **Tests** on real Win32 windows in `window.rs`:
  `floating_windows_are_owned_by_the_main_window_and_float_above_panels` (the band part needs
  the test to get the foreground, else it says so and checks the rest),
  `menu_windows_stay_above_the_others_without_the_focus`,
  `a_maximized_panel_comes_back_maximized_with_the_main_window`,
  `plugin_windows_hand_back_audiostradas_keys`.

### Linux (X11; Wayland runs in X11 mode)

Tried on GNOME Shell 50 (Mutter, Wayland session, AudioStrada through XWayland), two screens,
2026-11-22, driving the windows from a probe (`_NET_ACTIVE_WINDOW`, `_NET_MOVERESIZE_WINDOW`,
`_NET_WM_STATE`, `WM_CHANGE_STATE`) and reading `_NET_CLIENT_LIST_STACKING`. The acceptance
suite was played there on 2026-12-30, in headless sessions (below). Not tried on KWin or other
window managers yet.

On Wayland itself (Preferences, "Several screens" off) the suite sees no window: menus, dialogs
and an effect over a menu were tried by hand, on pictures of the desktop. The window clicked
comes to the front, over the effects, which nothing can keep above it. egui knows neither the
place nor the size of a window there (`inner_rect`): take the size from `viewport_rect`.

- **Above the main window:** `follow_main` ([window.rs](crates/audiostrada-plugins/src/window.rs)),
  called from `keep_windows_above` ([lib.rs](crates/audiostrada-ui/src/lib.rs)), makes every
  other window of the process `WM_TRANSIENT_FOR` the main one, as owned windows on Windows: it
  never goes behind it, and Mutter then gives the focus between AudioStrada's windows without
  "is ready" notices. On Mutter transient windows still move to another screen and maximize
  there (the worry behind the revert of 0ec8c08). Mutter restacks neither on `ConfigureWindow`
  nor on `_NET_RESTACK_WINDOW`, so restacking is no alternative.
- **The band:** every floating window but the panels floats (`floating_level`, egui's
  `AlwaysOnTop`, `_NET_WM_STATE_ABOVE`) while the active window is AudioStrada's or a plugin
  window (transient for the main one); with another application in front, none does.
  Sandboxed plugin windows do the same in `HostWindow::poll`.
- **Titles:** winit reports no window title on X11, so egui's viewport titles stay empty:
  another reason for `windowing::title_of`.
- **Activation:** Mutter refuses `_NET_ACTIVE_WINDOW` stamped 0 after a newer user action
  (the window only demands attention): `activate` sends the server's time, and checks the
  request: XWayland may drop one sent on a connection closed right after it. The last window
  opened is activated by `follow_main` once it is listed, since its own request may come
  before it is transient; not those mapped again with the main window. A plugin's window asks
  for it itself, once mapped, unless another application came in front (`HostWindow::poll`).
- **Menus**, on Wayland itself only: the floating windows over a menu drop to the normal level (`uncover_main`); over
  one of the main window's they also stop being transient meanwhile, so that it can come above
  them. The window showing the menu is activated 200 ms later, once the window manager has
  applied those changes. Once it closes they are transient again and the active window
  (About, opened from the menu) is activated again on top. The main
  window publishes the menu in `_AUDIOSTRADA_MENU` (window, left, top, right, bottom):
  sandboxed plugin windows over it step aside the same way.
- **Main window minimized:** the floating viewports are hidden (`with_visible` in
  `floating_builder`); plugin windows unmap themselves while it has `_NET_WM_STATE_HIDDEN`. The
  window manager forgets states of unmapped windows: `follow_main` maximizes again the windows
  that were, and plugin windows set their states again before mapping. A window mapped again
  takes the focus: `follow_main` gives it back to the main one, and plugin windows ask for none
  (`_NET_WM_USER_TIME` at 0). Restored within its 100 ms between two looks, the main window was
  never seen minimized: the interface tells it (`main_window_minimized`).
- **Back in the same order:** each window comes back in front, whenever its process shows it.
  `keep_order` notes their order (`_NET_CLIENT_LIST_STACKING`), the plugins' among them, and
  once they are all back with their levels raises, once, those that lost it.
- **A window closed:** Mutter gives its focus to the window it is transient for, always the main
  one. `follow_main` gives it to the window used before, as Windows does. It looks ten times a
  second only: a click or a key notes the window at once (`window_used`), or the mixer that has
  just opened an effect is not known to have been used.
- **Taskbar, pager, Alt+Tab:** `follow_main` adds `_NET_WM_STATE_SKIP_TASKBAR`, `SKIP_PAGER` and
  `_KDE_NET_WM_STATE_SKIP_SWITCHER` to every window but the main one; plugin windows get them
  before they are mapped. Mutter refuses to minimize a window skipping the taskbar (and a
  transient one): on GNOME a detached panel cannot be minimized, so it docks back only when
  closed (the mixer and the piano roll: through View). Window managers that allow it report
  `_NET_WM_STATE_HIDDEN`, which `follow_main` returns and docks after 300 ms: a panel coming back
  with the main window has it for an instant.
- **Leaving full screen:** winit asks for the window's place right after. Still as large as the
  screen, and on one without a top bar, Mutter takes that for an old application's way to ask
  for full screen, which could not be left there: `leaving_full_screen` asks again for a second.
- Plugin windows are `WM_TRANSIENT_FOR` the main window; the transport's keys are grabbed.
- **Plugin windows open where they were left** (`places`, by title, as long as their process
  runs; macOS too, Windows with its own `PLACES`): the visible frame's corner is kept and asked
  for with `USPosition`. Mutter shifts a window opened within a few milliseconds of the previous
  one's closing: leave a delay when testing it. The first time, one opened from another window
  than the main one is centered on it (`over_opener`), so on its screen.
- **Trying it without touching the desktop:** `dbus-run-session gnome-shell --headless
  --wayland --wayland-display=<name> --virtual-monitor 1920x1080 --virtual-monitor 1920x1080`
  runs the same Mutter with two screens and its own XWayland (its display and auth file are in
  its log and in `$XDG_RUNTIME_DIR/.mutter-Xwaylandauth.*`). Give it a runtime folder, a home
  and XDG folders of its own, and several run side by side. XTEST goes through the remote desktop
  portal, which asks permission, again after some ten idle minutes: its dialog is accepted there
  through the accessibility bus (`Atspi`), then the acceptance suite plays as on a real desktop.
  A new session starts on the Activities overview, which keeps the keyboard: Escape first.
- **Moving a window from a script:** Mutter keeps a window moved by `_NET_MOVERESIZE_WINDOW`
  whole on the screen; one dragged by its title bar goes past the edge.
- Tests (Xvfb, `AUDIOSTRADA_TEST_X11_KEYS`, one at a time; run by CI):
  `plugin_windows_hide_while_the_main_window_is_minimized`,
  `floating_windows_stay_transient_for_the_main_window_but_while_stepping_behind`,
  `the_window_used_before_the_one_closed_gets_the_focus_back`,
  `plugin_windows_take_the_focus_when_they_open_but_not_from_another_application`,
  `plugin_windows_find_their_order_again_when_the_main_window_comes_back`,
  `leaving_full_screen_is_asked_again_until_it_is_done`.

### macOS

Tried on macOS 26.4.1 (Mac mini M1), 2026-12-30, by the acceptance suite and other programs
moving the mouse, with third-party plugins in the sandbox (CLAP, VST3, Audio Unit): on one
screen (3008×1692 points, Retina), and on a second one of another scale, a virtual one
(`CGVirtualDisplay`, private to macOS, gone with the program that makes it). Not tried yet: a
hand on the mouse for the new menus and the Dock, two real screens, Stage Manager, one Space for
all screens.

- **Finding the windows:** `keep_windows_above` ([window.rs](crates/audiostrada-plugins/src/window.rs)),
  called at every frame from `keep_windows_above` ([lib.rs](crates/audiostrada-ui/src/lib.rs)),
  handles winit's windows by class name. Key-value observing renames that class
  (`NSKVONotifying_WinitWindow`): an exact match left every floating window alone, with no
  level, no stepping aside and no hiding with the main window (`is_winit_window`).
- **Levels**, while AudioStrada or one of its plugin hosts is the active application, the
  normal level otherwise (`keep_above`, `HostWindow::poll`): detached panels float
  (`NSFloatingWindowLevel`), every other floating window (editors, browser, Express Mix,
  dialogs, plugin windows of every process) one level above them, in one band, so that a panel
  clicked never covers them and the last one clicked or raised is in front. The main window
  rises one level above the band while it shows a dialog drawn inside it. Levels hold across
  processes, so the plugin hosts' windows need no message.
- **Menus without windows of their own** (asleep, see above): a window of this process over a
  menu drops behind the window showing it, at that window's level (not lower, or a window over
  the mixer's menu would go behind the main window too). Once the menu closes it goes to the back of the band (`orderBack`) and the key window
  (About, chosen from the menu) is ordered front again. The main window is redrawn every 50 ms
  while a menu or an inner dialog is noted: the pass closing a menu does not see it closed, and
  without another one the windows stayed aside and About under them for a second.
- **Sandboxed plugin windows over a menu** cannot be told to move: `plugin_host_frames` reads
  the frames of the windows of AudioStrada's executable in other processes from
  `CGWindowListCopyWindowInfo` (no permission needed for frames), and the window showing a
  menu that one of them covers rises above the band until it closes. This process's windows
  not over the menu are lifted along (`lifted_level`), in the same order, so they stay where
  they were; only the plugin windows go under it meanwhile. No request was added to the
  sandbox protocol.
- **Bringing a plugin window to the front:** since macOS 14 activation is cooperative.
  `allow_foreground` yields the activation to the plugin host before `OpenGui` and `RaiseGui`
  (`yieldActivationToApplication`), and `HostWindow::raise` calls `activate`; older systems
  keep `activateIgnoringOtherApps`.
- **Main window minimized:** its other windows are ordered out and come back with it; plugin
  windows hide while it is minimized or hidden (the parent given to plugin hosts is the main
  window's number, which `HostWindow::poll` looks for among the windows on screen). Restoring
  through Accessibility brought everything back; the Dock ignores synthetic clicks, so the Dock
  itself still needs a hand on the mouse. A detached panel minimized docks back.
- **Back in the same order:** windows ordered in again come in front one after the other. Each
  notes the windows it is over (`note_under`), those of the other processes too, and comes back
  just above the first of them still there (`come_back`), whichever comes first.
- **The keyboard** (`watch_keyboard`): AppKit gives it, once a window closes, to the one with the
  highest level; `watch_windows_closing` gives it to the one used before. A right click brings
  neither its window nor the application to the front, and the menu it opened closed at once:
  `watch_right_clicks` does it. A plugin host stays the active application once its last window
  is closed, and no window then has the keyboard: it gives the activation back to AudioStrada
  (`give_keyboard_back`), before the plugin takes its editor down, which can last a second.
- **Quit** (`watch_quit`): winit lets the system end the application at once, unsaved work and
  all (Cmd+Q, the Dock, a shutdown). The application's delegate answers instead: the interface
  asks about unsaved work first, the main window brought back if it was minimized.
- **File dialogs** run in the main thread (`runModal`), the interface and its control channel
  stopped meanwhile. The floating windows go down to the normal level first (`stop_floating`), or
  they stay over the application in front. The releases of the keys held go to the dialog:
  `let_go_of_keys`, or the next Cmd+S passes for a repeat and saves nothing.
- **Places:** editors and plugin windows open in the middle of the screen of the window they are
  opened from, whole, rather than in the middle of that window.
- **Full screen:** every floating window and plugin window gets
  `NSWindowCollectionBehaviorFullScreenAuxiliary`, and shows over the main window in its full
  screen Space.
- **Keys:** a local key monitor (`watch_keys`) takes the transport's keys from plugin windows
  before the plugin sees them; Space was checked in a plugin window, Preferences, an editor
  and Express Mix.
- **Driving it from a script:** send the modifier keys' own presses and releases
  (`flagsChanged`), not only flags on the key: winit otherwise keeps Command held, and the next
  click on a mixer slot is a Command-click, which removes the effect. The first click on a
  window of AudioStrada that is not the key window may only make it key. Let Home and the arrows
  go without their Fn flag: Fn stays held otherwise, and the system takes Fn+M for itself.
- Tests: `winit_windows_are_found_under_key_value_observing`,
  `windows_back_with_the_main_one_find_their_order_again`,
  `the_system_never_ends_audiostrada_over_unsaved_work`,
  `windows_lifted_for_a_menu_keep_their_order_above_the_window_showing_it`.

## Commits and documentation

- Commit messages: one short line saying what changed for the user, often prefixed by the area
  (`Mixer: ...`, `Tests: ...`, `CI: ...`). No issue or person mentions.
- One commit per coherent change, with its tests; never commit files you did not create on
  purpose (scratch notes, local experiments).
- User-visible changes update the manual in both languages (`docs/manual/en`, `docs/manual/fr`)
  and, when it lists the feature, `README.md`.

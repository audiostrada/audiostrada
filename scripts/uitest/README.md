# The acceptance suite

A virtual tester: it starts a real AudioStrada, uses it with the mouse and the keyboard as a
user does, feature by feature, and checks the project, the windows, the sound exported and how
fast it all was. It finds what the unit tests cannot: a menu behind a window, a click lost, a
freeze, a picture missing.

```sh
scripts/build.sh                                # the executable it tests
scripts/build.sh --release -p audiostrada-test-plugin   # the plugin it opens
python scripts/uitest/run.py                    # every scenario
python scripts/uitest/run.py midi "crossfade"   # those with one of these words in their name
python scripts/uitest/run.py --list             # their names
python scripts/uitest/run.py --app <path>       # another executable, an installed one say
```

Python 3.10 or later is all it needs. **Leave the mouse and the keyboard alone while it runs.**
It waits until nobody has used them for a few seconds, and stops as soon as the mouse is moved:
the scenario is then played again from its start.

Each scenario has a folder of its own in the system's temporary folder (`audiostrada-uitest`),
emptied first: a new profile, so that neither your settings nor your projects are touched, the
files it makes, the log, and a picture of each window when it failed. The sound goes to the
silent device, and your plugins are neither scanned nor loaded. A failure is played again and
reported only if it happens twice; what passed the second time says so. A scenario this computer
cannot play (a second screen is missing) is skipped, and says why.

## How it works

- With `AUDIOSTRADA_PROBE=1`, the application tells through its control channel what its windows
  show and where (`crates/audiostrada-ui/src/probe.rs`): the controls as the accessibility tree
  names them, the texts painted, and where a time, a note or an automation point is.
- [driver/app.py](driver/app.py) finds things by their names there, and uses the system's own
  mouse and keyboard events: nothing is clicked from inside the application. It refuses to click
  or type in another application's window.
- What depends on the system is in one module for each, with the same functions:
  [driver/windows.py](driver/windows.py), [driver/linux.py](driver/linux.py) and
  [driver/macos.py](driver/macos.py).
- [scenarios](scenarios) has a file for each chapter of the manual, and
  [floating.py](scenarios/floating.py) for which window is over which, as AGENTS.md wants it.

## On Linux

Written for GNOME on Wayland, AudioStrada's windows going through XWayland.

- The first time, GNOME asks to allow the remote interaction: accept it, keyboard and mouse
  included. The suite waits for it. It is asked again when the suite has not run for some ten
  minutes.
- The file dialog is the desktop's own (Nautilus), a window of Wayland that X11 does not see: it
  is read as a screen reader does, through `libatspi`, and only while AudioStrada waits for it.
- X11 does not see the windows of Wayland over AudioStrada's either: the pointer that does not
  arrive tells it, and nothing is clicked then.
- `python3 scripts/uitest/headless.py --sessions 4` plays it without taking the mouse, in GNOMEs
  without a screen, two virtual screens each, and gives each a part of the scenarios. It takes the
  words and the options of `run.py`, and needs `gnome-shell`, `xwayland`,
  `xdg-desktop-portal-gnome`, `nautilus`, `python3-gi` and `gir1.2-atspi-2.0`. Before a release,
  play the suite on the real desktop all the same.

## On macOS

- The program it is started from (Terminal, an editor) needs two permissions, in System Settings,
  Privacy & Security: Accessibility, for the mouse, the keyboard and the windows, and Screen &
  System Audio Recording, for the titles of the windows and the pictures. Start that program
  again once they are given.
- The Python 3.9 of Apple's command line tools (`xcode-select --install`) is enough there.
- The screen is kept on meanwhile; a locked session waits, as when someone is there.
- The Dock takes no click from a program: `minimize` and `restore` go through accessibility, as a
  screen reader does. Try the Dock by hand before a release.
- "Ctrl" in a scenario is Cmd, but for the few shortcuts that macOS keeps for itself (`CONTROL` in
  the driver), which are on Control there.

## On GitHub's machines

The Acceptance workflow, started by hand from the Actions tab, plays it on Linux, Windows and
macOS, or one of them, whole or by words separated by commas. The logs and the pictures of the
scenarios are kept a week with the run. These machines have no graphics card, and Windows one screen
(`second_screen.py` gives macOS a virtual one): it does not replace real computers before a release.

## Writing a scenario

```python
@scenario("a clip is moved with the Smart tool")
def move(start):
    app = with_tone(start)
    app.drag(on(app, "tone", 2.0), on(app, "tone", 3.0))
    app.expect(lambda: shape(app.clips("tone")), [(1.0, 4.0)], "the clip moved", close=0.02)
```

- Its name says what must hold. It does what the manual says, with the gestures and the keys of
  the manual; the control channel (`app.call`) only prepares what is not being tested.
- Check what the user gets: the project, then the sound (`render`).
- Never wait for a fixed time: `app.wait`, `app.expect` and `app.find` go on as soon as they can.
- Texts are those of the interface in English.
- Figures go in the dictionary a scenario takes as its second argument; they are compared
  between runs on the same computer only.

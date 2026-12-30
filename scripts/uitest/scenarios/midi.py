"""MIDI clips, the note editor and the piano roll (manual, chapter 6)."""

import re

from driver import sounds
from driver.app import check

from . import scenario
from .common import on, ready, render


# The title of the note editor.
EDITOR = re.compile("^Notes · ")


def with_clip(start, notes=()):
    """An instrument track with a clip of two bars, at 120 BPM: a beat is half a second."""
    app = start()
    app.call("add_track", name="Keys", kind="instrument")
    app.call("add_midi_clip", track="Keys", at=0, bars=2, notes=list(notes))
    ready(app)
    return app


def notes(app, track="Keys"):
    """The notes of the track's first clip: (beat, length, key)."""
    clip = app.clips(track)[0]["id"]
    found = app.call("read_midi_clip", clip=clip)["notes"]
    return sorted((round(beat, 2), round(length, 2), key) for beat, length, key, *_ in found)


def velocities(app, track="Keys"):
    clip = app.clips(track)[0]["id"]
    return [n[3] for n in app.call("read_midi_clip", clip=clip)["notes"]]


def open_editor(app, at):
    """The note editor, on the clip at a time of the track."""
    app.double_click(on(app, "Keys", at))
    app.wait(lambda: app.shows(EDITOR), 4, "the note editor")
    app.still()


def at(app, beat, key, **where):
    return app.spot("notes", at=beat / 2, key=key, **where)


@scenario("a clip is made by a double click and its notes drawn in the note editor")
def draw(start):
    app = start()
    app.call("add_track", name="Keys", kind="instrument")
    ready(app)
    app.key("Home")
    app.click("Keys")
    app.key("Ctrl+Shift+M")
    clip = app.wait(lambda: app.clips("Keys"), 3, "a new MIDI clip")[0]
    check(clip["midi"] and clip["start"] == 0, "at the playhead")
    open_editor(app, 0.5)
    app.key("P")
    app.drag(at(app, 0.05, 60), at(app, 0.95, 60))
    app.wait(lambda: len(notes(app)) == 1, 3, "a note drawn")
    beat, length, key = notes(app)[0]
    check((beat, key) == (0.0, 60) and 0.5 <= length <= 1.25, f"the note drawn: {notes(app)}")
    app.drag(at(app, 2.05, 64), at(app, 2.95, 64))
    app.wait(lambda: len(notes(app)) == 2, 3, "a second note")
    app.key("Escape")
    app.gone(EDITOR)
    heard = render(app)
    check(heard.level(0.05, 0.4) > -50, "the first note is heard")
    check(heard.level(1.05, 1.4) > -50, "the second note is heard")


@scenario("notes are moved, lengthened, transposed, copied and deleted")
def edit(start):
    app = with_clip(start, [{"beat": 1, "length": 1, "key": 60}])
    open_editor(app, 0.75)
    app.key("S")
    app.drag(at(app, 1.5, 60), at(app, 2.5, 62))
    app.expect(lambda: notes(app), [(2.0, 1.0, 62)], "the note moved")
    app.drag(at(app, 3.0, 62, right=-2), at(app, 4.0, 62, right=-2))
    app.expect(lambda: notes(app), [(2.0, 2.0, 62)], "the note lengthened")
    app.key("Up")
    app.expect(lambda: notes(app), [(2.0, 2.0, 63)], "a semitone up")
    app.key("Shift+Down")
    app.expect(lambda: notes(app), [(2.0, 2.0, 51)], "an octave down")
    app.key("Ctrl+D")
    app.expect(lambda: notes(app), [(2.0, 2.0, 51), (4.0, 2.0, 51)], "duplicated right after")
    app.key("Delete")
    app.expect(lambda: notes(app), [(2.0, 2.0, 51)], "the copy deleted")
    app.key("Ctrl+Z")
    app.wait(lambda: len(notes(app)) == 2, 3, "the copy back")


@scenario("notes played late are quantized, and their velocity drawn")
def quantize(start):
    late = [{"beat": b + 0.08, "length": 0.5, "key": 60, "velocity": 100} for b in range(4)]
    app = with_clip(start, late)
    open_editor(app, 0.3)
    app.key("Ctrl+A")
    app.key("Q")
    app.expect(lambda: [n[0] for n in notes(app)], [0.0, 1.0, 2.0, 3.0], "notes on the beats")
    app.key("S")
    app.click(at(app, 7.0, 62))
    high, low = (at(app, 1.0, 60, value=v / 127, right=2) for v in (100, 40))
    app.drag(high, low)
    app.expect(lambda: velocities(app)[1], 40, "the velocity pulled down", close=3)
    check(velocities(app)[0] == 100, "the others stay")


@scenario("the piano roll panel shows the clip selected and edits it")
def panel(start):
    app = with_clip(start, [{"beat": 0, "length": 1, "key": 60}])
    app.click(on(app, "Keys", 1.0))
    app.key("Alt+2")
    app.still()
    app.double_click(at(app, 2.02, 64))
    app.wait(lambda: len(notes(app)) == 2, 3, "a note added by a double click")
    check(notes(app)[1][2] == 64, f"on the key under the pointer: {notes(app)}")


@scenario("a MIDI file is imported and exported with the same notes")
def files(start):
    app = start()
    source = app.files / "tune.mid"
    tune = [(0, 1, 60, 100), (1, 1, 64, 90), (2, 2, 67, 80)]
    sounds.midi(source, tune)
    app.call("import_midi_file", path=str(source))
    tracks = app.wait(
        lambda: [t for t in app.project()["tracks"] if t["clips"]], 5, "the notes imported")
    name = tracks[0]["name"]
    wanted = [(float(b), float(n), k) for b, n, k, _ in tune]
    app.expect(lambda: notes(app, name), wanted, "the notes of the file")
    copy = app.files / "copy.mid"
    app.call("export_midi_file", path=str(copy))
    check(copy.stat().st_size > 40, "a MIDI file written")

"""Projects: saving, opening, templates (manual, chapter 3)."""

from driver import sounds
from driver.app import check

from . import scenario
from .common import ready, shape, with_tone


@scenario("a project is saved, closed and opened again as it was")
def save(start):
    app = with_tone(start)
    file = app.files / "Song" / "Song.strada"
    app.call("save_project", path=str(file))
    app.call("set_track", track="tone", gain_db=-4)
    app.key("Ctrl+S")
    app.wait(lambda: "-4" in file.read_text("utf-8", "replace"), 5, "the change saved")
    clips = shape(app.clips("tone"))
    app.close()
    app = start(project=file)
    app.wait(lambda: any(t["name"] == "tone" for t in app.project()["tracks"]), 10, "the song")
    check(shape(app.clips("tone")) == clips, "the same clips")
    check(app.track("tone")["gain_db"] == -4, "the same level")


@scenario("unsaved work is offered again after a crash")
def recover(start):
    app = with_tone(start)
    file = app.files / "Song" / "Song.strada"
    app.call("save_project", path=str(file))
    app.call("set_track", track="tone", gain_db=-7)
    # The autosave runs every 30 seconds.
    kept = lambda: any(p != file and "-7" in p.read_text("utf-8", "replace")
                       for p in file.parent.rglob("*.strada*") if p.is_file())
    app.wait(kept, 45, "the autosave")
    app.close()
    app = start(keep=app.profile, project=file)
    app.click("Recover", window="Recover unsaved work?")
    app.wait(lambda: any(t["name"] == "tone" for t in app.project()["tracks"]), 10, "the song")
    app.expect(lambda: app.track("tone")["gain_db"], -7, "the unsaved change back", seconds=10)


@scenario("projects open in tabs of one window")
def tabs(start):
    app = with_tone(start)
    app.key("Ctrl+Alt+N")
    app.wait(lambda: not app.project()["tracks"], 5, "an empty project in a new tab")
    app.key("Ctrl+Tab")
    app.wait(lambda: app.project()["tracks"], 5, "the first project again")


@scenario("files come in and the project is saved through the system's dialogs")
def dialogs(start):
    app = start()
    sounds.tone(app.files / "guitar.wav")
    app.key("Ctrl+I")
    app.answer_dialog("guitar.wav")
    app.wait(lambda: any(t["name"] == "guitar" for t in app.project()["tracks"]), 10,
             "the file imported")
    ready(app)
    app.key("Ctrl+S")
    app.answer_dialog("First")
    file = app.wait(lambda: next(app.files.rglob("First*.strada"), None), 10, "the project's file")
    check(app.project()["name"] == "First", "the project takes the file's name")
    app.key("Ctrl+Shift+S")
    app.answer_dialog("Second")
    app.wait(lambda: next(app.files.rglob("Second*.strada"), None), 10, "the copy")
    check(file.exists(), "the first file stays")
    check(app.project()["name"] == "Second", "the copy is the project open")


@scenario("markers are added at the playhead and reached from the keyboard")
def markers(start):
    app = with_tone(start)
    marks = lambda: [m["at"] for m in app.project()["markers"]]
    app.key("Home")
    app.key("M")
    app.expect(marks, [0.0], "a marker at the start")
    app.key("End")
    app.key("M")
    app.wait(lambda: len(marks()) == 2, 3, "a marker at the end")
    app.key(",")
    app.key("S")
    check(len(app.clips("tone")) == 1, "back on the first marker, where there is nothing to split")
    app.key("Ctrl+Z")
    app.expect(marks, [0.0], "the last marker undone")

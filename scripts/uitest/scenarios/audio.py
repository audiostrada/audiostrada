"""Editing audio in the timeline and in the audio editor (manual, chapter 5)."""

from driver import sounds
from driver.app import check, system

from . import scenario
from .common import import_files, on, render, shape, with_tone


@scenario("a clip is moved, copied and trimmed with the Smart tool")
def smart_tool(start):
    app = with_tone(start)
    clips = lambda: shape(app.clips("tone"))
    app.drag(on(app, "tone", 2.0), on(app, "tone", 3.0))
    app.expect(clips, [(1.0, 4.0)], "the clip moved by a second", close=0.02)
    app.key("Ctrl+Z")
    app.expect(clips, [(0.0, 4.0)], "the move undone")
    app.drag(on(app, "tone", 4.0, right=-2), on(app, "tone", 3.0))
    app.expect(clips, [(0.0, 3.0)], "the end trimmed", close=0.02)
    app.drag(on(app, "tone", 0.0, right=2), on(app, "tone", 1.0))
    app.expect(clips, [(1.0, 2.0)], "the start trimmed", close=0.02)
    heard = render(app)
    check(heard.level(0.1, 0.9) < -90, "silence before the clip")
    check(heard.level(1.2, 2.8) > -20, "the clip is heard where it is")
    check(heard.level(3.1, 3.9) < -90, "silence after the clip")
    app.drag(on(app, "tone", 2.0), on(app, "tone", 4.0), holding=["Ctrl"])
    app.expect(clips, [(1.0, 2.0), (3.0, 2.0)], "the clip copied with Ctrl", close=0.02)
    heard = render(app)
    check(heard.level(3.2, 4.8) > -20, "the copy is heard")


@scenario("fades and the clip's volume are drawn on it")
def fades(start):
    app = with_tone(start)
    clip = lambda: app.clips("tone")[0]
    app.drag(on(app, "tone", 0.0, down=5, right=4), on(app, "tone", 1.0, down=5))
    app.expect(lambda: clip()["fade_in"], 1.0, "the fade in", close=0.03)
    app.drag(on(app, "tone", 4.0, down=5, right=-4), on(app, "tone", 3.0, down=5))
    app.expect(lambda: clip()["fade_out"], 1.0, "the fade out", close=0.03)
    heard = render(app)
    full = heard.level(1.5, 2.5)
    check(heard.level(0.0, 0.1) < full - 12, "the start fades in")
    check(heard.level(3.9, 4.0) < full - 12, "the end fades out")
    middle = on(app, "tone", 2.0, down=5)
    app.drag(middle, (middle[0], middle[1] + 30))
    gain = app.wait(lambda: clip()["gain_db"], 3, "the clip's volume")
    check(gain < -0.5, f"the volume goes down with the mouse, not to {gain} dB")
    change = render(app).level(1.5, 2.5) - full
    check(abs(change - gain) < 0.2, f"{gain} dB shown, {change:.2f} dB heard")


@scenario("the scissors, the eraser, the mute and the range tools")
def tools(start):
    app = with_tone(start)
    clips = lambda: shape(app.clips("tone"))
    app.key("3")
    app.click(on(app, "tone", 2.0))
    app.expect(clips, [(0.0, 2.0), (2.0, 2.0)], "the scissors", close=0.02)
    app.key("5")
    app.click(on(app, "tone", 1.0))
    app.expect(lambda: [c["muted"] for c in app.clips("tone")], [True, False], "the mute tool")
    check(render(app).level(0.2, 1.8) < -90, "a muted clip is silent")
    app.key("4")
    app.click(on(app, "tone", 1.0))
    app.expect(clips, [(2.0, 2.0)], "the eraser", close=0.02)
    app.key("2")
    app.drag(on(app, "tone", 2.5), on(app, "tone", 3.0))
    app.key("Delete")
    app.expect(clips, [(2.0, 0.5), (3.0, 1.0)], "the range deleted", close=0.02)
    heard = render(app)
    check(heard.level(2.6, 2.9) < -60, "the range is silent")
    check(heard.level(3.1, 3.9) > -20, "what follows stays in place")
    app.key("Escape")
    app.key("Ctrl+Z")
    app.expect(clips, [(2.0, 2.0)], "the range back", close=0.02)


@scenario("split, duplicate, copy, paste and heal with the keyboard")
def keyboard(start):
    app = with_tone(start)
    clips = lambda: shape(app.clips("tone"))
    app.click(on(app, "tone", 2.0, height=0.35))
    app.click(on(app, "tone", 1.0))
    app.key("S")
    app.expect(clips, [(0.0, 2.0), (2.0, 2.0)], "split at the playhead", close=0.02)
    app.key("Ctrl+A")
    app.key("Ctrl+H")
    app.expect(clips, [(0.0, 4.0)], "healed", close=0.02)
    app.click(on(app, "tone", 1.0))
    app.key("Ctrl+D")
    app.expect(clips, [(0.0, 4.0), (4.0, 4.0)], "duplicated", close=0.02)
    app.key("Ctrl+X")
    app.wait(lambda: len(clips()) == 1, 3, "one clip after the cut")
    app.key("End")
    app.key("Ctrl+V")
    app.wait(lambda: len(clips()) == 2, 3, "the clip pasted")
    for _ in range(3):
        app.key("Ctrl+Z")
    app.expect(clips, [(0.0, 4.0)], "undone step by step", close=0.02)
    app.key("Ctrl+Y")
    app.expect(clips, [(0.0, 4.0), (4.0, 4.0)], "redone", close=0.02)


@scenario("in Shuffle mode, a deletion closes the gap")
def shuffle(start):
    app = with_tone(start)
    clips = lambda: shape(app.clips("tone"))
    app.key("3")
    app.click(on(app, "tone", 1.0))
    app.click(on(app, "tone", 2.0))
    app.wait(lambda: len(clips()) == 3, 3, "three clips")
    app.key("1")
    app.key("F1")
    app.click(on(app, "tone", 1.5))
    app.key("Delete")
    app.expect(clips, [(0.0, 1.0), (1.0, 2.0)], "the gap closed", close=0.02)
    app.key("F2")


@scenario("overlapping clips crossfade, and the crossfade is lengthened by hand")
def crossfade(start):
    app = with_tone(start)
    app.key("3")
    app.click(on(app, "tone", 2.0))
    app.key("1")
    app.wait(lambda: len(app.clips("tone")) == 2, 3, "two clips")
    app.drag(on(app, "tone", 3.0), on(app, "tone", 2.5))
    clips = lambda: shape(app.clips("tone"))
    app.expect(clips, [(0.0, 2.0), (1.5, 2.0)], "the overlap", close=0.02)
    check(render(app).level(1.6, 1.9) > -25, "no hole in the crossfade")
    # Its top edge lengthens it by both of its sides.
    app.drag(on(app, "tone", 1.75, down=4), on(app, "tone", 2.0, down=4))
    app.expect(clips, [(0.0, 2.25), (1.25, 2.25)], "a longer overlap", close=0.02)
    check(render(app).level(1.3, 2.2) > -25, "no hole in the longer crossfade")


@scenario("a clip is stretched and transposed without changing the rest")
def stretch(start):
    app = with_tone(start, seconds=3.0)
    clip = lambda: app.clips("tone")[0]
    # Until what is after the clip is in the window too.
    right = app.look().window("")["area"][2]
    end = lambda: on(app, "tone", 4.5)[0]
    app.move(on(app, "tone", 1.0))
    for _ in range(8):
        if app.steady(end) < right - 20:
            break
        app.key("-")
    app.drag(on(app, "tone", 3.0, right=-2), on(app, "tone", 4.5), holding=["Alt"], seconds=0.5)
    app.expect(lambda: clip()["length"], 4.5, "the clip stretched", close=0.03)
    heard = render(app)
    pitch = heard.frequency(1.0, 3.5)
    check(abs(pitch - 220) < 2, f"the pitch stays at 220 Hz, not {pitch:.1f}")
    app.right_click(on(app, "tone", 2.0))
    app.click("Pitch")
    app.click("+12 st")
    app.wait(lambda: not app.look().menus(), 3, "the pitch chosen, its menu closed")
    app.still()
    heard = render(app)
    pitch = heard.frequency(1.0, 3.5)
    check(abs(pitch - 440) < 4, f"an octave up is 440 Hz, not {pitch:.1f}")


@scenario("the silences of a clip are stripped from their window")
def strip_silence(start):
    app = start()
    path = app.files / "hits.wav"
    sounds.hits(path, [0.5, 1.5, 2.5])
    import_files(app, [path])
    app.click(on(app, "hits", 0.55))
    app.key("Ctrl+U")
    app.settled("Strip Silence")
    before = render(app).starts()
    app.click("Strip", window="Strip Silence")
    app.wait(lambda: app.is_main(system.front()), 3, "the window closed, the keyboard back")
    app.wait(lambda: len(app.clips("hits")) == 3, 5, "a clip for each hit")
    after = render(app).starts()
    check(len(after) == 3 and all(abs(a - b) < 0.01 for a, b in zip(before, after)),
          f"the hits stay in place: {before}, then {after}")


@scenario("clips are consolidated, and processed into new files")
def consolidate(start):
    app = with_tone(start)
    app.key("3")
    app.click(on(app, "tone", 2.0))
    app.key("1")
    app.wait(lambda: len(app.clips("tone")) == 2, 3, "two clips")
    before = render(app, "before")
    app.key("Ctrl+A")
    app.key("Ctrl+Shift+C")
    app.wait(lambda: len(app.clips("tone")) == 1, 10, "one clip")
    after = render(app, "after")
    change = after.level(0.5, 3.5) - before.level(0.5, 3.5)
    check(abs(change) < 0.1, f"consolidated at the same level, not {change:.2f} dB away")


@scenario("the audio editor removes a part of a clip, and gives it back")
def audio_editor(start):
    app = start()
    path = app.files / "hits.wav"
    sounds.hits(path, [0.5, 1.5, 2.5])
    import_files(app, [path])
    app.double_click(on(app, "hits", 0.55))
    app.find("Retouched")
    app.find("Hits")
    app.still()
    check(render(app, "before").starts() == [0.5, 1.5, 2.5], "three hits")
    part = [app.spot("audio", at=at) for at in (1.4, 1.8)]
    app.drag(*part)
    app.key("Delete")
    app.expect(lambda: render(app, "without").starts(), [0.5, 2.5], "the second hit removed")
    app.key("Ctrl+Z")
    app.expect(lambda: render(app, "back").starts(), [0.5, 1.5, 2.5], "the hit back")
    app.key("Escape")
    app.key("Escape")
    app.gone("Retouched")


@scenario("the timeline zooms and scrolls with the keys and the wheel")
def zoom(start):
    app = with_tone(start, seconds=8.0)
    width = lambda: on(app, "tone", 2.0)[0] - on(app, "tone", 1.0)[0]
    fitted = width()
    app.move(on(app, "tone", 2.0))
    app.key("+")
    app.wait(lambda: width() > fitted * 1.1, 3, "the zoom in")
    app.key("F")
    app.expect(width, fitted, "the whole session again", close=1)
    at = on(app, "tone", 3.0)
    app.wheel(at, 3, holding=["Ctrl"])
    app.wait(lambda: width() > fitted * 1.1, 3, "the zoom with the wheel")
    app.steady(width)
    now = on(app, "tone", 3.0)
    check(abs(now[0] - at[0]) < 3, "the zoom keeps the place under the pointer")
    app.key("F")
    app.key("2")
    app.drag(on(app, "tone", 2.0), on(app, "tone", 4.0))
    app.key("Z")
    app.wait(lambda: width() > fitted * 2, 3, "the zoom to the selection")
    app.key("Z")
    app.expect(width, fitted, "back to the view before", close=1)


@scenario("a track is renamed, reordered, duplicated and deleted")
def tracks(start):
    app = with_tone(start, tracks=("one", "two"))
    names = lambda: [t["name"] for t in app.project()["tracks"]]
    first = names()
    app.double_click("one")
    app.key("Ctrl+A")
    app.write("Lead")
    app.key("Enter")
    app.wait(lambda: "Lead" in names(), 3, "the new name")
    app.click("Lead")
    app.key("Alt+Down")
    app.expect(names, first[:-2] + ["two", "Lead"], "the track moved down")
    app.key("Ctrl+Shift+D")
    app.wait(lambda: len(names()) == len(first) + 1, 3, "the track duplicated")
    app.key("Ctrl+Z")
    app.wait(lambda: len(names()) == len(first), 3, "the copy undone")
    app.still()
    app.click("Lead")
    app.key("Ctrl+Delete")
    app.wait(lambda: "Lead" not in names(), 3, "the track deleted")
    app.key("Ctrl+Z")
    app.wait(lambda: "Lead" in names(), 3, "the track back")

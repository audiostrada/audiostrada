"""The mixer and the effects (manual, chapters 8 and 10)."""

import re

from driver import sounds
from driver.app import check

from . import scenario
from .common import beside, header, import_files, open_mixer, render, strip, with_tone


@scenario("mute and solo from the mixer are heard")
def mute_solo(start):
    app = with_tone(start, tracks=("low", "high"))
    full = render(app).level(1, 3)
    open_mixer(app)
    app.click("Mute", window="Mixer", within=strip(app, "low"))
    app.expect(lambda: app.track("low")["mute"], True, "muted")
    pitch = render(app).frequency(1, 3)
    check(abs(pitch - 440) < 2, f"only the other track is heard, at 440 Hz, not {pitch:.0f}")
    app.click("Mute", window="Mixer", within=strip(app, "low"))
    app.click("Solo", window="Mixer", within=strip(app, "low"))
    app.expect(lambda: app.track("low")["solo"], True, "soloed")
    pitch = render(app).frequency(1, 3)
    check(abs(pitch - 220) < 2, f"only this track is heard, at 220 Hz, not {pitch:.0f}")
    app.click("Solo", window="Mixer", within=strip(app, "low"))
    app.expect(lambda: app.track("low")["solo"], False, "no longer soloed")
    change = render(app).level(1, 3) - full
    check(abs(change) < 0.1, "both are back as before")


@scenario("an effect is added from the browser, bypassed and removed")
def effect(start):
    app = with_tone(start)
    open_mixer(app)
    app.click("Add an effect or a plugin", window="Mixer", within=strip(app, "tone"))
    app.still()
    app.write("Strada-EQ")
    app.still()
    app.key("Enter")
    app.wait(lambda: app.track("tone")["inserts"], 4, "the effect added")
    inserts = lambda: [(i["effect"], i["bypass"]) for i in app.track("tone")["inserts"]]
    check(inserts() == [("eq", False)], f"the effect asked for, not {inserts()}")
    beside(app, "tone: Strada-EQ", strip(app, "tone"))
    slot = re.compile("^tone: Strada-EQ")
    app.right_click(slot, window="Mixer", within=strip(app, "tone"))
    app.choose("Bypass")
    app.expect(inserts, [("eq", True)], "bypassed")
    app.right_click(slot, window="Mixer", within=strip(app, "tone"))
    app.choose("Remove")
    app.expect(inserts, [], "removed")
    app.wait(lambda: not app.look().window("Strada-EQ"), 3, "its window closed with it")


@scenario("tracks are routed to a new bus and heard through it")
def bus(start):
    app = with_tone(start, tracks=("one", "two"))
    before = render(app).level(1, 3)
    app.click("one")
    app.click("two", holding=["Ctrl"])
    app.key("Ctrl+Shift+B")
    bus = app.wait(
        lambda: [t for t in app.project()["tracks"] if t["kind"] == "bus"], 4, "a bus")[0]
    for name in ("one", "two"):
        check(app.track(name)["parent"] == bus["id"], f"{name} goes to the bus")
    change = render(app, "bus").level(1, 3) - before
    check(abs(change) < 0.1, f"the same level through the bus, not {change:.2f} dB away")
    app.call("set_track", track=bus["name"], gain_db=-6)
    change = render(app, "lower").level(1, 3) - before
    check(abs(change + 6) < 0.1, f"6 dB less through the bus, not {change:.2f}")


@scenario("a track with an effect is frozen, sounds the same, and is unfrozen")
def freeze(start):
    app = with_tone(start, tracks=("one", "two"))
    app.call("add_insert", track="one", effect="eq")
    before = render(app)
    row = header(app, "one")
    app.right_click("one", within=row)
    app.choose("Freeze")
    app.still()
    change = render(app, "frozen").level(1, 3) - before.level(1, 3)
    check(abs(change) < 0.1, f"the same sound once frozen, not {change:.2f} dB away")
    app.right_click("one", within=row)
    app.choose("Unfreeze")
    app.still()
    app.right_click("one", within=row)
    offered = lambda: [text for menu in app.look().menus() for text, _ in menu["texts"]]
    app.wait(lambda: "Freeze" in offered(), 3, "the track live again")
    app.key("Escape")


@scenario("an Express Mix prepares every track and is undone in one step")
def express(start):
    app = start()
    paths = [app.files / f"{name}.wav" for name in ("Kick", "Bass", "Lead vocal")]
    sounds.hits(paths[0], [t / 2 for t in range(16)], seconds=8, frequency=60)
    sounds.tone(paths[1], 8, 82)
    sounds.tone(paths[2], 8, 440, level=0.3)
    import_files(app, paths)
    open_mixer(app)
    effects = lambda: {t["name"]: len(t["inserts"]) for t in app.project()["tracks"]}
    before = effects()
    # The one at the top is for every track.
    top = min(app.look().texts("Express Mix", "Mixer"), key=lambda t: t.area[1])
    app.click(top)
    app.wait(lambda: app.look().window("Express Mix"), 5, "its window")
    app.click("Continue", window="Express Mix", seconds=20)
    app.find("After", window="Express Mix", seconds=20)
    app.wait(lambda: not app.shows(re.compile("^Listening"), "Express Mix"), 30, "the analysis")
    app.click(re.compile("^Apply"), window="Express Mix")
    app.wait(lambda: not app.look().window("Express Mix"), 10, "the window closed")
    after = effects()
    check(all(after[name] for name in before), f"every track prepared, not {after}")
    check(render(app).level(1, 7) > -50, "the mix is heard")
    app.front()
    app.key("Ctrl+Z")
    app.expect(effects, before, "the tracks as before")

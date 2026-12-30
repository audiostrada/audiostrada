"""The instruments and the effects, each in its window (manual, chapters 7 and 10)."""

import re

from driver.app import check

from . import scenario
from .common import open_mixer, ready, render, strip, with_tone

NOTES = [{"beat": b, "length": 1, "key": k} for b, k in enumerate((36, 38, 42, 60))]


@scenario("a synth and a drum machine play what their clips hold")
def instruments(start):
    app = start()
    for name, effect in (("Synth", "synth"), ("Drums", "drums")):
        app.call("add_track", name=name)
        app.call("add_insert", track=name, effect=effect)
        app.call("add_midi_clip", track=name, at=0, bars=1, notes=NOTES)
        ready(app)
        heard = render(app, name)
        check(heard.level(0.02, 0.4) > -50, f"{name} plays its first note")
        app.call("set_track", track=name, mute=True)
    check(render(app, "muted").level(0, 1.5) < -90, "both are silent once muted")


@scenario("every built-in effect opens its window and lets the sound through")
def effects(start):
    app = with_tone(start)
    open_mixer(app)
    names = {e["id"]: e["name"] for e in app.call("list_effects") if not e["instrument"]}
    silent = []
    for effect, name in names.items():
        app.call("add_insert", track="tone", effect=effect)
        insert = app.wait(lambda: app.track("tone")["inserts"], 4, f"{name} added")[0]["id"]
        app.front("Mixer")
        # The channel strip has a place of its own.
        slot = "CHANNEL STRIP" if effect == "channel" else re.compile(f"^tone: {name}")
        app.click(slot, window="Mixer", within=strip(app, "tone"))
        shown = lambda: app.look().window(f"tone: {name}")
        app.wait(shown, 6, f"the window of {name}")
        app.still()
        if render(app, effect).level(1.0, 3.0) < -60:
            silent.append(name)
        app.call("remove_insert", track="tone", insert=insert)
        app.wait(lambda: not shown(), 4, f"{name} closed")
    check(not silent, f"no sound through {', '.join(silent)}")

"""Recording, on the silent device of the suite (manual, chapter 4)."""

from driver.app import check

from . import scenario
from .common import clock, header, ready, render, with_tone


def with_track(start, tracks=("Voice",)):
    app = start()
    for name in tracks:
        app.call("add_track", name=name)
        app.call("set_track", track=name, arm=True)
    ready(app)
    app.key("Home")
    return app


def record(app, seconds, loop=None):
    """Records that much of the song, which a slow machine plays late."""
    passed, before = 0.0, clock(app)

    def done():
        nonlocal passed, before
        now = clock(app)
        passed += (now - before) % loop if loop else max(now - before, 0)
        before = now
        return passed >= seconds

    app.key("R")
    app.wait(done, seconds * 3 + 5, f"{seconds} s recorded")
    app.key("Space")


@scenario("a take is recorded on every armed track and undone in one step")
def take(start):
    app = with_track(start, ("Voice", "Guitar"))
    record(app, 2.0)
    for name in ("Voice", "Guitar"):
        clip = app.wait(lambda: app.clips(name), 5, f"a take on {name}")[0]
        check(1.0 < clip["length"] < 3.5, f"two seconds recorded, not {clip['length']}")
    files = list(app.folder.rglob("*.wav"))
    check(len(files) >= 2, "a file for each take")
    app.key("Ctrl+Z")
    app.wait(lambda: not app.clips("Voice") and not app.clips("Guitar"), 4, "the takes undone")


@scenario("a loop recording keeps each pass as a take")
def loop(start):
    app = with_track(start)
    app.call("transport", action="loop", start=0.0, end=1.0)
    app.call("transport", action="stop")
    app.key("Home")
    record(app, 2.6, loop=1.0)
    app.wait(lambda: app.clips("Voice"), 5, "a take")
    app.wait(lambda: app.shows("Take 2", ""), 4, "a lane for each pass")


@scenario("part of what a take replaced is brought back by a drag on its lane")
def comp(start):
    app = with_tone(start)
    app.call("set_track", track="tone", arm=True)
    app.key("Home")
    record(app, 3.0)
    app.wait(lambda: app.shows("Before recording", ""), 4, "a lane for what was there")
    check(render(app).level(0.5, 2.5) < -80, "the take, silent, is what plays")
    lane = lambda at: app.spot("take", track="tone", take=0, at=at)
    app.drag(lane(1.0), lane(2.0))
    app.still()
    heard = render(app)
    check(heard.level(1.2, 1.8) > -20, "the part dragged over plays again")
    check(heard.level(0.3, 0.8) < -80 and heard.level(2.2, 2.7) < -80, "the rest does not")
    app.key("Ctrl+Z")
    app.still()
    check(render(app).level(0.5, 2.5) < -80, "undone in one step")


@scenario("a track is armed and disarmed from its header")
def arm(start):
    app = start()
    app.call("add_track", name="Voice")
    ready(app)
    armed = lambda: app.track("Voice")["armed"]
    row = header(app, "Voice")
    app.click("Record arm", within=row)
    app.expect(armed, True, "armed")
    app.click("Record arm", within=row)
    app.expect(armed, False, "disarmed")

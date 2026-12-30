"""Automation lanes (manual, chapter 9)."""

import re

from driver.app import check

from . import scenario
from .common import header, render, with_tone

EDITOR = re.compile("^Automation · ")


def lane(app, at, value):
    return app.spot("lane", track="tone", lane="Volume", at=at, value=value)


@scenario("a volume lane under its track is drawn in the editor and heard")
def volume(start):
    app = with_tone(start)
    before = render(app)
    app.click("Automation", within=header(app, "tone"))
    app.choose("Lanes under the track")
    app.click("+", role="Button", within=header(app, "tone"))
    app.choose("Volume")
    app.wait(lambda: spotted(app), 3, "the volume lane")
    app.click(lane(app, 1.0, 0.0))
    app.wait(lambda: app.shows(EDITOR), 3, "the editor, by a click on the lane")
    app.key("F")
    app.still()
    app.click(lane(app, 1.0, 0.0))
    app.click(lane(app, 3.0, 0.0))
    app.drag(lane(app, 3.0, 0.0), lane(app, 3.0, -30.0), holding=["Ctrl"])
    app.key("Escape")
    app.wait(lambda: not app.shows(EDITOR), 3, "the editor closed")
    after = render(app, "after")
    start_change = after.level(0.2, 0.8) - before.level(0.2, 0.8)
    end_change = after.level(3.2, 3.9) - before.level(3.2, 3.9)
    check(abs(start_change) < 1.0, f"no change before the curve, not {start_change:.1f} dB")
    check(end_change < -20, f"30 dB lower after it, not {end_change:.1f} dB")


def spotted(app):
    try:
        return lane(app, 1.0, 0.0)
    except AssertionError:
        return None


@scenario("the automation editor opens from the track's menu and closes with Escape")
def editor(start):
    app = with_tone(start)
    app.click("Automation", within=header(app, "tone"))
    app.choose("Volume")
    app.wait(lambda: app.shows(EDITOR), 4, "the editor")
    app.still()
    app.key("Escape")
    app.wait(lambda: not app.shows(EDITOR), 4, "the timeline as before")

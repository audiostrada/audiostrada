"""What several scenarios start from."""

import re
import time

from driver import sounds
from driver.app import Failed, system
from driver.sounds import Sound


def with_tone(start, seconds=4.0, tracks=("tone",), frequency=220.0, **options):
    """An AudioStrada with a steady tone on each of `tracks`, shown whole in the timeline."""
    app = start(**options)
    paths = []
    for n, name in enumerate(tracks):
        path = app.files / f"{name}.wav"
        sounds.tone(path, seconds, frequency * (n + 1))
        paths.append(str(path))
    import_files(app, paths)
    return app


def import_files(app, paths):
    before = len(app.project()["tracks"])
    app.call("import_audio", paths=[str(p) for p in paths])
    app.wait(lambda: len(app.project()["tracks"]) >= before + len(paths), 20, "the files imported")
    ready(app)


def ready(app):
    """The timeline takes the keys and shows the whole song."""
    app.action("Uncluttered layout")
    app.action("Deselect")
    app.action("Zoom to fit session")
    app.still()


def render(app, name="render", **options):
    """What the project sounds like, exported."""
    path = app.files / f"{name}.wav"
    path.unlink(missing_ok=True)
    window = system.front()
    app.call("export_mix", path=str(path), format="wav16", **options)
    app.wait(lambda: path.exists() and not app.look().window("Export"), 60, path.name)
    app.steady(lambda: path.stat().st_size)
    # The export's window took the keyboard, and gives it back.
    app.wait(lambda: system.front() == window, 3, "the keyboard back in the window used")
    return Sound(path)


def clock(app):
    """Where the playhead is, in seconds, as the transport shows it."""
    shown = next(app.look().texts(re.compile(r"^\d\d:\d\d\.\d{3}$"), "")).name
    return int(shown[:2]) * 60 + float(shown[3:])


def playing(app):
    """Whether the clock runs."""
    before = clock(app)
    time.sleep(0.3)
    return clock(app) != before


def on(app, track, at, **where):
    """A place on a track's clips."""
    return app.spot("timeline", track=track, at=at, **where)


def shape(clips):
    """Where clips start and how long they are."""
    return [(c["start"], c["length"]) for c in clips]


def header(app, track):
    """The area of a track's header in the timeline."""
    y = on(app, track, 0)[1]
    for c in app.look().controls(re.compile("^Click to select .* to rename")):
        if c.area[1] <= y <= c.area[3]:
            return c.area
    raise Failed(f"no header for {track!r}")


def strip(app, track, window="Mixer"):
    """The area of a track's strip, in the mixer's window or in the main one (`window=""`)."""
    seen = app.look()
    plates = re.compile("^Click to select .*drag to reorder, right")
    for plate in seen.controls(plates, None, window):
        if "rename" not in plate.name and next(seen.texts(track, window, plate.area), None):
            return plate.area[0] - 4, plate.window["area"][1], plate.area[2] + 4, plate.area[3]
    raise Failed(f"no strip for {track!r}")


def beside(app, title, area):
    """Moves an effect's window, which stays above the mixer, to the right of `area`."""
    window = app.wait(lambda: app.named(title), 6, f"the window of {title}")
    system.place(window, area[2] + 12, system.area(window)[1])
    app.still()


def open_mixer(app):
    """The mixer in its own window, where every slot shows."""
    app.key("Ctrl+M")
    app.settled("Mixer")

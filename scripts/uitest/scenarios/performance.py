"""How fast the interface is: figures compared with those of the same computer."""

import time

from driver import sounds
from driver.app import check

from . import scenario
from .common import import_files, on, with_tone


@scenario("a song of thirty tracks opens, plays and scrolls without a freeze")
def song(start, figures):
    app = start()
    figures["window open"] = f"{app.opened:.1f} s"
    paths = []
    for n in range(30):
        path = app.files / f"track {n + 1}.wav"
        sounds.hits(path, [t / 4 for t in range(0, 230, 1 + n % 5)], seconds=60.0,
                    frequency=80 + 30 * n)
        paths.append(path)
    import_files(app, paths)
    for n in range(30):
        for effect in ("eq", "compressor"):
            app.call("add_insert", track=f"track {n + 1}", effect=effect)
    app.still()
    figures["at rest"] = f"{app.cpu(3) * 100:.0f} % of a core"
    app.key("Home")
    app.key("Space")
    figures["playing"] = f"{app.cpu(4) * 100:.0f} % of a core"
    with app.freezes() as playing:
        at = on(app, "track 3", 20.0)
        for notches in (4, -4, 4, -4):
            app.wheel(at, notches, holding=["Ctrl"])
            time.sleep(0.2)
    figures["longest freeze zooming"] = f"{playing.worst * 1000:.0f} ms"
    app.key("Space")
    figures["memory"] = f"{app.usage()['memory']:.0f} MB"
    check(playing.worst < 0.25, f"zooming froze for {playing.worst * 1000:.0f} ms")


@scenario("windows opened and closed many times leave nothing behind")
def leaks(start, figures):
    app = with_tone(start)
    app.call("add_insert", track="tone", effect="eq")
    for _ in range(3):
        toggle(app)
    before = app.usage()["memory"]
    for _ in range(12):
        toggle(app)
    grown = app.usage()["memory"] - before
    figures["memory after 12 openings"] = f"{grown:+.0f} MB"
    check(grown < 40, f"{grown:.0f} MB more after opening the mixer 12 times")


def toggle(app):
    app.front()
    app.key("Ctrl+M")
    app.wait(lambda: app.look().window("Mixer"), 4, "the mixer's window")
    app.front()
    app.key("Ctrl+M")
    app.wait(lambda: not app.look().window("Mixer"), 4, "the mixer docked")

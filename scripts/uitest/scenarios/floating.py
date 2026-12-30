"""Which window is over which: the rules of AGENTS.md, "Windowing: floating windows". The windows
floating here are the mixer, a built-in effect's and a plugin's, which another process draws."""

import re

from driver.app import TEST_PLUGIN, Skipped, check, inside, system

from . import scenario
from .common import on, open_mixer, strip, with_tone

MIXER, EFFECT, PLUGIN = "Mixer", "tone: Strada-EQ", "tone: Test Gain"


def floating(start):
    """The three windows open, the plugin's over the effect's, both over the mixer."""
    app = with_tone(start, plugin=True)
    app.call("add_insert", track="tone", effect="eq")
    app.call("add_insert", track="tone", effect=TEST_PLUGIN)
    open_mixer(app)
    # Under the clips, which stay in sight.
    left, top, *_ = app.look().window("")["area"]
    system.place(app.named(MIXER), left + 300, top + 420)
    app.still()
    open_window(app, EFFECT)
    put(app, EFFECT, 60, 40)
    open_window(app, PLUGIN)
    put(app, PLUGIN, 260, 90)
    return app


def slot(app, title):
    """The slot of an effect in the mixer, whose window is `title`."""
    return app.find(re.compile(f"^{title}"), window=MIXER, within=strip(app, "tone"))


def open_window(app, title):
    app.click(slot(app, title))
    app.wait(lambda: app.named(title), 10, f"the window {title!r}")
    app.still()


def put(app, title, right, down):
    """Puts a window over the mixer, its strips left in sight."""
    *_, edge, _ = strip(app, "tone")
    top = system.area(app.named(MIXER))[1]
    system.place(app.named(title), edge + right, top + down)
    app.still()


def cover(app, title, place):
    """Puts a window over what opens under `place`, and the others out of the way."""
    left, _, _, bottom = place.area
    system.place(app.named(title), left - 60, bottom + 6)
    app.still()


def grip(app, title):
    """A place of a window's title bar, to click it."""
    left, top, *_ = system.area(app.named(title))
    return left + 120, top + 14


def in_order(app, *titles):
    """Each window is over the next one."""
    app.wait(lambda: all(app.above(a, b) for a, b in zip(titles, titles[1:])), 3,
             " over ".join(repr(t or "the main window") for t in titles))


@scenario("menus and submenus open over an effect's and a plugin's window")
def menus(start):
    app = floating(start)
    for title in (EFFECT, PLUGIN):
        app.front()
        before = len(app.project()["tracks"])
        cover(app, title, app.find("Track", window=""))
        app.click("Track", window="")
        item = app.wait(lambda: listed(app, "Add"), 3, "the menu")
        check(inside(item.area, system.area(app.named(title))), f"{title} is where the menu opens")
        app.wait(lambda: app.seen(listed(app, "Add")), 2, f"the menu over {title}")
        app.choose("Add")
        app.wait(lambda: listed(app, "Add bus") and app.seen(listed(app, "Add bus")), 3,
                 f"the submenu over {title}")
        app.choose("Add bus")
        app.wait(lambda: len(app.project()["tracks"]) == before + 1, 3, "its command run")
        check(app.above(title, ""), f"{title} stays over the main window")
        put(app, title, 260, 90)


def listed(app, item):
    """An item of the menu open, in a window of its own or inside the one it belongs to."""
    seen = app.look()
    for menu in seen.menus():
        found = next(seen.texts(item, menu["title"]), None)
        if found:
            return found
    return None if seen.menus() else seen.find(item)


@scenario("the menu of a slot of the mixer opens over the effect's window")
def slot_menu(start):
    app = floating(start)
    put(app, EFFECT, 0, 40)
    app.right_click(slot(app, EFFECT))
    wide = "Save effects as a chain…"
    item = app.wait(lambda: listed(app, wide), 3, "the menu")
    check(inside(item.area, system.area(app.named(EFFECT))), "the window is where the menu opens")
    app.wait(lambda: app.seen(listed(app, wide)), 2, "the menu over it")
    app.choose("Bypass")
    app.expect(lambda: app.track("tone")["inserts"][0]["bypass"], True, "bypassed")


@scenario("a dialog opens in front of every floating window")
def dialogs(start):
    app = floating(start)
    for open_, title in ((lambda: app.key("Ctrl+,"), "Preferences"),
                         (lambda: app.menu("Help", "About AudioStrada"),
                          "AudioStrada — AudioStrada")):
        app.front()
        left, top, right, bottom = app.look().window("")["area"]
        for window in (EFFECT, PLUGIN):
            system.place(app.named(window), (left + right) / 2 - 200, (top + bottom) / 2 - 150)
        app.still()
        open_()
        app.wait(lambda: app.look().window(title), 4, title)
        app.still()
        for window in (EFFECT, PLUGIN, MIXER, ""):
            in_order(app, title, window)
        app.key("Escape")
        app.wait(lambda: not app.look().window(title), 3, f"{title} closed")
        in_order(app, EFFECT, "")
        in_order(app, PLUGIN, "")


@scenario("the system's file dialog opens in front of every floating window")
def file_dialog(start):
    app = floating(start)
    app.front()
    app.key("Ctrl+I")
    dialog = app.dialog()
    check(app.windows()[0] == dialog, f"in front, not {system.title(app.windows()[0])!r}")
    app.key("Escape")
    app.wait(lambda: dialog not in app.windows(), 4, "the dialog closed")
    for window in (EFFECT, PLUGIN):
        in_order(app, window, MIXER, "")


@scenario("the mixer and the main window, clicked, never cover the windows over them")
def clicked(start):
    app = floating(start)
    in_order(app, PLUGIN, EFFECT, MIXER, "")
    app.click(grip(app, MIXER))
    app.still()
    in_order(app, PLUGIN, EFFECT, MIXER, "")
    app.click(on(app, "tone", 1.0))
    app.still()
    in_order(app, PLUGIN, EFFECT, MIXER, "")
    app.expect(lambda: app.is_main(system.front()), True, "the keyboard in the main window")


@scenario("the window clicked, or opened again from its slot, comes in front of the others")
def raised(start):
    app = floating(start)
    # Its title bar above the effect's, so that both can be clicked.
    put(app, PLUGIN, 260, -20)
    app.click(grip(app, EFFECT))
    in_order(app, EFFECT, PLUGIN, MIXER)
    app.click(grip(app, PLUGIN))
    in_order(app, PLUGIN, EFFECT, MIXER)
    app.click(slot(app, EFFECT))
    in_order(app, EFFECT, PLUGIN, MIXER)
    app.click(slot(app, PLUGIN))
    in_order(app, PLUGIN, EFFECT, MIXER)


@scenario("floating windows leave with the main window minimized, and come back with it")
def minimized(start):
    app = floating(start)
    main = app.front()
    system.minimize(main)
    app.wait(lambda: not app.windows(), 4, "no window left on the screen")
    system.restore(main)
    app.wait(lambda: len(app.windows()) >= 4, 5, "every window back")
    app.still()
    for window in (EFFECT, PLUGIN):
        in_order(app, window, MIXER, "")
    app.expect(lambda: app.is_main(system.front()), True, "the keyboard in the main window")


@scenario("on a second screen, the maximized mixer stays under the windows opened from it")
def second_screen(start):
    if len(system.screens()) < 2:
        raise Skipped("it needs two screens")
    app = with_tone(start, plugin=True)
    app.call("add_insert", track="tone", effect="eq")
    app.call("add_insert", track="tone", effect=TEST_PLUGIN)
    open_mixer(app)
    # The one the main window did not open on.
    main = app.look().window("")["area"]
    second = next(s for s in system.screens() if not inside(main, s))
    system.place(app.named(MIXER), second[0] + 60, second[1] + 60)
    app.still()
    system.maximize(app.named(MIXER))
    app.still()
    for title in (EFFECT, PLUGIN):
        open_window(app, title)
        check(inside(system.area(app.named(title)), second), f"{title} on the mixer's screen")
        put(app, title, 60, 60)
        in_order(app, title, MIXER)
    app.click(grip(app, MIXER))
    app.still()
    for title in (EFFECT, PLUGIN):
        in_order(app, title, MIXER)
    main = app.front()
    system.minimize(main)
    app.wait(lambda: not app.windows(), 4, "no window left on either screen")
    system.restore(main)
    app.wait(lambda: len(app.windows()) >= 4, 5, "every window back")
    app.wait(lambda: system.is_maximized(app.named(MIXER)), 3, "the mixer maximized again")
    for title in (EFFECT, PLUGIN):
        in_order(app, title, MIXER)

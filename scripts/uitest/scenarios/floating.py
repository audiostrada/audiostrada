"""Which window is over which: the rules of AGENTS.md, "Windowing: floating windows". The windows
floating here are the mixer, a built-in effect's and a plugin's, which another process draws."""

import re
import time

from driver.app import TEST_PLUGIN, Skipped, check, inside, system

from . import scenario
from .common import header, on, open_mixer, playing, strip, with_tone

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


def on_second_screen(app, title):
    """Maximizes a window on the screen the main one did not open on, and gives this screen."""
    main = app.look().window("")["area"]
    second = next(s for s in system.screens() if not inside(main, s))
    system.place(app.named(title), second[0] + 60, second[1] + 60)
    app.still()
    system.maximize(app.named(title))
    app.still()
    return second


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


def open_menu(app):
    """The Track menu of the main window, at one click."""
    app.click("Track", window="")
    return app.wait(lambda: listed(app, "Duplicate selected tracks"), 3, "the menu")


def no_menu(app, after):
    app.wait(lambda: not app.look().menus() and not listed(app, "Duplicate selected tracks"), 2,
             f"the menu closed by {after}")


@scenario("a menu opens at the first click from another window, and closes at a click elsewhere")
def menu_from_another(start):
    app = floating(start)
    app.front()
    # The effect, once clicked, covers the plugin's title bar. The mixer's, clicked twice in a
    # row, would maximize it.
    for title in (MIXER, PLUGIN, EFFECT):
        app.click(grip(app, title))
        app.wait(lambda: system.front() == app.named(title), 3, f"the keyboard in {title!r}")
        open_menu(app)
        app.click(grip(app, MIXER))
        no_menu(app, "a click in the mixer")
    open_menu(app)
    app.click(on(app, "tone", 2.0))
    no_menu(app, "a click in the timeline")


@scenario("a list of a dialog opens over it, and Escape closes the list alone")
def list_of_dialog(start):
    app = floating(start)
    app.front()
    app.key("Ctrl+,")
    app.wait(lambda: app.named("Preferences"), 4, "the preferences")
    app.click("Appearance", window="Preferences")
    app.still()
    app.click(app.find("English", role="ComboBox", window="Preferences"))
    app.wait(lambda: listed(app, "Français") and app.seen(listed(app, "Français")), 3, "the list")
    app.key("Escape")
    app.wait(lambda: not listed(app, "Français"), 2, "the list closed")
    app.still()
    check(app.named("Preferences"), "the preferences stay")
    check(system.front() == app.named("Preferences"), "the keyboard still in the preferences")


def height(app, title=""):
    """What a window shows, without its title bar."""
    _, top, _, bottom = app.look().window(title)["area"]
    return bottom - top


@scenario("in full screen, menus open under their name and the floating windows stay")
def full_screen(start):
    app = floating(start)
    # It would fill the screen too, over the main window.
    system.close(app.named(MIXER))
    app.wait(lambda: not app.named(MIXER), 3, "the mixer closed")
    app.still()
    app.front()
    in_order(app, PLUGIN, EFFECT, "")
    before = height(app)
    app.action("Full screen")
    app.wait(lambda: height(app) > before + 10, 5, "the full screen")
    app.still()
    in_order(app, PLUGIN, EFFECT, "")
    app.front()
    name = app.find("Track", window="")
    app.click(name)
    item = app.wait(lambda: listed(app, "Add"), 3, "the menu")
    check(abs(item.area[1] - name.area[3]) < 30, f"the menu under its name, not {item.area}")
    tracks = len(app.project()["tracks"])
    app.choose("Add")
    app.choose("Add bus")
    app.wait(lambda: len(app.project()["tracks"]) == tracks + 1, 3, "its command run")
    app.action("Full screen")
    app.wait(lambda: abs(height(app) - before) <= 1, 5, "the window as before")
    app.still()
    in_order(app, PLUGIN, EFFECT, "")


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


@scenario("the windows back with the main one are in the order they had")
def order(start):
    app = floating(start)
    for first, second in ((EFFECT, PLUGIN), (PLUGIN, EFFECT)):
        for title in (second, first):
            check(system.activate(app.named(title)), f"{title} comes to the front")
        main = app.front()
        in_order(app, first, second, MIXER, "")
        app.still()
        system.minimize(main)
        app.wait(lambda: not app.windows(), 4, "no window left on the screen")
        system.restore(main)
        app.wait(lambda: len(app.windows()) >= 4, 5, "every window back")
        app.still()
        in_order(app, first, second, MIXER, "")


@scenario("the floating windows stay over the main one while a clip's editor is open in it")
def clip_editor(start):
    app = floating(start)
    app.front()
    app.double_click(on(app, "tone", 1.0))
    app.find("Retouched")
    app.still()
    in_order(app, PLUGIN, EFFECT, MIXER, "")
    app.key("Escape")
    app.gone("Retouched")
    in_order(app, PLUGIN, EFFECT, MIXER, "")


@scenario("a window closed gives the keyboard back to the one used before it")
def keyboard_back(start):
    app = floating(start)
    for title in (EFFECT, PLUGIN):
        open_window(app, title)
        app.wait(lambda: system.front() == app.named(title), 3, f"the keyboard in {title}")
        system.close(app.named(title))
        app.wait(lambda: not app.named(title), 3, f"{title} closed")
        app.wait(lambda: system.front() == app.named(MIXER), 3, f"the keyboard back after {title}")
        open_window(app, title)
        put(app, title, 260, 90)
    # The windows in front are not the one it was opened from.
    app.front()
    app.key("Ctrl+,")
    app.wait(lambda: app.named("Preferences") and system.front() == app.named("Preferences"), 4,
             "the preferences")
    app.key("Escape")
    app.wait(lambda: not app.named("Preferences"), 3, "the preferences closed")
    app.wait(lambda: app.is_main(system.front()), 3, "the keyboard back in the main window")


def opened_for_good(app, title):
    """A window just opened has the keyboard: selecting its track does not take it back."""
    open_window(app, title)
    app.wait(lambda: system.front() == app.named(title), 3, f"the keyboard in {title!r}")
    time.sleep(0.6)
    check(system.front() == app.named(title), f"the keyboard still in {title!r}")


@scenario("a plugin's window just opened has the keyboard and keeps it")
def keyboard_kept(start):
    app = with_tone(start, tracks=("other", "tone"), plugin=True)
    app.call("add_insert", track="tone", effect=TEST_PLUGIN)
    open_mixer(app)
    left, top, right, bottom = header(app, "other")
    app.click(((left + right) / 2, (top + bottom) / 2))
    opened_for_good(app, PLUGIN)
    # Again, its track selected already.
    system.close(app.named(PLUGIN))
    app.wait(lambda: not app.named(PLUGIN), 3, "its window closed")
    opened_for_good(app, PLUGIN)


def plays_from(app, title):
    """Space plays and stops from a window clicked."""
    app.click(grip(app, title))
    app.wait(lambda: system.front() == app.named(title), 3, f"the keyboard in {title!r}")
    app.key("Space")
    app.wait(lambda: playing(app), 2, f"the song playing from {title!r}")
    app.key("Space")
    app.wait(lambda: not playing(app), 2, f"the song stopped from {title!r}")


@scenario("Space plays and stops from every window, a plugin's too")
def space(start):
    app = floating(start)
    for title in (PLUGIN, EFFECT, MIXER):
        plays_from(app, title)
    app.front()
    app.key("Ctrl+,")
    # Clicked before it shows, the main window gets the click.
    app.wait(lambda: app.named("Preferences") and system.front() == app.named("Preferences"), 4,
             "the preferences in front")
    plays_from(app, "Preferences")


@scenario("an Audio Unit's window has the keyboard once opened, and Space plays from it")
def audio_unit(start):
    if not hasattr(system, "PLUGINS"):
        raise Skipped("Audio Units are macOS's")
    app = with_tone(start, plugin=True)
    app.call("add_insert", track="tone", effect="au:aufx:dely:appl")
    open_mixer(app)
    opened_for_good(app, "tone: AUDelay")
    plays_from(app, "tone: AUDelay")


@scenario("on a second screen, the maximized mixer stays under the windows opened from it")
def second_screen(start):
    if len(system.screens()) < 2:
        raise Skipped("it needs two screens")
    app = with_tone(start, plugin=True)
    app.call("add_insert", track="tone", effect="eq")
    app.call("add_insert", track="tone", effect=TEST_PLUGIN)
    open_mixer(app)
    second = on_second_screen(app, MIXER)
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


@scenario("in full screen, the mixer of a second screen fills it too, and both windows leave it")
def both_full_screen(start):
    if len(system.screens()) < 2:
        raise Skipped("it needs two screens")
    app = with_tone(start)
    open_mixer(app)
    on_second_screen(app, MIXER)
    app.front()
    before = {title: height(app, title) for title in ("", MIXER)}
    app.action("Full screen")
    app.wait(lambda: all(height(app, t) > b + 10 for t, b in before.items()), 5,
             "both in full screen")
    app.still()
    app.action("Full screen")
    app.wait(lambda: all(abs(height(app, t) - b) <= 1 for t, b in before.items()), 5,
             "both as before")

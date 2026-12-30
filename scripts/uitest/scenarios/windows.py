"""The windows, the menus and the keyboard between them (manual, chapter 2)."""

import re

from driver.app import check, system

from . import scenario
from .common import on, open_mixer, shape, strip, with_tone


@scenario("each menu opens at the first click and closes with Escape")
def menus(start):
    app = with_tone(start)
    for name in ("File", "Edit", "View", "Track", "Transport", "Help"):
        app.click(name, window="")
        app.wait(lambda: menu_items(app), 2, f"the menu {name}")
        app.key("Escape")
        app.wait(lambda: not menu_items(app), 2, f"the menu {name} closed")


def menu_items(app):
    """The texts of the menus open, wherever the system draws them."""
    seen = app.look()
    menus = seen.menus()
    if menus:
        return [t for w in menus for t, _ in w["texts"]]
    commands = ("Save as", "Undo", "Command palette", "Add", "Go to start", "Manual")
    return [c for c in commands if next(seen.texts(c, ""), None)]


@scenario("a command of a submenu runs at one click")
def submenu(start):
    app = with_tone(start)
    before = len(app.project()["tracks"])
    app.menu("Track", "Add", "Add bus")
    app.wait(lambda: len(app.project()["tracks"]) == before + 1, 3, "the bus added")


@scenario("a dialog opens at the first click over an effect's window")
def about(start):
    app = with_tone(start)
    app.call("add_insert", track="tone", effect="eq")
    open_mixer(app)
    app.click(re.compile("^tone: Strada-EQ"), window="Mixer", within=strip(app, "tone"))
    app.wait(lambda: app.look().window("Strada-EQ"), 4, "the effect's window")
    app.front()
    app.menu("Help", "About AudioStrada")
    about = lambda: app.look().window("AudioStrada — AudioStrada")
    app.wait(about, 3, "the About window")
    # Its keys go to it once it is there, a few passes after it is known.
    title = "AudioStrada — AudioStrada"
    app.wait(lambda: app.named(title) and system.front() == app.named(title), 3, "it in front")
    app.key("Escape")
    app.wait(lambda: not about(), 3, "the About window closed")
    check(app.look().window("Strada-EQ"), "the effect's window stays")


@scenario("the mixer goes to a window of its own and comes back")
def detach(start):
    app = with_tone(start)
    app.key("Ctrl+M")
    app.wait(lambda: app.look().window("Mixer"), 4, "the mixer's window")
    app.front()
    app.key("Ctrl+M")
    app.wait(lambda: not app.look().window("Mixer"), 4, "the mixer docked")
    app.click(on(app, "tone", 2.0))


@scenario("closing with unsaved work asks first, and Cancel keeps everything")
def close(start):
    app = with_tone(start)
    system.close(app.front())
    app.find("Cancel")
    app.key("Escape")
    app.gone("Cancel")
    app.alive()
    check(app.clips("tone"), "the work is still there")


@scenario("quitting with unsaved work asks first, and Cancel keeps everything")
def quit_(start):
    app = with_tone(start)
    app.key("Ctrl+Q")
    app.find("Cancel")
    app.key("Escape")
    app.gone("Cancel")
    app.alive()
    check(app.clips("tone"), "the work is still there")


@scenario("a colour is chosen in the picker, which shows its gradients")
def color_picker(start):
    app = start(preferences={"theme": "Custom"})
    app.key("Ctrl+,")
    app.wait(lambda: app.look().window("Preferences"), 4, "the preferences")
    app.click("Appearance", window="Preferences")
    app.click("Customize…")
    app.still()
    app.click(app.find(None, role="ColorWell"))
    label = app.find("U8")
    picker = label.window["area"]
    if label.window["title"].startswith("Preferences"):
        # Drawn inside its window: the picker is under its values.
        left, top, right, bottom = label.area
        picker = left - 10, top - 10, left + 280, top + 360
    app.still()
    shares = app.wait(lambda: vivid(app, picker), 3, "a gradient of every colour")
    check(min(shares) > 0.002, f"red, green and blue in the picker: {shares}")


def vivid(app, box):
    shares = app.colors(box)
    return shares if min(shares) > 0.002 else None


@scenario("the command palette finds a command and runs it")
def palette(start):
    app = with_tone(start)
    before = len(app.project()["tracks"])
    app.key("Ctrl+Shift+P")
    app.still()
    app.write("add bus")
    app.still()
    app.key("Enter")
    app.wait(lambda: len(app.project()["tracks"]) == before + 1, 3, "the bus added")
    app.gone("Commands")


@scenario("Escape closes a tool's window and leaves the timeline as it is")
def escape(start):
    app = with_tone(start)
    app.click(on(app, "tone", 1.0))
    app.key("Ctrl+U")
    app.wait(lambda: app.look().window("Strip Silence"), 4, "the window")
    app.still()
    app.key("Escape")
    app.wait(lambda: not app.look().window("Strip Silence"), 3, "the window closed")
    app.front()
    app.key("Ctrl+D")
    app.expect(lambda: shape(app.clips("tone")), [(0.0, 4.0), (4.0, 4.0)],
               "the clip still selected, so duplicated", close=0.02)


@scenario("a shortcut is changed in the preferences and works at once")
def shortcut(start):
    app = with_tone(start)
    app.key("Ctrl+,")
    app.wait(lambda: app.look().window("Preferences"), 4, "the preferences")
    app.click("Keyboard shortcuts", window="Preferences")
    app.click("Search a command", window="Preferences")
    app.write("add bus")
    app.still()
    app.click("Change", role="Button", window="Preferences")
    app.find("Press a key… (Esc cancels)")
    app.key("Escape")
    app.gone("Press a key… (Esc cancels)")
    check(app.look().window("Preferences"), "Escape only cancels the key")
    app.click("Change", role="Button", window="Preferences")
    app.key("Shift+F9")
    app.gone("Press a key… (Esc cancels)")
    app.find(app.label("Shift+F9"), window="Preferences")
    app.key("Escape")
    app.wait(lambda: not app.look().window("Preferences"), 3, "the preferences closed")
    before = len(app.project()["tracks"])
    app.front()
    app.key("Shift+F9")
    app.wait(lambda: len(app.project()["tracks"]) == before + 1, 3, "the new shortcut's command")

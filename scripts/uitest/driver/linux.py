"""Linux: the mouse, the keyboard, the windows and the figures of a process, through X11.

AudioStrada's windows are X11's, under XWayland too; places are in pixels. On Wayland the
events go through the desktop's remote control, which asks for a permission first. The file
dialog is the desktop's own, a window X11 does not know: it is reached as a screen reader does.
"""

import ctypes
import functools
import math
import os
import pathlib
import re
import subprocess
import time
import typing

_x = ctypes.CDLL("libX11.so.6")
_test = ctypes.CDLL("libXtst.so.6")
_randr = ctypes.CDLL("libXrandr.so.2")
_res = ctypes.CDLL("libXRes.so.1")

# The key that starts commands, as the menus write it.
COMMAND = "Ctrl"

_P, _int, _uint = ctypes.POINTER, ctypes.c_int, ctypes.c_uint
_long, _id, _ptr, _text = ctypes.c_long, ctypes.c_ulong, ctypes.c_void_p, ctypes.c_char_p


class _Attributes(ctypes.Structure):
    _fields_ = [("x", _int), ("y", _int), ("width", _int), ("height", _int), ("border", _int),
                ("depth", _int), ("visual", _ptr), ("root", _id), ("kind", _int),
                ("bit_gravity", _int), ("win_gravity", _int), ("backing", _int),
                ("planes", _id), ("pixel", _id), ("save_under", _int), ("colormap", _id),
                ("installed", _int), ("map_state", _int), ("all_masks", _long),
                ("mask", _long), ("no_propagate", _long), ("override", _int), ("screen", _ptr)]


class _Image(ctypes.Structure):
    _fields_ = [("width", _int), ("height", _int), ("offset", _int), ("format", _int),
                ("data", _ptr), ("byte_order", _int), ("unit", _int), ("bit_order", _int),
                ("pad", _int), ("depth", _int), ("line", _int), ("bits", _int)]


class _Message(ctypes.Structure):
    _fields_ = [("type", _int), ("serial", _id), ("sent", _int), ("display", _ptr),
                ("window", _id), ("kind", _id), ("format", _int), ("data", _long * 5)]


class _Property(ctypes.Structure):
    _fields_ = [("type", _int), ("serial", _id), ("sent", _int), ("display", _ptr),
                ("window", _id), ("atom", _id), ("time", _id), ("state", _int)]


class _Event(ctypes.Union):
    _fields_ = [("message", _Message), ("property", _Property), ("room", _long * 24)]


class _Keyboard(ctypes.Structure):
    _fields_ = [("group", ctypes.c_ubyte), ("locked_group", ctypes.c_ubyte),
                ("room", ctypes.c_ubyte * 30)]


class _Monitor(ctypes.Structure):
    _fields_ = [("name", _id), ("primary", _int), ("automatic", _int), ("outputs", _int),
                ("x", _int), ("y", _int), ("width", _int), ("height", _int), ("mm_width", _int),
                ("mm_height", _int), ("output", _ptr)]


class _Client(ctypes.Structure):
    _fields_ = [("window", _id), ("mask", _uint), ("length", _long), ("value", _P(_uint))]


_ints = _P(_int)
for _lib, _name, _result, _arguments in [
    (_x, "XOpenDisplay", _ptr, [_text]),
    (_x, "XDefaultRootWindow", _id, [_ptr]),
    (_x, "XInternAtom", _id, [_ptr, _text, _int]),
    (_x, "XSync", _int, [_ptr, _int]),
    (_x, "XFree", _int, [_ptr]),
    (_x, "XQueryPointer", _int,
     [_ptr, _id, _P(_id), _P(_id), _ints, _ints, _ints, _ints, _P(_uint)]),
    (_x, "XQueryTree", _int, [_ptr, _id, _P(_id), _P(_id), _P(_P(_id)), _P(_uint)]),
    (_x, "XGetWindowAttributes", _int, [_ptr, _id, _P(_Attributes)]),
    (_x, "XTranslateCoordinates", _int, [_ptr, _id, _id, _int, _int, _ints, _ints, _P(_id)]),
    (_x, "XGetWindowProperty", _int,
     [_ptr, _id, _id, _long, _long, _int, _id, _P(_id), _ints, _P(_id), _P(_id), _P(_ptr)]),
    (_x, "XChangeProperty", _int, [_ptr, _id, _id, _id, _int, _int, _text, _int]),
    (_x, "XSendEvent", _int, [_ptr, _id, _int, _long, _P(_Event)]),
    (_x, "XWindowEvent", _int, [_ptr, _id, _long, _P(_Event)]),
    (_x, "XSelectInput", _int, [_ptr, _id, _long]),
    (_x, "XCreateSimpleWindow", _id, [_ptr, _id, _int, _int, _uint, _uint, _uint, _id, _id]),
    (_x, "XIconifyWindow", _int, [_ptr, _id, _int]),
    (_x, "XStringToKeysym", _id, [_text]),
    (_x, "XKeysymToKeycode", ctypes.c_ubyte, [_ptr, _id]),
    (_x, "XDisplayKeycodes", _int, [_ptr, _ints, _ints]),
    (_x, "XkbKeycodeToKeysym", _id, [_ptr, ctypes.c_ubyte, _int, _int]),
    (_x, "XkbGetState", _int, [_ptr, _uint, _P(_Keyboard)]),
    (_x, "XGetImage", _P(_Image), [_ptr, _id, _int, _int, _uint, _uint, _id, _int]),
    (_x, "XDestroyImage", _int, [_P(_Image)]),
    (_test, "XTestFakeMotionEvent", _int, [_ptr, _int, _int, _int, _id]),
    (_test, "XTestFakeRelativeMotionEvent", _int, [_ptr, _int, _int, _id]),
    (_test, "XTestFakeButtonEvent", _int, [_ptr, _uint, _int, _id]),
    (_test, "XTestFakeKeyEvent", _int, [_ptr, _uint, _int, _id]),
    (_randr, "XRRGetMonitors", _P(_Monitor), [_ptr, _id, _int, _ints]),
    (_randr, "XRRFreeMonitors", None, [_P(_Monitor)]),
    (_res, "XResQueryClientIds", _int, [_ptr, _long, _P(_Client), _P(_long), _P(_P(_Client))]),
    (_res, "XResClientIdsDestroy", None, [_long, _P(_Client)]),
]:
    _call = getattr(_lib, _name)
    _call.restype, _call.argtypes = _result, _arguments

# A window may close between two questions about it: X11's errors must not end the suite.
_ignored = ctypes.CFUNCTYPE(_int, _ptr, _ptr)(lambda *_: 0)
_x.XSetErrorHandler(_ignored)
_display = _x.XOpenDisplay(None)
if not _display:
    raise SystemExit("no X11 display: AudioStrada's windows are X11's, under XWayland too")
_root = _x.XDefaultRootWindow(_display)
_sent = 0.0


def _send(call, *arguments):
    global _sent
    _sent = time.perf_counter()
    call(_display, *arguments, 0)
    _x.XSync(_display, 0)


# The mouse.

# Where the pointer was put since X11 last told where it was, and where that was.
_trail, _known = [], None


def _pointer():
    """Where X11 says the pointer is."""
    root, child, mask = _id(), _id(), _uint()
    x, y, a, b = _int(), _int(), _int(), _int()
    _x.XQueryPointer(_display, _root, root, child, x, y, a, b, mask)
    return x.value, y.value


def _near(a, b):
    return abs(a[0] - b[0]) <= 1 and abs(a[1] - b[1]) <= 1


def cursor():
    """On Wayland, X11 follows the pointer over its own windows only, and a little late:
    anywhere else, it is where it was put."""
    global _known
    here = _pointer()
    if not _trail or _near(here, _trail[-1]):
        _trail[:-1] = []
        _known = here
        return _trail[-1] if _trail else here
    if here == _known or any(_near(here, place) for place in _trail):
        return _trail[-1]
    return here


def move(x, y):
    if not _trail:
        cursor()
    _trail.append((int(x), int(y)))
    _send(_test.XTestFakeMotionEvent, -1, int(x), int(y))


def button(which, down):
    _send(_test.XTestFakeButtonEvent, {"left": 1, "middle": 2, "right": 3}[which], down)


def wheel(notches):
    for _ in range(abs(int(notches))):
        for down in (True, False):
            _send(_test.XTestFakeButtonEvent, 4 if notches > 0 else 5, down)


# The keyboard.

_KEYS = {
    "Ctrl": "Control_L", "Shift": "Shift_L", "Alt": "Alt_L", "Enter": "Return",
    "Backspace": "BackSpace", "Space": "space", "PageUp": "Prior", "PageDown": "Next",
}


def _symbol(character):
    """X11's number for a character."""
    code = ord(character)
    return code if 0x20 <= code <= 0x7E or 0xA0 <= code <= 0xFF else 0x1000000 + code


def _places(character):
    """The keys giving a character in the layout in use, each with what is held: 0 nothing,
    1 Shift, 2 AltGr, 3 both."""
    state, first, last = _Keyboard(), _int(), _int()
    _x.XkbGetState(_display, 0x100, state)
    _x.XDisplayKeycodes(_display, first, last)
    return [(code, level) for level in range(4) for code in range(first.value, last.value + 1)
            if _x.XkbKeycodeToKeysym(_display, code, state.group, level) == _symbol(character)]


def key(name, down):
    if len(name) == 1:
        # The key that has it, whatever must be held to write it.
        places = _places(name.lower())
        if not places:
            raise RuntimeError(f"no key gives {name!r} in this layout")
        code = places[0][0]
    else:
        symbol = _x.XStringToKeysym(_KEYS.get(name, name).encode())
        code = _x.XKeysymToKeycode(_display, symbol)
    _send(_test.XTestFakeKeyEvent, code, down)


def write(text, pause=0.01):
    held = {1: ["Shift_L"], 2: ["ISO_Level3_Shift"], 3: ["Shift_L", "ISO_Level3_Shift"]}
    for character in text:
        places = _places(character)
        if not places:
            raise RuntimeError(f"{character!r} is not in this keyboard layout")
        code, level = places[0]
        for name in held.get(level, []):
            key(name, True)
        for down in (True, False):
            _send(_test.XTestFakeKeyEvent, code, down)
        for name in held.get(level, []):
            key(name, False)
        time.sleep(pause)


def quiet():
    """Seconds since someone else used the mouse or the keyboard."""
    since = _idle()
    if not _allowed and since < 3:
        return 0
    if not _allow(since):
        return 0
    ours = time.perf_counter() - _sent
    return math.inf if since > ours - 0.5 else since


_allowed, _told = False, False


def _allow(since):
    """Whether GNOME lets the suite use the mouse and the keyboard, which it asks the user."""
    global _allowed, _told
    if not _allowed:
        # There and back: the time since they were last used starts again if it had an effect.
        for step in (1, -1):
            _send(_test.XTestFakeRelativeMotionEvent, step, 0)
        _allowed = _until(lambda: _idle() < since, 0.5)
        if not _allowed and not _told:
            print("  (GNOME asks to allow the remote interaction: please accept it)", flush=True)
            _told = True
    return _allowed


def _idle():
    """Seconds since the mouse or the keyboard was last used, as GNOME counts them."""
    asked = subprocess.run(
        ["gdbus", "call", "--session", "--dest", "org.gnome.Mutter.IdleMonitor",
         "--object-path", "/org/gnome/Mutter/IdleMonitor/Core",
         "--method", "org.gnome.Mutter.IdleMonitor.GetIdletime"],
        capture_output=True, text=True)
    if asked.returncode:
        raise SystemExit(f"GNOME does not tell when the computer was last used: {asked.stderr}")
    return int(re.search(r"uint64 (\d+)", asked.stdout)[1]) / 1000


# The windows.


def family(pid):
    """A process and those it started, the plugins' among them."""
    parents = {}
    for stat in pathlib.Path("/proc").glob("[0-9]*/stat"):
        try:
            # The name between the brackets may hold anything.
            fields = stat.read_text("utf-8", "replace").rpartition(")")[2].split()
        except OSError:
            continue
        parents[int(stat.parent.name)] = int(fields[1])
    found, grown = {pid}, True
    while grown:
        children = {p for p, parent in parents.items() if parent in found}
        grown = not children <= found
        found |= children
    return found


@functools.cache
def _atom(name):
    return _x.XInternAtom(_display, name.encode(), 0)


def _property(window, name):
    """A property: numbers, or bytes for a text. None if the window has none."""
    kind, format_, count, after, data = _id(), _int(), _id(), _id(), _ptr()
    failed = _x.XGetWindowProperty(_display, window, _atom(name), 0, 65536, 0, 0, kind, format_,
                                   count, after, data)
    if failed or not data:
        return None
    try:
        if not kind.value:
            return None
        if format_.value == 8:
            return ctypes.string_at(data, count.value)
        return list(ctypes.cast(data, _P(_id))[:count.value])
    finally:
        _x.XFree(data)


def _attributes(window):
    known = _Attributes()
    return known if _x.XGetWindowAttributes(_display, window, known) else None


def _children(window):
    """From the back to the front."""
    root, parent, children, count = _id(), _id(), _P(_id)(), _uint()
    if not _x.XQueryTree(_display, window, root, parent, children, count):
        return []
    found = children[:count.value] if children else []
    if children:
        _x.XFree(children)
    return found


def _within(top):
    """The window of an application in `top`, which may be the frame drawn around it."""
    for window in [top, *_children(top)]:
        if _property(window, "WM_STATE"):
            return window
    return top


def _stack():
    """The applications' windows on the screen, from the front to the back, with their frames."""
    found = []
    for top in reversed(_children(_root)):
        known = _attributes(top)
        # Drawn (not for input only), and shown.
        if known and known.kind == 1 and known.map_state == 2:
            window = _within(top)
            # A window minimized stays shown for X11.
            hidden = _atom("_NET_WM_STATE_HIDDEN") in (_property(window, "_NET_WM_STATE") or [])
            if not hidden and (known.override or _property(window, "WM_STATE")):
                found.append((window, top))
    return found


def title(window):
    if is_dialog(window):
        return window.name
    text = _property(window, "_NET_WM_NAME") or _property(window, "WM_NAME") or b""
    return text.decode("utf-8", "replace")


def area(window):
    """With its title bar, and without the shadow some draw themselves."""
    if is_dialog(window):
        # Wayland tells nobody where a window is.
        return 0, 0, 0, 0
    known, x, y, child = _attributes(window), _int(), _int(), _id()
    if not known:
        return 0, 0, 0, 0
    _x.XTranslateCoordinates(_display, window, _root, 0, 0, x, y, child)
    left, right, top, bottom = _property(window, "_NET_FRAME_EXTENTS") or (0, 0, 0, 0)
    a, b, c, d = _property(window, "_GTK_FRAME_EXTENTS") or (0, 0, 0, 0)
    return (x.value - left + a, y.value - top + c,
            x.value + known.width + right - b, y.value + known.height + bottom - d)


def pid_of(window):
    """The process X11 knows it from: not every window tells its own."""
    if is_dialog(window):
        return pid_of(window.owner)
    asked, count, found = _Client(window, 2), _long(), _P(_Client)()
    if _res.XResQueryClientIds(_display, 1, asked, count, found) or not count.value:
        return 0
    pid = found[0].value[0] if found[0].length >= 4 else 0
    _res.XResClientIdsDestroy(count, found)
    return pid


def windows(pids):
    """The windows seen on the screen, from the front to the back."""
    found = [w for w, _ in _stack() if pid_of(w) in pids and title(w)]
    dialog = _dialog([w for w in found if _property(w, _ASKING)])
    if dialog:
        # Over every window once it is in use, but those kept above the others.
        above = [w for w in found if _atom("_NET_WM_STATE_ABOVE") in (
            _property(w, "_NET_WM_STATE") or []) or _attributes(w).override]
        under = [w for w in found if w not in above]
        found = above + ([dialog] + under if _in_use(dialog) else under + [dialog])
    return found


def at(x, y):
    """The window under a place, None if X11 does not know it."""
    if _trail and _near((x, y), _trail[-1]):
        # Where the pointer is, X11 hears of it only if no window of Wayland is over its own.
        end = time.perf_counter() + 0.5
        while not _near(_pointer(), (x, y)):
            if time.perf_counter() > end:
                return None
            time.sleep(0.005)
    for window, _ in _stack():
        left, top, right, bottom = area(window)
        if left <= x < right and top <= y < bottom:
            return window
    return None


def front():
    window = (_property(_root, "_NET_ACTIVE_WINDOW") or [0])[0] or None
    if window and _property(window, "WM_STATE"):
        return window
    dialog = _dialog([w for w, _ in _stack() if _property(w, _ASKING)])
    return dialog if dialog and _in_use(dialog) else window


def _now():
    """The time of the X11 server, without which a request passes for an old one."""
    global _own
    if not _own:
        _own = _x.XCreateSimpleWindow(_display, _root, -9, -9, 1, 1, 0, 0, 0)
        _x.XSelectInput(_display, _own, 1 << 22)
    _x.XChangeProperty(_display, _own, _atom("WM_NAME"), 31, 8, 2, b"", 0)
    event = _Event()
    _x.XWindowEvent(_display, _own, 1 << 22, event)
    return event.property.time


_own = 0


def _ask(window, kind, *data):
    """A request to the window manager, as a taskbar makes it."""
    event = _Event()
    event.message = _Message(33, 0, 1, _display, window, _atom(kind), 32, (_long * 5)(*data))
    _x.XSendEvent(_display, _root, 0, (1 << 19) | (1 << 20), event)
    _x.XSync(_display, 0)


def _until(condition, seconds=1.0):
    end = time.perf_counter() + seconds
    while not condition():
        if time.perf_counter() > end:
            return False
        time.sleep(0.01)
    return True


def activate(window):
    if front() != window and not is_dialog(window):
        _ask(window, "_NET_ACTIVE_WINDOW", 2, _now(), 0)
        _until(lambda: front() == window)
        time.sleep(0.12)
    return front() == window


def close(window):
    if is_dialog(window):
        if front() == window:
            _press("Escape")
        return
    _ask(window, "_NET_CLOSE_WINDOW", _now(), 2)


def place(window, x, y, width=None, height=None):
    left, right, top, bottom = _property(window, "_NET_FRAME_EXTENTS") or (0, 0, 0, 0)
    given = 0x3 | (0xC if width else 0)
    _ask(window, "_NET_MOVERESIZE_WINDOW", 1 | given << 8 | 2 << 12, int(x), int(y),
         int(width - left - right if width else 0), int(height - top - bottom if height else 0))
    if not _until(lambda: _near(area(window), (int(x), int(y))), 0.4):
        _drag(window, x, y)


def _follows(window, place):
    """Where a window stops, away from `place`, after the mouse: late on a slow machine."""
    _until(lambda: area(window)[:2] != place, 2)
    end, before, since = time.perf_counter() + 2, None, 0
    while time.perf_counter() < end:
        now = area(window)[:2]
        if now != before:
            before, since = now, time.perf_counter()
        elif time.perf_counter() - since > 0.15:
            break
        time.sleep(0.02)
    return before


def _drag(window, x, y):
    """Moves a window by its title bar: the window manager lets a hand alone put one partly out
    of the screen."""
    back = cursor()
    # A press on a window the slow manager still has at its old place takes hold of nothing.
    for hover in (0.05, 0.4, 0.8):
        if _dragged(window, x, y, hover):
            break
    move(*back)
    if not _near(area(window), (int(x), int(y))):
        raise RuntimeError(f"{title(window)!r} went to {area(window)[:2]}, not {int(x), int(y)}")


def _dragged(window, x, y, hover):
    a, b, *_ = area(window)
    grip = a + 120, b + 14
    move(*grip)
    time.sleep(hover)
    if at(*grip) != window and not (activate(window) and at(*grip) == window):
        raise RuntimeError(f"the title bar of {title(window)!r} is covered")
    button("left", True)
    # Further, then back: the edge of a screen holds a window that goes a few pixels past it.
    for n in range(1, 13):
        time.sleep(0.02)
        move(grip[0] + (x + 60 - a) * n / 12, grip[1] + (y + 60 - b) * n / 12)
    stopped = _follows(window, (a, b))
    for _ in range(6):
        if stopped == (a, b) or _near(stopped, (int(x), int(y))):
            break
        here = cursor()
        move(here[0] + int(x) - stopped[0], here[1] + int(y) - stopped[1])
        stopped = _follows(window, stopped)
    button("left", False)
    time.sleep(0.05)
    return _near(area(window), (int(x), int(y)))


def minimize(window):
    _x.XIconifyWindow(_display, window, 0)
    _x.XSync(_display, 0)


def restore(window):
    """As its icon in the dock does: back, and in front."""
    activate(window)


def maximize(window):
    _ask(window, "_NET_WM_STATE", 1, _atom("_NET_WM_STATE_MAXIMIZED_VERT"),
         _atom("_NET_WM_STATE_MAXIMIZED_HORZ"), 2)


def is_maximized(window):
    states = _property(window, "_NET_WM_STATE") or []
    return all(_atom(f"_NET_WM_STATE_MAXIMIZED_{way}") in states for way in ("VERT", "HORZ"))


def screens():
    """The part of each screen windows can use, the main one first."""
    count = _int()
    monitors = _randr.XRRGetMonitors(_display, _root, 1, count)
    all_ = [(not m.primary, m.x, m.y, m.x + m.width, m.y + m.height)
            for m in monitors[:count.value]]
    _randr.XRRFreeMonitors(monitors)
    numbers = _property(_root, "_GTK_WORKAREAS_D0") or []
    free = [(a, b, a + w, b + h) for a, b, w, h in zip(*[iter(numbers)] * 4)]
    return [next((f for f in free if left <= f[0] < right and top <= f[1] < bottom),
                 (left, top, right, bottom)) for _, left, top, right, bottom in sorted(all_)]


# The file dialog: the desktop's, a window of Wayland, which a screen reader alone can read.


class _Dialog(typing.NamedTuple):
    # The window of AudioStrada that waits for it, and its title.
    owner: int
    name: str


# What AudioStrada's main window has while a file dialog is open.
_ASKING = "_AUDIOSTRADA_DIALOG"
# The programs that show the file dialogs of the others.
_CHOOSERS = ("org.gnome.Nautilus", "xdg-desktop-portal")
_ACTIVE, _EDITABLE, _FOCUSED, _MODAL, _SHOWING = 1, 7, 12, 16, 25


@functools.cache
def _reader():
    """The library of the screen readers."""
    lib = ctypes.CDLL("libatspi.so.0")
    failure = _P(_ptr)
    for name, result, arguments in [
        ("atspi_init", _int, []),
        ("atspi_get_desktop", _ptr, [_int]),
        ("atspi_accessible_clear_cache", None, [_ptr]),
        ("atspi_accessible_get_child_count", _int, [_ptr, failure]),
        ("atspi_accessible_get_child_at_index", _ptr, [_ptr, _int, failure]),
        ("atspi_accessible_get_name", _ptr, [_ptr, failure]),
        ("atspi_accessible_get_state_set", _ptr, [_ptr]),
        ("atspi_accessible_get_text_iface", _ptr, [_ptr]),
        ("atspi_text_get_text", _ptr, [_ptr, _int, _int, failure]),
        ("atspi_state_set_contains", _int, [_ptr, _int]),
        ("g_free", None, [_ptr]),
        ("g_object_unref", None, [_ptr]),
        ("g_main_context_iteration", _int, [_ptr, _int]),
    ]:
        call = getattr(lib, name)
        call.restype, call.argtypes = result, arguments
    if lib.atspi_init() not in (0, 1):
        raise RuntimeError("the desktop's accessibility does not answer")
    return lib


class _Node:
    """Something on the screen, as a screen reader knows it."""

    def __init__(self, pointer):
        # As it is now, not as it was when last read.
        self.pointer = pointer
        _reader().atspi_accessible_clear_cache(pointer)

    def __del__(self):
        _reader().g_object_unref(self.pointer)

    def children(self):
        lib = _reader()
        for n in range(max(0, lib.atspi_accessible_get_child_count(self.pointer, None))):
            child = lib.atspi_accessible_get_child_at_index(self.pointer, n, None)
            if child:
                yield _Node(child)

    def all(self):
        yield self
        for child in self.children():
            yield from child.all()

    def _string(self, pointer):
        text = ctypes.string_at(pointer).decode("utf-8", "replace") if pointer else ""
        _reader().g_free(pointer)
        return text

    @property
    def name(self):
        return self._string(_reader().atspi_accessible_get_name(self.pointer, None))

    @property
    def text(self):
        lib = _reader()
        written = lib.atspi_accessible_get_text_iface(self.pointer)
        if not written:
            return ""
        text = self._string(lib.atspi_text_get_text(written, 0, -1, None))
        lib.g_object_unref(written)
        return text

    def has(self, *states):
        lib = _reader()
        known = lib.atspi_accessible_get_state_set(self.pointer)
        if not known:
            return False
        try:
            return all(lib.atspi_state_set_contains(known, s) for s in states)
        finally:
            lib.g_object_unref(known)


def _choosers():
    """The file dialogs on the screen."""
    lib = _reader()
    while lib.g_main_context_iteration(None, 0):
        pass
    for program in _Node(lib.atspi_get_desktop(0)).children():
        if program.name.startswith(_CHOOSERS):
            yield from (w for w in program.children() if w.has(_MODAL, _SHOWING))


def _dialog(owners):
    """The file dialog one of these windows waits for, once it is on the screen."""
    node = next(_choosers(), None) if owners else None
    return _Dialog(owners[0], node.name) if node else None


def _shown(dialog):
    node = next((n for n in _choosers() if n.name == dialog.name), None)
    if not node:
        raise RuntimeError("the file dialog is gone")
    return node


def _in_use(dialog):
    return any(n.name == dialog.name and n.has(_ACTIVE) for n in _choosers())


def is_dialog(window):
    return isinstance(window, _Dialog)


def dialog_texts(window):
    """What a file dialog shows, to know which folder it is on."""
    return [text for n in _shown(window).all() for text in {n.name, n.text} if text]


def _field(dialog):
    """The text field that has the keyboard."""
    return next((n for n in _shown(dialog).all() if n.has(_FOCUSED, _EDITABLE)), None)


def _press(*names):
    for name in names:
        key(name, True)
    for name in reversed(names):
        key(name, False)


def answer_dialog(window, name):
    """Writes a file's name in a file dialog and accepts it."""
    if not activate(window):
        raise RuntimeError("the file dialog did not come to the front")
    path = pathlib.Path(name)
    # A field for the name: a file to write. Else a file to open, by its whole path.
    writing = _field(window) is not None
    if writing:
        # The field takes no folder.
        if path.parent.name not in dialog_texts(window):
            raise RuntimeError(f"the file dialog is not on {path.parent}")
        _press("Ctrl", "a")
    else:
        _press("Ctrl", "l")
        if not _until(lambda: _field(window)):
            raise RuntimeError("the file dialog takes no path")
    wanted = path.name if writing else str(path)
    write(wanted)
    if not _until(lambda: _field(window).text == wanted):
        raise RuntimeError(f"the file dialog holds {_field(window).text!r}")
    _press("Enter")
    if not writing:
        # The file is chosen in its folder, then opened.
        _until(lambda: not _field(window))
        _press("Enter")
    elif not _until(lambda: _closed(window)):
        # The system's dialog, on a busy machine, may miss a key.
        _press("Enter")


def _closed(dialog):
    try:
        return not _field(dialog)
    except RuntimeError:
        return True


# Figures and pictures.


def usage(pid):
    """Memory (MB) and processor time (s) of a process."""
    status = pathlib.Path(f"/proc/{pid}/status").read_text()
    kilobytes = sum(int(re.search(rf"{name}:\s+(\d+)", status)[1])
                    for name in ("RssAnon", "VmSwap"))
    fields = pathlib.Path(f"/proc/{pid}/stat").read_text().rpartition(")")[2].split()
    ticks = int(fields[11]) + int(fields[12])
    return {"memory": kilobytes / 1024, "cpu": ticks / os.sysconf("SC_CLK_TCK")}


def grab(box):
    """The part `box` of the screen: its width, its height and its pixels, 3 bytes each. Only
    X11's windows are in it: Wayland shows the others to nobody."""
    left, top, right, bottom = (int(v) for v in box)
    width, height = right - left, bottom - top
    rgb = bytearray(width * height * 3)
    for _, frame in reversed(_stack()):
        known = _attributes(frame)
        if not known:
            continue
        a, b = max(left, known.x), max(top, known.y)
        c, d = min(right, known.x + known.width), min(bottom, known.y + known.height)
        if a >= c or b >= d:
            continue
        image = _x.XGetImage(_display, frame, a - known.x, b - known.y, c - a, d - b,
                             0xFFFFFFFF, 2)
        if not image:
            continue
        seen = image.contents
        if seen.bits == 32:
            pixels = ctypes.string_at(seen.data, seen.line * seen.height)
            for y in range(d - b):
                row = pixels[y * seen.line:y * seen.line + (c - a) * 4]
                start = ((b - top + y) * width + a - left) * 3
                for n in range(3):
                    rgb[start + n:start + (c - a) * 3:3] = row[2 - n::4]
        _x.XDestroyImage(image)
    return width, height, bytes(rgb)

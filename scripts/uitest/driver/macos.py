"""macOS: the mouse, the keyboard, the windows and the figures of a process.

Places are in points from the top left of the main screen. The program that starts Python needs
two permissions of the system's settings (Privacy & Security): Accessibility for the mouse, the
keyboard and the windows, Screen & System Audio Recording for the titles and the pictures.
"""

import ctypes
import functools
import math
import os
import pathlib
import platform
import subprocess
import time


def _framework(name):
    return ctypes.CDLL(f"/System/Library/Frameworks/{name}.framework/{name}")


_cf, _cg, _ax = map(_framework, ("CoreFoundation", "CoreGraphics", "ApplicationServices"))
_carbon, _appkit = map(_framework, ("Carbon", "AppKit"))
_objc = ctypes.CDLL("/usr/lib/libobjc.A.dylib")
_system = ctypes.CDLL("/usr/lib/libSystem.B.dylib")

# The key that starts commands, as the scenarios write it "Ctrl".
COMMAND = "Cmd"
# The keys that keep Control instead: with Cmd, the system hides or changes the application.
CONTROL = {"H", "Tab"}
# How the interface writes the modifier keys there, with nothing between them.
SIGNS = {"Ctrl": "⌘", "Shift": "⇧", "Alt": "⌥"}
# Plugins that every computer has: Apple's Audio Units.
PLUGINS = [("Au", "/System/Library/Components/CoreAudio.component")]

_P, _int, _uint, _long = ctypes.POINTER, ctypes.c_int, ctypes.c_uint, ctypes.c_long
_ptr, _float, _bool, _char = ctypes.c_void_p, ctypes.c_double, ctypes.c_bool, ctypes.c_uint16


class _Point(ctypes.Structure):
    _fields_ = [("x", _float), ("y", _float)]


class _Box(ctypes.Structure):
    _fields_ = [("x", _float), ("y", _float), ("width", _float), ("height", _float)]


class _Process(ctypes.Structure):
    _fields_ = [("high", _uint), ("low", _uint)]


for _lib, _name, _result, _arguments in [
    (_cf, "CFRelease", None, [_ptr]),
    (_cf, "CFRetain", _ptr, [_ptr]),
    (_cf, "CFGetTypeID", ctypes.c_ulong, [_ptr]),
    (_cf, "CFStringGetTypeID", ctypes.c_ulong, []),
    (_cf, "CFNumberGetTypeID", ctypes.c_ulong, []),
    (_cf, "CFBooleanGetTypeID", ctypes.c_ulong, []),
    (_cf, "CFArrayGetTypeID", ctypes.c_ulong, []),
    (_cf, "CFDictionaryGetTypeID", ctypes.c_ulong, []),
    (_cf, "CFStringCreateWithCString", _ptr, [_ptr, ctypes.c_char_p, _uint]),
    (_cf, "CFStringGetLength", _long, [_ptr]),
    (_cf, "CFStringGetCString", _bool, [_ptr, ctypes.c_char_p, _long, _uint]),
    (_cf, "CFNumberGetValue", _bool, [_ptr, _long, _ptr]),
    (_cf, "CFBooleanGetValue", _bool, [_ptr]),
    (_cf, "CFArrayGetCount", _long, [_ptr]),
    (_cf, "CFArrayGetValueAtIndex", _ptr, [_ptr, _long]),
    (_cf, "CFArrayCreate", _ptr, [_ptr, _P(_ptr), _long, _ptr]),
    (_cf, "CFDictionaryGetCount", _long, [_ptr]),
    (_cf, "CFDictionaryGetKeysAndValues", None, [_ptr, _P(_ptr), _P(_ptr)]),
    (_cf, "CFDataGetBytePtr", _ptr, [_ptr]),
    (_cg, "CGPreflightScreenCaptureAccess", _bool, []),
    (_cg, "CGSessionCopyCurrentDictionary", _ptr, []),
    (_cg, "CGMainDisplayID", _uint, []),
    (_cg, "CGDisplayBounds", _Box, [_uint]),
    (_cg, "CGEventSourceCreate", _ptr, [_int]),
    (_cg, "CGEventSourceSetLocalEventsSuppressionInterval", None, [_ptr, _float]),
    (_cg, "CGEventSourceSecondsSinceLastEventType", _float, [_int, _uint]),
    (_cg, "CGEventCreate", _ptr, [_ptr]),
    (_cg, "CGEventGetLocation", _Point, [_ptr]),
    (_cg, "CGEventCreateMouseEvent", _ptr, [_ptr, _uint, _Point, _uint]),
    (_cg, "CGEventCreateScrollWheelEvent2", _ptr, [_ptr, _uint, _uint, _int, _int, _int]),
    (_cg, "CGEventCreateKeyboardEvent", _ptr, [_ptr, _char, _bool]),
    (_cg, "CGEventKeyboardSetUnicodeString", None, [_ptr, ctypes.c_ulong, _P(_char)]),
    (_cg, "CGEventSetIntegerValueField", None, [_ptr, _uint, ctypes.c_int64]),
    (_cg, "CGEventGetFlags", ctypes.c_uint64, [_ptr]),
    (_cg, "CGEventSetFlags", None, [_ptr, ctypes.c_uint64]),
    (_cg, "CGEventPost", None, [_uint, _ptr]),
    (_cg, "CGWindowListCopyWindowInfo", _ptr, [_uint, _uint]),
    (_cg, "CGWindowListCreateDescriptionFromArray", _ptr, [_ptr]),
    (_cg, "CGWindowListCreateImage", _ptr, [_Box, _uint, _uint, _uint]),
    (_cg, "CGImageGetWidth", ctypes.c_size_t, [_ptr]),
    (_cg, "CGImageGetHeight", ctypes.c_size_t, [_ptr]),
    (_cg, "CGColorSpaceCreateDeviceRGB", _ptr, []),
    (_cg, "CGBitmapContextCreate", _ptr, [_ptr, *[ctypes.c_size_t] * 4, _ptr, _uint]),
    (_cg, "CGContextDrawImage", None, [_ptr, _Box, _ptr]),
    (_ax, "AXIsProcessTrusted", _bool, []),
    (_ax, "AXUIElementCreateApplication", _ptr, [_int]),
    (_ax, "AXUIElementCopyAttributeValue", _int, [_ptr, _ptr, _P(_ptr)]),
    (_ax, "AXUIElementSetAttributeValue", _int, [_ptr, _ptr, _ptr]),
    (_ax, "AXUIElementPerformAction", _int, [_ptr, _ptr]),
    (_ax, "AXValueCreate", _ptr, [_uint, _ptr]),
    # The number of a window known by accessibility, which nothing else tells.
    (_ax, "_AXUIElementGetWindow", _int, [_ptr, _P(_uint)]),
    (_ax, "GetFrontProcess", _int, [_P(_Process)]),
    (_ax, "GetProcessPID", _int, [_P(_Process), _P(_int)]),
    (_ax, "GetProcessForPID", _int, [_int, _P(_Process)]),
    (_ax, "SetFrontProcessWithOptions", _int, [_P(_Process), _uint]),
    (_carbon, "TISCopyCurrentKeyboardLayoutInputSource", _ptr, []),
    (_carbon, "TISGetInputSourceProperty", _ptr, [_ptr, _ptr]),
    (_carbon, "LMGetKbdType", ctypes.c_uint8, []),
    (_carbon, "UCKeyTranslate", _int, [_ptr, _char, _char, _uint, _uint, _uint, _P(_uint),
                                       ctypes.c_ulong, _P(ctypes.c_ulong), _P(_char)]),
    (_objc, "objc_getClass", _ptr, [ctypes.c_char_p]),
    (_objc, "sel_registerName", _ptr, [ctypes.c_char_p]),
    (_objc, "objc_autoreleasePoolPush", _ptr, []),
    (_objc, "objc_autoreleasePoolPop", None, [_ptr]),
    (_system, "proc_listpids", _int, [_uint, _uint, _ptr, _int]),
    (_system, "proc_pid_rusage", _int, [_int, _int, _ptr]),
    (_system, "mach_timebase_info", _int, [_ptr]),
]:
    _call = getattr(_lib, _name)
    _call.restype, _call.argtypes = _result, _arguments

for _allowed, _where in [(_ax.AXIsProcessTrusted, "Accessibility"),
                         (_cg.CGPreflightScreenCaptureAccess, "Screen & System Audio Recording")]:
    if not _allowed():
        raise SystemExit(f"the program running this suite needs a permission: System Settings, "
                         f"Privacy & Security, {_where}")


# The system's own values.

_UTF8 = 0x08000100


class _Ref:
    """A Core Foundation object of ours."""

    def __init__(self, pointer):
        self.pointer = pointer

    def __del__(self):
        _cf.CFRelease(self.pointer)


@functools.cache
def _name(text):
    """A name of the system's, kept: they are few."""
    return _cf.CFStringCreateWithCString(None, text.encode(), _UTF8)


def _read(pointer):
    """A Core Foundation value as one of Python's, or a `_Ref` for what has none."""
    kind = _cf.CFGetTypeID(pointer)
    if kind == _cf.CFStringGetTypeID():
        room = ctypes.create_string_buffer(_cf.CFStringGetLength(pointer) * 4 + 1)
        _cf.CFStringGetCString(pointer, room, len(room), _UTF8)
        return room.value.decode("utf-8", "replace")
    if kind == _cf.CFNumberGetTypeID():
        number = _float()
        _cf.CFNumberGetValue(pointer, 13, ctypes.byref(number))
        return number.value
    if kind == _cf.CFBooleanGetTypeID():
        return _cf.CFBooleanGetValue(pointer)
    if kind == _cf.CFArrayGetTypeID():
        return [_read(_cf.CFArrayGetValueAtIndex(pointer, n))
                for n in range(_cf.CFArrayGetCount(pointer))]
    if kind == _cf.CFDictionaryGetTypeID():
        count = _cf.CFDictionaryGetCount(pointer)
        keys, values = (_ptr * count)(), (_ptr * count)()
        _cf.CFDictionaryGetKeysAndValues(pointer, keys, values)
        return {_read(k): _read(v) for k, v in zip(keys, values)}
    return _Ref(_cf.CFRetain(pointer))


def _taken(pointer):
    """A value given to us, which is ours to release."""
    if not pointer:
        return None
    try:
        return _read(pointer)
    finally:
        _cf.CFRelease(pointer)


def _send(result, target, name, *arguments):
    """An Objective-C message; the arguments are ctypes' values."""
    function = "objc_msgSend"
    if result is _Box and platform.machine() == "x86_64":
        function += "_stret"
    call = ctypes.CFUNCTYPE(result, _ptr, _ptr, *map(type, arguments))((function, _objc))
    return call(target, _objc.sel_registerName(name.encode()), *arguments)


def _until(condition, seconds=1.0):
    end = time.perf_counter() + seconds
    while not condition():
        if time.perf_counter() > end:
            return False
        time.sleep(0.005)
    return True


# The mouse.

# The state of the real keyboard and mouse, and nothing of theirs held back after our events.
_source = _cg.CGEventSourceCreate(1)
_cg.CGEventSourceSetLocalEventsSuppressionInterval(_source, 0.0)
_sent = -math.inf
# Pressed, released, dragged, and its number.
_BUTTONS = {"left": (1, 2, 6, 0), "right": (3, 4, 7, 1), "middle": (25, 26, 27, 2)}
# The button held, the modifier keys held, and the clicks made at one place.
_button, _held, _clicks = None, [], (0, 0.0, None, (0, 0))


def _post(event, flags=0):
    """As the devices send it, with the modifier keys held."""
    global _sent
    _sent = time.perf_counter()
    for name in _held:
        flags |= _MODIFIERS[name][1]
    _cg.CGEventSetFlags(event, flags)
    _cg.CGEventPost(0, event)
    _cf.CFRelease(event)


def cursor():
    event = _cg.CGEventCreate(None)
    here = _cg.CGEventGetLocation(event)
    _cf.CFRelease(event)
    return round(here.x), round(here.y)


def move(x, y):
    before, here = cursor(), (int(x), int(y))
    pressed, _, dragged, number = _BUTTONS[_button or "left"]
    event = _cg.CGEventCreateMouseEvent(_source, dragged if _button else 5, _Point(*here), number)
    for field, change in zip((4, 5), (here[0] - before[0], here[1] - before[1])):
        _cg.CGEventSetIntegerValueField(event, field, change)
    _post(event)
    # The system moves it a little later.
    _until(lambda: cursor() == here, 0.1)


def button(which, down):
    global _button, _clicks
    pressed, released, _, number = _BUTTONS[which]
    here, now = cursor(), time.perf_counter()
    count, at, last, place = _clicks
    if down:
        again = (which == last and now - at < 0.5
                 and max(abs(a - b) for a, b in zip(here, place)) <= 4)
        count = count + 1 if again else 1
        _clicks = (count, now, which, here)
    event = _cg.CGEventCreateMouseEvent(
        _source, pressed if down else released, _Point(*here), number)
    _cg.CGEventSetIntegerValueField(event, 1, count)
    _button = which if down else None
    _post(event)


def wheel(notches):
    _post(_cg.CGEventCreateScrollWheelEvent2(_source, 1, 1, int(notches), 0, 0))


# The keyboard.

# Each modifier key and what it adds to the events, on the left of the keyboard.
_MODIFIERS = {"Cmd": (55, 0x100008), "Shift": (56, 0x20002), "Alt": (58, 0x80020),
              "Control": (59, 0x40001)}
_KEYS = {
    "Enter": 36, "Tab": 48, "Space": 49, "Backspace": 51, "Escape": 53, "Delete": 117,
    "Home": 115, "End": 119, "PageUp": 116, "PageDown": 121, "Left": 123, "Right": 124,
    "Down": 125, "Up": 126,
    **{f"F{n}": code for n, code in enumerate(
        (122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111), 1)},
}


def _places(character):
    """The keys giving a character in the layout in use, those that need none held first."""
    source = _carbon.TISCopyCurrentKeyboardLayoutInputSource()
    try:
        data = _carbon.TISGetInputSourceProperty(
            source, _ptr.in_dll(_carbon, "kTISPropertyUnicodeKeyLayoutData"))
        layout, kind = _cf.CFDataGetBytePtr(data), _carbon.LMGetKbdType()
        found = []
        # Nothing, Shift, Option, both. The keys up to 50 are not those of the number pad.
        for held in (0, 2, 8, 10):
            for code in range(51):
                dead, count, text = _uint(), ctypes.c_ulong(), (_char * 4)()
                _carbon.UCKeyTranslate(layout, code, 0, held, kind, 1, dead, 4, count, text)
                if "".join(map(chr, text[:count.value])) == character:
                    found.append(code)
        return found
    finally:
        _cf.CFRelease(source)


def key(name, down):
    if name in _MODIFIERS:
        # A press of its own, as a hand makes it: told only on the next key, it stays held.
        code = _MODIFIERS[name][0]
        if down:
            _held.append(name)
        elif name in _held:
            _held.remove(name)
    elif name in _KEYS:
        code = _KEYS[name]
    else:
        # The key that has it, whatever must be held to write it.
        places = _places(name.lower())
        if not places:
            raise RuntimeError(f"no key gives {name!r} in this layout")
        code = places[0]
    event = _cg.CGEventCreateKeyboardEvent(_source, code, down)
    # What the arrows and their neighbours add by themselves: Fn, and the number pad. Not let go
    # of, Fn stays held for the system, which then takes some letters for shortcuts of its own.
    _post(event, _cg.CGEventGetFlags(event) & (0xA00000 if down else 0x200000))


def write(text, pause=0.01):
    for character in text:
        units = character.encode("utf-16-le")
        letters = (_char * (len(units) // 2)).from_buffer_copy(units)
        code = 49 if character == " " else (_places(character) or [0])[0]
        for down in (True, False):
            event = _cg.CGEventCreateKeyboardEvent(_source, code, down)
            _cg.CGEventKeyboardSetUnicodeString(event, len(letters), letters)
            _post(event)
        time.sleep(pause)


def quiet():
    """Seconds since someone else used the mouse or the keyboard."""
    _stay_awake()
    if _locked():
        return 0
    since = _cg.CGEventSourceSecondsSinceLastEventType(1, 0xFFFFFFFF)
    ours = time.perf_counter() - _sent
    return math.inf if since > ours - 0.5 else since


@functools.cache
def _stay_awake():
    """The screen on until the suite ends: nothing is drawn while it is off."""
    subprocess.Popen(["caffeinate", "-u", "-t", "2"])
    subprocess.Popen(["caffeinate", "-di", "-w", str(os.getpid())])


def _locked():
    return bool((_taken(_cg.CGSessionCopyCurrentDictionary()) or {}).get("CGSSessionScreenIsLocked"))


# The windows.

# The system tells what is at a place to applications only: this one has no picture in the Dock.
_send(_bool, _send(_ptr, _objc.objc_getClass(b"NSApplication"), "sharedApplication"),
      "setActivationPolicy:", _long(2))


def family(pid):
    """A process and those it started, the plugins' among them."""
    found, new = {pid}, [pid]
    while new:
        room = (_int * 256)()
        size = _system.proc_listpids(6, new.pop(), room, ctypes.sizeof(room))
        children = {p for p in room[:size // ctypes.sizeof(_int)] if p} - found
        found |= children
        new += children
    return found


def _listed():
    """The windows on the screen, from the front to the back, as the system describes them."""
    return _taken(_cg.CGWindowListCopyWindowInfo(1 | 16, 0)) or []


def _known(window):
    """What the system tells of a window, on the screen or not; nothing once it is closed."""
    numbers = _cf.CFArrayCreate(None, (_ptr * 1)(window), 1, None)
    try:
        found = _taken(_cg.CGWindowListCreateDescriptionFromArray(numbers))
    finally:
        _cf.CFRelease(numbers)
    return found[0] if found else {}


def title(window):
    return _known(window).get("kCGWindowName") or ""


def area(window):
    """With its title bar, without its shadow."""
    box = _known(window).get("kCGWindowBounds") or dict.fromkeys(("X", "Y", "Width", "Height"), 0)
    left, top = round(box["X"]), round(box["Y"])
    return left, top, left + round(box["Width"]), top + round(box["Height"])


def pid_of(window):
    return int(_known(window).get("kCGWindowOwnerPID") or 0)


def windows(pids):
    """The windows seen on the screen, from the front to the back."""
    found = []
    for one in _listed():
        if one["kCGWindowOwnerPID"] in pids and one.get("kCGWindowAlpha", 1) > 0:
            window = int(one["kCGWindowNumber"])
            if one.get("kCGWindowName") or is_dialog(window):
                found.append(window)
    return found


def at(x, y):
    """The window under a place, as a click there would find it."""
    height = _cg.CGDisplayBounds(_cg.CGMainDisplayID()).height
    pool = _objc.objc_autoreleasePoolPush()
    try:
        return _send(_long, _objc.objc_getClass(b"NSWindow"),
                     "windowNumberAtPoint:belowWindowWithWindowNumber:",
                     _Point(x, height - y), _long(0)) or None
    finally:
        _objc.objc_autoreleasePoolPop(pool)


def _application(pid):
    return _Ref(_ax.AXUIElementCreateApplication(pid))


def _get(element, name):
    """Something a screen reader can ask of a control, None if it does not have it."""
    found = _ptr()
    if _ax.AXUIElementCopyAttributeValue(element.pointer, _name(name), found):
        return None
    return _taken(found.value)


def _set(element, name, value):
    if isinstance(value, bool):
        pointer = _ptr.in_dll(_cf, "kCFBooleanTrue" if value else "kCFBooleanFalse")
    else:
        pointer = value.pointer
    return _ax.AXUIElementSetAttributeValue(element.pointer, _name(name), pointer) == 0


def _do(element, action):
    return _ax.AXUIElementPerformAction(element.pointer, _name(action)) == 0


def _number(element):
    number = _uint()
    failed = _ax._AXUIElementGetWindow(element.pointer, number) if element else True
    return None if failed else number.value


def _element(window):
    """A window as a screen reader knows it, on the screen or not."""
    for one in _get(_application(pid_of(window)), "AXWindows") or []:
        if _number(one) == window:
            return one
    raise RuntimeError(f"{title(window)!r} is not a window that can be moved")


def front():
    """The window with the keyboard."""
    process, pid = _Process(), _int()
    _ax.GetFrontProcess(process)
    _ax.GetProcessPID(process, pid)
    return _number(_get(_application(pid.value), "AXFocusedWindow"))


def activate(window):
    if front() != window:
        element = _element(window)
        _set(element, "AXMain", True)
        _do(element, "AXRaise")
        # This window alone, as a click does: accessibility brings the others along.
        process = _Process()
        _ax.GetProcessForPID(pid_of(window), process)
        _ax.SetFrontProcessWithOptions(process, 1)
        _until(lambda: front() == window)
        time.sleep(0.12)
    return front() == window


def close(window):
    if is_dialog(window):
        closing = _part(window, "CancelButton")
    else:
        closing = _get(_element(window), "AXCloseButton")
    if closing:
        _do(closing, "AXPress")


def place(window, x, y, width=None, height=None):
    element = _element(window)
    if width:
        size = _Point(width, height)
        _set(element, "AXSize", _Ref(_ax.AXValueCreate(2, ctypes.byref(size))))
    corner = _Point(int(x), int(y))
    _set(element, "AXPosition", _Ref(_ax.AXValueCreate(1, ctypes.byref(corner))))


def minimize(window):
    _set(_element(window), "AXMinimized", True)


def restore(window):
    """As its picture in the Dock does: back, and in front."""
    _set(_element(window), "AXMinimized", False)
    activate(window)


def maximize(window):
    """To the whole room of its screen: the green button goes to full screen instead."""
    left, top, right, bottom = _room(window)
    place(window, left, top, right - left, bottom - top)
    # Its place first, or the size is cut to what the old one leaves.
    place(window, left, top, right - left, bottom - top)


def is_maximized(window):
    return all(abs(a - b) <= 2 for a, b in zip(area(window), _room(window)))


def _room(window):
    left, top, right, bottom = area(window)
    x, y = (left + right) / 2, (top + bottom) / 2
    all_ = screens()
    return next((s for s in all_ if s[0] <= x < s[2] and s[1] <= y < s[3]), all_[0])


def screens():
    """The part of each screen windows can use, the main one first."""
    height = _cg.CGDisplayBounds(_cg.CGMainDisplayID()).height
    pool = _objc.objc_autoreleasePoolPush()
    try:
        all_ = _send(_ptr, _objc.objc_getClass(b"NSScreen"), "screens")
        found = []
        for n in range(_send(_long, all_, "count")):
            screen = _send(_ptr, all_, "objectAtIndex:", _long(n))
            box = _send(_Box, screen, "visibleFrame")
            top = height - box.y - box.height
            found.append((round(box.x), round(top), round(box.x + box.width),
                          round(top + box.height)))
        return found
    finally:
        _objc.objc_autoreleasePoolPop(pool)


# The file dialog.


def is_dialog(window):
    """The system's file dialog."""
    # Asked of the application only when the title does not tell: it may be busy.
    if "AudioStrada" in title(window):
        return False
    try:
        return _get(_element(window), "AXIdentifier") in ("open-panel", "save-panel")
    except RuntimeError:
        return False


def _inside(element):
    """A control and all those in it."""
    yield element
    for one in _get(element, "AXChildren") or []:
        yield from _inside(one)


def _part(window, name):
    """A control of the file dialog by its identifier, the same in every language."""
    return next((one for one in _inside(_element(window)) if _get(one, "AXIdentifier") == name),
                None)


def dialog_texts(window):
    """What a file dialog shows, to know which folder it is on."""
    found = [_get(one, name) for one in _inside(_element(window)) for name in ("AXTitle", "AXValue")]
    return [text for text in found if text and isinstance(text, str)]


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
    writing = _get(_element(window), "AXIdentifier") == "save-panel"
    if writing:
        # The field takes no folder.
        if path.parent.name not in dialog_texts(window):
            raise RuntimeError(f"the file dialog is not on {path.parent}")
        _fill(window, "saveAsNameTextField", path.name)
    else:
        # The system's own way to a file by its whole path, in a sheet.
        _press("Cmd", "Shift", "g")
        _fill(window, "PathTextField", str(path))
        _until(lambda: not _part(window, "PathTextField"), 3)
        _until(lambda: _get(_part(window, "OKButton"), "AXEnabled"), 3)
    _press("Enter")


def _fill(window, name, text):
    """Types over what a field of the file dialog holds; Enter goes on once it is right."""
    if not _until(lambda: _part(window, name), 3):
        raise RuntimeError(f"the file dialog has no {name}")
    field = _part(window, name)
    if name == "PathTextField":
        _press("Cmd", "a")
        kept = ""
    else:
        # The panel selects the name it proposes, often without its extension, which then stays.
        _until(lambda: _get(field, "AXSelectedText"), 3)
        chosen, proposed = _get(field, "AXSelectedText") or "", _get(field, "AXValue") or ""
        kept = proposed[len(chosen):] if proposed.startswith(chosen) else ""
    typed = text[:-len(kept)] if kept and text.endswith(kept) else text
    write(typed)
    if not _until(lambda: _get(field, "AXValue") == typed + kept, 3):
        raise RuntimeError(f"the file dialog holds {_get(field, 'AXValue')!r}")
    if name == "PathTextField":
        _press("Enter")


# Figures and pictures.


def usage(pid):
    """Memory (MB) and processor time (s) of a process."""
    # An identifier of 16 bytes, then numbers: the times first, the memory the eighth.
    known, ticks = (ctypes.c_uint64 * 32)(), (_uint * 2)()
    if _system.proc_pid_rusage(pid, 2, known):
        raise RuntimeError(f"the process {pid} is gone")
    _system.mach_timebase_info(ticks)
    user, kernel, *_ = known[2:]
    return {"memory": known[9] / 2**20, "cpu": (user + kernel) * ticks[0] / ticks[1] / 1e9}


def grab(box):
    """The part `box` of the screen: its width, its height and its pixels, 3 bytes each, one for
    each point whatever the screen."""
    left, top, right, bottom = (int(v) for v in box)
    image = _cg.CGWindowListCreateImage(_Box(left, top, right - left, bottom - top), 1, 0, 16)
    if not image:
        raise RuntimeError("the system gives no picture of the screen")
    width, height = _cg.CGImageGetWidth(image), _cg.CGImageGetHeight(image)
    pixels = ctypes.create_string_buffer(width * height * 4)
    colors = _cg.CGColorSpaceCreateDeviceRGB()
    # Red, green, blue and a byte left alone.
    canvas = _cg.CGBitmapContextCreate(pixels, width, height, 8, width * 4, colors, 5)
    _cg.CGContextDrawImage(canvas, _Box(0, 0, width, height), image)
    for one in (canvas, colors, image):
        _cf.CFRelease(one)
    rgb = bytearray(width * height * 3)
    for n in range(3):
        rgb[n::3] = pixels.raw[n::4]
    return width, height, bytes(rgb)

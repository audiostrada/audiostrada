"""Windows: the mouse, the keyboard, the windows and the figures of a process.

Every system module offers the same functions; places are in the system's units (pixels here),
as AudioStrada's probe gives them.
"""

import ctypes
import ctypes.wintypes as w
import math
import struct
import time

user = ctypes.WinDLL("user32", use_last_error=True)
kernel = ctypes.WinDLL("kernel32", use_last_error=True)
gdi = ctypes.WinDLL("gdi32")
dwm = ctypes.WinDLL("dwmapi")
psapi = ctypes.WinDLL("psapi")
user.SetProcessDpiAwarenessContext(ctypes.c_void_p(-4))

# The key that starts commands, as the menus write it.
COMMAND = "Ctrl"

_P = ctypes.POINTER
_ints = [ctypes.c_int] * 4
for _lib, _name, _result, _arguments in [
    (user, "WindowFromPoint", w.HWND, [w.POINT]),
    (user, "GetForegroundWindow", w.HWND, []),
    (user, "GetAncestor", w.HWND, [w.HWND, w.UINT]),
    (user, "PostMessageW", w.BOOL, [w.HWND, w.UINT, w.WPARAM, w.LPARAM]),
    (user, "SetForegroundWindow", w.BOOL, [w.HWND]),
    (user, "SetWindowPos", w.BOOL, [w.HWND, w.HWND, *_ints, w.UINT]),
    (user, "ShowWindow", w.BOOL, [w.HWND, ctypes.c_int]),
    (user, "IsWindow", w.BOOL, [w.HWND]),
    (user, "IsWindowVisible", w.BOOL, [w.HWND]),
    (user, "GetWindowRect", w.BOOL, [w.HWND, _P(w.RECT)]),
    (user, "GetWindowTextW", ctypes.c_int, [w.HWND, w.LPWSTR, ctypes.c_int]),
    (user, "GetClassNameW", ctypes.c_int, [w.HWND, w.LPWSTR, ctypes.c_int]),
    (user, "GetWindowThreadProcessId", w.DWORD, [w.HWND, _P(w.DWORD)]),
    (user, "GetDC", w.HDC, [w.HWND]),
    (user, "ReleaseDC", ctypes.c_int, [w.HWND, w.HDC]),
    (user, "SendMessageW", ctypes.c_ssize_t, [w.HWND, w.UINT, w.WPARAM, ctypes.c_void_p]),
    (gdi, "CreateCompatibleDC", w.HDC, [w.HDC]),
    (gdi, "CreateCompatibleBitmap", w.HBITMAP, [w.HDC, ctypes.c_int, ctypes.c_int]),
    (gdi, "SelectObject", w.HGDIOBJ, [w.HDC, w.HGDIOBJ]),
    (gdi, "DeleteObject", w.BOOL, [w.HGDIOBJ]),
    (gdi, "DeleteDC", w.BOOL, [w.HDC]),
    (gdi, "BitBlt", w.BOOL, [w.HDC, *_ints, w.HDC, ctypes.c_int, ctypes.c_int, w.DWORD]),
    (gdi, "GetDIBits", ctypes.c_int,
     [w.HDC, w.HBITMAP, w.UINT, w.UINT, ctypes.c_void_p, ctypes.c_void_p, w.UINT]),
    (kernel, "CreateToolhelp32Snapshot", w.HANDLE, [w.DWORD, w.DWORD]),
    (kernel, "OpenProcess", w.HANDLE, [w.DWORD, w.BOOL, w.DWORD]),
    (kernel, "CloseHandle", w.BOOL, [w.HANDLE]),
]:
    _call = getattr(_lib, _name)
    _call.restype, _call.argtypes = _result, _arguments

_EACH = ctypes.WINFUNCTYPE(w.BOOL, w.HWND, w.LPARAM)


class _Mouse(ctypes.Structure):
    _fields_ = [("dx", w.LONG), ("dy", w.LONG), ("data", w.DWORD), ("flags", w.DWORD),
                ("time", w.DWORD), ("extra", ctypes.c_size_t)]


class _Key(ctypes.Structure):
    _fields_ = [("vk", w.WORD), ("scan", w.WORD), ("flags", w.DWORD), ("time", w.DWORD),
                ("extra", ctypes.c_size_t)]


class _Either(ctypes.Union):
    _fields_ = [("mouse", _Mouse), ("key", _Key)]


class _Input(ctypes.Structure):
    _fields_ = [("type", w.DWORD), ("u", _Either)]


_sent = 0.0


def _send(event):
    global _sent
    _sent = time.perf_counter()
    user.SendInput(1, ctypes.byref(event), ctypes.sizeof(_Input))


# The mouse.


def cursor():
    p = w.POINT()
    user.GetCursorPos(ctypes.byref(p))
    return p.x, p.y


def move(x, y):
    """Through the input queue, in order with the buttons, as a mouse's own moves."""
    left, top, width, height = (user.GetSystemMetrics(n) for n in (76, 77, 78, 79))
    event = _Input(0)
    event.u.mouse = _Mouse(
        -(-(int(x) - left) * 65536 // width),
        -(-(int(y) - top) * 65536 // height), 0, 0x1 | 0x8000 | 0x4000, 0, 0)
    _send(event)


def button(which, down):
    flags = {"left": (0x2, 0x4), "right": (0x8, 0x10), "middle": (0x20, 0x40)}[which]
    event = _Input(0)
    event.u.mouse = _Mouse(0, 0, 0, flags[0 if down else 1], 0, 0)
    _send(event)


def wheel(notches):
    event = _Input(0)
    event.u.mouse = _Mouse(0, 0, int(notches * 120) & 0xFFFFFFFF, 0x800, 0, 0)
    _send(event)


# The keyboard.

_KEYS = {
    "Ctrl": 0x11, "Shift": 0x10, "Alt": 0x12, "Enter": 0x0D, "Escape": 0x1B, "Space": 0x20,
    "Tab": 0x09, "Delete": 0x2E, "Backspace": 0x08, "Home": 0x24, "End": 0x23, "Left": 0x25,
    "Up": 0x26, "Right": 0x27, "Down": 0x28, "PageUp": 0x21, "PageDown": 0x22,
    **{f"F{n}": 0x6F + n for n in range(1, 13)},
}
_EXTENDED = {"Delete", "Home", "End", "Left", "Up", "Right", "Down", "PageUp", "PageDown"}


def key(name, down):
    if name in _KEYS:
        code = _KEYS[name]
    elif len(name) == 1 and name.isalnum():
        # Letters where the layout has them; digits by their key, Shift or not.
        code = ord(name.upper())
    else:
        code = user.VkKeyScanW(w.WCHAR(name)) & 0xFF
    event = _Input(1)
    flags = (0 if down else 2) | (1 if name in _EXTENDED else 0)
    event.u.key = _Key(code, user.MapVirtualKeyW(code, 0), flags, 0, 0)
    _send(event)


def write(text, pause=0.01):
    for character in text:
        for up in (0, 2):
            event = _Input(1)
            event.u.key = _Key(0, ord(character), 0x4 | up, 0, 0)
            _send(event)
        time.sleep(pause)


def quiet():
    """Seconds since someone else used the mouse or the keyboard."""

    class Last(ctypes.Structure):
        _fields_ = [("size", w.UINT), ("tick", w.DWORD)]

    last = Last(8, 0)
    user.GetLastInputInfo(ctypes.byref(last))
    since = ((kernel.GetTickCount() - last.tick) & 0xFFFFFFFF) / 1000
    ours = time.perf_counter() - _sent
    return math.inf if since > ours - 0.5 else since


# The windows.


def family(pid):
    """A process and those it started, the plugins' among them."""

    class Entry(ctypes.Structure):
        _fields_ = [("size", w.DWORD), ("usage", w.DWORD), ("pid", w.DWORD),
                    ("heap", ctypes.c_size_t), ("module", w.DWORD), ("threads", w.DWORD),
                    ("parent", w.DWORD), ("priority", w.LONG), ("flags", w.DWORD),
                    ("exe", w.WCHAR * 260)]

    snapshot = kernel.CreateToolhelp32Snapshot(2, 0)
    entry, all_ = Entry(), []
    entry.size = ctypes.sizeof(Entry)
    more = kernel.Process32FirstW(w.HANDLE(snapshot), ctypes.byref(entry))
    while more:
        all_.append((entry.pid, entry.parent))
        more = kernel.Process32NextW(w.HANDLE(snapshot), ctypes.byref(entry))
    kernel.CloseHandle(snapshot)
    found, grown = {pid}, True
    while grown:
        children = {p for p, parent in all_ if parent in found}
        grown = not children <= found
        found |= children
    return found


def _text(call, window):
    text = ctypes.create_unicode_buffer(300)
    call(window, text, 300)
    return text.value


def title(window):
    return _text(user.GetWindowTextW, window)


def is_dialog(window):
    """A window of the system, such as its file dialog."""
    return _text(user.GetClassNameW, window) == "#32770"


def area(window):
    r = w.RECT()
    user.GetWindowRect(window, ctypes.byref(r))
    return r.left, r.top, r.right, r.bottom


def pid_of(window):
    pid = w.DWORD()
    user.GetWindowThreadProcessId(window, ctypes.byref(pid))
    return pid.value


def _on_screen(window):
    if not user.IsWindowVisible(window) or user.IsIconic(w.HWND(window)):
        return False
    cloaked = w.DWORD()
    dwm.DwmGetWindowAttribute(w.HWND(window), 14, ctypes.byref(cloaked), 4)
    return cloaked.value == 0


def windows(pids):
    """The windows seen on the screen, from the front to the back."""
    found = []

    def each(window, _):
        if pid_of(window) in pids and _on_screen(window) and (title(window) or is_dialog(window)):
            found.append(window)
        return True

    user.EnumWindows(_EACH(each), 0)
    return found


def at(x, y):
    """The window under a place."""
    return user.GetAncestor(user.WindowFromPoint(w.POINT(int(x), int(y))), 2)


def front():
    return user.GetForegroundWindow()


def activate(window):
    end = time.perf_counter() + 2
    while front() != window and time.perf_counter() < end:
        # Windows lets a program take the front only just after a key.
        key("Alt", True)
        user.SetForegroundWindow(window)
        key("Alt", False)
        time.sleep(0.12)
        shown = time.perf_counter() + 0.4
        while front() != window and time.perf_counter() < shown:
            time.sleep(0.02)
    return front() == window


def close(window):
    user.PostMessageW(window, 0x10, 0, 0)


def place(window, x, y, width=None, height=None):
    flags = 0x14 | (0 if width else 1)
    user.SetWindowPos(window, None, int(x), int(y), int(width or 0), int(height or 0), flags)


def minimize(window):
    user.ShowWindow(window, 6)


def restore(window):
    """As its button in the taskbar does: back, and in front."""
    user.ShowWindow(window, 9)
    activate(window)


def maximize(window):
    user.ShowWindow(window, 3)


def is_maximized(window):
    return bool(user.IsZoomed(w.HWND(window)))


def screens():
    """The part of each screen windows can use, the main one first."""
    found = []

    class Info(ctypes.Structure):
        _fields_ = [("size", w.DWORD), ("all", w.RECT), ("work", w.RECT), ("flags", w.DWORD)]

    def each(screen, *_):
        info = Info(ctypes.sizeof(Info))
        user.GetMonitorInfoW(w.HMONITOR(screen), ctypes.byref(info))
        r = info.work
        found.append((info.flags & 1, (r.left, r.top, r.right, r.bottom)))
        return True

    call = ctypes.WINFUNCTYPE(w.BOOL, w.HMONITOR, w.HDC, _P(w.RECT), w.LPARAM)
    user.EnumDisplayMonitors(None, None, call(each), 0)
    return [box for _, box in sorted(found, key=lambda s: -s[0])]


def dialog_texts(window):
    """What a file dialog shows, to know which folder it is on."""
    texts = []

    def each(child, _):
        texts.append(title(child))
        return True

    user.EnumChildWindows(window, _EACH(each), 0)
    return texts


def _focused(window):
    """The control of a window that has the keyboard."""

    class Focus(ctypes.Structure):
        _fields_ = [("size", w.DWORD), ("flags", w.DWORD), ("active", w.HWND), ("focus", w.HWND),
                    ("others", w.HWND * 4), ("caret", w.RECT)]

    focus = Focus(ctypes.sizeof(Focus))
    user.GetGUIThreadInfo(user.GetWindowThreadProcessId(w.HWND(window), None), ctypes.byref(focus))
    return focus.focus


def answer_dialog(window, name):
    """Writes a file's name in a file dialog and accepts it."""
    if not activate(window):
        raise RuntimeError("the file dialog did not come to the front")
    key("Alt", True)
    key("n", True)
    key("n", False)
    key("Alt", False)
    time.sleep(0.2)
    field = w.HWND(_focused(window))
    text = ctypes.create_unicode_buffer(1024)
    for pause in (0.01, 0.03, 0.06, 0.1):
        # Typed over what is there. The system's suggestions sometimes take a letter: slower then.
        for k, down in (("Ctrl", True), ("a", True), ("a", False), ("Ctrl", False)):
            key(k, down)
        write(name, pause)
        time.sleep(0.2)
        user.SendMessageW(field, 0x000D, w.WPARAM(1024), text)
        if text.value == name:
            break
    else:
        raise RuntimeError(f"the file dialog holds {text.value!r}")
    key("Enter", True)
    key("Enter", False)


# Figures and pictures.


def usage(pid):
    """Memory (MB) and processor time (s) of a process."""

    class Memory(ctypes.Structure):
        _fields_ = [("size", w.DWORD), ("faults", w.DWORD),
                    *[(f"m{n}", ctypes.c_size_t) for n in range(8)], ("private", ctypes.c_size_t)]

    process = kernel.OpenProcess(0x1000 | 0x400 | 0x10, False, pid)
    memory = Memory()
    memory.size = ctypes.sizeof(memory)
    psapi.GetProcessMemoryInfo(w.HANDLE(process), ctypes.byref(memory), memory.size)
    times = [w.FILETIME() for _ in range(4)]
    kernel.GetProcessTimes(w.HANDLE(process), *[ctypes.byref(t) for t in times])
    kernel.CloseHandle(process)
    cpu = sum((t.dwHighDateTime << 32 | t.dwLowDateTime) for t in times[2:]) / 1e7
    return {"memory": memory.private / 2**20, "cpu": cpu}


def grab(box):
    """The part `box` of the screen: its width, its height and its pixels, 3 bytes each."""
    left, top, right, bottom = (int(v) for v in box)
    width, height = right - left, bottom - top
    screen = user.GetDC(None)
    copy = gdi.CreateCompatibleDC(screen)
    bitmap = gdi.CreateCompatibleBitmap(screen, width, height)
    before = gdi.SelectObject(copy, bitmap)
    gdi.BitBlt(copy, 0, 0, width, height, screen, left, top, 0x00CC0020 | 0x40000000)
    gdi.SelectObject(copy, before)
    header = struct.pack("<IiiHHIIiiII", 40, width, -height, 1, 32, 0, 0, 0, 0, 0, 0)
    pixels = ctypes.create_string_buffer(width * height * 4)
    gdi.GetDIBits(copy, bitmap, 0, height, pixels, ctypes.create_string_buffer(header, 44), 0)
    gdi.DeleteObject(bitmap)
    gdi.DeleteDC(copy)
    user.ReleaseDC(None, screen)
    rgb = bytearray(width * height * 3)
    for n in range(3):
        rgb[n::3] = pixels.raw[2 - n::4]
    return width, height, bytes(rgb)

#!/usr/bin/env python3
"""A second screen for macOS, as long as this program runs: CGVirtualDisplay, private to the
system, for test machines alone. The first one becomes as large by itself."""

import ctypes
import sys
import time

from driver import macos

WIDTH, HEIGHT = 1920, 1080

_P, _uint, _double = ctypes.c_void_p, ctypes.c_uint, ctypes.c_double


class _Size(ctypes.Structure):
    _fields_ = [("width", _double), ("height", _double)]


def _class(name):
    return macos._objc.objc_getClass(name)


def _made(name, init="init", *arguments):
    return macos._send(_P, macos._send(_P, _class(name), "alloc"), init, *arguments)


def _set(thing, **values):
    for name, value in values.items():
        macos._send(None, thing, f"set{name}:", value)


def second_screen():
    system = ctypes.CDLL("/usr/lib/libSystem.B.dylib")
    system.dispatch_get_global_queue.restype = _P
    system.dispatch_get_global_queue.argtypes = [ctypes.c_long, ctypes.c_ulong]
    kind = _made(b"CGVirtualDisplayDescriptor")
    _set(kind, Queue=_P(system.dispatch_get_global_queue(0, 0)), Name=_P(macos._name("Second")),
         MaxPixelsWide=_uint(WIDTH), MaxPixelsHigh=_uint(HEIGHT),
         SizeInMillimeters=_Size(WIDTH * 0.277, HEIGHT * 0.277),
         ProductID=_uint(1), VendorID=_uint(1), SerialNum=_uint(1))
    screen = _made(b"CGVirtualDisplay", "initWithDescriptor:", _P(kind))
    mode = _made(b"CGVirtualDisplayMode", "initWithWidth:height:refreshRate:",
                 ctypes.c_ulong(WIDTH), ctypes.c_ulong(HEIGHT), _double(60))
    settings = _made(b"CGVirtualDisplaySettings")
    _set(settings, HiDPI=_uint(0),
         Modes=_P(macos._send(_P, _class(b"NSArray"), "arrayWithObject:", _P(mode))))
    if not screen or not macos._send(ctypes.c_bool, screen, "applySettings:", _P(settings)):
        sys.exit("macOS makes no second screen")


if __name__ == "__main__":
    second_screen()
    time.sleep(4)
    print("screens:", *macos.screens(), flush=True)
    while True:
        time.sleep(60)

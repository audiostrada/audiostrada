"""The export window (manual, chapter 12)."""

from driver.app import check, system
from driver.sounds import Sound

from . import scenario
from .common import with_tone


@scenario("a mix is exported from its window to the file chosen")
def mix(start):
    app = with_tone(start)
    app.key("Ctrl+Shift+E")
    app.wait(lambda: app.look().window("Export"), 4, "the export window")
    app.still()
    app.click("CD", window="Export")
    # The window gets shorter, and its buttons move.
    app.still()
    app.click("Export…", window="Export")
    app.answer_dialog("mix.wav")
    file = app.files / "mix.wav"
    app.wait(file.exists, 20, "the file")
    app.steady(lambda: file.stat().st_size)
    heard = Sound(file)
    check(heard.rate == 44_100, f"a CD plays at 44100 Hz, not {heard.rate}")
    check(abs(heard.seconds - 6.0) < 0.2, f"four seconds and the tail, not {heard.seconds:.2f}")
    pitch = heard.frequency(1, 3)
    check(abs(pitch - 220) < 1, f"the tone is at 220 Hz, not {pitch:.1f}")

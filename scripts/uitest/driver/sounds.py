"""Sounds made for the scenarios, and the measures of those they render."""

import array
import math
import struct
import wave

RATE = 48_000


def tone(path, seconds=4.0, frequency=220.0, level=0.5, channels=1, rate=RATE):
    """A steady sine: whatever cuts it, moves it or changes its level is heard at once."""
    step = 2 * math.pi * frequency / rate
    _write(path, (level * math.sin(step * n) for n in range(int(seconds * rate))), channels, rate)


def hits(path, times, seconds=4.0, frequency=180.0, level=0.8, length=0.12, rate=RATE):
    """Short decaying hits at `times`, silence between them, as drums."""
    samples = array.array("d", bytes(8 * int(seconds * rate)))
    for at in times:
        first = int(at * rate)
        for n in range(min(int(length * rate), len(samples) - first)):
            decay = math.exp(-n / (length * rate / 5))
            samples[first + n] = level * decay * math.cos(2 * math.pi * frequency * n / rate)
    _write(path, samples, 1, rate)


def _write(path, samples, channels, rate):
    data = array.array("h", (round(max(-1.0, min(1.0, s)) * 32767) for s in samples))
    if channels == 2:
        both = array.array("h", bytes(4 * len(data)))
        both[0::2], both[1::2] = data, data
        data = both
    with wave.open(str(path), "wb") as out:
        out.setnchannels(channels)
        out.setsampwidth(2)
        out.setframerate(rate)
        out.writeframes(data.tobytes())


class Sound:
    """A rendered WAV file, 16 bits."""

    def __init__(self, path):
        with wave.open(str(path), "rb") as f:
            self.rate, self.channels = f.getframerate(), f.getnchannels()
            if f.getsampwidth() != 2:
                raise ValueError("a 16-bit file is needed")
            data = array.array("h", f.readframes(f.getnframes()))
        self.sides = [data[side::self.channels] for side in range(self.channels)]

    @property
    def seconds(self):
        return len(self.sides[0]) / self.rate

    def _part(self, start, end, side):
        return self.sides[side][int(start * self.rate):int(end * self.rate)]

    def level(self, start, end, side=0):
        """The level in dB, a full sine being -3 dB; -120 for silence."""
        part = self._part(start, end, side)
        power = sum(s * s for s in part) / max(1, len(part)) / 32768**2
        return max(-120.0, 10 * math.log10(power)) if power else -120.0

    def frequency(self, start, end, side=0):
        """The frequency of a steady tone, from its zero crossings."""
        part = self._part(start, end, side)
        ups = [n for n in range(1, len(part)) if part[n - 1] < 0 <= part[n]]
        return (len(ups) - 1) * self.rate / (ups[-1] - ups[0]) if len(ups) > 2 else 0.0

    def starts(self, threshold=-40.0, step=0.005):
        """When the sound starts after a silence."""
        found, loud = [], False
        for n in range(int(self.seconds / step)):
            now = self.level(n * step, (n + 1) * step) > threshold
            if now and not loud:
                found.append(round(n * step, 3))
            loud = now
        return found


def midi(path, notes, bpm=120, beats=480):
    """A MIDI file of one track: notes as (beat, length, key, velocity)."""
    events = []
    for beat, length, key, velocity in notes:
        events.append((round(beat * beats), 1, bytes((0x90, key, velocity))))
        events.append((round((beat + length) * beats), 0, bytes((0x80, key, 0))))
    track, now = b"\0\xff\x51\x03" + round(60e6 / bpm).to_bytes(3, "big"), 0
    for at, _, message in sorted(events):
        track += _length(at - now) + message
        now = at
    track += b"\0\xff\x2f\0"
    with open(path, "wb") as out:
        out.write(b"MThd" + struct.pack(">IHHH", 6, 0, 1, beats))
        out.write(b"MTrk" + struct.pack(">I", len(track)) + track)


def _length(ticks):
    out = [ticks & 0x7F]
    while ticks > 0x7F:
        ticks >>= 7
        out.append(ticks & 0x7F | 0x80)
    return bytes(reversed(out))

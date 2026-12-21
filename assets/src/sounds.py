"""Builds the placeholder sounds in assets/sounds/*.wav.

Plain Python with numpy (no Blender): `python3 assets/src/sounds.py`, or
`assets/build.sh sounds`. Every sound is synthesized from sines and seeded
noise, so the same script always writes the same files.

Mono, 16-bit, 44.1 kHz. Keep them short and quiet at the edges (the
envelopes below start and end at zero) so they can overlap freely.
"""

import os
import wave

import numpy as np

RATE = 44100
OUT = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "sounds")


def t(seconds):
    return np.arange(int(RATE * seconds)) / RATE


def sweep(seconds, f0, f1):
    """A sine gliding from f0 to f1 Hz."""
    x = t(seconds)
    freq = f0 + (f1 - f0) * x / seconds
    return np.sin(2 * np.pi * np.cumsum(freq) / RATE)


def tone(seconds, freq, harmonics=(1.0,)):
    x = t(seconds)
    return sum(a * np.sin(2 * np.pi * freq * (i + 1) * x) for i, a in enumerate(harmonics))


def noise(seconds, seed, smooth=1):
    """White noise, low-passed by a moving average of `smooth` samples."""
    n = np.random.default_rng(seed).uniform(-1, 1, int(RATE * seconds))
    if smooth > 1:
        n = np.convolve(n, np.ones(smooth) / smooth, mode="same")
        n /= np.abs(n).max()
    return n


def envelope(n, attack, decay):
    """Rises over `attack` seconds, then dies away with time constant `decay`."""
    x = np.arange(n) / RATE
    env = np.minimum(x / attack, 1.0) * np.exp(-x / decay)
    # Fade the last 5 ms to exactly zero.
    tail = min(n, int(RATE * 0.005))
    env[-tail:] *= np.linspace(1, 0, tail)
    return env


def shaped(signal, attack, decay):
    return signal * envelope(len(signal), attack, decay)


def notes(freqs, each, decay, harmonics=(1.0, 0.3, 0.1)):
    """Notes one after another, each ringing over the ones that follow."""
    total = np.zeros(int(RATE * (each * len(freqs) + 4 * decay)))
    for i, f in enumerate(freqs):
        note = shaped(tone(4 * decay, f, harmonics), 0.005, decay)
        start = int(RATE * each * i)
        total[start : start + len(note)] += note
    return total


def write(name, signal, peak):
    signal = signal / np.abs(signal).max() * peak
    data = (signal * 32767).astype("<i2")
    path = os.path.join(OUT, name + ".wav")
    with wave.open(path, "wb") as w:
        w.setnchannels(1)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes(data.tobytes())
    print(f"wrote {os.path.normpath(path)} ({len(data) / RATE:.2f} s)")


def main():
    os.makedirs(OUT, exist_ok=True)
    # A bowstring: a quick falling twang over a breath of air.
    write(
        "shot",
        shaped(sweep(0.12, 620, 240), 0.002, 0.03) + 0.5 * shaped(noise(0.12, 1, 6), 0.004, 0.02),
        0.5,
    )
    # An arrow landing: a dull knock.
    write(
        "hit",
        shaped(sweep(0.10, 190, 90), 0.001, 0.025) + 0.35 * shaped(noise(0.10, 2, 12), 0.001, 0.008),
        0.6,
    )
    # A unit going down: lower and longer.
    write(
        "death",
        shaped(sweep(0.32, 150, 48), 0.003, 0.09) + 0.3 * shaped(noise(0.32, 3, 30), 0.003, 0.05),
        0.7,
    )
    # An order taken: a soft blip.
    write("ack", shaped(tone(0.07, 700, (1.0, 0.2)), 0.004, 0.02), 0.3)
    # The countdown, and the start.
    write("tick", shaped(tone(0.12, 880, (1.0, 0.25)), 0.003, 0.03), 0.45)
    write("start", shaped(tone(0.45, 1320, (1.0, 0.3, 0.1)), 0.004, 0.12), 0.5)
    # Results: up for a win, down for a loss, level for a draw.
    c5, e5, g5, c6 = 523.25, 659.25, 783.99, 1046.5
    write("win", notes([c5, e5, g5, c6], 0.11, 0.16), 0.5)
    write("lose", notes([392.0, 311.13, 261.63], 0.16, 0.2), 0.5)
    write("draw", notes([440.0, 440.0], 0.18, 0.16), 0.45)


if __name__ == "__main__":
    main()

"""Makes the small audio test files in src/fixture-gen/tests/data/audio (development only; the program does not use PyAV).

Needs: pip install numpy av   (PyAV bundles FFmpeg's encoders)
Run:   python tools/make-audio-fixtures.py [output-dir]

Two synthetic "songs" (melody with overtones and a bass line, 20 s) and a third unrelated one; the first song is written in several
formats, bitrates and sample rates so that the tests can check that the same recording is recognised through real codecs.
"""
import os, sys
import numpy as np
import av

out = sys.argv[1] if len(sys.argv) > 1 else os.path.join(os.path.dirname(__file__), '..', 'src', 'fixture-gen', 'tests', 'data', 'audio')
os.makedirs(out, exist_ok=True)
RATE = 44100
SECONDS = 20


def song(seed, seconds=SECONDS, rate=RATE):
    rng = np.random.default_rng(seed)
    n = int(seconds * rate)
    mono = np.zeros(n)
    scale = [0, 2, 4, 5, 7, 9, 11, 12, 14, 16]
    t = 0
    while t < n:
        length = int((0.18 + rng.integers(0, 30) / 100.0) * rate)
        note = 57 + scale[rng.integers(0, 10)] + (12 if rng.integers(0, 5) == 0 else 0)
        f = 440.0 * 2 ** ((note - 69) / 12)
        m = min(length, n - t)
        tt = np.arange(m) / rate
        env = np.exp(-3 * tt) * (1 - np.exp(-60 * tt))
        v = sum(a * np.sin(2 * np.pi * f * k * tt) for k, a in ((1, 1.0), (2, 0.5), (3, 0.3), (4, 0.15)))
        mono[t:t + m] += v * env * 0.5 + 0.25 * np.sin(2 * np.pi * (f / 4) * tt)
        t += length
    mono = mono * 0.35 + (rng.random(n) - 0.5) * 0.01
    left = mono
    right = mono * (0.9 + 0.1 * np.sin(np.arange(n) / n))
    return np.clip(np.stack([left, right], axis=1) * 32767, -32768, 32767).astype(np.int16)


def encode(path, codec, samples, rate, layout='stereo', bit_rate=None, gain=1.0):
    """samples: (n, 2) int16 at 44.1 kHz; resampled/mixed to `rate` / `layout` by FFmpeg."""
    data = np.clip(samples.astype(np.float64) * gain, -32768, 32767).astype(np.int16)
    c = av.open(path, 'w')
    s = c.add_stream(codec, rate=rate)
    s.layout = layout
    if bit_rate:
        s.bit_rate = bit_rate
    rs = av.AudioResampler(format=s.format.name, layout=layout, rate=rate)
    frame = av.AudioFrame.from_ndarray(data.reshape(1, -1), format='s16', layout='stereo')
    frame.sample_rate = RATE
    for f in rs.resample(frame):
        for p in s.encode(f):
            c.mux(p)
    for f in rs.resample(None):
        for p in s.encode(f):
            c.mux(p)
    for p in s.encode(None):
        c.mux(p)
    c.close()


A, B, C = song(11), song(22), song(33)
encode(os.path.join(out, 'songA_22k_mono.flac'), 'flac', A, 22050, layout='mono')
encode(os.path.join(out, 'songA_128.mp3'), 'libmp3lame', A, 44100, bit_rate=128000)
encode(os.path.join(out, 'songA_64_22k_mono.mp3'), 'libmp3lame', A, 22050, layout='mono', bit_rate=64000)
encode(os.path.join(out, 'songA_128.m4a'), 'aac', A, 44100, bit_rate=128000)
encode(os.path.join(out, 'songA_48k_loud.m4a'), 'aac', A, 48000, bit_rate=96000, gain=1.6)
encode(os.path.join(out, 'songA.opus'), 'libopus', A, 48000, bit_rate=96000)
encode(os.path.join(out, 'songB_128.mp3'), 'libmp3lame', B, 44100, bit_rate=128000)
encode(os.path.join(out, 'songC_96.m4a'), 'aac', C, 44100, bit_rate=96000)
for f in sorted(os.listdir(out)):
    print(f'{f:28s} {os.path.getsize(os.path.join(out, f)) / 1024:7.1f} KB')

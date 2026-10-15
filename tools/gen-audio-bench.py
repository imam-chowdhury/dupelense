"""Makes a music library for the audio benchmark (development only). Needs: pip install numpy av

Run:   python tools/gen-audio-bench.py <output-dir> [families] [singles] [seconds]

`families` songs, each written three times (MP3 128 kbit/s 44.1 kHz, MP3 64 kbit/s 22.05 kHz mono, AAC in M4A 96 kbit/s 48 kHz,
a little louder), plus `singles` unrelated songs. Defaults: 100 families, 100 singles, 120 s each = 400 files.
"""
import os, sys
import numpy as np
import av

here = os.path.dirname(os.path.abspath(__file__))
_src = open(os.path.join(here, 'make-audio-fixtures.py'), encoding='utf-8').read()
# reuse song() and encode() from the fixture script (everything between the first "def song" and the line that makes the test files)
_src = 'RATE = 44100; SECONDS = 20\n' + _src[_src.index('def song'):_src.index('A, B, C = song(11)')]
exec(compile(_src, 'fixtures', 'exec'), globals())
out = sys.argv[1]
fam = int(sys.argv[2]) if len(sys.argv) > 2 else 100
sing = int(sys.argv[3]) if len(sys.argv) > 3 else 100
secs = float(sys.argv[4]) if len(sys.argv) > 4 else 120
os.makedirs(out, exist_ok=True)


def family(i):
    s = song(1000 + i, secs)
    d = os.path.join(out, f'family{i // 20:02d}')
    os.makedirs(d, exist_ok=True)
    encode(os.path.join(d, f'f{i:04d}_128.mp3'), 'libmp3lame', s, 44100, bit_rate=128000)
    encode(os.path.join(d, f'f{i:04d}_64_mono.mp3'), 'libmp3lame', s, 22050, layout='mono', bit_rate=64000)
    encode(os.path.join(d, f'f{i:04d}_96.m4a'), 'aac', s, 48000, bit_rate=96000, gain=1.3)


def single(i):
    s = song(50000 + i, secs)
    d = os.path.join(out, f'single{i // 50:02d}')
    os.makedirs(d, exist_ok=True)
    encode(os.path.join(d, f's{i:04d}.mp3'), 'libmp3lame', s, 44100, bit_rate=128000)


def work(job):
    (family if job[0] == 'f' else single)(job[1])


if __name__ == '__main__':
    from multiprocessing import Pool
    jobs = [('f', i) for i in range(fam)] + [('s', i) for i in range(sing)]
    with Pool(8) as p:
        p.map(work, jobs, chunksize=1)
    print('done', fam * 3 + sing, 'files')

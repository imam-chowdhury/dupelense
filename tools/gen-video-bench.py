"""Makes a video library for the video benchmark (development only). Needs FFmpeg on the PATH.

Run:   python tools/gen-video-bench.py <output-dir> [families] [singles] [seconds]

`families` videos (a 1280x720 moving-gradient clip with a moving box), each written three times (720p H.264 crf 22, 480p H.264 crf 30,
360p MPEG-4 in AVI), plus `singles` unrelated 720p clips. Defaults: 60 families, 40 singles, 30 s each = 220 files.
"""
import os, subprocess, sys, tempfile
from concurrent.futures import ThreadPoolExecutor

out = sys.argv[1]
fam = int(sys.argv[2]) if len(sys.argv) > 2 else 60
sing = int(sys.argv[3]) if len(sys.argv) > 3 else 40
secs = int(sys.argv[4]) if len(sys.argv) > 4 else 30
os.makedirs(out, exist_ok=True)
tmp = tempfile.mkdtemp(prefix='vidbench-')


def src(seed):
    return (f"gradients=s=1280x720:d={secs}:r=25:seed={seed}:speed=0.04:nb_colors=5,"
            f"drawbox=x='mod(t*{30 + seed % 40},1200)':y='{60 + seed * 13 % 400}+40*sin(t+{seed})':w=120:h=120:color=white@0.9:t=fill")


def ff(*a):
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-y', '-threads', '2', *a], check=True)


def family(i):
    d = os.path.join(out, f'family{i // 20:02d}')
    os.makedirs(d, exist_ok=True)
    master = os.path.join(tmp, f'm{i}.mkv')
    ff('-f', 'lavfi', '-i', src(1000 + i), '-c:v', 'libx264', '-crf', '8', '-preset', 'ultrafast', '-pix_fmt', 'yuv420p', master)
    ff('-i', master, '-c:v', 'libx264', '-crf', '22', '-preset', 'veryfast', os.path.join(d, f'f{i:04d}_720p.mp4'))
    ff('-i', master, '-vf', 'scale=-2:480', '-c:v', 'libx264', '-crf', '30', '-preset', 'veryfast', os.path.join(d, f'f{i:04d}_480p.mp4'))
    ff('-i', master, '-vf', 'scale=-2:360', '-c:v', 'mpeg4', '-q:v', '6', os.path.join(d, f'f{i:04d}_360p.avi'))
    os.remove(master)


def single(i):
    d = os.path.join(out, f'single{i // 50:02d}')
    os.makedirs(d, exist_ok=True)
    ff('-f', 'lavfi', '-i', src(50000 + i), '-c:v', 'libx264', '-crf', '22', '-preset', 'veryfast', '-pix_fmt', 'yuv420p', os.path.join(d, f's{i:04d}.mp4'))


jobs = [(family, i) for i in range(fam)] + [(single, i) for i in range(sing)]
with ThreadPoolExecutor(6) as ex:
    list(ex.map(lambda j: j[0](j[1]), jobs))
print('done', fam * 3 + sing, 'files')

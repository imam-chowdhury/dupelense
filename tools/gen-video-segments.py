"""Hard real-footage test set for video matching (development only). Needs FFmpeg on the PATH.

Run:   python tools/gen-video-segments.py <output-dir> <video> [<video> ...]

Every input video is cut into 10-second segments. Segments of the same video share the scene, the camera and the colours, so they
are the hardest "different videos" there are. Each segment is written as an original (H.264 crf 18) and three copies: 360p H.264
crf 35, HEVC crf 32 and 480p VP9 crf 40. Files are named seg<NNN>_<form>.<ext>; the same NNN = the same video.
"""
import os, subprocess, sys
from concurrent.futures import ThreadPoolExecutor

out = sys.argv[1]
inputs = sys.argv[2:]
os.makedirs(out, exist_ok=True)


def duration(path):
    r = subprocess.run(['ffprobe', '-v', 'error', '-show_entries', 'format=duration', '-of', 'csv=p=0', path], capture_output=True, text=True)
    return float(r.stdout.strip() or 0)


def ff(*a):
    subprocess.run(['ffmpeg', '-hide_banner', '-loglevel', 'error', '-y', '-threads', '2', *a], check=True)


jobs = []
n = 0
for src in inputs:
    d = duration(src)
    start = 0.0
    while start + 10.0 <= d + 0.01:
        jobs.append((n, src, start))
        n += 1
        start += 10.0


def make(job):
    i, src, start = job
    base = os.path.join(out, f'seg{i:03d}')
    orig = base + '_orig.mp4'
    ff('-ss', f'{start}', '-t', '10', '-i', src, '-an', '-c:v', 'libx264', '-crf', '18', '-preset', 'veryfast', '-pix_fmt', 'yuv420p', orig)
    ff('-i', orig, '-vf', 'scale=-2:360', '-c:v', 'libx264', '-crf', '35', '-preset', 'veryfast', base + '_360p.mp4')
    ff('-i', orig, '-c:v', 'libx265', '-crf', '32', '-preset', 'ultrafast', '-x265-params', 'log-level=error', base + '_hevc.mkv')
    ff('-i', orig, '-vf', 'scale=-2:480', '-c:v', 'libvpx-vp9', '-crf', '40', '-b:v', '0', '-deadline', 'realtime', '-cpu-used', '8', base + '_vp9.webm')


with ThreadPoolExecutor(4) as ex:
    list(ex.map(make, jobs))
print('done', len(jobs), 'segments,', len(jobs) * 4, 'files')

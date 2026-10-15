"""Generate a mixed benchmark tree: many small files, some medium, a few big 'videos'; ~15% are copies of others
placed in different folders. Content comes from a random pool (slices at different offsets) so it is incompressible.
Usage: gen-bench.py <root> <small> <medium> <big>"""
import os, random, sys, time, json
root = sys.argv[1]; n_small, n_med, n_big = int(sys.argv[2]), int(sys.argv[3]), int(sys.argv[4])
random.seed(2026)
pool = os.urandom(64 * 1024 * 1024)
exts_small = ['txt', 'pdf', 'jpg', 'mp3', 'docx', 'zip', 'csv', 'png', 'md', '']
exts_med = ['pdf', 'mp3', 'jpg', 'zip', 'flac', 'pptx']
exts_big = ['mp4', 'mkv', 'mov', 'avi', 'iso']
dirs = [os.path.join(root, f'd{a:02d}', f's{b:02d}') for a in range(40) for b in range(25)]
for d in dirs: os.makedirs(d, exist_ok=True)
t0 = time.time()
made = []  # (path, offset, size) of originals, to copy later
total = 0
def make(kind, n, lo, hi, exts):
    global total
    for i in range(n):
        size = random.randint(lo, hi)
        off = random.randint(0, len(pool) - size - 1) if size < len(pool) - 2 else 0
        ext = random.choice(exts)
        p = os.path.join(random.choice(dirs), f'{kind}{i:06d}' + (('.' + ext) if ext else ''))
        data = pool[off:off + size]
        # make content unique per file even when the pool slice overlaps: stamp the first 16 bytes
        data = i.to_bytes(8, 'little') + hash(p).to_bytes(8, 'little', signed=True) + data[16:]
        with open(p, 'wb') as f: f.write(data)
        made.append((p, data if size < 100_000 else None))
        total += size
make('s', n_small, 2_000, 40_000, exts_small)
make('m', n_med, 200_000, 2_800_000, exts_med)
make('v', n_big, 20_000_000, 60_000_000, exts_big)
orig = len(made)
# copies (about 15%), into other folders, sometimes renamed
ncopy = int(orig * 0.15)
copied = 0
for src, data in random.sample(made, ncopy):
    if data is None:
        with open(src, 'rb') as f: data = f.read()
    base = os.path.basename(src)
    name, dot, ext = base.rpartition('.')
    newname = (f'{name} - copy.{ext}' if dot else base + ' (1)') if random.random() < 0.5 else base
    p = os.path.join(random.choice(dirs), newname)
    if os.path.exists(p): continue
    with open(p, 'wb') as f: f.write(data)
    total += len(data); copied += 1
print(json.dumps({'originals': orig, 'copies': copied, 'files': orig + copied, 'gb': round(total / 1e9, 2), 'seconds': round(time.time() - t0, 1)}))

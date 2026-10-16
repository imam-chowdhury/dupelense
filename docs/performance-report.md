# Performance report

All numbers are from release builds of the shipped binary (`dist\DupeLens\dupelens.exe`, static CRT), measured by the
scripts in `tools\` with raw output in `bench\final\`. "Median (min-max, n)" is reported where repeated.

## Test conditions

* **Hardware/OS**: Intel Core i7-12700K (12 cores / 20 threads), 55.8 GiB RAM, Windows 11 Enterprise 10.0.26200, 100 % display scaling.
* **Storage**: C: Samsung SSD 980 500 GB (NVMe) - SSD tests; D: Toshiba DT01ACA100 1 TB (HDD) - HDD tests.
* **Background load**: ordinary desktop apps were running (browsers, Teams, ...): about 16-20 % CPU before every run. No exclusive machine.
* **Dataset** (`fixture-gen bench ..\bench\data\ssd-10k 10000 20 10 42`, deterministic): 10,000 JPEG files, 563,151,107 bytes,
  800x600 (q85; variants q55-74): 7,000 unique + 2,000 byte-identical copies (20 %) + 1,000 re-encoded
  variants (10 %); independent SHA-256 check (Python `hashlib`) = 1,260 exact groups / 3,277 files, equal to the engine's result. Same bytes copied to the HDD.
* **File cache**: the dataset was written earlier, so the OS file cache is **warm**. A cold-disk scan could not be forced
  without elevation, so *cold-cache scan speed is not reported*. (One HDD run that happened to be cold-ish took 4.3 s
  with the earlier build; it is an uncontrolled sample.)
* "Cold launch" below = first launch of a newly written executable (no warm file cache for that file); a true cold boot was not tested.
* There is **no comparison with PictureEcho's speed**: the original was not run in isolation, so no superiority claim is made.

## Target table

| Metric | Target | Measured result | Test conditions | Pass / gap | Next action |
|---|---|---|---|---|---|
| Cold launch to usable window | <= 2 s | **1.45 s** (single sample: first launch of the new exe) | Process.Start -> first visible titled window | Pass (n=1, weak evidence) | Measure after a reboot |
| Warm launch to usable window | <= 2 s | **141 ms** median (125-170, n=6); window shown in-process after ~30 ms | same | Pass | - |
| Previous session restored | - | results back ~125-140 ms after start (1,260 + 769 groups) | trace `restored_results` | informational | - |
| Idle private bytes (after settling) | <= 100 MiB | **8.5 MiB** (empty); **11.4 MiB** with 2,029 groups restored; working set 27.5 / 30.5 MiB | 10 s settle, 1 process | Pass | - |
| Peak private bytes during a 10k-file scan | (bounded) | **25.9 MiB** exact (WS 44.8); **34.5 MiB** with similarity (WS 53) | app with window, 50 ms sampling | Pass | - |
| Result list with 100,000 groups (400,000 rows) | (bounded) | **83 MiB** private, 100 MiB WS (peak) | synthetic list, lazily generated rows | Pass for private bytes; WS borderline | cache fewer bytes per file (~245 B/file today) |
| Idle CPU | near zero | **0.00 %** (0 - 0.05 % over 5 s, 12 samples) | event-driven; no repaint/poll timers | Pass | - |
| Ordinary UI interaction latency p95 | <= 100 ms | handler time p95: 1.0 ms (apply rule), 1.6 ms (review plan) at 1,000 groups; 5.8 / 10.4 ms at 10,000 groups | UI Automation drives the real app, in-app timers | Pass for ordinary sizes | - |
| Same at the extreme | <= 100 ms | 100,000 groups (300,000 files): apply rule p95 **107 ms**, review plan p95 **128 ms** | same | **Gap** (extreme size only) | build the plan off the UI thread |
| UI event-loop latency during a scan | p95 <= 100 ms | 10 ms timer: p95 10.6-11.0 ms, max <= 11.8 ms over every app-level scan | in-app timer | Pass | - |
| UI event-loop latency while scrolling 400,000 rows | p95 <= 100 ms | p95 11.1 ms, p99 11.9 ms, max 14.4 ms | programmatic scroll 3,600 px/s, 8 s | Pass (loop stalls; not a pixel-latency capture) | - |
| Cancel acknowledged by UI | <= 200 ms | **0.04-0.06 ms** (n=7) | cancel requested 1.5 s into a similarity scan | Pass | - |
| Background work stops | <= 2 s | **22-28 ms** after the click (n=7) | same | Pass | report any non-interruptible OS call if seen (none observed) |
| Portable package | <= 50 MiB | **9.8 MiB** zip; 19.1 MiB unpacked (exe 16.7 MiB) | excl. nothing (demo files 2.4 MiB included) | Pass | - |
| External runtime | none desired | none: 21 imported DLLs, all Windows system DLLs, static CRT (`bench\final\09-dependencies.txt`) | dumpbin | Pass | - |

## Scan benchmarks (10,000 files, 563 MB; warm cache; median (min-max), n=5)

| Case | First scan | Cached rescan (nothing changed) |
|---|---|---|
| Engine, SSD, exact only (4 reader threads) | **0.882 s** (0.860-0.907) | **0.282 s** (0.275-0.298) |
| Engine, SSD, exact + similar (rotation invariant) | **4.93 s** (4.88-4.96) | **0.521 s** (0.514-0.523) |
| Engine, HDD, exact only, auto = 1 reader thread | 1.58 s (1.52-1.64) | 0.540 s (0.497-0.557) |
| Engine, HDD, exact only, forced 4 threads | 0.606 s (0.595-0.634) | 0.239 s (0.235-0.251) |
| App (with UI window), SSD, exact | 0.908 s (0.897-0.910) | - |
| App, SSD, exact + similar | 5.05 s (4.93-5.30, n=4; a 5th run reused a leftover index = 0.53 s and is excluded) | - |
| App, HDD, exact | 1.61 s (1.57-1.73) | - |

Notes:
* The "cached rescan" still byte-compares every exact group (so it reports *verified* groups). Skipping that step would
  be faster but would label groups as `HashOnly`.
* Exact detection phases (first scan): enumerate 0.11 s, reconcile 0.08 s, identify 0.11 s, partial hash 0.39 s, full hash 0.08 s,
  verify 0.10 s. Similarity adds ~4 s: image decode+signature is CPU-bound (10 worker threads), matching 18 ms.
* Scan **speed is not promised** per file; it depends on file sizes, storage, codecs and mode.
* With the HDD warm cache, 4 threads were 2.6x faster than the 1-thread auto policy. Cold-disk behaviour, where seeks matter,
  is unmeasured; the 1-thread HDD default is a gentleness choice (D-013) and can be changed in Settings.

## Without / with thumbnail generation

A scan never generates thumbnails (similarity uses its own scaled decode). Thumbnails are produced on demand for visible
rows only (2 workers, 400-entry cache): **2.5 ms** per 112 px row thumbnail and **9.5 ms** per 480 px preview image per
image (single thread, 57 KiB / 800x600 JPEGs, file read included; `bench\final\08-decode-microbench.txt`). The app-level exact
scan (0.91 s) already includes rendering of the first visible rows' thumbnails after the scan; there is no scan mode
that decodes images for exact detection.

## Similarity quality (labelled, independent truth)

10,000 files, 2,000 base pictures, 1,000 re-encoded variants (q55-74) and 2,000 exact copies; truth from the
generator's manifest only; pair-level on content classes (`bench\final\03-similarity-quality.txt`):

| Threshold (max Hamming) | Precision | Recall |
|---|---|---|
| 4 | 1.0000 | 0.9509 |
| **6 (default)** | **0.9975** | **0.9620** |
| 8 | 0.9894 | 0.9636 |
| 10 | 0.8037 | 0.9660 |

Small labelled fixture (58 truth pairs: re-encode, resize, rotate 90/270, metadata-only, brightness, PNG/BMP/TIFF/GIF/WebP
copies): precision 1.000, recall 1.000. Rotation invariance changes nothing on the bench set (it has no rotated files);
the fixture covers rotation.

## Optimisations (each measured before and after)

| Change | Before | After |
|---|---|---|
| Composite SQLite indexes (planner used a single-column index and scanned all rows per lookup) | first scan 6.2 s, cached 1.8 s | 0.88 s, 0.28 s |
| JPEG scaled DCT decode + `thumbnail_exact` for signatures | similarity scan 8.1 s | 4.9 s |
| Static CRT | needs VC++ redistributable | none; no measurable speed change (A/B on an idle system) |

## Process-tree totals

DupeLens is a single process (no child processes, no WebView). PictureEcho (passive observation of the user's own
already-running instance, idle, unknown state, one sample): 7 processes, 420 MiB private, 374 MiB working set, 0 % CPU
(`bench\original-passive-observation.csv`). This is context, not a controlled comparison.

## All file types on a big tree, hard disk and network share (v0.3.0, measured 2026-10-15)

Machine: i7-12700K, 55.8 GiB RAM, Windows 11. Raw output: `bench\final\13-17*.txt`. These are single-machine measurements with
one hard disk and one NAS; nothing here is a comparison with other products.

**Data set** (generated, ground truth known): 122,027 files, 18.2 GB on a local hard disk (D:, reports a seek penalty): 100,000 small
files (2-40 KB, mixed text/PDF/JPG/MP3/DOCX/ZIP/no extension), 6,000 medium (0.2-2.8 MB), 120 video-sized (20-60 MB), of which 15,907
are copies of other files in other folders (half renamed). "All file types" mode, first scan on cold data:

| | v0.2.1 policy (1 reader, walk order) | v0.3.0 policy (4 readers, physical order) |
|---|---|---|
| total first scan | 489 s | **92.5 s (5.3x faster)** |
| partial-fingerprint phase | 442 s | 31 s |
| exact groups found | 15,907 (= the 15,907 planted copies) | 15,907 (identical) |
| peak memory / index size | 38 MiB / 52 MiB | 45 MiB / 54 MiB |
| bytes read | 11.4 GB (includes byte-comparing all 15,907 pairs) | same |

A cached rescan of the same tree takes 33-40 s, almost all of it listing the folders (26-28 s for 122k files on this disk).
Cold means: the second tree was generated right before the scan, the same way the first one was; Windows' cache cannot be flushed
without administrator rights, so this is the closest controlled comparison available here.

**Why** (cold-read micro-benchmark `examples/coldio.rs`, reads the first 64 KB of small files with the OS cache bypassed, every
condition on its own never-read slice, two rounds with reversed assignment so that disk position cannot favour one condition):

| hard disk (D:) | files/s |
|---|---|
| walk order, 1 reader (v0.2.1) | 69 |
| walk order, 16 readers | 120 |
| physical order, 1 reader | 165 (2.4x) |
| physical order, 4 readers (v0.3.0) | 225 (3.3x) |
| physical order, 16 readers | 234 |

| network share (NAS, 2,500 files) | files/s |
|---|---|
| 1 reader | 15 |
| 2 readers (v0.2.1) | 39 |
| 4 / 8 / 16 readers | 95 / 163 / 352 (16 readers = 23x one reader) |
| 32 / 64 readers (another folder) | 216 / 230 (small extra gain, so 16 is used) |

**Listing folders in parallel on the share** (`--walk N`, 15,249 files): 1 listing at a time 7.6 s; 4 at a time 3.2 s; 8 at a time
1.2 s; 16-32 at a time 0.7-4 s (the NAS answers vary from run to run; every run found the same 15,249 files and 9 groups). On
a big NAS the folder listing, not the hashing, is what dominates, so the app now lists 16 folders at once on network shares and
reads with 16 readers; the reader count, the physical ordering and the parallel listing all follow automatically from the type of
drive and can be overridden (Settings > Disk reading).

What is not measured: cold SSD behaviour, other NAS models, USB disks, SMR drives, and speed relative to other duplicate finders.

## Documents with the same text (v0.5.0, measured 2026-10-15)

Same machine (i7-12700K, SSD). Set of 2,002 documents: 500 families of three (Word file, plain-text copy with the same words, Word
file with about 4 % of the words edited), 400 unrelated notes, and 102 PDFs printed by Microsoft Edge (6 different documents, each in
17 byte-different copies). Raw output: `bench\final\22-documents-benchmark.txt`.

| | result |
|---|---|
| first scan, all 2,002 documents read, fingerprinted and grouped | **1.7 s** (documents phase 1.5 s, matching 13 ms) |
| of which PDFs | 102 read by the helper process at about 50 ms each (including starting the process) |
| cached rescan | 0.2 s (nothing is read again) |
| groups | 503 = the 500 planted families + 3 PDF families; no unrelated note grouped |

Not measured: very large libraries (100,000+ documents), documents of hundreds of pages, other PDF producers (Word, LibreOffice, scanners).

## The same song in different files (v0.6.0, measured 2026-10-15)

Same machine (i7-12700K, SSD, 10 decoding threads). Set of 300 tracks of 60 s: 80 songs each as MP3 128 kbit/s, MP3 64 kbit/s 22 kHz mono and
AAC (M4A) 96 kbit/s 48 kHz 1.3x louder, plus 60 unrelated songs (`tools\gen-audio-bench.py 80 60 60`, 222 MB). Raw output:
`bench\final\24-audio-benchmark.txt`.

| | result |
|---|---|
| groups | **80 = the 80 planted families; none of the 60 unrelated songs grouped** |
| first scan, CPU cool | **2.2-2.9 s** (300 tracks decoded and fingerprinted, about 100-135 tracks/s) |
| first scan, CPU already hot from a previous heavy run | 7.7-9.2 s (the machine's sustained power limit; the figure to expect for long continuous use) |
| cached rescan | 0.35-0.39 s (nothing is decoded again; this is the comparison of all 44,850 pairs, which all have the same length here) |

Only the first 90 s of a track are decoded, so a 3-4 minute song costs the same as a 90 s one (these test tracks are 60 s, so real music costs up to
1.5x more per track). Not measured: libraries of 10,000+ tracks, spinning disks or network shares (decoding is CPU-bound for MP3/AAC; the storage
policy of D-025 applies to the reading), very different track lengths, real recorded music (the test songs are synthetic; the end-to-end test
with real codecs is in `test-report.md`).

## The same video in different files (v0.7.0, measured 2026-10-15)

Same machine (i7-12700K, SSD, 10 FFmpeg runs at a time, FFmpeg 8.1 "full" build). Set of 220 videos of 30 s: 60 videos each as 720p H.264,
480p H.264 and 360p MPEG-4 in AVI, plus 40 unrelated 720p clips (`tools\gen-video-bench.py 60 40 30`, 227 MB). Raw output:
`bench\final\25-video-benchmark.txt`.

| | result |
|---|---|
| groups | **60 = the 60 planted families; none of the 40 unrelated clips grouped; no planted copy missing** |
| first scan (all 220 videos watched, 12 frames each) | **29-30 s** (about 7.4 videos a second; about 0.8 s of one core per video plus 0.1 s to read the header) |
| cached rescan | 0.23 s (nothing is decoded again) |

How the speed was reached (same set): first version, where the one-thread limit reached only the first of the 12 inputs, 60-68 s; one decoder
thread per input 38 s; plus
skipping non-reference frames while seeking (`-skip_frame noref`) 30 s. `-skip_frame bidir` gave 27 s but dropped some MPEG-4 copies to 67 %, so
it is not used. Hardware decoding (`-hwaccel auto`) was slower for single short seeks (2.6 s against 0.9 s for one video).

Accuracy checks beyond the planted set: 4,950 pairs of unrelated videos from the 100 distinct clips, 0 at 50 % or more (the first method,
64-bit picture hashes, gave 86 such pairs and was replaced); real footage from this PC (five videos, 1080p and 720 x 1280 clips, 10-120 s)
re-encoded to 360p H.264 crf 35, HEVC crf 32 and VP9 480p crf 40: every re-encode scored 92-100 % (92 % where one of the twelve frames
correlated lower) with frame correlations of 0.97-1.00, and no unrelated pair of the real videos scored above 0; a re-export of one real video
(`export.mp4`, `original.mp4`) was recognised as the same video.

Not measured: libraries of thousands of videos, long films (a 2-hour 4K film needs more decoding per seek than a 30 s clip, so scans of
such files are slower per file), network drives, hard disks (seeking inside many files is slower there), videos from phones with variable
frame rates, interlaced or 10-bit video, and speed relative to other tools.

## Exact duplicates, v0.8.0 against v0.7.1 (measured 2026-10-16)

Same machine. Both engines were run on the same data in the same cache state (`bench\bench-baseline-0.7.1.exe` is the 0.7.1
engine kept for this comparison). Raw output: `bench\final\29` (0.7.1 cold), `bench\final\31` (SSD), `bench\final\33-34` (hard disk), `bench\final\30` (read order).

**SSD**, 10,000 pictures (563 MB, 1,260 groups), warm cache, median of 5:

| | v0.7.1 | v0.8.0 |
|---|---|---|
| first scan | 0.986 s | **0.833 s** (-16 %) |
| rescan, nothing changed | 0.305 s, 237 MB read | **0.207 s, 0 bytes read** (-32 %) |

**Hard disk**, 122,027 files of every kind (18.2 GB, 15,907 planted copies), "all file types", data in the file cache:

| | v0.7.1 | v0.8.0 |
|---|---|---|
| first scan | 29.8 s, 11.4 GB read | **22.1 s, 7.3 GB read** (-26 % time, -36 % bytes) |
| of which: identifying candidates | 10.2 s | 3.7 s |
| rescan, nothing changed | 8.1 s, 4.7 GB read | **5.9 s, 0 bytes read** |
| of which: listing + index | 4.1 s | 1.7 s |
| groups | 15,907 | 15,907 (the planted ones) |

Where it comes from: the folder listing returns every file's identity on local NTFS drives, so files are not opened just to identify
them (on hard disks they are still asked where they lie, now in file-number order); duplicates are hashed and compared in one read
(side by side) instead of two; rescans do not read groups proven identical earlier; unchanged files are marked seen in one statement.

**Cold hard disk.** With nothing in the cache, 0.7.1 needed **702 s** for the same tree (`bench\final\29`): 123 s identifying,
540 s reading the start of 112,000 small files at about 4.8 ms each. That cost is the disk's rotation and seek time per file, and no
program can avoid it without reading the disk's raw sectors (which needs administrator rights). What v0.8.0 changes there: 36 % fewer
bytes, the identification in file-number order, and 16 small reads waiting at a time instead of 4 for the quick fingerprints, which in
a controlled cold-read test reads 218 instead of 165 small files per second (`bench\final\30-cold-io-order.txt`; the same test showed that
file-number order is no substitute for true disk order: 134 files/s). A cold end-to-end run of v0.8.0 could not be compared fairly:
Windows keeps recently written files in memory and cannot be told to forget them without administrator rights, and the fresh trees
written for the comparison were partly cached (v0.8.0 on one 97.9 s, v0.7.1 on a fully cached one 29.8 s - a comparison of caches, not
of programs; both kept in `bench\final\32-33`).

Network shares (D-034): identities now come from the listing there too. On the owner's NAS listing 30,000 files with their numbers took
5.1 s (0.17 ms per file) while opening a file to identify it costs 3.2 ms, so each candidate file is about 3 ms cheaper; a full scan of
a large NAS folder was not run (it would read many of the owner's photos). Not measured: USB disks, SSD cold cache, more than 122,000 files.

## Against other duplicate finders (v0.8.0, measured 2026-10-16)

One small, controlled comparison, not a general ranking. Same machine, same data on the hard disk D: (18,179 files / 2.2 GB of every
kind, 2,369 planted copies, file cache warm), 3 rounds in rotating order, median. Raw output and exact command lines:
`bench\final\36-compare-tools.txt`.

| | first scan | rescan, nothing changed | groups found | how groups are confirmed |
|---|---|---|---|---|
| DupeLens 0.8.0 | 1.08 s | **0.36 s** | 2,369 (all planted) | byte-for-byte comparison |
| Czkawka 12.0.2 (CLI) | **0.85 s** | 0.78 s | 2,369 (all planted) | hash only |
| fclones 0.35.0 | 1.48 s | 1.65 s | 2,369 (all planted) | hash only |

Reading it honestly: all three are exact on this set. Czkawka is the fastest on a first scan, by about 0.2 s; DupeLens is second while
being the only one that compares the bytes of every group (a hash match is not a proof) and that keeps an index (which is what makes its
rescans the fastest: 2x Czkawka, 4.6x fclones, and nothing at all is read). The other programs' times include starting the program
(tens of milliseconds); DupeLens' do not. Not compared: cold disks, network shares, huge trees, similar-file features, dupeGuru (GUI
only, last release 2022).

## Reproduce

`tools\run-final-benchmarks.ps1` (everything), or the individual scripts `bench-engine.ps1`, `bench-app.ps1`,
`measure-proc.ps1`, `bench-scroll.ps1`, `bench-interact.ps1`. Results of the first complete run overlapped with antivirus
scanning of fresh test binaries and were slower (SSD exact first scan 1.38 s); the scan stages were re-run on a quiet
system and those numbers are the ones above.

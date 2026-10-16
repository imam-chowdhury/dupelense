# Roadmap: videos, audio, PDFs and "one app that cleans everything"

Status at v0.3.0: **exact duplicates of any file type are built and tested**. Look-alike ("similar") matching exists for pictures
only. This document says how the rest can be built, what each step costs, and what must be proven before anyone may call the result
"world class".

## 1. What "same file" means here (done)

Any two files are reported as exact duplicates only after this chain, which is the same for pictures, videos, audio, PDFs and every
other kind (container and codec do not matter, the bytes do):

1. same size (files with a unique size are never read);
2. same fingerprint of the first, middle and last 64 KB (BLAKE3);
3. same fingerprint of the whole file (BLAKE3, 256 bit);
4. byte-for-byte comparison of the candidates (can be switched off in Settings; it is what makes a false positive impossible rather
   than merely unlikely);
5. hard links to one physical file are counted once (no false "space you can free").

Cached results are reused only while path, size and modified time are unchanged, so a rescan reads almost nothing.

## 2. Why "similar" needs different tools per kind

A look-alike file has different bytes, so the program must *understand* the content. Nothing generic works across kinds; each kind
needs a decoder and a fingerprint that survives the changes people actually make (re-encode, resize, re-tag, re-save).

| Kind | What "similar" should catch | Decoder | Fingerprint | Licence / size cost |
|---|---|---|---|---|
| Pictures (**done**) | resized, re-saved, rotated | built in (JPEG scaled decode) | 64-bit dHash x4 rotations + BK-tree | none |
| Audio | same song at another bitrate/format, re-tagged | Symphonia (pure Rust, MPL-2.0, MP3/FLAC/AAC/OGG/WAV/ALAC) | Chromaprint-style acoustic fingerprint (rusty-chromaprint, MIT), compared by bit-error rate, candidates from an inverted index | no extra DLL; notices only |
| Video | same video re-encoded, resized, other container | **Windows Media Foundation** (already in Windows; H.264/AAC/MP4/WMV, HEVC only with the Windows extension) or a bundled **FFmpeg LGPL** build (all formats) | 8-16 frames at fixed positions (key frames only, so no full decode), each through the picture hash, plus duration/resolution; compare by frame-hash distance | Media Foundation: 0 MB. FFmpeg: +30-60 MB, LGPL rules (dynamic link, notices, no GPL parts) |
| PDF / Office | same text re-saved, "final_v2" copies, scanned copy of same file is *not* covered | PDF text: `lopdf`/`pdf-extract` (MIT/Apache); docx/xlsx/pptx are zip+XML (zip crate) | normalised text -> word shingles -> SimHash/MinHash, LSH for candidates | no extra DLL |
| PDF page preview | thumbnail of page 1 | PDFium (BSD/Apache) | - | +6 MB `pdfium.dll` |
| Scanned PDFs / photos of documents | needs OCR | Windows.Media.Ocr (built into Windows 10/11) | text, then as above | slow (seconds per page) |

Realistic limits to state honestly: covers/remixes of songs, edited or trimmed videos and differently worded documents are different
problems and are not promised.

## 3. Features that matter more than another decoder (recommended next)

These solve "my storage is full of copies" faster than similarity does, and need no new libraries:

1. **Duplicate folders**: report "folder A is a complete copy of folder B" as one line instead of 5,000 file rows.
2. **Protected ("reference") folders**: files in a protected folder are never marked; copies elsewhere are marked. This is what makes
   cleaning a whole drive safe.
3. **Smarter keep rules**: keep the file in the folder I rank highest, keep the best tagged/largest/newest copy.
4. **Big-file preview/open helpers** (play, reveal) and drag-to-select groups.
5. **Instant listing and incremental rescans from the NTFS journal** (see below).

## 4. Speed: what is done and what is planned

Done (measured, see `performance-report.md`): size-first pruning, 3x64 KB partial fingerprint, parallel reads sized by drive type
(one reader on spinning disks, a few on network shares), SQLite index with composite indexes, cache keyed by path/size/mtime, cancel
in milliseconds.

Done in v0.3.0 (measured, `performance-report.md`): readers tuned per drive type (hard disk 4, network 16), **physical-order reads on
hard disks** (first scan of 18 GB / 122k files: 489 s -> 92 s) and **parallel folder listing on network shares** (up to ~10x).

Planned, in order of expected gain:

1. **NTFS MFT / USN-journal enumeration** (what WizTree and Everything do): listing millions of files in seconds and, after the first
   scan, learning exactly which files changed since last time. Needs a local NTFS drive and administrator rights for the raw MFT
   path (the USN-journal query works without elevation on many systems); network shares keep the current directory walk.
2. **One open per file** instead of two (identify and fingerprint currently open each file separately; identify is now the largest phase).
3. **Hash-while-comparing for very large files**: read each big file once instead of twice (hash and verify in one pass) when the
   byte-verify option is on.
4. **Do not store rows for files with a unique size** in "all files" mode (smaller index, faster first scan).
5. **Resumable scans** (continue an interrupted 4-hour scan).

## 5. Proving "world class" (required before the claim is used)

Nobody can honestly say "the best" without a public comparison. Proposal:

* Same machine, same data sets (this repository's generated trees plus a real photo/video library), cold and warm cache.
* Compare against Czkawka, fclones, dupeGuru and AllDup (the closest tools) on: time to first result, total time, bytes read, peak
  memory, and **false positives / false negatives against known ground truth** (the generated sets have exact truth manifests).
* Publish the raw numbers next to the claim.
* First result (v0.8.0, `performance-report.md`): on one 18,000-file set DupeLens, Czkawka and fclones all found every planted copy;
  Czkawka was fastest on the first scan (0.85 s against 1.08 s), DupeLens on rescans (0.36 s against 0.78 s and 1.65 s). If another tool wins a category, say so; the product claim can then be "fastest for
  X" instead of an unprovable "best".

## 6. Suggested order and effort

| Step | Effort (rough) | Result |
|---|---|---|
| A. Exact duplicates of any file (done, v0.3.0) | done | videos, audio, PDFs, everything, safely |
| B. Duplicate folders + protected folders (**done, v0.4.0**) | done | the biggest practical clean-up win |
| C. PDF/Office text similarity (**done, v0.5.0**) | done | "same document, different file" |
| D. Audio similarity (**done, v0.6.0**) | done | same song in different formats |
| E. Video similarity (**done, v0.7.0**, FFmpeg as an optional separate program) | done | re-encoded/resized videos |
| F. NTFS-journal speed-up + benchmark vs other tools | 5-8 days | measured, publishable speed |

Each step ships on its own behind its own checkbox and arrives with a ground-truth test set like the picture one (synthetic copies
are produced at development time only, so no decoder is needed in the shipped product just for tests).

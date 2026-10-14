# DupeLens architecture

DupeLens is an original Windows desktop application written in Rust. It reproduces the *user-visible behaviour* that
was documented from PictureEcho 5.0.0 (see `feature-matrix.md`); no PictureEcho code, assets or branding are used.

## Why this stack

| Choice | Reason (measured, see `performance-report.md` and decision D-007) |
|---|---|
| Rust | Engine needs bounded memory, predictable latency and safe concurrency. 2 small, isolated `unsafe` blocks only (below). |
| Slint 1.18.1, `winit-software` renderer | Prototype: window in ~155 ms, 8.8 MiB private bytes, 0 % idle CPU. The OpenGL renderer (femtovg) cost 89-141 MiB. |
| SQLite (rusqlite, bundled) | The scan state lives in a compact on-disk index, so memory does not grow with library size. |
| BLAKE3 | Fast 256-bit content hash for candidate filtering and cache keys. Equality is *proved* by byte comparison, not by the hash. |
| `image` + `jpeg-decoder` (scaled DCT decode) | Thumbnails and perceptual hashes never expand a large JPEG to full size. |
| No WebView / Electron / Tauri | No demonstrated need; the original's WebView2 profile is exactly the cost being avoided. |

## Crates

```
src/
  dupelens-core   scan engine, index, file actions (no UI code; tested directly)
  dupelens-app    Slint desktop app (ui/app.slint + src/main.rs)
  fixture-gen     deterministic fixtures + independent ground truth + integration tests (dev-depends on core)
  proto-slint     UI-stack prototype used for decision D-007 (not shipped)
```

`dupelens-core` modules: `walk` (enumeration, exclusions, overlap pruning, link policy), `identity` (Windows file identity,
the first `unsafe`), `hashing` (streaming quick/full hash + byte compare), `store` (SQLite index, schema v2), `scan`
(orchestrator + bounded worker pool), `imaging` (decode, EXIF orientation, perceptual signatures), `similar` (BK-tree
grouping), `select` (keep rules), `actions` (plan / revalidate / execute), `tidy` (empty folders), `import` (Windows Photos /
Lightroom folder lists), `storage` (HDD detection, the second `unsafe`), `thumbs` (bounded LRU).

## Scan pipeline

```
Enumerate -> Reconcile -> Identify -> Partial hash -> Full hash -> Verify  -> [Analyse -> Match]
 (walk)      (index)      (file id)   (size+head/mid/tail)  (whole file)  (byte compare)   (optional, separate)
```

* **Enumerate**: streaming `read_dir`; skips reparse points unless asked, cloud placeholders (counted, not read), excluded
  folders, and roots nested inside other roots. Each file becomes/updates one row in the index (`seen_gen = current scan`).
* **Reconcile** (only after a *complete* enumeration): rows no longer present under scanned roots are removed; a vanished
  row and a new row with the same size+mtime *and the same physical file identity* are a **rename** and keep their cache.
  Rows under roots that were not scanned (or that could not be read) are never touched.
* **Identify**: files that share a size get their physical identity (volume serial + file index, link count). Paths with
  the same identity (hard links, junction aliases) are one physical file; they are hashed once and never inflate the
  "can be freed" total.
* **Partial hash**: for files > 128 KiB, BLAKE3 of size + first/middle/last 64 KiB. It can only *reject* equality.
  (Files up to 128 KiB are hashed completely in this step.)
* **Full hash**: only for files whose size and partial hash collide with another physical file.
* **Verify**: each group is confirmed by streaming byte comparison against the group leader (`verify_bytes`, default on).
  Hash-equal-but-different content would be split into separate classes. Groups carry `ByteIdentical` or `HashOnly`.
* **Similarity** (optional, never mixes with exact): scaled decode -> EXIF-upright 32x32 gray -> 64-bit dHash for 4 rotations,
  aHash, 16x16 signature. Candidates come from a BK-tree (exact within the Hamming radius), are verified by signature
  correlation (>= 0.80), then grouped with union-find. One representative per exact-content class takes part.

Files that change while being read (size/mtime differ before vs after), vanish, or cannot be opened are reported per file
and excluded; they never abort the scan.

## Concurrency and memory

* IO stage (`io_threads`): 1 on spinning disks (detected with the seek-penalty query), 2 for unknown/network volumes, else 4;
  user override in Settings. CPU stage (`cpu_threads` = logical cores / 2) is a separate pool.
* `run_pool`: bounded task queue (2x threads) and bounded result queue (4x threads) give back-pressure; the coordinator thread
  owns the database connection. One reusable 1 MiB scratch pair per worker; no per-file allocation or thread.
* Pages of 2,000 rows are streamed from SQLite; the library is never held in RAM. Result lists are generated lazily per
  visible row; thumbnails are a 400-entry LRU.
* Cancellation is a shared atomic checked once per 1 MiB buffer and between files.

## Cache and invalidation rules

| Datum | Reused while | Dropped when |
|---|---|---|
| quick/full hash | path, size, mtime and (once known) physical file id are unchanged | any of them changes; "Re-read every file" (full verify) clears all |
| image signature | same as above **and** `analysis_version` unchanged | pipeline version bump (`imaging::ANALYSIS_VERSION`) |
| exact group "verified" | never cached: set only when bytes were compared *in the scan that reports it* | n/a |
| results of the previous session | shown with a banner and "From last session" labels | next scan; every action re-checks files first |

Size + mtime do not prove unchanged content; this is why full verification exists and why groups restored from a previous
session are labelled and actions re-verify. Schema versions: v1 initial; v2 composite indexes (planner scanned the whole
table per lookup: 7x slower first scans) - see decision log.

## File actions (safety design)

1. Nothing is selected or touched after a scan. Rules only *propose* a selection.
2. A selection that would remove every copy in a group is refused when building the plan (and the last tick is refused in the UI).
3. The review dialog lists every path and the exact action. Default: Recycle Bin. Move-to-folder verifies the copy before
   removing a source across volumes. Permanent delete needs an explicit checkbox and is never a silent fallback.
4. Immediately before each file: stat (size, mtime), keeper still present and unchanged, physical identity differs from
   the keeper, and a fresh byte comparison with the keeper. Anything off is *skipped* and reported.
5. Partial failures are reported per file; history rows are written (kept: newest 1,000).

Remaining race window: between the final comparison and the OS delete call (microseconds); documented, not eliminated.

## Unsafe code

* `identity::query_identity`: one `GetFileInformationByHandle` on an owned handle.
* `storage::is_rotational`: one `DeviceIoControl` seek-penalty query on a handle that is closed right after.

## Persistence

`%LOCALAPPDATA%\DupeLens` (override: `DUPELENS_DATA`): `index.db` (files, settings, saved tasks, history),
`last-outcome.json` (last results), `demo\` (working copy of the demo pictures). PictureEcho's own folders are never read.

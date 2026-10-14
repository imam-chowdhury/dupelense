# Workflows (what the user can do, and how it maps to the original)

Status of each original behaviour is in `feature-matrix.md`; evidence IDs refer to `evidence/findings.jsonl`.

## 1. Select folders -> initial scan -> exact duplicates

1. **Scan** page -> *Add folder...* (or *Use my Windows Photos folders*, *Use a Lightroom catalog...*; both only read the folder
   list). Folders inside another chosen folder are scanned once. Default exclusions (Program Files, Program Files (x86),
   Windows, System Volume Information, $RECYCLE.BIN) are editable under *Settings*. (F-007, F-010)
   Each chosen folder has *Include subfolders* (off = only the pictures directly in that folder) and an arrow that lists
   the folders inside it (listed on demand, also on network shares); unticking one skips it and everything below it for
   every scan. Folders excluded in *Settings* show as "Never scanned (Settings)". Files left out this way are not reported
   as gone on the next scan and keep their cached fingerprints.
2. *Start scan*. Progress is phase-based and honest: finding files, comparing with the previous scan, checking which files
   are the same on disk, checking file starts and ends, reading whole files, confirming identical content, (analysing
   pictures, finding similar pictures). Each phase shows counts and bytes; *Cancel scan* stops within milliseconds.
3. **Exact duplicates** page: groups with a "Verified identical" badge (byte-compared in that scan) or a warning badge
   (grouped by fingerprint only / restored from a previous session). Hard-link paths are explained, not double counted.
4. Click a row (or press Enter): side-by-side comparison, *Open*, *Show in folder*.

## 2. Choose what to keep -> act safely

* Rules (original: keep-oldest / newest / smallest / largest / lowest-res / highest-res - F-013) plus *keep the shortest path*;
  ties resolve by shorter path then alphabetical order, so results are deterministic. Tick/untick any file by hand
  (Space); the last remaining copy of a group cannot be ticked.
* *Review and remove...* shows the exact list and the action: Recycle Bin (default), another folder, or permanent delete
  (explicit confirmation). Each file is re-checked right before it is touched; changed files are skipped and listed.
* **History** keeps what was requested/done/not done (the original keeps its newest 100; DupeLens keeps 1,000).

## 3. Similar pictures (kept strictly separate)

Optional ("Also find similar pictures"). Results live on their own page with the label *Looks alike, not identical*, and
removal is only offered after the same review step. Strictness 1-12 maps to the maximum Hamming distance (default 6,
"Balanced"). Measured on a labelled 10k-file set: threshold 6 gives precision 0.9975 and recall 0.962 (`performance-report.md`).

## 4. Rescan and reconciliation ("sync")

The original has no evidence of folder synchronisation (F-012): its "sync-like" behaviour is *rescan + index
reconciliation*. DupeLens does the same and documents it: a rescan reports new / changed / renamed / gone files, reuses
cached hashes for unchanged files, and offers a full-verification mode. There is no watcher and no copying between
folders, by design; if a watcher is added later it must still end with a reconciliation scan.

## 5. Starter tasks (demo pictures, never your own folders)

1. *Find exact duplicates* 2. *Review similar pictures* 3. *Rescan after folder changes* (simulates an add, an edit, a
rename and a deletion in the demo folder, then rescans and reports the differences) 4. *Rehearse a safe clean-up*
(selects with a rule and opens the review dialog; Recycle Bin is recoverable). *Settings -> Reset demo pictures*
restores the originals.

## 6. Other

* **Empty folders**: *Tidy up -> Find empty folders* lists top-most folders with no files at any depth (Thumbs.db /
  desktop.ini ignored); moved to the Recycle Bin after re-checking each one (original: `scan_empty_folders`,
  `delete_empty_folders`).
* **Settings**: exclusions, file types, byte-by-byte checking, link following, disk-reading policy.
* **Keyboard**: Tab moves between sidebar items and rows; Space ticks a row; Enter shows the comparison.
* **About** shows the required Slint attribution and states that DupeLens is unaffiliated with PictureEcho.

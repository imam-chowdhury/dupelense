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
   **What is looked at** (Scan page, "What to look for"): Pictures (JPEG, PNG, GIF, BMP, TIFF, WebP, HEIC/HEIF from iPhones, AVIF), Videos, Audio, Documents (PDF, Office, text), Archives and
   "All other files" (any other type). Exact duplicates are found for every kind the same way: equal size, equal start/middle/end,
   equal whole-file fingerprint, then a byte-for-byte comparison. Only pictures also get thumbnails and look-alike matching; other
   kinds show a coloured kind badge and a details panel (type, size, dates, folder) with Open / Show in folder. "Ignore files
   smaller than" (10 KB / 100 KB / 1 MB) skips tiny files. Programs and system files (.exe, .dll, .sys, .msi ... and files marked
   "system") and folders named .git, .svn, .hg, node_modules, AppData below a chosen folder are never touched in "All other
   files" mode, because removing one copy could break software; a folder you choose yourself is always scanned.
   **Results of the last session** come back when the program is opened again, marked "Results from your last session". You can mark
   and remove from them right away: every file is checked again (still there, unchanged, still identical to a copy that stays)
   right before it is touched, and anything that changed is skipped. *Scan again* in that banner refreshes them.
   *Review and remove all extra copies...* marks the extra copies by the chosen rule and opens the review in one step; nothing is
   removed until Confirm. In the free version, if more files are selected than are allowed today, the review offers *Remove only
   the first N files* (N = what is left today) next to *Enter key...*.
   **Protected folders** (Scan page, *Protect* next to a folder in the tree): the files in a protected folder are never marked, never
   removed and never proposed; their cards show a blue "Protected" badge and cannot be ticked. Copies of them elsewhere can be
   removed: with a protected copy in a group, *Mark extra copies* marks every unprotected copy whatever the keep rule says. Use it for
   "this is my master library, clean up everything else". The protection is checked again when the review is built, so a marked file
   in a protected folder is refused even if it got marked by an older session.
   **Duplicate folders** (own page): a folder is listed when every file the scan saw in it is an exact duplicate of the file at the same
   place in one other folder ("is an exact copy of ..." or "is part of ..., which has N more files"). *Mark the copy for removal* marks
   those files (the other folder's files stay, so every group keeps a copy); *Remove the other* swaps the sides of an identical pair;
   *Mark all copies* and *Review and remove...* work as on the Exact page and nothing is removed before Confirm. A folder that holds even
   one file that is not a duplicate is never listed, an inner folder is not listed when its outer folder is, protected folders are
   never the copy (and win as the original), and a safety pass keeps overlapping reports from taking the last copy of any group.
   **Documents with the same text** (Scan page, "Also find documents with the same text", with a "How alike" setting of 90 / 75 / 55 %):
   the words of PDF, Word, PowerPoint, Excel, OpenDocument, EPUB, RTF and text files are read, and documents that say (nearly) the
   same are grouped on the *Similar files* page whatever their format or layout: a PDF saved again, "final_v2" copies, a Word file and
   its PDF export, a text copy. The group header says "About N% of the text is the same"; the preview panel and the side-by-side
   comparison show the start of each document's text. Scanned pages (pictures of text), old .doc/.xls/.ppt files and documents with
   fewer than 30 words are skipped and counted in the scan summary. Exact byte-for-byte copies are on the Exact page as before.
   **The same song in different files** (Scan page, "Also find the same song in different files", "How alike" 90 / 75 / 50 %; keep *Audio*
   ticked): the first 90 seconds of every MP3, FLAC, M4A/AAC, OGG, WAV and AIFF track are listened to and turned into an acoustic
   fingerprint, so the same recording is grouped whatever the format, bitrate, sample rate, channel layout or volume. Groups appear on the
   *Similar files* page, headed "Same recording · different file" and "About N% of the sound is the same"; the details panel and the
   comparison show length, sample rate and channels. Tracks must be about the same length (within 6 %), so a remix, a live version or a
   cover is not grouped. Tracks under 15 seconds, damaged files and WMA/APE/Opus files are skipped and counted in the scan summary.
   **The same video in different files** (Scan page, "Also find the same video in different files", "How alike" 90 / 75 / 60 %; keep *Videos*
   ticked; needs the free FFmpeg program, which DupeLens does not include): twelve pictures spread through every video are compared, so a
   video that was re-encoded, resized, saved in another container (MP4, MKV, AVI, WebM, MOV...), given a semi-transparent watermark or made brighter is grouped with
   the original. Groups appear on *Similar files* as "Same video · different file" / "About N% of the picture is the same"; the cards, the
   details panel and the comparison show a frame of each video. Videos must be about the same length (within 2 %), so a trimmed or extended
   version is not grouped. If FFmpeg is not found the option is greyed out and says how to install it (`winget install Gyan.FFmpeg`, or put
   `ffmpeg.exe` into an `ffmpeg` folder next to `dupelens.exe`).
   **Starting clean** (v0.7.1): DupeLens does not bring back old results by itself. Every start is clean, and a second scan of the same
   folders is still quick because it remembers what it learned about the files (the "Index" at the bottom left), not the results. To
   keep the results between sessions, tick *Settings > Results > Remember the results when I close DupeLens*; they then return at the
   next start, marked "From last session". *Clear results* (on the Exact, Similar and Duplicate folders pages and in the last-session
   banner) empties the lists, the ticks and the saved copy; *Start fresh* (Scan page, next to *Start scan*) does that and also empties
   the list of folders to scan and puts the options of the Scan page back to their defaults. Neither touches any file on disk; protected
   folders, excluded folders and the Settings page stay as they are.
   **Rescans read only what changed** (v0.8.0): files found byte-for-byte identical are remembered as proven. A later scan does not read
   them again while none of them changes (size, time and identity are checked for every file); their group says "Verified identical
   (earlier scan)", the scan summary says how many groups that was, and every one of those files is re-read against the kept copy right
   before it is removed. "Re-read every file" (Scan page) forgets all proofs.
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

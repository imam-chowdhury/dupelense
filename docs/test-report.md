# Test report

Run: `cargo test --release --workspace` on the shipped configuration (static CRT). Raw output: `bench\final\01-cargo-test.txt`.
Result (v0.9.0): **118 passed, 0 failed**. Fixtures are generated on the fly by `fixture-gen`, whose ground
truth is derived *by construction* and shares no code with the detector.

## Automated tests

| Test | What it proves |
|---|---|
| `exact_groups_match_ground_truth` | Exact groups equal the manifest set-for-set: identical bytes with different names/folders, same filename with different content (not grouped), Unicode path, 260+ char path, hard links (one physical file; recoverable bytes not inflated), junction loop not double counted, empty/truncated/garbage files not grouped. All groups `ByteIdentical`. |
| `similar_groups_precision_recall_and_exact_separation` | With similarity on: exact results unchanged; similar groups P = R = 1.00 on 58 truth pairs (re-encode, resize, rotate 90/270, metadata-only, brightness, PNG/BMP/TIFF/GIF/WebP); different-content-same-name files never grouped; broken files never grouped; truncated + garbage reported as undecodable. |
| `rescan_reconciles_added_changed_renamed_missing` | After add/edit/rename/delete: stats added 2 / changed 1 / renamed 1 / missing 2 and exact groups equal the independent expectation; a second rescan hashes nothing; full-verify re-reads everything and gives the same groups. |
| `overlapping_roots_are_pruned_and_not_double_counted` | Nested/duplicate roots are scanned once. |
| `exclusions_by_absolute_path_and_by_folder_name_are_honoured` | Both exclusion forms work; other groups unchanged. |
| `cancellation_stops_and_a_new_scan_completes` | Cancel returns a cancelled outcome and a following scan completes normally (600 files). |
| `plan_refuses_to_remove_every_copy_and_rules_keep_one` | Selecting every copy is refused; all 7 rules keep one file in every group. |
| `move_action_revalidates_and_reports_partial_failure` | A file edited after the scan is skipped and stays; others are moved; history row written; every group still has a copy. |
| `permanent_delete_is_explicit_revalidated_and_keeps_one_copy` | Same for permanent delete. |
| `exclusively_locked_file_is_reported_and_the_rest_still_groups` | A file open with share mode 0 is reported, not claimed identical; the scan continues. |
| `permission_denied_folder_is_reported_and_other_folders_are_scanned` | An ACL-denied folder is reported; others are scanned (ACL restored by a guard). |
| `empty_folders_found_rechecked_and_removed` | Top-most empty folders (junk files ignored); a folder that gains a file is skipped. |
| `lightroom_import_...`, `windows_photos_import_...` | Folder lists read from a *copy* of synthetic catalogs (catalog bytes unchanged; both Photos layouts; missing/garbage inputs give errors). |
| `thumbs::tests` (2) | Byte-bounded LRU eviction; a changed mtime misses the cache. |
| `photo::tests` (3) | Camera-embedded previews used when their shape matches; orientation; EXIF date format. |
| `holding.rs` (7) | Restorable removal: hold/restore/purge, real UNC path (`\\localhost\C$`), >260-char path, held files never rescanned, restore never overwrites. |
| `skipped_folders_and_only_this_folder` | A skipped folder (and everything below it) is left out; "only this folder" scans 1 of 4 files; left-out files are not reported as gone and keep their cached data (4 unchanged on the full rescan). |
| `folder_chosen_twice_with_and_without_subfolders_includes_them` | Mixed "only this folder" root plus nested roots: every file seen exactly once. |
| `exclusion_on_a_network_path` | A folder skipped under `\\localhost\C$\...` is honoured (this failed before v0.1.2). |
| `quota::tests` (3) | Allowance checksum (edited value detected), same-day / next-day / clock-set-back rules, real registry round trip on a throwaway key. |
| `license::tests` (7), `licensing::tests` (4) | Key round trip incl. Unicode names, typing tolerance, every single-character change rejected, wrong key / garbage / truncation rejected, revocation, calendar; free-session counting and unlimited with a key. |
| `kinds::tests` (3), `storage::tests` (1) | Kind of every extension (no extension in two kinds, none protected), protected/risky names, reader-count policy for HDD/SSD/network/mixed. |
| `anyfile.rs` (8) | Videos, audio, PDFs and text found by kind (a file one byte different is not grouped; all `ByteIdentical`); "everything" mode keeps .exe/.dll and `.git`/`node_modules` out but a folder you chose is always entered; an explicit extension overrides protection; the picture stage never reads other kinds; kind stored per file; physical-order reading gives the same groups and records disk positions (volume permitting) and a rescan reads nothing; listing folders with 2/8/32 workers finds exactly the same files as one worker for plain, "everything", skipped-folder, "only this folder" and nested-roots configurations; a cancelled parallel listing does not hang. |
| `folders::tests` (3) | Tick/untick bookkeeping, removing a chosen folder drops only its own choices, tree lines (Settings exclusions, skipped, inside a skipped folder, holding folder hidden). |

Recycle Bin behaviour is exercised in the app (below) because it needs the shell; the recycle path is `trash::delete` with no fallback.

## Independent cross-check on the 10,000-file set

Python `hashlib.sha256` over all files (no shared code): 7,983 distinct contents, **1,260 exact groups, 3,277 files in groups** -
identical to the engine's result (`bench\final\02-engine-matrix.txt`). Similarity quality: see `performance-report.md`.

## Real-application checks (UI Automation + PrintWindow screenshots, `screenshots\`)

| Flow | Result |
|---|---|
| Starter task 1 on demo pictures | 9 groups, 23 files, 661.6 KB; thumbnails load lazily; "Verified identical" badges; hard-link note |
| Rule "Keep the oldest file" + click row | "14 files selected in 9 groups (661.6 KB). At least one copy stays in every group."; side-by-side comparison with real images |
| Review dialog -> Confirm (Recycle Bin) | 14 of 14 handled; 51 -> 37 files on disk; groups cleared; history entry; "Reset demo pictures" restores 51 |
| Starter task 2 (similar) | 2 groups / 10 pictures incl. the rotated variant; "Looks alike, not identical" |
| Starter task 3 (rescan after changes) | "1 new, 1 changed, 1 renamed, 1 gone" = the independent expectation |
| Restart | results restored with "From last session" banner/labels; settings persist (the similar-pictures checkbox did **not** persist at first - fixed: toggles now save) |
| Scan in progress | phase-based progress with counts, bytes and current file; Cancel responds in < 0.1 ms |
| Empty folders | found `a` (with nested folders) and `e1`, kept `keep`; both recycled |
| Keyboard | sidebar buttons and result rows are keyboard-focusable (6/6, 7/7 via UIA); Space on a row toggles it ("not selected" -> "selected for action") |
| Accessibility tree | named buttons/checkboxes/list items with state in their names (e.g. "base_02.jpg, ..., selected for action") |
| Portable zip | unzipped to a new folder, started from there, starter task 1 produced the same 9 groups; data folder and demo copy created |
| Folder tree (v0.1.2) | chosen folder opened, `A` opened, `C` and `E` unticked via UI Automation: lines show "Skipped", root says "except 2 folders you skipped", settings saved `skip=[...\\C, ...\\E]` (`screenshots\21-folders-tree.png`) |
| Licence (v0.2.1) | free banner "15 of 15 removals left today"; a 62-photo removal is refused (Confirm disabled, red message, *Enter key...*); a mistyped key and a key with one changed character are rejected with a clear message; a real test key unlocks, Confirm works and 62 of 62 photos are moved to the holding folder; the key survives a restart (no banner); "Remove key from this PC" deletes `license.key` (62 were removed earlier that day, so 0 are left); a free day removes 13 photos, the banner shows "2 of 15 left today" and still does after an app restart; the real allowance value was restored after the test (`bench\final\11-license-ui-test.txt`, screenshots 23-29) |
| Uninstall removes the key | a throwaway installer identity (the real installation is untouched): install, dummy `license.key`, upgrade keeps it, silent uninstall deletes it; program, shortcut and uninstall entry are gone |
| All file types (v0.3.0) | mixed folder (pictures, videos, audio, PDFs, text, DLLs) scanned by the new build on an index created by v0.2.1 (schema 3 -> 5 migration worked); video/audio/PDF cards show a coloured kind badge, details panel shows "Video · MP4", "Document · PDF" and "no picture preview"; 18 files removed to the holding folder, one copy of each kind kept, the one-byte-different video and both DLLs untouched (`bench\final\12-anyfile-ui-test.txt`, screenshots 30-32) |
| Big-tree benchmarks (v0.3.0) | 122,027 files / 18 GB on a hard disk: first scan 489 s -> 92.5 s, same 15,907 groups as planted; NAS reader and listing scaling (`bench\final\13-17`, `performance-report.md`) |
| Last session, one click, free limit (v0.3.1) | close after a scan, reopen: banner "Results from your last session..." with *Scan again*; *Review and remove all extra copies...* opens a review of 62 files; Confirm is disabled by the free limit; *Remove only the first 15 files* trims to 15 (967.5 KB) and enables Confirm; 15 of 15 removed, banner shows "0 of 15 left today" (`bench\final\18-last-session-removal.txt`, screenshots 33-36); with a key the same flow removes all 13 of a single copy of the demo set |
| Restore from minimize (v0.3.1) | minimize 3 s, restore: `repaint_forced` fires 3 times (start, after maximize, restore), the window is completely painted and shows no tint afterwards (`screenshots\40-restore-after-*`); the original glitch itself could not be reproduced here |
| `dupelens-keygen` with a locked log | key printed, warning shown, key saved to `issued-<id>.csv`; normal case logs one row |
| `dupfolders::tests` (8) | Identical folders report one copy; a folder that is part of another is "contained" with the extra count; inner folders are covered by the outer one; a unique or unscanned file inside makes a folder ineligible; different relative names never match; three identical copies leave exactly one keeper; protection decides copy and original, protected-inside and all-protected give nothing; tiny input. Every test also checks that no group loses its last copy. |
| `folders.rs` (4) | Real files, real scan, real index: copies found (Backup/Photos 2019 identical, 2020 contained, Odd not listed), protection picks the direction, rules never select a protected file, a plan with a protected file is refused (and accepted without protection), protection typed as `\\localhost\C$\...` matches files stored as `\\?\UNC\...`. |
| Protected + duplicate folders (v0.4.0) | tree shows a Protect switch per folder; Backup protected, scanned: 3 cards show the blue "Protected" badge; page "Duplicate folders" lists Photos\2019 as an exact copy of the protected Backup\2019 (not the reverse); mark, review (4 files), confirm: Photos 8 -> 4, Backup unchanged at 7 (`bench\final\19-protect-and-folders-ui-test.txt`, screenshots 50-54) |
| Duplicate folders after restart + swap (v0.4.0) | scan, close, reopen: navigation shows "Duplicate folders, 2" from the restored results; *Remove the other* turns Photos\2019 into Backup\2019; mark, review, confirm: Backup\2019's 4 files go, Photos untouched (`bench\final\20-folder-swap-ui-test.txt`, screenshot 55) |
| `doctext::tests` (7) | Text from docx/pptx/xlsx/odt (runs split inside words stay whole, slides in numeric order, deleted text skipped, entities, CDATA), plain text encodings, RTF (fonts, escapes, \\u), repair of wrongly decoded text and a check that real accented/Bengali text is left alone, recognition of unreadable-script garbage, excerpt, unsupported/missing/damaged files. |
| `docsim::tests` (6) | Same words in any layout/case/punctuation are identical, scores fall with the share of edited words, short texts are not fingerprinted and Bengali words count, groups collect versions and leave others alone, stricter thresholds split what looser ones join, 120 documents grouped correctly and cancellation stops. |
| `docs.rs` (4) | Real PDFs (plain and compressed, three byte layouts), Word files and text: six versions of a contract in one group across formats, a PDF and a Word file with the same words at 100 %, byte-identical copy on the Exact page, unrelated/short/scanned/old-format documents counted and never grouped, stricter setting drops the edited version, rescans read nothing and an edit reads one file, off unless asked. |
| Similar documents in the app (v0.5.0) | six documents printed by Edge, Word files and text; scan with "documents with the same text" on: "Similar files, 3" groups (the contract family of five at 81 %, the report as PDF and Word at 100 %, a Bengali PDF pair), the preview panel and the compare view show the text, the damaged PDF is reported, the old .doc is skipped (`bench\final\21-documents-ui-test.txt`, screenshots 60-63) |
| Audio engine (v0.6.0) | 5 unit tests on synthetic songs: the same song as 16/22/44/48 kHz, mono/stereo, louder/quieter, with noise and with a missing start is grouped; other songs are not; a short, a damaged and an unsupported file are counted; the sketch path used for libraries of more than 3,000,000 comparable pairs finds the same groups as the full comparison |
| Audio in real codecs (v0.6.0) | 2 end-to-end tests: one recording as MP3 128 kbit/s, MP3 64 kbit/s 22 kHz mono, M4A 128 kbit/s, M4A 48 kHz louder and FLAC 22 kHz mono lands in one group (weakest link 100 %), two other songs in none, the byte-identical copy stands behind its twin, the Opus file, the damaged MP3 and the 3-byte file are counted, a rescan decodes nothing again |
| Similar audio in the app (v0.6.0) | music folder of 5 formats of one song plus two other songs; scan with "same song in different files": "Similar files, 1", one group of 5 "Same recording · different file / About 100 % of the sound is the same", the preview shows "Audio file 0:20 · 44.1 kHz · stereo", the compare view shows it on both sides (`bench\final\23-audio-ui-test.txt`, screenshots 64-67) |
| Video engine (v0.7.0) | 6 unit tests on synthetic fingerprints: re-encoded copies match, other videos do not, flat frames and too few informative frames never match, videos that hardly change are judged strictly, lengths must agree, the bucket path for huge libraries finds the same groups as the full comparison, FFmpeg's header text is understood |
| Video in real codecs (v0.7.0, needs FFmpeg) | 2 end-to-end tests: one video rendered once and re-encoded as H.264 720p, H.264 360p crf 36, HEVC in MKV, VP9 in WebM, MPEG-4 in AVI, brightness and contrast changed, a semi-transparent watermark in a corner and the original lands in one group (weakest link 100 %); two other videos of the same length, a 2 s clip and a damaged file are not grouped and are counted; a rescan decodes nothing; a missing FFmpeg gives one clear message and no groups. Skipped when FFmpeg is not installed |
| Similar video in the app (v0.7.0) | six videos (three forms of one, two of another, one unrelated): "Similar files, 2", "Same video · different file / About 100 % of the picture is the same", frames shown on the cards and in the compare view, the summary says "2 groups of the same video (6 videos watched)" (`bench\final\26-video-ui-test.txt`, screenshots 68-71) |
| Starting clean (v0.7.1) | real app, three exact copies of a picture: scan -> "Exact duplicates, 1"; *Clear results* -> list empty and "No exact duplicates to show"; scan again, close, start again with the default setting -> nothing restored and no last-session banner; with "Remember results" on -> restored with the banner, *Clear results* in the banner empties it and a restart stays empty; *Start fresh* after a scan -> no results, no folders, Start scan disabled (`bench\final\27-reset-ui-test.txt`, screenshots 72-74) |
| Proofs and one-read duplicates (v0.8.0) | 6 tests (`proofs.rs`): an unchanged rescan reads 0 bytes and labels every group `VerifiedEarlier`; a rewritten file and a new copy are compared again with one member of their group; "re-read every file" forgets every proof; a copy changed with its date put back stays "verified earlier" (so removal re-reads it) and is dropped by a full re-read; side-by-side reading finds exactly the identical files (last-byte and early differences split off) and gives every file its full hash; a first scan reads each large duplicate once (under 8 MB where hash-then-compare read about 13 MB) |
| Fast folder listing (v0.8.0) | 3 tests (`listing.rs`): the listing with file numbers equals the ordinary listing (names incl. Unicode, sizes, times, folders, 600 entries over several batches), its numbers equal the identities from opening the files, hard links share one number, folders deeper than 260 characters are listed; the older listing used for network shares (FileIdBothDirectoryInfo) gives the same entries and numbers |
| Video, exactness (v0.8.0) | 3 more unit tests (two moments of one scene are not the same video although every frame looks alike; a still picture with another length is another video) and a regression test for a video file replaced by another one; real-footage segments `bench\final\28-video-real-segments.txt`: 48/48 copies, 0/120 different moments |
| Verified earlier in the app (v0.8.0) | real app, three pairs of copies: first scan "Verified identical", 707 KB read; second scan "Verified identical (earlier scan)", 0 bytes read, and the summary says the groups were not read again and are re-read before removal (`bench\final\35-proof-ui-test.txt`, screenshot 75) |
| HEIC/AVIF pictures (v0.9.0) | 3 tests (`heic.rs`, real HEIC files written with Windows' encoder during the test): decoded upright and turned the right way (orientation 6 -> portrait, clockwise), thumbnail and details size, the byte copy is an exact duplicate, the JPG and the turned HEIC of the same photo form one similar group, an unrelated photo is in none, FFmpeg's way also turns upright, a damaged .heic is reported |
| HEIC in the app (v0.9.0) | real app, HEIC files written by Windows' encoder: thumbnails shown, the turned HEIC shown turned, PNG + HEIC + turned HEIC in one similar group, the byte copy an exact duplicate, an unrelated HEIC in no group (`bench\final\38-heic-ui-test.txt`, screenshots 76-77) |
| Document benchmark (v0.5.0) | 2,002 documents in 1.7 s, 503 groups as planted (`bench\final\22`, `performance-report.md`) |
| 100,000-group synthetic list | loads, scrolls, applies a rule; see performance report for latencies |

## Defects found and fixed during testing (kept for honesty)

1. First scans were 7x slower than necessary (SQLite planner picked an unselective index) - found by pool timing, fixed with composite indexes (schema v2).
2. Mixed row heights made the virtual list start scrolled in the middle - all rows now have one height.
3. The standard checkbox lost its binding after a click, so a refused "last copy" tick looked ticked - replaced by a bound `Tick` control.
4. A cut-off JPEG was decoded leniently and could join similarity groups - now flagged as damaged (EOI heuristic) and excluded.
5. The similar-pictures setting was not saved on toggle - fixed.
6. A save of the last results could be lost if the app quit immediately after a scan - exit now waits for it.
7. **Stray synthetic clicks.** During early UI testing, four or five synthetic mouse clicks (screen positions about (603,182), (520,290), (834,182), (118,200)) were sent while the DupeLens window was not the window under the cursor; they most likely landed in another application's window (a Comet browser window was found there). Their effect on that window was not observed or verified. The practice was stopped immediately: all later UI driving uses UI Automation, and the helper refuses to send input unless the window under the cursor is the DupeLens window.
8. Absolute folder exclusions never matched on network shares or mapped drives (roots are walked as `\\?\UNC\...`) - found while adding per-folder skipping; exclusions are now matched in both spellings (v0.1.2).

## Not tested

Screen-reader speech, high-contrast themes, scaled-DPI displays, real Windows Photos/Lightroom libraries, cold-disk scan speed,
HEIC, network drives, volumes other than NTFS, and a run of the original PictureEcho in isolation.

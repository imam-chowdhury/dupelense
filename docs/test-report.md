# Test report

Run: `cargo test --release --workspace` on the shipped configuration (static CRT). Raw output: `bench\final\01-cargo-test.txt`.
Result (v0.2.1): **45 passed, 0 failed** (22 unit, 23 integration). Fixtures are generated on the fly by `fixture-gen`, whose ground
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
| `holding.rs` (6) | Restorable removal: hold/restore/purge, real UNC path (`\\localhost\C$`), >260-char path, held files never rescanned, restore never overwrites. |
| `skipped_folders_and_only_this_folder` | A skipped folder (and everything below it) is left out; "only this folder" scans 1 of 4 files; left-out files are not reported as gone and keep their cached data (4 unchanged on the full rescan). |
| `folder_chosen_twice_with_and_without_subfolders_includes_them` | Mixed "only this folder" root plus nested roots: every file seen exactly once. |
| `exclusion_on_a_network_path` | A folder skipped under `\\localhost\C$\...` is honoured (this failed before v0.1.2). |
| `quota::tests` (3) | Allowance checksum (edited value detected), same-day / next-day / clock-set-back rules, real registry round trip on a throwaway key. |
| `license::tests` (7), `licensing::tests` (4) | Key round trip incl. Unicode names, typing tolerance, every single-character change rejected, wrong key / garbage / truncation rejected, revocation, calendar; free-session counting and unlimited with a key. |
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

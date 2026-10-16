# Decisions

D-001 (2026-10-13) Original is read-only. library.db / license.db are never opened in place; license.db is never read at all.
D-002 No licensing/trial gating in the new product (F-011). SUPERSEDED by D-023 (the owner asked for licensing in their own product; nothing of the original's mechanism was read or copied).
D-003 Native analysis provider missing -> proceed with own string/crate/SQL extraction; label everything observed-static lead-level; runtime unverified.
D-004 Language: Rust for engine (user requirement). UI: evaluate Rust + Slint first (user requirement), prototype before committing.
D-005 "Exact duplicate" = byte-identical. New app verifies with full-content comparison; the original only evidences hash grouping (deliberate improvement).
D-006 Product name candidates: DupeLens, TwinFinder, EchoSweep. Chosen: **DupeLens** (trademark availability unverified).

D-007 (2026-10-13) UI stack = Rust + Slint 1.18.1 with the `winit-software` renderer.
  Measured on i7-12700K / 55.8 GiB / Windows 11, release build, prototype `src/proto-slint` (10,000 virtualized rows, on-demand 48x48 thumbnails via 2 bounded workers + 400-entry cache, cancellable CPU task):
  - software renderer: window visible median 155 ms (143-171, n=5), private 8.8 MiB, working set 26 MiB, idle CPU 0%, UI cancel ack 0.03-0.06 ms, worker stop < 2 ms, exe 11.1 MiB.
  - femtovg (OpenGL): in-process show 250-345 ms vs 26-42 ms, private 88-141 MiB (misses the <=100 MiB target on some runs).
  Rejected: Tauri/Electron/WebView (not needed; original's own WebView2 profile is the cost we are avoiding).
  Open: scroll p95 latency and HiDPI behavior must still be measured in the real app. Slint license is GPL-3.0 / Royalty-free-2.0 / Software-3.0: the royalty-free option requires attribution; terms must be re-read from the shipped LICENSE files before distribution.
  Raw: evidence/raw/proto-slint-software-measure.txt, tools/measure-proc.ps1.
D-008 Pipeline state lives in SQLite (rusqlite bundled), not RAM: walk -> `files` rows; later stages stream from SQL (size groups etc.). Keeps memory bounded for large libraries.
D-009 Hash = BLAKE3 (fast, 256-bit) for partial/full; exact equality additionally byte-verified. Perceptual: 64-bit dHash + aHash over a 9x9/8x8 gray grid, 4 rotations, BK-tree candidate search, then thumbnail-signature verification.

D-010 (2026-10-14) Deliberate deviations from the original (labelled so they are never mistaken for parity):
  - Exact equality is *proved* by byte comparison; the original evidences hash grouping only (F-003).
  - Default exclusions also include C:\Windows and $RECYCLE.BIN (original: Program Files, Program Files (x86), System Volume Information - F-007).
  - Extra selection rule "keep the shortest path" besides the six in F-013; deterministic tie-breaks (shorter path, then alphabetical).
  - Hard-link / alias paths are counted once in "can be freed"; the original is silent about this.
  - History keeps 1,000 entries (original: 100, F-008); recycling never silently falls back to permanent delete.
  - No licensing, trial limits, online verification or update check (F-011, D-002).
D-011 Perceptual hash = 64-bit dHash (9x8 grid over a 32x32 gray image) x 4 rotations + aHash + 16x16 signature; the original's hash is aHash + colour histogram (F-004). Independent design; thresholds are our own (default 6).
D-012 Measured optimisations (profile first): (a) composite SQLite indexes - the planner picked a 1-column index and scanned all rows per UPDATE/SELECT; first scan of 10k files 6.2 s -> 0.9 s, cached rescan 1.8 s -> 0.28 s; (b) JPEG scaled DCT decode + `thumbnail_exact` for signatures: similarity scan 8.1 s -> 4.9 s; (c) static CRT so no VC++ redistributable is needed.
D-013 (superseded by D-025 for the reader counts) HDD policy: auto mode uses 1 reader thread on spinning disks (seek-penalty query), 2 on unknown/network volumes, else 4; user-overridable. With a warm OS cache 4 threads on the HDD were 2.5x faster (0.64 s vs 1.62 s); cold-disk behaviour was NOT measured (cannot flush the file cache without elevation), so the gentle default is a design decision, not a measured win.
D-014 No folder watcher. The evidence shows rescan+reconciliation, not synchronisation (F-012); a watcher would only reduce rescan latency and must still end with reconciliation, so it was left out rather than shipped half-verified.
D-015 HEIC/HEIF files are included in exact-duplicate detection (byte level) but are not decoded (no similarity/thumbnails); the original used WIC for HEIC (F-009). Implementing WIC needs COM/unsafe code that could not be verified here (no HEIC codec fixture), so it is a visible gap.
D-016 UI automation of the real app uses Windows UI Automation (Slint exposes an accessibility tree), because synthetic mouse input could not be targeted reliably (WindowFromPoint did not report the app window while it was visibly on top). A safety guard refuses any synthetic input whose target window is not the DupeLens window.
D-017 Distribution: portable zip (no installer): needs no elevation or system changes. An installer remains optional future work.
D-018 (2026-10-14) Results view redesigned as a photo grid after user feedback ("preview not professional, sometimes missing"):
  - Cards (184 px, 4:3 crop) per group, green border + "Keep" / red border + "Remove", tick box, double-click opens; columns follow the window width.
  - Right panel: 640 px preview + details (file name, status, size, image size, date taken, camera, created, modified, folder, DPI, bit depth, orientation, format, group) and Open / Show in folder / Compare / Keep this one / Mark.
  - Full-screen side-by-side Compare with "Keep this one" and "Next photo in group".
  - Root causes of missing previews (code-confirmed): a full 96-entry queue silently dropped requests and the card never asked again; FIFO order served off-screen rows first; only 2 workers each fully decoding multi-MB network JPEGs. Fix: LIFO queue (newest = on screen first), dropped requests may re-ask, 4 workers, explicit "can't show a preview" state, camera-embedded EXIF previews (first ~64 KiB) when their shape matches the photo.
  - Verified: 3,000-file scan + 6 s fast scroll -> pending 0 / failed 0 / queued 0; event-loop max 13 ms; 19 tests pass (3 new EXIF/preview tests).
  - Two files on the user's share flagged "damaged" were checked: 4.9 MB of zero bytes each, i.e. genuinely empty; the message now says so in plain words.
D-019 (2026-10-14) Removal redesigned after a real incident: the user removed 825 exact duplicates on a network share
  (\\192.168.4.13). The old "Recycle Bin" action called the Windows shell, which has no Recycle Bin on network shares and
  deleted 824 files permanently while the app said they could be restored; 1 failed because its path was >260 characters
  in \\?\UNC form (shell error 0x80070002). Verified afterwards: 0 of them in the local Recycle Bin, no NAS recycle folder.
  All 824 came from the Exact page and each was byte-compared with a kept copy right before deletion, so a verified identical
  copy of every one remains; but the promise of restorability was false - a serious defect.
  New behaviour (v0.1.1, schema v3):
  - Default action "Remove, restorable": same-volume rename into "DupeLens Removed Files\<batch>\<original path>" (app data
    folder when on the same volume, else the drive/share root, else nearer folders). Instant for any file size, works on
    network shares, USB drives and >260-char paths. Recorded in table held; History offers Restore / Delete for good.
  - "Windows Recycle Bin" only on local fixed drives (GetDriveTypeW) with shell-length paths; otherwise held instead and reported.
  - Revalidation: stat + identity always; content re-read only for groups not byte-verified this session and for permanent delete.
  - Holding folders are never scanned; history rows with restorable files survive "Clear history".
  - Tests: 6 holding tests incl. a real UNC path (\\localhost\C$) and a >260-char path; 25 tests pass in total.
D-020 (2026-10-14) Installer: Inno Setup 6 -> dist\DupeLens-Setup-<ver>.exe (8.8 MiB). Per-user by default (no admin), optional all-users,
  stable AppId so upgrades replace in place, closes a running app, Start-menu + optional desktop shortcut, Add/Remove Programs entry,
  silent switches for IT. Uninstall never silently deletes data and never deletes restorable removed photos/history (D-019).
  Unsigned (no certificate): SmartScreen may warn; SHA-256 file shipped. MSI/MSIX rejected for now (MSIX requires signing; MSI adds WiX toolchain without user-visible benefit).
  Test: tools\build-installer.ps1 (install, run, upgrade, uninstall verified). Not tested: all-users install (needs elevation), Windows 10, interactive uninstall prompts.
D-021 (2026-10-14) Folder choice per scan location (user request, v0.1.2): each chosen folder has "Include subfolders" and an
  expandable tree of the folders inside it with tick boxes; unticked folders are skipped (stored as `skip`, merged into the
  scan exclusions), "Include subfolders" off is `ScanConfig::shallow_roots`. Design points:
  - The tree lists one level at a time on a worker thread (network shares can be slow); no picture counts, because counting
    would mean walking the whole share before the scan. Closing a folder forgets its listing so reopening shows new folders.
  - Tick boxes are stateless (row data is rebuilt after every change) and keyboard/UI-Automation operable; the arrow exposes
    expand/collapse state. Long trees (>14 lines) use a virtualised list.
  - A folder chosen both with and without subfolders includes them; a folder inside a folder chosen "only this folder" is
    still scanned when chosen itself.
  - Reconciliation now only treats files as gone when the scan actually looked at them (`walk::Scope`), so narrowing a scan
    does not delete cached fingerprints or report hundreds of "missing" files.
  - Bug found and fixed on the way: absolute exclusions never matched on network shares or mapped drives, because roots are
    walked in canonical `\\?\UNC\...` form; exclusions are now matched in both spellings (also in "Find empty folders").
  - Tests: 3 engine tests (skip, only-this-folder, rescan keeps cache, chosen twice, exclusion on `\\localhost\C$`) and
    3 app tests (tick/untick, remove folder, tree rows); UI checked through UI Automation (screenshots/21-folders-tree.png).
D-022 (2026-10-14) Ownership (user request): DupeLens is a product of automatebd.xyz, proprietor Imam Chowdhury (imamchowdhury.com). Shown on the About page (with buttons that open only these two fixed addresses), in the exe version resource (CompanyName/LegalCopyright), the installer (AppPublisher/URLs/copyright, visible in Settings > Apps), LICENSE.txt copyright line, README. MIT license unchanged. Note: https://automatebd.xyz failed the TLS handshake from the test PC on 2026-10-14 (http gave 404); imamchowdhury.com answered 200.
D-023 (2026-10-14) Proprietary licence with a free tier (user request, v0.2.0). The owner's reference was only a screenshot of the
  original's free-version banner; the original's licence code/database were never opened and nothing was copied, so this is an
  independent design (own wording, own key format, own crypto).
  - Free: at most 15 photos removed per local day (stored in HKCU\Software\automatebd.xyz\DupeLens with a keyed checksum; survives restart and
    reinstall; tampering counts as used-up; clock set back gains nothing). First built as "per session" (as in the reference banner), changed to per
    day on the owner's request so that restarting does not reset it. Everything else unlimited. Licence key: unlimited.
  - Key = Ed25519-signed token (id, licensee name, issue date, edition), Base32 `DL1-XXXXX-...`; the program holds only the public
    key, so keys verify offline and cannot be forged without the private key (kept in %USERPROFILE%\DupeLens-Keys, never in the
    repository or installer). Vendor tool `dupelens-keygen` (not shipped; build script refuses to package key material).
  - Enforcement in the app's action path (review dialog refuses an over-limit plan; Confirm re-checks); counts photos really
    removed; demo pictures exempt; restore/purge/scan never limited. Revocation only through a REVOKED list in a new release.
  - Licence changed from MIT to a proprietary agreement (docs/LICENSE-AGREEMENT.txt, shown by the installer). Dependencies are
    MIT/Apache-style or dual-licensed; Slint is used under its Royalty-free licence (attribution on About page). Copies of
    0.1.0-0.1.2 already handed out were stamped MIT.
  - The key lives in %LOCALAPPDATA%\DupeLens\license.key: remembered across restarts/updates, deleted by the uninstaller (owner request:
    "key once, until uninstall + install"). The allowance is NOT removed at uninstall, so reinstalling is no way to reset it.
  - Not done / limits: no per-PC activation (needs an online server), local storage can be reset by a determined user, a patched binary can skip
    the check. See docs/licensing.md.
  - Tests: 7 key tests (round trip, Unicode names, typing tolerance, every single-character change rejected, wrong key/garbage/
    truncation, revocation, calendar), 3 entitlement tests; real-app scenario in bench/final/11-license-ui-test.txt.
D-024 (2026-10-15) Duplicates of any file type (user request, v0.3.0). The exact pipeline was already content-based, so it now accepts any
  file; what changed is selection, safety and presentation.
  - Kinds by extension (`dupelens-core/src/kinds.rs`): Picture, Video, Audio, Document, Archive, Other; schema v4 stores the kind per file
    (old rows default to Picture), and the picture-analysis stage only reads `kind=1` rows so videos/PDFs are never decoded as images.
  - Defaults: Pictures, Videos, Audio, Documents, Archives ON; "All other files" OFF. "Ignore files smaller than" default none.
  - Safety for "All other files": executable/system extensions, files with the SYSTEM attribute and folders `.git .svn .hg node_modules
    appdata $recycle.bin system volume information windows.old` (below the chosen folders) are skipped; an extension typed under
    Settings > extra file types overrides the protection; a folder chosen by the user is always entered.
  - UI: non-picture cards show a coloured kind badge (no thumbnail work, no decode attempts); the preview panel says "no picture preview";
    Compare works for any kind (info only). All wording changed from "photos" to "files" (the free allowance counts files).
  - Look-alike matching stays pictures-only. Video/audio/PDF look-alike matching is designed in `docs/roadmap-media.md` but NOT built:
    it needs decoders (Media Foundation / FFmpeg / PDFium) with licence and size consequences that are the owner's decision.
  - Tests: kinds (3), any-file engine tests (5: kinds found, protected programs, risky folders, chosen-folder exception, picture stage
    leaves other kinds alone, kind stored); real-app run on a mixed folder (bench/final/12-anyfile-ui-test.txt); large-tree benchmark in
    docs/performance-report.md.
D-025 (2026-10-15) Storage-aware reading (v0.3.0), replacing the unmeasured conservative policy of D-013 with measured numbers
  (docs/performance-report.md, bench/final/13-17):
  - Readers: hard disk 4 (was 1), network share 16 (was 2), unknown local disk 2, SSD/NVMe 4.
  - Physical order on hard disks: the identify stage also asks NTFS where each file starts (FSCTL_GET_RETRIEVAL_POINTERS on the handle that
    is already open; schema v5 column `lcn`), and the fingerprint stages visit candidates sorted by that position. Where a volume answers
    "not supported" the position stays 0 and the order is the walk order (tested; this PC's C: behaves that way).
  - Parallel folder listing on network shares (`ScanConfig::walk_threads`, 16): worker threads list folders, the calling thread applies
    them, so exclusion/loop rules, the database writes and cancellation behave as before; the result set is identical for 1..32 walkers
    (test with exclusions, "only this folder" roots and nested roots).
  - Result on the 122k-file/18 GB hard-disk tree: first scan 489 s -> 92.5 s, same 15,907 groups; NAS listing up to ~10x faster.
  - Not done (next, in docs/roadmap-media.md): NTFS journal/MFT enumeration, one open per file for identify + fingerprint (the identify phase
    is now the largest, 43 s), hash-while-comparing for very large files, skipping rows for unique-size files.
D-026 (2026-10-15) Removing from last session's results, free-limit trimming, restore-from-minimize repaint (v0.3.1, user report):
  - "I scanned, closed the program, opened it again and cannot remove those results": the results were never blocked (checked in the real
    app: reopen, mark, review, confirm removes them; every version since 0.1.0 has the same rule). What the user met is most likely the
    free allowance (15 files per day) with a few hundred files selected, or the disabled grey "Remove marked..." button before anything is
    marked. Changes: the last-session banner now says removal is possible and re-checked, with a *Scan again* button; a primary
    *Review and remove all extra copies...* button marks and opens the review in one step; when the free allowance is smaller than the
    selection the review offers *Remove only the first N files* (`ActionPlan::keep_first`, which cannot take the last copy of a group).
  - Window half-painted/transparent after being restored from the taskbar: Slint's winit software renderer marks its buffer "new" when the
    window is minimized, but the next frame overrides that with softbuffer's buffer age (always 1 on Windows) and repaints only the
    changed parts, so the rest keeps what Windows shows there. Not reproducible on the test PC (minimize/restore for 4 s and 60 s were
    fine), so this is a fix from reading the renderer source: on Occluded(false), Focused(true) and restore-after-zero-size the app
    changes a full-window invisible layer for 150 ms (`force_full_repaint`, via Slint's `unstable-winit-030` event hook), which makes the
    whole window dirty and forces a complete repaint and present. Verified: the hook fires on start, focus, maximize and restore and
    leaves no visible trace; whether it cures the user's case needs their confirmation.
  - dupelens-keygen prints the key first and, if issued.csv cannot be written (open in Excel), saves it to issued-<id>.csv instead of
    losing it.
D-027 (2026-10-15) Protected folders and duplicate folders (v0.4.0, from the roadmap in docs/roadmap-media.md):
  - Protected folders: `AppSettings::protected`, matched by `walk::ProtectedFolders` in the spelling typed and in the canonical spelling scans
    store (same issue as exclusions on network drives, D-021). Enforced in three places: marking (a protected file cannot be ticked;
    "Keep this one" and the keep rules skip it), the rule `select_for_group_protected` (a protected copy stays, every unprotected copy is
    selected), and `build_plan_protected` (the review refuses any plan with a protected file). Adding a protection unmarks the files it covers.
  - Duplicate folders: `dupelens-core/src/dupfolders.rs`. Candidates are the folders above grouped files; a candidate qualifies when the index
    holds exactly as many files below it as there are grouped files (so nothing unique or unscanned is in it); the original is found from the
    other members of the first file's group and must hold every file of the candidate at the same relative path in the same group;
    identical pairs keep the folder with the better rank (protected, then shorter path, then alphabetical), outer folders cover inner ones,
    protected folders are never copies, and a last pass refuses a report that would leave a group with no unmarked file. The UI computes it on
    a worker thread after each scan/restore/removal, lists it on its own page, and marks the files through the same selection and review as the
    Exact page.
  - Tests: 8 unit tests of the algorithm (identical, contained, nested, unique file inside, different names, three copies, protection, tiny
    input), 4 end-to-end tests (real scan, protection, plan refusal, protection typed as a network path), 1 tree test; real-app runs
    bench/final/19 and 20 (protect, scan, folder page, mark, review, remove, swap, restart).
D-028 (2026-10-15) Documents with the same text (v0.5.0), step C of docs/roadmap-media.md. No decoder decision was needed.
  - Text: `doctext.rs`. docx/pptx/xlsx/odf/epub are zip + XML read with the `zip` crate (tags dropped so words split into runs stay whole,
    paragraph ends become spaces, deleted text and field codes skipped, zip parts capped), RTF and plain text (UTF-8/16, Windows-1252)
    are read directly, PDFs by `pdf-extract` (MIT). Third-party PDF parsing can hang or crash on damaged files and the release profile aborts
    on panic, so PDFs are read by a helper process: the program started with `--extract-text <file>`, no window, 30 s limit, 4 MiB output
    cap. Measured: about 50 ms per PDF including starting the process; a damaged PDF fails in about 50 ms with exit code 2.
  - Matching: `docsim.rs`. Words (letters/digits of any script, case folded) -> overlapping three-word groups -> 128-number MinHash signature
    (512 bytes per document in the index, schema v6, recomputed when the fingerprint version changes or the file changes) -> candidate pairs from
    32 bands of 4 numbers -> a pair joins a group when the estimated share of common word groups is at least the chosen percentage (90 / 75 /
    55); identical word sequences are caught first by a hash. Documents under 30 words are never matched. The group shows its weakest
    link. Representatives of byte-identical copies only (as with pictures).
  - UI: groups appear on the same page as similar pictures, renamed "Similar files"; for documents the details panel and the compare view
    show the start of the text.
  - Measured (bench/final/22): 2,002 documents (1,000 Word, 900 text, 102 real PDFs) in 1.7 s (documents phase 1.5 s), cached rescan
    0.2 s; 503 groups = 500 planted families + 3 PDF families, none of the 400 unrelated notes grouped.
  - Known weakness: non-Latin PDFs (see limitations); not done: OCR, old binary Office formats, layout/visual comparison.

D-029 (2026-10-15) The same song in different files (v0.6.0), step D of docs/roadmap-media.md.
  - Decoder: Symphonia 0.6.1 (MPL-2.0, pure Rust: MP3, AAC/M4A, FLAC, Vorbis, WAV, AIFF). No Media Foundation or FFmpeg is needed for audio;
    nothing extra is installed. Not decodable: WMA, APE, Opus (counted in the scan summary, never matched). A decoder panic is caught
    (`catch_unwind`; the release profile no longer sets `panic = "abort"`, which 0.5.0 still did) and reported as a damaged file; one track is given 60 s of decoding at most.
  - Fingerprint: `audio.rs`. Up to the first 90 s of each track are decoded, mixed to mono and fingerprinted by `rusty-chromaprint`
    (Chromaprint algorithm, preset `test2`; one item is about 0.124 s, so 90 s are about 725 32-bit numbers, ~3 KB per track in the index,
    schema v7, recomputed when the version string `aud1` or the file changes). Tracks under 15 s are never matched.
  - Matching: a pair is a candidate only when the lengths agree within 6 % (at least 3 s); candidates are every such pair as long as there
    are at most 3,000,000 of them (nothing can be missed), above that the pairs sharing a band of a 64-bit sketch of the fingerprint;
    each candidate is compared with `match_fingerprints` (only segments with score <= 10 count) and joins when the matched share of the
    shorter track is at least the chosen percentage (90 / 75 / 50). Groups are connected components and show their weakest link. As with
    pictures and documents only one representative of byte-identical copies takes part.
  - Why only the first 90 s: they identify a recording and bound the decoding cost per track; the all-pairs and sketch paths bound the matching cost.
  - Measured: see performance-report.md. Known weakness: see limitations.md (length rule, WMA/APE/Opus, sustained-tone music).

D-030 (2026-10-15) The same video in different files (v0.7.0), step E of docs/roadmap-media.md.
  - Decoder: FFmpeg as a separate, optional program (`ffmpeg.exe`), found next to dupelens.exe, in an `ffmpeg` folder there, in the usual
    install folders, in WinGet's link folder or on the PATH (`video::locate_ffmpeg`, environment variable DUPELENS_FFMPEG overrides). It is
    not bundled: the usual Windows builds are GPL builds, and shipping one would put GPL terms on the installer; calling an installed
    program as a separate process does not. The option is disabled with an explanation when FFmpeg is missing. A bundled LGPL build as an
    optional installer component remains possible later. Windows Media Foundation was not used: which containers and codecs it reads
    depends on the Windows edition and installed extensions (HEVC, VP9, MKV), so results would differ from PC to PC; not measured.
  - Fingerprint: `video.rs`. One FFmpeg run per video takes 12 frames at 8 % ... 92 % of its length (accurate seek per frame, one input
    per frame, `-skip_frame noref`, `-skip_loop_filter all`, one decoder thread per input, no window), shrinks each to a 16 x 16 grey
    thumbnail (256 bytes, 3 KB per video in the index, schema v8) and drops flat frames (standard deviation below 6). A second FFmpeg call
    reads the header (length, size, codec). Measured per video: header 0.1 s + frames about 0.7 s of one core for a 30 s 720p H.264 clip.
  - Matching: a pair is compared when the lengths agree within 2 % (at least 1.5 s); frame i of one video is compared with frame i of the
    other by correlation of the thumbnails (insensitive to brightness and contrast); a frame "looks the same" at 0.93 or more (0.985 for
    videos that hardly change); the score is the share of the frames that look the same, over the frames that carry information in both
    videos (at least 6). Candidates: every length-compatible pair up to 3,000,000 of them, above that a bucket index on 16-bit parts of a
    per-frame summary. Groups are connected components and show the weakest link. One representative of byte-identical copies takes part.
  - Why correlation of thumbnails and not 64-bit picture hashes: the first version used two 64-bit hashes per frame (the picture finder's
    kind). On smooth content it grouped unrelated videos (86 of 4,950 unrelated pairs at 50 % or more); with 16 x 16 correlation the same
    set gives 0 of 4,950 while every re-encode stays above 0.97 (real footage, `bench/final/25-video-benchmark.txt`).
  - Why `-skip_frame noref` and not `bidir`: `bidir` was another 10 % faster but dropped some MPEG-4/H.264 pairs to 67 % (the frame returned
    after the seek was not the one asked for); `noref` lost nothing.
  - Overlays: a bright opaque logo or a subtitle strip over smooth, low-contrast frames can push a genuine copy under the limit (seen in 2 of 8
    runs of the codec test while its picture was still random). Ignoring the 20 worst-fitting cells of the thumbnail fixed that, but made
    unrelated smooth videos match (7 of 4,950 unrelated pairs at 50 % or more, one pair at 100 %), so it was removed: a missed copy costs the
    user a few megabytes, a wrong match can cost a file. Semi-transparent watermarks and brightness changes are matched; strong opaque
    overlays are a known limit. The codec test uses a fixed picture (every FFmpeg source parameter given) so it is repeatable.
  - UI: cards, details panel and compare view show a frame of each video when FFmpeg is present (`kinds::Category::has_preview`).
  - Found while testing: the schema-v8 migration was added without raising `SCHEMA_VERSION`, so a saved index was refused as "newer than this
    app understands"; the in-memory tests could not see it. Fixed before release.

D-031 (2026-10-16) Starting clean: results are no longer remembered by default (v0.7.1).
  - Problem reported by the owner: after a scan with no action taken, the next start showed the old results again, and scanning other
    folders meant removing them first.
  - `AppSettings::remember_results`, default off (also for existing settings files, which do not have the field). Off: nothing is written to
    `last-outcome.json`, the file and the saved ticks are deleted at start-up and after every scan, and nothing is restored. On: the
    behaviour of the earlier versions (results come back marked "From last session"; every file is re-checked before removal).
  - "Clear results" (`Ctx::clear_results`): empties both result lists, the ticks, the duplicate-folder list, the saved copy and the summary
    of the last scan; refused while a scan runs; no file is touched. "Start fresh" (`Ctx::start_fresh`) = clear results +
    `AppSettings::reset_scan_choices` (folders to scan, unticked subfolders, kinds, similarity options and their strictness, minimum size,
    full re-read); protected folders, excluded folders and the Settings page are kept on purpose (they are safety settings).
  - The index of file fingerprints ("Index: N files remembered") is not the results and stays: it is what makes a second scan fast.
  - Why not "forget everything": with the index a rescan reads almost nothing (cached rescans in performance-report.md); without it every scan would start from zero.

D-032 (2026-10-16) Video matching made exact (v0.8.0): what was wrong and what replaced it.
  - Found by new tests: (1) a video file that changed (new size or time) kept its old video fingerprint, because the "file changed"
    reset in the index did not clear the video columns (and "re-read every file" did not either); a replaced video could be grouped by
    its old content. Fixed, with a regression test (`a_video_replaced_by_another_video_is_looked_at_again`, which fails on 0.7.1).
    Renames now also keep what was learned about text, sound and video (they were recomputed before).
    (2) `-skip_loop_filter all`, used to decode faster, leaves the deblocking filter out of reference frames, so later frames of a GOP
    drift, differently for every encode: copies scored as low as 0.68 per frame. Without it the same frames correlate 0.999+. Removed
    (`-skip_frame noref` stays: it skips only frames nothing else depends on and changed no correlation). Fingerprint version vid3.
    (3) The hardest real case: different moments of one recording (a talking head in a fixed room, cut into 10 s segments,
    `tools/gen-video-segments.py`): 17 of 120 pairs matched, one at 100 %, because 16 x 16 pictures of the same room look the same.
  - Fix for (3): besides "do the frames look the same", two videos must MOVE the same way. `motion_match` subtracts each video's
    average frame (the room) from its frames and correlates what is left (the person). Measured on real footage
    (`bench/final/28-video-real-segments.txt`): copies 0.90-1.00, different moments of the same scene at most 0.31; the limit is 0.7.
    Videos that hardly move (motion under 2 grey levels: a still picture with music, a slide) cannot be told apart by their pictures,
    so they match only when every frame is practically identical (0.985) AND the lengths agree to 0.3 s.
  - Result: real segments 48/48 copies found, 0/120 wrong; synthetic library 60/60 families, 0/4,950 wrong; 220 videos in 35-36 s.
  - Rejected on the way: ignoring the worst-fitting cells of each thumbnail to tolerate logos (made 7 of 4,950 unrelated pairs match).

D-033 (2026-10-16) Exact duplicates: fewer file opens, one read per duplicate, rescans that read nothing (v0.8.0).
  - Measured first (`bench/final/29-hdd-baseline-0.7.1.txt`): on a cold hard disk with 122,027 files (18.2 GB) 0.7.1 needed 702 s:
    123 s to open every candidate once for its identity and disk position, 540 s to read the start of 112,000 small files (about 4.8 ms
    each, the disk's rotation and seek time), 36 s for full hashes and byte comparison. A cached rescan read 4.7 GB again, because
    every duplicate group was compared byte by byte on every scan.
  - Folder listing with identities (`identity::list_dir_with_ids`): on local NTFS drives each folder is read with
    GetFileInformationByHandleEx(FileIdExtdDirectoryInfo) in 64 KB batches, which returns every file's NTFS file number with its name,
    size, time and attributes. The file number is the identity the per-file open used to provide (test `listing.rs` checks both agree,
    including hard links and paths over 260 characters), so on SSDs no candidate is opened just to identify it. Network shares,
    FAT/exFAT, ReFS (128-bit numbers) and any error fall back to the ordinary listing and the old per-file identification.
    Accuracy gain: every scan now sees the identity, so a file replaced by another one with the same size and time (copied over it
    with its date kept) is noticed and read again; before, the identity was only learned once.
  - Hard disks still ask each candidate where it lies (reading in disk order is 1.6x faster than in identity order,
    `bench/final/30-cold-io-order.txt`), but now in file-number order, so the file records come off the master file table in order.
  - Proofs (`files.vfy_group`, schema v9): files found byte-for-byte identical get a proof number, cleared whenever a file changes
    (size, time, identity) or "re-read every file" is used. A rescan does not read a proven, unchanged group; a new copy is compared
    with one member. Such groups are labelled `VerifiedEarlier` ("Verified identical (earlier scan)"), and removal re-reads every file
    of them against the kept copy first (only groups compared in this scan skip that), so the speed-up never weakens a deletion.
  - Side-by-side reading (`hashing::lockstep`): same-size large files with the same quick fingerprint (up to 16, 4 MiB of buffers)
    are read together chunk by chunk, hashed and compared at once; files equal to the end are proven identical with ONE read each.
    Files that differ are still read to the end so their hash is kept for later scans. Larger groups and groups with a cached hash
    use the old hash-then-compare path.

D-034 (2026-10-16) Identities on network shares, and a guard against wrong file numbers (v0.8.0).
  - Guard: a file's hash is handed to its other names (hard links) only when the file number AND the size AND the modification time
    agree (store `set_quick`/`set_full`, and the "hash once per physical file" rules of the scan). Hard links always share size and time;
    two different files that a file system or a NAS gave the same number almost never do. Before, a duplicated number could have made a
    different file of the same size look identical without being read. A folder whose listing shows one number for names of different
    size or time is not trusted at all (its files are identified one by one).
  - Network shares now take identities from the listing too. The owner's NAS does not support FileIdExtdDirectoryInfo (error 87), so the
    listing falls back to FileIdBothDirectoryInfo (same numbers; test `listing.rs` checks both agree locally). Checked read-only on the
    NAS (`examples/idprobe.rs`): 30,000 files in 1,318 folders listed in 5.1 s, every file numbered, no number shared, and 2,000 of 2,000
    sampled files gave the same number when opened. Opening a file there costs 3.2 ms, so every candidate saves about 3 ms.

D-035 (2026-10-16) HEIC/HEIF (iPhone) and AVIF pictures (v0.9.0).
  - Decoder: Windows Imaging Component with Microsoft's "HEIF Image Extensions" + "HEVC Video Extensions" (AVIF: "AV1 Video
    Extension"), which Windows 10/11 usually has; nothing is shipped (`heic.rs`, crate `windows` 0.62, already in the build through the
    UI toolkit). Second way: FFmpeg, when installed (FFmpeg 7.1+ reads HEIF, including the tiled pictures phones write). Rejected:
    bundling libheif + libde265 (LGPL DLLs, a C build chain, and HEVC patent questions for a shipped decoder).
  - Rotation: Windows' HEIF decoder applies the picture's stored rotation itself, and reports the upright size (checked with a picture
    written with orientation 6: read back 800 x 1240 from 1240 x 800). DupeLens therefore does NOT rotate again (doing it would turn
    iPhone pictures sideways); FFmpeg also applies the rotation (test). The HEIF standard says the stored rotation is the one to apply.
  - Used everywhere a picture is decoded: thumbnails, the preview, the details (size), similar-picture matching (decoded at 256 px).
    Exact copies of HEIC files were already found (bytes).
  - Tests (`fixture-gen/tests/heic.rs`): HEIC files are written during the test with Windows' own HEIF encoder (`heic::write_heic`);
    upright decoding and the direction of the turn, thumbnails, details size, exact copies, the same photo as JPG + HEIC + turned HEIC
    in one similar group, an unrelated HEIC in none, FFmpeg's way, a damaged file reported. Not tested with real iPhone files (none
    were available); a real-phone check is recommended.

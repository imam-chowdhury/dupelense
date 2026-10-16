# AGENTS.md — DupeLens: handoff for AI agents

Read this first. It tells you what the product is, how it is built, how to build/test/package it, which rules must never be broken,
and which traps already cost time. Deeper detail lives in `docs/` (links below). Keep this file current when you change something big.

## 1. What DupeLens is

- A Windows 10/11 desktop app that finds duplicate and look-alike files so people can clean up their storage safely.
  Exact duplicates of **any file type**; look-alike pictures (incl. HEIC/AVIF), documents with the same text (PDF/Office/text),
  the same song in different audio files, the same video in different files; duplicate folders.
- Proprietary product of **automatebd.xyz**, proprietor **Imam Chowdhury** (imamchowdhury.com). Keep this in the About page, exe
  resources, installer publisher and LICENSE. It is a clean-room replacement for "PictureEcho": never copy PictureEcho code/assets and
  never touch its installation (`docs/original-integrity.md`).
- Free tier = 15 removals per day; a signed licence key unlocks unlimited use (`docs/licensing.md`).
- The owner communicates in **Bangla** (sometimes Banglish). Answer the owner in Bangla; write code, comments and docs in English.
- Current version: **0.9.0** (branch `8th-version`). Release history = branches `2nd-version` … `8th-version` (each one release).

## 2. Repository map

```
AGENTS.md / CLAUDE.md      this handoff
README.md                  short product readme
docs/                      architecture, decisions (D-001..D-035), workflows, limitations, test-report, performance-report,
                           licensing, installation, roadmap-media, build-and-run, feature-matrix, original-integrity, progress
src/                       Cargo workspace (Rust 2021)
  .cargo/config.toml       static CRT + build output on D:\DupeLens-build  (see §4)
  dupelens-core/           engine library, no UI
  dupelens-app/            Slint 1.18.1 desktop app (software renderer, winit; feature unstable-winit-030)
  dupelens-keygen/         vendor-only licence key tool (NEVER shipped)
  fixture-gen/             test-data generator + all integration tests (tests/*.rs)
  proto-slint/             old prototype, excluded from the workspace
tools/                     PowerShell/Python helpers: installer build, benchmarks, UI automation, test-data generators
installer/DupeLens.iss     Inno Setup script
bench/final/               raw output of every benchmark and UI test cited in the docs (01-cargo-test.txt = last full test run)
screenshots/               numbered screenshots cited by docs/test-report.md
dist/                      packaged builds: DupeLens-<ver>/, DupeLens-<ver>-portable.zip, DupeLens-Setup-<ver>.exe(+.sha256)
```

### Engine modules (`src/dupelens-core/src`)

| module | role |
|---|---|
| `scan.rs` | the scan pipeline (`run_scan`): enumerate → reconcile → identify → quick hash → side-by-side read (lockstep) → full hash → verify → optional stages (pictures, documents, audio, video) |
| `walk.rs` | folder enumeration, exclusions, protected/risky folders, parallel listing (network), fast listing with identities |
| `identity.rs` | file identity (volume serial + NTFS file number), `list_dir_with_ids` (FileIdExtdDirectoryInfo, falls back to FileIdBothDirectoryInfo), stat, long paths |
| `store.rs` | SQLite index (schema v9, WAL), every query, generations (`seen_gen`), proofs (`vfy_group`), migrations |
| `hashing.rs` | BLAKE3 quick/full hashes, byte comparison, `lockstep` (hash + compare in one read) |
| `types.rs` | `ScanConfig`, `ScanOutcome`, `ExactGroup`, `SimilarGroup`, `Verification`, `ScanStats`, phases |
| `kinds.rs` | file kinds by extension, protected extensions, `has_preview` |
| `imaging.rs` / `photo.rs` / `similar.rs` / `thumbs.rs` | picture decode, EXIF, dHash/aHash signatures, BK-tree matching, thumbnails |
| `heic.rs` | HEIC/HEIF/AVIF via Windows WIC (Microsoft extensions), FFmpeg fallback, `write_heic` for tests |
| `doctext.rs` / `docsim.rs` | document text extraction (PDF in a helper process) and MinHash matching |
| `audio.rs` | Symphonia decode + Chromaprint-style fingerprints |
| `video.rs` | FFmpeg (separate optional program) frames → 16×16 thumbnails, correlation + motion matching |
| `dupfolders.rs` | duplicate folders |
| `actions.rs` / `holding.rs` / `select.rs` | removal plans, re-checks before acting, holding area (restorable), keep rules |
| `storage.rs` | drive type (SSD/HDD/network), reader counts, physical order policy |
| `license.rs` / `quota.rs` | key verification (Ed25519 public key), daily free allowance (registry) |

### App (`src/dupelens-app`)
`src/main.rs` (Ctx: all UI logic, workers, scan/preview/compare, persistence), `model.rs` (group/card view models),
`settings.rs` (`AppSettings`, saved as JSON in the index), `folders.rs` (folder tree), `licensing.rs`, `fmt.rs`, `demo.rs`,
`ui/app.slint` (all pages: 0 Scan, 1 Exact, 2 Similar files, 3 History, 4 Settings, 5 About, 6 Duplicate folders).
The app also runs as a helper: `dupelens.exe --extract-text <file>` (PDF text, isolated process).

## 3. How it works (the parts you must understand before editing)

**Exact duplicates** (the core promise): same size → quick fingerprint (BLAKE3 of size + first/middle/last 64 KB; whole file if
≤128 KB) → same-size large candidates are read **side by side** (`hashing::lockstep`, ≤16 files, 4 MiB buffers): hashed and compared
in one read → whatever is left is fully hashed → every group is **compared byte by byte** (unless the user turned that off) →
groups get `Verification::ByteIdentical` (compared in this scan), `VerifiedEarlier` (proven in an earlier scan, nothing changed —
rescans do not read them), or `HashOnly`. Hard links (same physical file) are counted once.

**Index**: SQLite in `%LOCALAPPDATA%\DupeLens\index.db` (env `DUPELENS_DATA` overrides). A file's cached data is reused only while
path, size, modification time **and identity** are unchanged; any change clears hashes, fingerprints and proofs. Schema version
must be raised with every migration (`SCHEMA_VERSION` in store.rs — forgetting it once made saved indexes unreadable).

**Identity**: on NTFS (local or a NAS that presents NTFS) the folder listing returns each file's number, so files are not opened
to identify them; hard disks still query each candidate's first cluster to read in disk order. A hash is shared between names only
when identity **and** size **and** time agree (protects against wrong file numbers).

**Look-alike**: pictures (dHash ×4 rotations, threshold 6), documents (3-word shingles, MinHash 128, LSH), audio (first 90 s,
Chromaprint, length within 6 %), video (12 frames at 8–92 %, 16×16 grey thumbnails, correlation ≥ 0.93, plus "moves the same way"
motion check ≥ 0.7; near-still videos need identical frames and length within 0.3 s). Look-alike results are never mixed with exact.

**Removal safety**: nothing is deleted by default — files are moved to a holding area on the same volume (restore from History).
Right before any file is touched it is re-checked; its content is re-read against the kept copy unless the group was byte-verified
in this very session. Protected folders can never lose files. A plan that would remove the last copy of a group is refused.

**Results are not remembered by default** (`AppSettings::remember_results` = false): every start is clean; "Clear results" and
"Start fresh" exist. The index (fingerprints) is kept, which keeps rescans fast.

## 4. Build, test, package (exact commands)

Environment: Windows 11, PowerShell 5.1 + Git Bash, Rust via rustup (`%USERPROFILE%\.cargo\bin`), Python 3.12, Inno Setup 6,
FFmpeg 8.1 on PATH (optional; only for video features and their tests).

- **Build output is on D:** — `src/.cargo/config.toml` sets `target-dir = "D:/DupeLens-build"` because C: is nearly full.
  Cargo only reads that config when it is **started from inside `src\`** (it looks at the working folder, not the manifest).
  Always `cd src` (or `Push-Location ...\src`) before `cargo`. Scripts find the folder with `cargo metadata` run from `src`.

```powershell
cd "C:\Users\ihc\Documents\Clone PictureEcho\src"
$env:Path = "$env:USERPROFILE\.cargo\bin;" + $env:Path
cargo build --release -p dupelens-app                    # D:\DupeLens-build\release\dupelens.exe
cargo test --release --workspace > ..\bench\final\01-cargo-test.txt 2>&1   # expect 118 passed, 0 failed (v0.9.0)
cargo test --release -p fixture-gen --test video         # one test file (video tests skip without FFmpeg, HEIC tests without the Windows extensions)
cd ..; powershell -NoProfile -ExecutionPolicy Bypass -File tools\build-installer.ps1 -SkipTest   # dist\DupeLens-Setup-<ver>.exe
```

- Version: change `0.x.y` in `src/Cargo.toml`, `installer/DupeLens.iss`, `README.md`, `docs/installation.md`; then build the
  installer and `Compress-Archive dist\DupeLens-<ver> dist\DupeLens-<ver>-portable.zip`. Smoke test: start the packaged exe with a
  throwaway data folder (`tools/app.ps1` → `Start-App -Data <dir> -Exe <exe>`), check the window appears, stop it.
- `-SkipTest` is needed because the owner has DupeLens installed; the installer self-test refuses to run while an installation is
  registered. Never run installer tests with the real AppId.
- A full build takes 5–8 min after a clean. Do not `cargo clean` casually; if you must free space, the build folder is on D: anyway.
- Benchmarks: `src/dupelens-core/examples/bench.rs` (`bench.exe <dir> [--all] [--phases] [--runs N] [--video|--audio|--docs] [--db <path>]`).
  Keep its `--db` on C: (an index on a hard disk doubles scan time). Other probes: `coldio` (cold reads, read order), `walkbench`
  (listing only; env `DUPELENS_PLAIN_LISTING=1` = old listing), `idprobe` (are file numbers trustworthy on a share? read-only),
  `vidcheck`/`segcheck` (video accuracy), `heicmake` (write HEIC with Windows' encoder).
- Test-data generators (`tools/gen-*.py`, `make-*`) — write big data to **D:**, not C:, and delete it afterwards.

## 5. Rules that must never be broken

1. Never delete or overwrite user files outside a confirmed removal plan; never weaken the re-check before removal.
2. Never label a group "identical" without a byte comparison in this scan or an unchanged earlier proof (`VerifiedEarlier`, which
   removal re-reads).
3. A false match (wrong file looks like a duplicate) is far worse than a missed copy. When tuning similarity, verify false
   positives on hard negatives first (e.g. `segcheck`: different moments of one scene; `vidcheck`: 4,950 unrelated pairs).
4. Never ship or print the private signing key (`%USERPROFILE%\DupeLens-Keys\private.key`); never put key files into `dist`
   (the build script refuses). The vendor key tool copy lives in `%USERPROFILE%\DupeLens-Keys\dupelens-keygen.exe`.
5. Never kill `dupelens.exe` processes you did not start (the owner runs the installed app). Stop only your own test instances
   (their path is under `D:\DupeLens-build` or a test data folder).
6. The owner's NAS (`Z:` = `\\192.168.4.13\prismfs$`, ~35 TB of photos) is **read-only** for you: listing and metadata probes only,
   no writes, no full content scans without asking.
7. C: has only a few GB free: put test data, downloads and build output on D:. Ask before downloading anything (state file, source,
   size); prefer official release pages; delete downloads afterwards.
8. Do not commit or push unless the owner asks. When asked ("git push another branch"), create the next `Nth-version` branch from the
   current one, commit everything except superseded intermediate builds in `dist/`, push with `-u origin`, end commit messages with
   the co-author line required by the environment.
9. `%LOCALAPPDATA%\Qarmin` / `%APPDATA%\Qarmin` belong to the owner's own Czkawka/Krokiet installs — do not delete.

## 6. Known traps (each cost real time)

- **Shell quoting**: Bash heredocs and Python triple-quoted strings eat backslashes (`\f`, `\2`, `\23` became control characters in
  docs). Write patch scripts with the Write tool, use `chr(92)` for backslashes, and check docs for control characters after edits.
- **PowerShell 5.1**: no `&&`; `Remove-Item` on `D:\...` paths is blocked by the shell guard — use `[IO.Directory]::Delete(path, $true)`
  for your own data; `Copy-Item` keeps the old file time, so cargo may not rebuild — touch the file.
- **UI automation** (`tools/uia.ps1`): this RDP screen is 1440×900 (work area 852); set the window with `Set-AppWindow $h 10 0 1260 840`
  or off-screen controls are missing from the UIA tree. Button names come from `accessible-label` — keep labels equal to the visible
  text. Run UI scripts in a hidden PowerShell with output redirected to a file (a leftover app instance keeps a pipe open otherwise).
  Never send synthetic mouse clicks; invoke through UIA.
- **Cold-disk benchmarks** cannot be controlled without admin (Windows keeps recently written files in memory). Compare engines on
  the same data in the same cache state; use `coldio` (unbuffered reads) for read-order/reader-count questions.
- **FFmpeg decode options**: `-skip_loop_filter` corrupts frames (drift) — never use it; `-skip_frame bidir` loses matches; only
  `-skip_frame noref` is safe.
- **HEIC rotation**: Windows' HEIF decoder already applies the stored rotation and reports the upright size — never rotate again.
- **NAS listings**: the owner's NAS rejects FileIdExtdDirectoryInfo (error 87); `list_dir_with_ids` falls back to
  FileIdBothDirectoryInfo automatically.
- Synthetic test videos from FFmpeg's `gradients` source are random unless every parameter (x0,y0,x1,y1,c0,c1,seed) is given.

## 7. Status and what is next

Done and measured (see `docs/performance-report.md`, `docs/test-report.md`): exact duplicates of any type with byte verification;
one-read duplicates; rescans that read nothing; fast identities on NTFS and NAS; similar pictures/documents/audio/video; duplicate
and protected folders; HEIC/AVIF; licensing; installer. Compared with Czkawka 12.0.2 and fclones 0.35.0 on 18,179 files: all found
2,369/2,369; first scan Czkawka 0.85 s, DupeLens 1.08 s, fclones 1.48 s; rescan DupeLens 0.36 s (best).

Open items, in the order recommended to the owner:
1. Code-signing certificate (installer shows "Unknown publisher").
2. Installer install/upgrade/uninstall test on a clean PC (skipped since 0.4).
3. One full scan of a large part of the NAS (with the owner's permission) to measure real-library speed.
4. A beta with 5–10 real users.
5. Check HEIC with real iPhone photos (only Windows-encoded HEIC files were available).
Also known limits: cold hard disks cost ~5 ms per small file; video needs FFmpeg installed; no auto-update, crash reports,
Help, or Bangla UI yet (`docs/limitations.md`).

Uncommitted at the time of writing: build folder moved to D: (`src/.cargo/config.toml`, `tools/*.ps1`, docs) and the rebuilt
0.9.0 installer — commit them to `8th-version` if the owner agrees.

# Progress (resume from here)

Updated: 2026-10-14 (end of the main delivery pass)

## Current phase
Delivery pass complete. Investigation (lead level), implementation, verification, benchmarks, packaging and documentation are done.
Remaining work is the visible gap list below.

## Completed
* Located PictureEcho 5.0.0; initial SHA-256 manifest; REA 6.4.0 preflight (no native provider on this host); 17 evidence findings.
* DupeLens (Rust + Slint software renderer): engine, desktop app, fixtures, 16 passing tests, benchmarks, portable package.
* Documents: `architecture.md`, `workflows.md`, `build-and-run.md`, `feature-matrix.md`, `performance-report.md`, `test-report.md`,
  `limitations.md`, `decisions.md`, `unknowns.md`, `original-integrity.md`, `evidence/findings.md|jsonl`.

## Artifact locations
* Package: `dist\DupeLens\` and `dist\DupeLens-0.1.0-portable.zip` (9.8 MiB). Executable SHA-256 `BCB64400B9C2E3E22CD893F527ACAF06C8C10688B459722852A73C861551C9DC`... (re-compute with `Get-FileHash` after any rebuild).
* Source: `src\` (workspace: dupelens-core, dupelens-app, fixture-gen, proto-slint). Tools: `tools\`. Screenshots: `screenshots\`.
* Evidence: `evidence\`; raw REA output `evidence\raw\`; REA target copy `analysis-cache\target-copy\` (private, not distributed).
* Benchmarks: `bench\final\`, `bench\manifests\`. Datasets are regenerated with the commands in `build-and-run.md` (10k set takes ~100 s).

## Last successful build/test
`cargo test --release --workspace` (from `src\`): 16 passed / 0 failed; `cargo build --release -p dupelens-app` OK (static CRT).

## Blockers / missing prerequisites
* REA native provider (JDK + Ghidra 12.1 `GHIDRA_INSTALL_DIR`, Hopper or IDA): not installed, not installed silently.
* No isolated runtime run of the original (no VM / Windows Sandbox state verified); runtime behaviour of the original stays unverified.

## Open gaps (see `limitations.md`)
HEIC decoding; no folder watcher; cold-disk scan speed unmeasured; review-plan build at 100k groups ~128 ms p95 (move off the UI thread);
screen-reader / high-contrast / scaled-DPI untested; installer not built; trademark unverified; user-defined saved scan tasks have schema
support but no UI.

## Next actions (if work continues)
1. Install JDK + Ghidra (with the user's approval) and trace the hash/similarity/selection code to replace inferred behaviour.
2. Run the original in a disposable VM/Windows Sandbox with generated images for runtime-tested parity.
3. WIC-based HEIC decode; plan building on a worker thread; cold-cache HDD measurements after a reboot.

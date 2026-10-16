# Build, test, run

## Requirements

* Windows 10/11 x64. The shipped executable has no external runtime requirement (static CRT; it imports only Windows DLLs).
* To build: Rust stable (developed with rustc 1.99.0, MSVC target `x86_64-pc-windows-msvc`), Visual Studio Build Tools with the
  C++ workload and a Windows 10/11 SDK (needed for the C code of bundled SQLite and for embedding the icon with `rc.exe`).
* Optional for tooling: Python 3 (a few helper scripts), PowerShell 5.1.

## Commands (run from `src\`)

```powershell
cargo build --release -p dupelens-app          # D:\DupeLens-build\release\dupelens.exe (build output is on D:, src\.cargo\config.toml)
cargo test  --release --workspace              # engine + integration tests (fixtures are generated on the fly)
cargo build --release -p fixture-gen           # fixture / benchmark dataset generator
cargo build --release -p dupelens-core --example bench --example quality --example iotest --example decodebench
```

Generate fixtures and datasets:

```powershell
D:\DupeLens-build\release\fixture-gen.exe gen    ..\fixtures\demo 1                 # labelled demo set + manifest.json
D:\DupeLens-build\release\fixture-gen.exe mutate ..\fixtures\demo                   # add/edit/rename/delete + expected-after.json
D:\DupeLens-build\release\fixture-gen.exe bench  ..\bench\data\ssd-10k 10000 20 10 42  # 10k files, 20 % exact copies, 10 % similar
```

Benchmarks and UI checks (from the workspace root; they use the packaged exe in `dist\DupeLens`):

```powershell
tools\run-final-benchmarks.ps1       # tests + engine/app/idle/scroll/interaction benchmarks -> bench\final\
tools\make-screenshots.ps1           # drives the real app through UI Automation and captures screenshots
tools\make-notices.py dist\DupeLens\THIRD_PARTY_NOTICES.txt
```

## Package

`dist\DupeLens\` (portable): `dupelens.exe`, `demo-pristine\`, `THIRD_PARTY_NOTICES.txt`, `LICENSE.txt`, `README.txt`.
Unzip anywhere and run `dupelens.exe`; data goes to `%LOCALAPPDATA%\DupeLens` (set `DUPELENS_DATA` to relocate it).
No installer is provided: a portable zip was chosen because it needs no elevation and no system changes.

## Test / automation hooks (no effect on normal use)

`dupelens.exe --scan <folder> [--similar] [--full-verify] [--quit-when-done] [--cancel-after-ms N] [--find-empty]`,
env `DUPELENS_DATA`, `DUPELENS_TRACE=<file>`, `DUPELENS_SYNTHETIC=<groups>`, `DUPELENS_AUTOSCROLL=<seconds>`,
`DUPELENS_AUTOQUIT`, `DUPELENS_DEMO_SRC`, `DUPELENS_PROFILE` (scan-pool timing to stderr).

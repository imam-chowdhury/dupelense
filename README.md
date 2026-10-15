# DupeLens (clean-room replacement for PictureEcho's user-facing workflows)

Proprietary software - see `docs\licensing.md`. A product of [automatebd.xyz](https://automatebd.xyz). Proprietor: Imam Chowdhury ([imamchowdhury.com](https://imamchowdhury.com)).

Install: run `dist\DupeLens-Setup-0.6.0.exe` (see `docs\installation.md`), or unzip `dist\DupeLens-0.6.0-portable.zip` and run `dupelens.exe`. Windows 10/11 x64, no extra runtime.

| Folder | Contents |
|---|---|
| `dist\` | portable package + zip |
| `src\` | Rust workspace: `dupelens-core` (engine), `dupelens-app` (Slint UI), `fixture-gen` (fixtures + tests), `proto-slint` (UI-stack prototype) |
| `docs\` | architecture, workflows, feature matrix, performance report, test report, limitations, decisions, unknowns, build instructions, original-file integrity check |
| `evidence\` | evidence ledger (`findings.jsonl`, `findings.md`) and raw REA/extraction output |
| `fixtures\demo\` | generated demo fixture with ground-truth `manifest.json` |
| `bench\final\` | raw benchmark/test output used by the reports |
| `screenshots\` | screenshots of the real running app |
| `tools\` | PowerShell/Python helpers used for measurement, UI automation and notices |
| `analysis-cache\` | private copy of the inspected original binary used for REA (not distributed) |

Start with `docs\limitations.md` and `docs\feature-matrix.md` for what is and is not verified.


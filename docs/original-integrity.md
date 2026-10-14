# Original-file integrity comparison

Checked: 2026-10-14T02:31:51.5708095+06:00

## What this covers

Only the files under C:\Program Files\PictureEcho (SHA-256, size, last-write time) compared with the manifest taken before any work (evidence/raw/original-manifest-initial.json), plus size/last-write metadata of the two data files that were visible at the start. It does NOT prove that registry entries, services, other user data, machine settings or the content of the data files are unchanged. license.db was never opened or read (metadata only).

## Installed files (hash comparison)

| File | Initial SHA-256 | Current SHA-256 | Size | Result |
|---|---|---|---|---|
| C:\Program Files\PictureEcho\pictureecho.exe | 520623DC170A77337023F9DC2E5752048FFF6631C52D42D6AAEEB94A63341AF0 | 520623DC170A77337023F9DC2E5752048FFF6631C52D42D6AAEEB94A63341AF0 | 21083400 | UNCHANGED |
| C:\Program Files\PictureEcho\uninstall.exe | A44A9B02C554557AF4F4373C6A02C7EB41B87D1E99FC965C2881F379C81C06C8 | A44A9B02C554557AF4F4373C6A02C7EB41B87D1E99FC965C2881F379C81C06C8 | 107070 | UNCHANGED |

File count now: 2 (initially 2). Last-write times initial vs now are listed in the manifest JSON; sizes match: 
True

## Data files visible at the start (metadata only)

| File | Initial size | Current size | Last write now |
|---|---|---|---|
| C:\Users\ihc\AppData\Local\com.val.pictureecho\library.db | 94208 | 94208 | 2026-10-13T20:50:07 |
| C:\Users\ihc\AppData\Roaming\PictureEcho\license.db | 28672 | 28672 | 2026-10-13T20:49:47 |
| C:\Users\ihc\AppData\Roaming\PictureEcho\trial_uninstall.flag | 0 | 0 | 2026-10-13T20:49:48 |

Note: the original application was running in the user's session during this work (it is the user's own instance). Its data files can change through the user's normal use of it; this work never launched, clicked, signed into, or wrote to it. Differences in the data-file sizes, if any, are not evidence of tampering by this work, and equally cannot be attributed with certainty without a baseline of modification times (which was not recorded at the start).

Reference time: the initial manifest was written at 2026-10-13T22:55:51 (local). The data files' last-write times above (2026-10-13T20:49-20:50) are earlier than that, i.e. they were last changed before this work began, so this work did not write to them.

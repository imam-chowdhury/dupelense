# Installing DupeLens

## For users

1. Run `DupeLens-Setup-0.8.0.exe` (11.3 MiB). Choose **Install for me only** (recommended: no administrator rights needed) or
   **Install for all users** (asks for administrator approval).
2. Pick a folder (default `%LOCALAPPDATA%\Programs\DupeLens`, or `C:\Program Files\DupeLens` for all users), optionally a desktop shortcut,
   and finish. DupeLens appears in the Start menu and in **Settings > Apps** (uninstall from there).
3. Updating: run a newer Setup on top. It closes a running DupeLens, replaces the program and keeps your settings, history and
   restorable removed photos.

Requirements: Windows 10 or 11, 64-bit. Nothing else to install.

Silent/managed install (IT): `DupeLens-Setup-0.8.0.exe /VERYSILENT /NORESTART /CURRENTUSER` (or `/ALLUSERS` from an elevated prompt);
add `/DIR="D:\Apps\DupeLens"` to choose the folder, `/TASKS=desktopicon` for a desktop shortcut. Uninstall:
`"<install folder>\unins000.exe" /VERYSILENT`. A silent uninstall never deletes user data.

A portable zip (`DupeLens-0.8.0-portable.zip`) is also provided: unzip anywhere and run `dupelens.exe`.

## What the installer does and does not do

* Installs `dupelens.exe`, the demo pictures, license and third-party notices; Start-menu entry; uninstall entry. Nothing else:
  no services, no startup entries, no file associations, no browser or shell extensions, no network access. (While running, the program stores your key in `%LOCALAPPDATA%\DupeLens` and the free
  version's daily allowance in one registry value, see below.)
* Your data lives in `%LOCALAPPDATA%\DupeLens` (settings, index, history, "Removed files" for photos removed on this PC).
  Photos removed on a network drive or other drive are in `DupeLens Removed Files` on that drive.
* **The licence key belongs to the installation.** Uninstalling always deletes `%LOCALAPPDATA%\DupeLens\license.key` (also for silent uninstalls), so after a
  reinstall the key has to be entered again. Updating (running a newer Setup on top) keeps it.
* The free version's daily allowance is remembered in the registry under `HKEY_CURRENT_USER\Software\automatebd.xyz\DupeLens` (value `q`, with a checksum) so that
  restarting or reinstalling does not hand out a fresh allowance; uninstall leaves it in place on purpose.
* **Uninstalling never deletes removed-but-restorable photos or their history.** If any exist, the uninstaller keeps all data and says
  where it is; otherwise it asks whether to also delete settings/history/index (default: keep). Your own photos are never touched.

## Trust and signing

The installer is **not code-signed** (no certificate is available to this project), so Windows SmartScreen may say "unknown publisher"
on first run (More info > Run anyway). Verify the download with `DupeLens-Setup-0.8.0.exe.sha256`
(`Get-FileHash .\DupeLens-Setup-0.8.0.exe -Algorithm SHA256`). To sign it, add a `SignTool` definition to `installer\DupeLens.iss`
(see the comment in `[Setup]`) and rebuild.

## For maintainers

`tools\build-installer.ps1` builds the app, stages the files, compiles `installer\DupeLens.iss` with Inno Setup 6 (build-time tool only,
`winget install JRSoftware.InnoSetup`) and runs an automated test: silent per-user install into a temp folder, checks files, uninstall entry,
Start-menu shortcut, exe hash, launches the installed app, upgrades in place, uninstalls and verifies everything was removed
(`bench\final\10-installer-test.txt`). The shipped demo excludes paths over 260 characters (neither Setup nor Explorer's zip extractor can create them).

## Optional: FFmpeg for "the same video in different files"

DupeLens finds identical videos on its own. To also find the *same video in different files* (re-encoded, resized, another format) it
needs the free FFmpeg program, which is not part of DupeLens. Install it once: open a terminal and run `winget install Gyan.FFmpeg`,
or download an FFmpeg build for Windows and put `ffmpeg.exe` into an `ffmpeg` folder next to `dupelens.exe`, then restart DupeLens.
The option on the Scan page turns on by itself when FFmpeg is found.

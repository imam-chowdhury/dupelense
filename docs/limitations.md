# Known limitations and open questions

## Evidence limits (about the original)

1. **No native analysis.** REA has no native provider on this host (no JDK/Ghidra, Hopper or IDA); installing a large
   toolchain silently was out of bounds. All statements about PictureEcho are string/SQL/crate/section level or from two
   REA artifact inspections. See `evidence/findings.md` for the exact coverage.
2. **No isolated runtime run of the original.** No VM/sandbox was used. The only runtime datum is a passive read of
   process counters of the user's already-running instance (F-017). Hence "parity" is *static-evidence parity of the
   workflows*, not runtime-tested parity.
3. The original's front-end bundle (UI text/layout) is compressed inside the executable and was not extracted; DupeLens's UI
   is an independent design.
4. Unknowns U-001..U-010 (`unknowns.md`) are replaced by labelled independent designs (`decisions.md` D-010..D-017).

## Product limits

* **HEIC/HEIF (iPhone) and AVIF pictures** are shown and matched through Windows' own decoder, which needs Microsoft's free "HEIF Image
  Extensions" and "HEVC Video Extensions" (AVIF: "AV1 Video Extension") from the Microsoft Store; without them FFmpeg is used if
  installed, otherwise the picture is not shown or compared by looks (exact copies are still found) and the preview says what to
  install. Live Photos are matched by their still picture only; the moving part (a separate .MOV) is a video like any other.
* **Look-alike matching exists for pictures, documents (text), audio and video.** Look-alike video matching needs FFmpeg (a separate free
  program that DupeLens does not ship; without it videos are matched only when they are *identical*, byte for byte).
* **Video matching** compares twelve pictures at fixed points of each video. It recognises re-encodes, other resolutions, qualities,
  codecs and containers, brightness changes and semi-transparent watermarks. It does not recognise (reliably): a trimmed, extended or re-edited version (the lengths
  must agree within 2 %), a version with different black bars or a crop, a mirrored or rotated copy, a version with a strong opaque logo
  or subtitles over smooth, low-contrast scenes (a missed copy was chosen over the risk of a wrong match, D-030), or a copy of a video that hardly moves when its length differs by more than 0.3 s.
  Two recordings of the same room (a talking head, a lecture) look alike in every frame; DupeLens tells them apart by how they move
  (D-032). Videos that hardly move (a still picture with music, a slide) cannot be told apart by their pictures: they are grouped only
  when every picture is practically identical and the lengths agree to 0.3 s, so two different songs over the same cover picture and of
  exactly the same length would be grouped - compare (and listen) before removing. About a second of work per video (30-second 720p
  clips: 6 videos a second on a 12-core PC; long 4K films take longer). Videos with no usable length in the header, under 4 seconds long, or damaged are counted and skipped.
* **Audio matching** reads MP3, FLAC, M4A/AAC, OGG Vorbis, WAV and AIFF. WMA, APE and Opus files cannot be decoded by the built-in reader:
  they are counted, never matched (exact copies still are). Only the first 90 seconds are compared and tracks must have about the same
  length (within 6 %), so a song with a long silence added or a different edit is not grouped; remixes, live versions and covers are
  different recordings and are not grouped. Music with very little change over time (white noise, a single sustained tone) carries too
  little to fingerprint and may group wrongly or not at all. The percentage is the share of the shorter track that matches.
* **No preview for pictures-less kinds** (no video frames, no PDF pages, no audio player): the card shows the kind and, for audio, the length
  and format, and for documents the start of the text; use Open to play or read the file.
* **"All other files" mode keeps one row per file in the local index** (about 0.5 KB each), so a 3-million-file drive needs roughly
  1.5 GB of index space; use "Ignore files smaller than" to keep it small. The index lives in `%LOCALAPPDATA%\DupeLens`.
* **HEIC/HEIF** is not decoded (exact detection works; similarity and thumbnails do not). The original used Windows
  Imaging Component. RAW formats are not included.
* **No folder watcher / live sync.** Changes are picked up by rescanning (cached, fast).
* **Cold-disk performance is unmeasured**: the OS file cache could not be flushed without elevation, so scan timings are
  warm-cache. The HDD single-reader default is a design choice (D-013), not a measured win.
* **Very large result sets**: with 100,000 groups (300,000 files) the review-plan build takes ~115-135 ms on the UI thread
  (target 100 ms) and the result list uses ~83 MiB; ordinary sizes (<= 10,000 groups) take <= 10 ms. Next action:
  build the plan on a worker thread.
* **Similarity** recall is 0.962 on the labelled 10k set at the default strictness (some low-quality re-encodes differ too
  much); groups are connected components, so chains can merge dissimilar pictures at loose strictness - the group header
  shows the largest difference inside the group. Colour-only changes (e.g. grayscale conversion) and mirrored copies are not
  recognised as similar.
* **Time-of-check/time-of-use**: a file can still change between the final comparison and the OS delete call.
* **Permissions**: files that Windows refuses to open (locked/denied) are reported and skipped; the app never changes ACLs.
* **Windows Photos / Lightroom import** reads folder lists from a copy of the database and was verified with synthetic
  databases only (not with the user's real libraries, to avoid reading private data).
* **Accessibility**: tested through the UI Automation tree (names, roles, focusability, Space/Enter). Screen-reader
  speech output and high-contrast themes were not tested. High-DPI scaling was not tested on a scaled display (the test PC
  runs 100 %).
* **Trademark**: "DupeLens" is unverified for trademark availability.
* **Half-painted window after restoring from the taskbar** was reported once on the owner's PC and could not be reproduced here; v0.3.1 adds a
  forced full repaint on restore/focus (D-026) based on the renderer's source. If it still happens, send a screenshot and the Windows
  display scaling and graphics driver.
* **Documents with the same text** need a readable text layer. Not covered: scanned pages and photos of text (needs OCR), old binary Office files
  (.doc, .xls, .ppt), documents with fewer than 30 words, spreadsheets that are mostly numbers. The match score is an estimate (about
  +-5 points) of how many three-word phrases the two texts share, so many small edits spread through a document lower it more than one
  rewritten paragraph does; use "Loose" for that. PDFs in a script that the built-in PDF reader cannot map to Unicode (checked: Bengali
  from a browser's PDF printer) come out as unreadable characters: two such PDFs made the same way still match each other, a PDF does
  not match the same text in a Word file, and the preview says the text cannot be shown. A more capable PDF reader (PDFium) would fix
  this. Documents are compared by words only, not by layout, images or formatting.
* **Duplicate folders** compare folders by relative file names and exact content: the same photos under different file names, or a folder
  whose files are spread over several other folders, are not recognised as copies (the files themselves still show on the Exact page).
  The claim covers what the scan looked at (the chosen file kinds, files above the size limit); a folder is listed only when the scan
  saw nothing else in it. After a removal the list is recomputed from the index, which still holds the removed files until the next
  scan, so it may list fewer folders than are really left until you scan again.
* **Protected folders** protect by folder path. A file moved out of a protected folder by another program is no longer protected, and
  a protected folder that is not inside any scanned folder has no effect.
* **Licensing** (D-023): offline signed keys cannot be revoked remotely and a patched program file can skip the check; there is no per-PC
  activation; the daily free allowance is stored locally (registry, with checksum), so it stops casual resets but not a determined one. The agreement text has not been reviewed by a lawyer.
* **Installer**: unsigned (SmartScreen may warn); all-users install, Windows 10 and the interactive uninstall dialogs were not tested (current-user install/upgrade/silent-uninstall were).


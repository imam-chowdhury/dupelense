# Unknowns

U-001 Exact-hash algorithm and any partial-hash prefilter in the original.
U-002 Perceptual hash size, histogram bins, threshold range/default, candidate search strategy.
U-003 Supported image extensions and their decode path per format.
U-004 Rules accepted by apply_selection_rule (names, tie-breaks).
U-005 Behavior on cancellation and restart (is progress resumable?).
U-006 Recycle failure behavior; what "permanent" does on failure.
U-007 Whether symlinks/junctions/hard links are followed or deduplicated.
U-008 Overlapping roots handling.
U-009 Thumbnail sizes and cache policy (lru crate present).
U-010 Whether runtime (UI) behavior matches static inference - NO runtime observation done.

## Status after implementation (2026-10-14)

Still unknown (no evidence): U-001 hash algorithm, U-002 original hash size/thresholds, U-003 exact extension list, U-004 tie-break details of the original rules, U-005 cancellation/restart behaviour, U-006 recycle-failure behaviour, U-007 link handling, U-008 overlapping-root handling, U-009 thumbnail sizes, U-010 any run-time behaviour.
Each is replaced by a labelled independent design (decisions D-010..D-015). Additional unknowns: the front-end text/layout of PictureEcho (compressed bundle not extracted), whether its "sync" has any behaviour beyond rescan (no evidence found).

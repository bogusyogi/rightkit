# Changelog

## 0.1.3

- Fixed: an SRT caption with a blank line or `-->` no longer ends its cue early. Not compiled.
- Fixed: when the subtitle file cannot be written, `export_fcpxml` leaves the earlier `.fcpxml` in place; the subtitle is written first. Not compiled.
- Fixed: a card, overlay or width whose frame or position sum overflows is refused, not wrapped or panicked. Not compiled.
- Fixed: a timeline with many captions is validated in one pass of the frame total. Not compiled.
- Fixed: a face-centre crop finds its anchor by bisection; the crop command file is named by content. Not compiled.
- Fixed: opening a long edit history keeps one state at a time, not one per revision. Not compiled.

- Add `TimelineStore::rewind` and `TimelineStore::squash`, to drop revisions or fold them into one undo step. Not compiled.
- Add `MIN_TRIM` (16 ms), the shortest source range an editor's typed trim leaves. Timeline validation is unchanged.

## 0.1.2

- Publish the dependency requirements main already declares: `rightkit-fs` 0.5.0, where the published 0.1.1 requires 0.4.9. The 0.1.1 manifest on crates.io stays as published; this version carries the new requirements.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from `cutright-timeline` (CutRight).

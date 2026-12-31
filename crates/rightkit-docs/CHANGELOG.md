# Changelog

## 0.1.13

- Changed: `.cmd` and `.bat` are not document formats any more. Windows runs them on double-click, and an app that registers this table took that over.

## 0.1.12

- Requires `rightkit-pdf` 0.5.0. Not compiled.

## 0.1.11

- Fixed: a `w:t` whose `xml:space` is single-quoted gets one `xml:space="preserve"`, not a second attribute. Not compiled.
- Fixed: a text file that grows after its size check is read only up to the text limit. Not compiled.
- Fixed: a `.rels` part with broken markup is refused as malformed, not taken as declaring nothing. Not compiled.
- Fixed: a package's zip directory is parsed once per open, not once per XML part. Not compiled.
- Fixed: a PDF text read keeps a running character count instead of recounting every page. Not compiled.
- Fixed: a calcChain relationship written with start and end tags is removed with its part. Not compiled.
- Requires `rightkit-pdf` 0.4.0. Not compiled.

## 0.1.10

- **Security** (not compiled): a sheet is read cell by cell and a mostly empty span is rendered by its filled columns, so one far cell no longer costs gigabytes; `IMAGE` formulas are refused like the other fetching ones.

- Added, **not compiled or tested**: `files::write_pdf_bytes` and `files::MAX_PDF_BYTES` write and compare a PDF up to 8 GiB.
- Fixed, not compiled: `write_raw_bytes_checked` and `write_raw_bytes` take a `.pdf` up to that limit too, so a save without a save plan is no longer refused past 150 MiB.

## 0.1.9

- Additive: `files::MAX_BINARY_BYTES` and `files::MAX_IMAGE_BYTES` are public, so a stream serves what opens. Not compiled.
- Added: `files::write_bytes_checked` and `write_raw_bytes_checked` refuse a binary save with `WRITE_CONFLICT` when the file no longer matches the given SHA-256; `write_bytes` and `write_raw_bytes` are unchanged. A checked binary save hashes an existing file up to 200 MiB, the largest image that opens; a checked text save keeps its 20 MiB limit; neither reads more than one byte past its limit. An additive interface. A write by another program between the last check and the replace is still possible. Not compiled.
- **Fixed: a document with two entries of exactly one name is refused as malformed.** The check saw only names that differ in case; of equal names the last was read.
- `format_groups` and `stream_extensions`: the document format families and the extensions read as a stream, moved from an app.

## 0.1.8

- Added: TIFF and HEIC/HEIF are listed as image formats.
- Changed: images up to 200 MB can be read; other formats keep their limit.

## 0.1.7

- Moves calamine to 0.39. calamine 0.38 carries RUSTSEC-2026-0628 (pulse#839, orthic#19). No API change.

## 0.1.6

- Added opt-in `passive-image` canonicalization from static PNG or JPEG to fresh PNG with per-call size limits & EXIF orientation applied to pixels.
- Added bounded APNG preview encoding with original frame controls, loop count & separate poster.
- Added bounded GIF preview encoding with indexed pixels, transparency, frame controls & looping.

## 0.1.5

- Fixed: the requirement on `rightkit-pdf` is `0.3.5` (was `0.3.4`). 0.1.4 uses API that first shipped in `rightkit-pdf` 0.3.5, so a lockfile still holding 0.3.4 failed to compile.

## 0.1.4 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.3 (unpublished)

- Feature `files` (off by default): `files` module with the document format table (`data/document_formats.tsv`), `format_of`, `document_mime`, `openable_extensions`, `text_extensions`, encoding-detecting `read`, re-encoding conflict-checked `write`, `write_bytes`, `copy_document`, `fingerprint`. Moved from ViewRight (src-tauri documents.rs). Existing API unchanged.
- Dependencies: `lopdf` 0.45 -> 0.46 (more lenient loading: damaged xref data is repaired) and `rust_xlsxwriter` 0.101 -> 0.102; no source change. (rightkit#1284)

## 0.1.2 (2026-10-22)

### Changed (rightkit#890, security)

- calamine 0.36.1 to 0.37.0 and rust_xlsxwriter 0.99.1 to 0.101.0. Both now require zip ^9.0, so the vulnerable zip 8.6 (yanked upstream) leaves the dependency graph and one zip copy links with this crate's own `zip` 9. calamine 0.37.0 also moves to quick-xml 0.42, ending the two-copy link noted in 0.1.1.
- Public API unchanged. No call-site changes were needed: the crate uses only `calamine::{Data, Reader, SheetType, SheetVisible, Xlsx}`, `open_workbook_from_rs`, and `rust_xlsxwriter::{Workbook, Formula}` write calls, none of which changed. rust_xlsxwriter 0.100 makes `add_worksheet_with_constant_memory` and `add_worksheet_with_low_memory` fallible; this crate calls only `add_worksheet`.
- calamine 0.37 reads XLSX boolean cells strictly: only `0`, `1`, `false` and `true` are accepted, other values are errors rather than `true`.

## 0.1.1 (2026-10-17)

### Changed (rightkit#528, active content)

- OOXML packages holding embedded OLE objects or ActiveX controls are refused before any part is parsed, with the new `DocsError::ActiveContent` (wire code `active_content`). Refused parts: any `embeddings/` part, any `activeX/` part, and any part whose name starts with `oleObject`. Pinned by an inline test in `src/package.rs`.
- External relationships (hyperlinks, external targets) are still not followed and still listed as omitted; they are not refused.

## 0.1.1 - unreleased

- quick-xml 0.41 to 0.42. Names, attribute values and text now arrive as `&str` and `Cow<str>`, so the `decode()` calls are gone (event content is read through `Deref`, raw and un-normalised exactly as `decode()` returned it), `local` and the new `prefix_of` in `xmlutil` take `&str`, and every `local(e.name().as_ref())` call site is unchanged. The DOCTYPE and entity preflight, the 256-level depth cap, `check_end_names`, entity handling (the five predefined entities and numeric references, nothing else) and attribute normalisation are untouched.
- One deliberate difference: 0.42 validates UTF-8 while reading, so a part with invalid UTF-8 is now refused as `malformed` where 0.41 silently skipped the text or attribute it could not decode. Pinned by new tests.
- The namespace-binding cap change (256 to 128) does not apply: the walker uses `Reader`, not `NsReader`.
- calamine 0.36.1 still depends on quick-xml 0.41, so two copies link until calamine moves.

## 0.1.0 - unreleased

First version. Issue Orthic-Labs/rightkit#85 (requested by Pulse for the Zenon replacement; second consumer ViewRight).

- `read(Source, &ReadOptions) -> DocumentRead` and `write(&Path, &[Op], &WriteOptions) -> WriteReceipt` for DOCX, XLSX and PDF; format detected from content.
- DOCX: paragraphs with style names, tables, headers and footers, text and Markdown renderings; create from blocks, append blocks, replace text across runs, all as byte-range patches that keep every untouched part byte-identical.
- XLSX: sheets, used ranges, typed cells, formulas with cached results, selection by sheet and A1 range, `max_cells` and `max_chars` caps; create (rust_xlsxwriter); set cells and append rows by patching `<sheetData>` in place.
- PDF: read and per-page text through `rightkit-pdf` (`extract`), replace text, add text, select pages.
- Safety: size, entry, ratio and depth caps; no DOCTYPE or entities in any XML part; macro-enabled and encrypted files refused with typed errors; external references never followed; unsafe formulas refused; formula-looking text always a string.
- Writes: `rightkit_fs::AtomicWriter` with a last source-hash recheck before the rename; the receipt lists parts touched, losses and warnings.
- Engine choice and the third-party bake-off: BAKEOFF.md.

Proof on macOS (Apple silicon): `cargo test` runs one journey per format (create, read back, edit, re-read) and hands the result to the system's own consumer: `textutil` (Apple's Word importer) for DOCX, Quick Look for XLSX, CoreGraphics (`sips`) for PDF. LibreOffice and Excel were not used: LibreOffice is not installed on the Mac and driving Excel is blocked by the workspace's no-desktop-intrusion rule. Windows consumer proof: pending (Dell).

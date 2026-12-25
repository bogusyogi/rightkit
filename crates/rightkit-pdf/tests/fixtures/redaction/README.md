# Files a redaction has to work on

Every PDF here is checked by `src/redact/bar.rs`.

- `irs-w9.pdf`: the US Internal Revenue Service's public form W-9 (March 2024), copied from `viewright` `docs/qa/fixtures/pdf-edit/`. SHA-256 `2d420cbb4123dcf1…`.
- `scan.pdf`: one page that is only a picture, copied from `viewright` `docs/qa/fixtures/pdf-find/`. SHA-256 `4e0c1f5702c099b8…`.
- `chrome-print.pdf`, `quartz-cff.pdf`, `quartz-truetype.pdf`: prints made for this folder.
- `jpeg-ocr-standin.pdf`: made for this folder, a JPEG page with a text layer in place of a real scan with OCR.

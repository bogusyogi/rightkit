# Changelog

## Unreleased

- New `find_command_start`: finds a misheard "zephyr stop" or "zephyr send" at the end of a transcript from the wake time, the word times and the sound of the words.

## 0.1.6

- The number before this one is on crates.io with other code: everything since that publication is in this version.
- **Fixed**: a `\uD83D\uDE00`-style surrogate pair decodes to one character in the JSON-lines polish path, so emoji are kept. Not compiled.
- **Fixed**: a run of number words that overflows stays as words instead of being written as a wrapped number. Not compiled.
- **Fixed**: an edit whose length difference alone exceeds the 40% rewrite bound returns no suggestions before the alignment table is built. Not compiled.
- Fixed: the word 'may' followed by a number or an ordinal word is no longer turned into a date. Not compiled.
- The JSON-lines polish harness reads a value that ends in an escaped backslash correctly. Not compiled.

## 0.1.5

- **Fixed** (not compiled): "at 9.30" is no longer read as an address, "config.json" keeps its dot unspaced, "at the rate" becomes @ only inside an address, and saved words with a sign at an edge ("C#", ".NET") match.
- The vocabulary store takes the changes moved from a host app. Written, not compiled.

## 0.1.4
- Add `PersistedVocabulary::check_loaded`: whether the file could be read at load, without writing. Additive. Written, not compiled.
- Add `polish_jsonl` (`polish_jsonl`, `polish_jsonl_line`, `json_string_field`, `json_escape`, `json_unescape`, and `polish_json_array` behind `store`): a JSON-lines driver that applies a host polish function to each `text` field, plus an `examples/polish_jsonl.rs` harness. Additive.

## 0.1.3
- Add `vocabulary_limits` (`Limits`, `validate_term`, `validate_aliases`, `check_import_count`; moved from HeardRight `commands/vocabulary.rs`).
- Add `text_pipeline::capitalize_first_alpha` (moved from HeardRight; same body).

## 0.1.2 (unpublished)

- Add opt-in `store`: host-configured lazy vocabulary loading & atomic ordered saves, retaining existing JSON format & operation signatures. Unreadable or malformed JSON permanently refuses persistence; saves release store locks before waiting.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from HeardRight.

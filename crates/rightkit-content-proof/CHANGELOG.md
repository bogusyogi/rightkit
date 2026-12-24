# Changelog

## Unreleased
- New `claims` module, moved from PostRight (postright-engine gate.rs unannotated-number rule, proof.rs span check).
- Fixed: a span over part of a number no longer states it (`1,240` over `21,240`, `96` over `96 of 120`, `1.2` over `1.2k`, digits after a bare decimal point).
- Stricter: thousands commas must be groups of three; `tokens` reads any `char::is_numeric` run (no value unless plain ASCII).
- `WORD_VALUES` adds thirty to ninety, dozen, half, trillion, lakh and crore.
- Indian grouping (`1,00,000`) is accepted; a grouped number with a leading zero (`0,500`) is refused.
- A magnitude (optionally spaced) is part of its number in both readings: abbreviations (`k`, `mm`, `mn`, `mil`, `B`, `tn`, `cr` and others) are claimed as the whole token (`4K`, value 4000); magnitude words are written as digits.
- A percentage is covered only by a percent claim: `NumberClaim::percent`, and a `percent` argument on `span_states_number`.
- `hundreds`, `thousands`, `millions`, `billions`, `twice`, `thrice` and other magnitude words are flagged number words.
- New `numbers::styled_as`; styled number words are read as number words.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from PostRight (postright-engine proof.rs number canonicalisation and tokens).

# rightkit-content-proof

Exact claim-number reading for content proof review: currency, thousands separators, k/m/bn suffixes, percentages and number words as exact decimals, with tokenization.

Moved into RightKit from PostRight (postright-engine proof.rs number canonicalisation and tokens) on 2026-11-01.

`claims` holds the claim rules over those numbers: `number_problems` (literal annotations) and `span_states_number` with `unbound_numbers` (span annotations). A claim over part of a number covers nothing: a magnitude (`4K`, `5 M`, `5 crore`) is part of its number, and abbreviations are claimed as the whole token while magnitude words are written as digits. A percentage is covered only by a percent claim (`NumberClaim::percent`, and the `percent` argument of `span_states_number`).

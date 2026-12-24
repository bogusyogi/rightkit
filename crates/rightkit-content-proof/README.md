# rightkit-content-proof

Exact claim-number reading for content proof review: currency, thousands separators, k/m/bn suffixes, percentages and number words as exact decimals, with tokenization.

Moved into RightKit from PostRight (postright-engine proof.rs number canonicalisation and tokens) on 2026-11-01.

`claims` holds the claim rules over those numbers: `number_problems` (literal annotations) and `span_states_number` with `unbound_numbers` (span annotations). A claim over part of a number covers nothing.

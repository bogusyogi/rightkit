# Changelog
## 0.1.5
- Compatible number kept on purpose: `TokenGrant` gains the public field `relay`. No caller outside RightKit builds it as a literal, and an empty relay keeps the old signed text.
- New `pairing` module: the pairing commitment and transcript hash (`Parties`), `code_for`, `confirm_input`, the
  join-token `join_verifier` and `join_proof`, `device_id_for_key` and `key_fingerprint` move here from
  `rightkit-device-link-core`, so a phone library computes the same bytes without linking the host code (pulse#669).

## 0.1.5

- `TokenGrant.relay`: the relay URL a join token or QR carries. When non-empty it is the last line of `TokenGrant::line`, so the owner check signs it. Empty keeps the old signed text (prana#457). Struct literals must add the field.
- `verify::verify_revokes` accepts a removal of any age that expires within 30 days of the given time, so a phone offline for longer still applies it. Not compiled here.

## 0.1.4

- The signed member list and removal (`list::MemberList`, `list::CircleMember`, `list::CircleRevoke`), the canonical
  byte encoder (`wire::Enc`, `wire::platform_tag`) and the encoders of the records a message carries (`list::encode_*`)
  move here from `rightkit-device-link-core`, which re-exports them under the same paths.
- New `verify` module: the pure checks a phone makes on those records, with the time and the trusted devices passed
  in (`verify::verify_list`, `verify::verify_revokes`, `verify::batch_valid`, `verify::check_bound`,
  `verify::host_admit_check`, `verify::host_grant_check`, `verify::KnownDevice`). The phone library
  (`rightkit-mesh-ffi` in Pulse) drops its hand-kept copy of the same code (pulse#669).

## 0.1.3

- `PairedDevice::member_role` reads an unclassified record that holds `admit` (and not `admit_denied`) as `Computer`:
  a Mac or Windows computer the owner check paired is the owner's own computer without a separate role step. An
  explicit `Server` stays a server; a guest stays a guest. Fixes `chat.said` refusing the owner's own computers
  (rightkit#1977, pulse#771).

## 0.1.2 (unpublished)

- One home for the device reference, effect classes and principals: the `device`, `effect` and `principal` modules
  are `rightkit-agent-task-contract` 0.1.0's, re-exported under the same paths (`rightkit_device_link_types::device::DeviceRef`,
  `rightkit_device_link_types::EffectClass`, ...). The copies here (line for line the task contract's, apart from
  comments) are deleted. Same names, fields, wire format and schema-version constants. Decision 4 of the
  2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended
  option, pending the owner's confirmation; design note:
  docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (pulse-core agent and devicelink).

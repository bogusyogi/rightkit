# W0 ledger — RightKit package audit R2

Revision: RightKit `fcdf8c568045b0541c51d7fd8f453c9363844d17` (audit base `d2e5eaee2` is its parent; the only change between them is docs/). Blueprint fresh at that revision, generations `xxh128:d312fc5f68868264a20a022e854420cb` (lead) and `xxh128:6a40d865c86c37f470e2d66c68c7ef8c` (later re-index, same revision). App HEADs read: heardright c928d699, viewright a8dee07f, pulse 7ad3a2460, coderight 1415fbd13, genright 6013711, mailright 1a3874d, scraperight 97d991f6, cutright 8c28b99, postright 5754016.

Evidence companion: `RightKit-audit-handoff-evidence.zip` SHA-256 `321e6e4d…9ae68b` and inner `RightKit-R2-source-evidence.zip` `1bdff303…19cf8d` verified, every member checksum OK. Not committed (handoff §6).

Method: read-only. Finding verification by four agents, adoption matrix and inventory by one each; the lead re-read the cited lines for F02, F03, F04, F05, F06, F07, F09, F12, F14, F16b and A03 and confirmed them. Nothing was built, tested or run. Status values below are dispositions, not fixes.

## 1. Inventory

- Units at fcdf8c568: 250 Cargo, 52 npm (51 + `@rightkit/release`), 48 Swift source directories: 349 in scope. No unit added, removed, moved or re-versioned since d2e5eae.
- 347 vs 349: R1 omits three Swift entries (`CRightKitDarwinNotify`, `CRightKitEngine`, `rightkit-engine-probe`) and includes `@rightkit/release`.
- Swift convention: the audit counts 48 source directories; the manifest declares 47 non-test targets (2 C shims), 31 test targets, 45 library products. `rightkit-engine-probe` is a directory no manifest declares.
- Metadata gaps: 159 of 250 crates and 39 of 52 npm packages lack manifest `rightkit` metadata; 29 crates and 1 npm package lack `rightkit-ownership.json`. Which of the two admits a new unit is not stated by any contract read — owner decision before W1 admission checks.
- `docs/port-matrix.json` is stale: stamped 2026-12-04 at `917c1c8` (112 commits behind), 37 version differences, 9 vault crates missing, 8 of 9 apps marked not present.
- Historical audit tools rerun read-only: on Windows `rk_metrics.py` and `rk_guard.py` mislabel test files (backslash paths). With paths normalised, all 349 units match the historical CSV on all 14 columns; zero metric delta.
- App lag (units behind the published registry version): viewright 33/37, genright 38/47, mailright 40/49, scraperight 41/48, cutright 45/58, postright 36/44, coderight 20/86, heardright 15/64, pulse 9/106. All 17 Swift pins are behind 0.9.8.

## 2. Findings

| ID | Disposition | Sev. | Evidence at fcdf8c568 | Apps | Owner / next |
|---|---|---|---|---|---|
| F01 | verified mismatch (docs) | docs | root `README.md:126-232` documents the removed storage/fetch licence API; `packages/license/README.md` is correct | none at runtime | W2-04 |
| F02 | verified defect | P2 | `packages/logs/src/index.ts:127-146` `sanitizeValue` has no depth, cycle or node cap; `log()` unguarded :188-199 | all nine (@rightkit/logs 0.1.6/0.1.7) | W2-01 |
| F03 | verified defect (JS); native ordering unresolved | P2 | `index.ts:203-223` failed writes swallowed, not counted; `clear()` :239-244 does not await the in-flight flush | all nine | W2-01; read `crates/rightkit-logs` sink for native |
| F04 | verified mismatch, latent | P3 | `packages/app-update/src/index.ts:406-409` legacy adapter emits `staged` without download; no app reaches it | none | W2-05 |
| F05 | verified mismatch | P2 | `crates/rightkit-http/src/retry.rs:43-45,95` Retry-After clamped to 30 s, `defer_over_cap: false`; config unvalidated | all nine use the default | W2-02; default flip is Adrian's decision |
| F06 | verified defect, conditional | P3 | `crates/rightkit-job-queue/src/lease.rs:27-50` name collision, prunes any stale file, plain write; no app calls it; Pulse's private copy `engine/src/activity_lease.rs` has the pattern | Pulse (own copy) | W2-03; Pulse owner for the copy |
| F07 | verified mismatch (overgrant rejected: role is takeover rank) | P3 | `crates/rightkit-agent-tools/src/lib.rs:73-74` `CTL_SPEECH_ROLE = HostRole::CutRight` | none | doc comment now; neutral role is a speech-client design call |
| F08 | verified mismatch (partial) | P3 | `packages/onboarding/src/index.ts` root export carries recognition/PTT/mic modules (~1,150 of 3,144 lines); orchestrator generic | HR 0.6.12, CR 0.6.10 | `/speech` subpath — design call + HeardRight owner |
| F09 | conditional risk | legal | `packages/onboarding/src/Onboarding.tsx:78` custom check returns before hash/version/timestamp checks | no app passes it; `packages/document-workspace` does | W2-05 |
| F10 | verified mismatch | P3 | `crates/rightkit-device/src/lib.rs:237-243` compat re-export of logs types | scraperight only | ScrapeRight owner repoint; removal later (major) |
| F11 | mismatch (flag/RW default); conditional (Drop without reset); `expect` rejected | P3 | `crates/rightkit-db/src/lib.rs:235-240,390-393,1014-1034` | mostly unknown | W3 |
| F12 | verified mismatch (ignored results); `expect` and "broad shell" rejected | P3 | `crates/rightkit-tauri-shell/src/lib.rs:1106,1136,1150` `let _ =` on open/restore/show | HR, Pulse on 0.8.14 | W2-05 |
| F13 | conditional risk + verified raw status text | P3 | `strictInstallHeaders` strict by default; `String(error)` at app-update `index.ts:332,415,495` | unproven | W2-05 |
| F14 | verified mismatch; root manifest drift is a verified defect | P2 | root `Package.swift` lacks `RightKitDesign` (inner manifest has it, #2018); `README.md:30`, `swift/README.md:5` say 15 products; `README.md:78` says private, live visibility PUBLIC | git-URL Swift consumers | W2-04 |
| F15 | verified mismatch — release owner | P3 | `packages/release/ownership-mandatory-set.json:3-7` says registryMax = live; all 30 owners older than tree | n/a | send to release owner |
| F16a | conditional + already fixed | P3 | device id blank-slot plain `set` (`credentials.rs:163-165`) can mint two ids on concurrent first launch | HR, VR, CU, PO | W2-06 |
| F16b | verified mismatch | P3 | `crates/rightkit-http/src/secret.rs:14` `Secret(String)`, no zeroize | all | W2-02 |
| F16c | conditional (two authorities, no link) | P2 | licence seats (`rightkit-license` account.rs) vs circle (`device-link-core`); removing in one leaves the other trusting | HR, Pulse | docs now; behaviour is Prana/product, held to H-1 |
| F16d | unresolved with owner | P2 | four unlinked membership stores (circle, sync-keys, vault-sync roster, licence seats); two pairing short-code formats (`rightkit-identity` rk-pair/1, `device-link-core/src/pairing.rs:57`) | RightPass side, Pulse | written authority matrix; Prana + RightPass leads |
| F17 | conditional risk | P3 | `packages/platform-ui/src/index.ts:98-100` caches result after failed plugin-os import | none observed | W2-05 |
| F18 | conditional; native part already fixed | update | native install rechecks licence (`rightkit-tauri-shell/src/update.rs:1331,1450`); JS client `install()` does not call `isEligible` | PostRight conditional | W2-05 |
| A01 | unresolved with owner | P4 | `rightkit-adapt-taste` is `pub use rightkit_adapt::*`; ci consumer text stale (0.1.2 vs =0.1.3) | none | crates.io reverse-dep check |
| A02 | verified mismatch | P3 | dictation engine/runtime overlapping re-exports; unexplained lint waiver in runtime `lib.rs:3-9`; HR lock has runtime 0.3.0 + 0.2.10 | HR | comment now; API change with HR owner |
| A03 | conditional risk | P3 | `rightkit-dictation-app-runtime` `OnceLock` config defaults silently; `rightkit-assist/src/poll.rs:33-34,188-195` `MODEL_CALLS_PER_DAY = 200` per UTC day, no setting | HR; Pulse (assist pin 0.1.1 lacks the const) | cap is a product decision for the Prana lead and Adrian |
| A04 | unresolved with owner | P4 | `rightkit-device-link` (delivery, zero dependents) vs `-core` (pairing/circle): different layers | none | held to SERVICE-HOSTING H-1/H-3 (Prana, CIR-2) |

## 3. Adoption matrix

Full table and per-cell evidence: `ADOPTION-MATRIX-W0.md` beside this file. 90 cells: 24 direct, 18 partial, 5 competing, 1 bypass, 2 unknown, 40 not applicable. Owner corrections: quiet hours live in `rightkit-agent-engine-attention` and `rightkit-presence`, not `rightkit-notifications`; grants to outside agents are `rightkit-agent-tools` (M22) and `rightkit-agent-gateway`, not `rightkit-agent-policy`. New items: Pulse shells to the Membrane CLI beside `rightkit-memory-client`; MailRight, CutRight and HeardRight mobile keep their own AI key stores (F16); two grant systems (M22 allowlist and gateway registry); ScrapeRight's own CLI as M22 host, CutRight and PostRight lack M22 (W4); `device-link-core` defaults to `"pulse.device-link"` (APP-BOUNDARY rule 1); Pulse hub and CodeRight copy `agent-ui-*` views. Six missing customizable components are listed with owners.

## 4. W1 blockers

1. Admission source: manifest `rightkit` metadata vs `rightkit-ownership.json` — no contract names which admits a unit (owner decision).
2. Metadata backfill: 159 crates, 39 npm packages (W5 closes; routine fixes are not blocked).
3. Protected baseline and final-tree integration belong to the release owner; integration request not yet sent.
4. Historical Python tools need path normalisation before any Windows baseline.
5. `docs/port-matrix.json` must be regenerated before its consumer data is used.

## 5. First work orders (source work under existing rules; no build, publish or pin without approval)

| ID | Scope | Write set | Findings |
|---|---|---|---|
| W2-01 | logs: bounded, cycle-safe sanitisation; serialised flush/collect/clear; failed delivery counted | `packages/logs/src/index.ts`, CHANGELOG, package.json | F02, F03 |
| W2-02 | http: zeroizing `Secret`; validate retry config; provider builders honour long Retry-After | `crates/rightkit-http/src/{secret.rs,retry.rs}`, CHANGELOG, Cargo.toml | F16b, F05 (no default flip) |
| W2-03 | job-queue lease: collision-free names, prune only own regular files, no-follow write | `crates/rightkit-job-queue/src/lease.rs`, CHANGELOG, Cargo.toml | F06 |
| W2-04 | Swift root manifest + README truth | `Package.swift`, `README.md`, `swift/README.md` | F14, F01 |
| W2-05 | app-update/onboarding/shell/platform correctness | `packages/app-update/src/index.ts`, `packages/onboarding/src/Onboarding.tsx`, `crates/rightkit-tauri-shell/src/lib.rs`, `packages/platform-ui/src/index.ts` | F04, F09, F12, F13, F17, F18 |
| W2-06 | device id first-launch race | `crates/rightkit-device` / `rightkit-credentials` | F16a |

Held: F05 default flip (Adrian); A03 model-call cap (Prana lead + Adrian); F15 (release owner); F16c/F16d, A04 (Prana, H-1); F08 subpath, F07 neutral role, A02 API (design call + package owners); F10, F06 Pulse copy (app owners); A01 (crates.io check).

## Held items decided, 7 December 2026

Adrian, 7 December 2026, typed in the RightKit audit chat (claude.ai project "RightKit"). Recorded verbatim; tracking issue bogusyogi/rightkit#2099. These replace the "Held" line of section 5 for the items named.

- F05: never retry before the server's Retry-After. Over the cap, return the error with the wait time. Validate the retry config. Minor bump.
- A03: MODEL_CALLS_PER_DAY becomes a setting, default 200, worded as the user's own limit with where to change it.
- F07: add a neutral host role at the lowest rank that never takes over, and move CTL_SPEECH_ROLE to it. Additive.
- F08: speech, push-to-talk and microphone modules move to @rightkit/onboarding/speech. The root re-exports them for one minor, then drops them at the next major.
- A02: one canonical path through rightkit-dictation-runtime. Explain or drop the lint waiver now. Duplicate re-exports go at the next major. HeardRight locks one version.
- F10: ScrapeRight repoints to rightkit-logs. The compatibility path goes at the next major.
- A01: check crates.io and act on the result.
- F15 goes to the release agent. F16c, F16d and A04 follow docs/SERVICE-HOSTING.md row H-1.
- docs/SERVICE-HOSTING.md is confirmed, including withdrawing the host rank. Change its status line to say so.

Owners after this decision: F05, A03 (rightkit-assist half), F07, F08 (RightKit half), A02 (RightKit half), A01 — this audit lane. A03 Pulse half and F06 Pulse copy — bogusyogi/pulse. F08 repoints — bogusyogi/heardright, bogusyogi/coderight. A02 HeardRight lock — bogusyogi/heardright. F10 repoint — bogusyogi/scraperight. F15 — release agent (issue in this repository). F16c, F16d, A04 — held to SERVICE-HOSTING H-1.

## Status after the 7 December work (audit lane, cloud container)

On main at f24fa7b2a (fast-forwarded from PR #2105 after CI hygiene ran Class A on the same tree: 518 class A change scans and 1,527 gate scans passed, 62 release-tier rules, 0 failed; push CI run 47712666439 success). F05, F16b and F11 are committed on branch `claude/rk-audit-held-http-db` (cca826de0) and held: rightkit-http and rightkit-db select 110 and 115 crates, and the hygiene fmt step runs `cargo fmt --all` once per selected crate (about 19 s each), past its 45-minute limit (bogusyogi/rightkit#2114, release agent). Push CI runs no Rust compile (native shards start only by broker dispatch), so the Rust changes on main are not compiled yet. Nothing here was compiled locally: the container cannot install the pinned Rust 1.99.1 or Node 26.12.1, or reach api.osv.dev, so Rust compile, clippy and tests are CI's (bogusyogi/rightkit#2099). No app was installed or run, so no per-app finding is closed; each stays open until its installed proof (handoff section 5, W2).

| Item | Package and version | Change | Probe evidence |
|---|---|---|---|
| hygiene | e2e-app lock and legal manifest | lock at rightkit-automation 0.7.9 (also fixed independently in 9de49a17b, #2113); manifest notice digest | CI hygiene `cargo-deny:e2e-app` pass on PR #2105 |
| F02, F03 | @rightkit/logs 0.1.8 | bounded, cycle-safe sanitisation; serial write/collect/clear; failed writes counted | scratch probe: 0.1.7 overflows the stack on a cyclic field; 0.1.8 logs it |
| F05, F16b | rightkit-http 0.4.2, rightkit-google-apis 0.2.5 (held branch) | never retry before Retry-After; over the cap, return with the wait; `RetryPolicy::validate`; zeroizing `Secret` | source read; held on #2114 |
| F06 | rightkit-job-queue 0.6.4 | collision-free lease names; prune only own regular files; rename, never write through links | source read; Pulse copy: pulse#837 |
| F14, F01 | root Package.swift, README.md, swift/README.md | RightKitDesign in the root manifest; counts, version, visibility, licence API | `scripts/swift-root-manifest.mjs` fails before, passes after |
| F04, F13, F18 | @rightkit/app-update 0.4.9 | legacy adapter stays `available`; install rechecks eligibility; scrubbed error text | scratch probe: 0.4.8 reports `staged` and installs after revocation; 0.4.9 does neither |
| F09 | @rightkit/onboarding 0.6.13 | host check narrows, never replaces, the receipt rules | source read |
| F17 | @rightkit/platform-ui 0.4.6 | failed native load retried inside Tauri | typecheck |
| F12 | rightkit-tauri-shell 0.8.15 | three ignored results reported | rustfmt; compile in CI |
| F16a | rightkit-device 0.5.3 | blank slot: compare-then-delete and atomic add | source read |
| A03 | rightkit-assist 0.1.2 (staged) | `PollHost::model_calls_per_day`, default 200; `daily_limit_text` | Pulse half: pulse#836 |
| F07 | rightkit-speech-client 0.5.3, rightkit-agent-tools 0.4.7 | `HostRole::Neutral`, rank 5; `CTL_SPEECH_ROLE` moves to it | read against rightkit-daemon `plan_from` |
| F08 | @rightkit/onboarding 0.6.13 | `./speech` subpath; root re-exports deprecated | repoints: heardright#649, coderight#842 |
| A02 | dictation runtime and engine 0.3.0 (staged) | waivers explained; engine duplicates dated to next major | HeardRight lock: heardright#650 |
| F11 (conditional part) | rightkit-db 0.5.12 (held branch) | a pooled reader returned inside a transaction is closed, not parked | source read; held on #2114 |
| F07 follow-up | rightkit-dictation-core 0.3.12 | exact pin on speech-client moves to =0.5.3 | CI run 47701525751 found it |
| A01 | rightkit-adapt-taste | crates.io: 0 reverse dependencies; consumer README fixed; W7 candidate | crates.io API |
| F10 | rightkit-device 0.5.3 | compatibility re-export dated to the next major | scraperight#296 |
| F15 | release-owned | sent to the release agent | rightkit#2111 |
| hygiene recurrence | release-owned preflight | rule for path-crate versions in consumer locks | rightkit#2110 |

Still held: F16c, F16d and A04 to SERVICE-HOSTING H-1 (not frozen at 9de49a17b). "Minor bump" is read with this repository's 0.x convention (third digit compatible, second digit breaking), so F05 ships as rightkit-http 0.4.2.

## W3 to W7 in this container (7 December)

| Wave | Done here | Blocked on | First step when unblocked |
|---|---|---|---|
| W3 internal cleanup | F11 conditional part (held branch) | The R2 evidence companion (`RightKit-audit-handoff-evidence.zip`) is not in this container or the repository, and Blueprint is unavailable, so the ~5,500 dead-code lines and the 51 + 22 clone clusters have no per-unit evidence to verify against. With no compile here, no internal deletion can be shown to leave public contracts unchanged | On the Dell, with the companion and a fresh Blueprint graph, verify each candidate cluster and compile through the gate |
| W4 pins and mandatory adoption | Issues filed for every app-side half (pulse#836, #837; heardright#649, #650; coderight#842; scraperight#296) | Each app's chat owns its pins (AGENTS.md). Packages from f24fa7b2a are not published yet (CI publication follows qualification). Installed negative journeys need installed apps | After publication, each app chat bumps and runs its installed journey; this lane re-reads their locks |
| W5 canonical mandatory shape | F08 subpath with deprecated root re-exports (first shim) | W1 blocker 1, the owner decision on which metadata admits a unit, gates the metadata backfill (159 crates, 39 npm packages). Mixed-version qualification needs native builds | The owner decision, then backfill in batches that stay under the hygiene fmt budget |
| W6 add-on families | none | The boundary test is measured build and runtime cost, which needs compiles. Device-link layers (A04) are held to H-1 | Measure on the Dell through the gate |
| W7 retire and tighten | A01 recorded as a candidate | It needs W3 to W6 discovery and Adrian's approval for any destructive step. Yanking is a publication action | After W3 to W6 |

GR-28 (cloud-container build governance), pulse, Blueprint and /Volumes are not reachable from this container.

## Update, 7 December 15:40 (Bangkok)

- F11 (rightkit-db 0.5.12) is on main (4e6c5610b): PR #2116 hygiene green, rebased over three other lanes' commits with only shared feed and generated files touched in common; push CI 8e6e0e15f success. Linux direct qualification (qualify-direct run 47780477289): fmt, clippy -D warnings on both feature sets, 6 tests, check and doc pass.
- Linux direct qualification of the batch 1 units (run 47774438501, no publish): rightkit-assist, -device, -speech-client, -job-queue, -dictation-engine, -tauri-shell and the npm units logs, app-update, onboarding, platform-ui pass. rightkit-dictation-core (13 tests) and rightkit-agent-tools (32 tests) compile and test green, and only packaging waits on rightkit-speech-client 0.5.3 reaching crates.io. rightkit-dictation-runtime compiles; its version is unchanged (comment-only change), so it is not re-released.
- ADOPTION.md and the port matrix are regenerated from app heads (8e6e0e15f): CodeRight, HeardRight, MailRight, PostRight, Pulse, ScrapeRight and ViewRight present. CutRight and GenRight could not be attached from this session.
- F05/F16b (rightkit-http 0.4.2): alone it still exceeds the hygiene job limit (PR #2115, run 47768198971, cancelled at 45:12 after Class A and fmt passed). It waits on #2114.
- Publication and Mac/Windows native verification (publish.yml) of the qualified units need Adrian's express approval in this chat. A publish dispatch was refused here as unapproved.
- W3: health/ledger kernel duplication measured and sent to its owner lane (#2117).

## W1 blocker 1 decided, 7 December 2026

Adrian, 7 December 2026, 21:23 Bangkok, in the RightKit audit chat: "W1 blocker 1 is decided: rightkit-ownership.json is the one admission source. A unit's manifest metadata is optional and, where present, is checked against it and never admits a unit on its own."

Consequences, applied by the audit lane:
- Admission: a crate under `crates/` or a package under `packages/` is admitted only by its own `rightkit-ownership.json`, whose `package` equals the manifest name. A new unit's candidate must carry that file.
- Manifest metadata (`[package.metadata.rightkit]`, package.json `rightkit`) is optional. Today it holds only operational keys (`continuous`, `continuous_reason`, `resources`, `permissions`, `supported_targets`, `consumer_patches`, `helpers`, `publishCheck`) and no ownership or admission key, so the check is: where it is present, it names no admission field, and its unit has an ownership file. It never admits a unit by itself.
- The 159-crate and 39-package metadata backfill is dropped. What the check needs is an ownership file for the units that lack one: 29 crates and `@rightkit/build-control-policy`. The crates get declaration-only records (W5 backfill). `@rightkit/build-control-policy` is release-owned, so it goes to the release agent.

## W5 progress, 7 December 2026 (evening)

On main at a78bcaa88. PR #2123's hygiene ran Class A on the same tree: 160 class A change scans and 1,528 gate scans pass, 62 release-tier rules, 0 fail.

- Admission backfill: 28 crates gained declaration-only `rightkit-ownership.json`. `rightkit-roots` follows on its own: it selects 104 crates, past the hygiene fmt budget, so it waits on #2114. `@rightkit/build-control-policy` and the catalog regeneration (222 of 302 units listed; new capabilities need the release owner's approval flag) are with the release agent (#2122).
- The check: `rightkit-lint admission` (@rightkit/lint 0.2.3, staged, not published) reports a unit without its ownership file, a `package` that differs from the manifest name, a missing capability or summary, and manifest metadata that names an admission or ownership key. At a78bcaa88 it gives 302 units, 2 findings (the two above). It is report-only until the release owner wires it in.

| W5 row | Disposition | Owner, issue |
|---|---|---|
| Speech, push-to-talk and microphone (F08) | `@rightkit/onboarding/speech`, root re-exports deprecated; published in 0.6.13 | HeardRight heardright#649; CodeRight imports none (coderight#842) |
| Memory (Pulse membrane CLI wrapper) | Record the boundary reason or move to `rightkit-memory-client` | pulse#838 |
| Hub remote views (Pulse) | Compose `@rightkit/agent-ui-approvals` remote views with customization points | pulse#838 |
| Agent UI copies (CodeRight) | Compose `@rightkit/agent-ui-components` | coderight#844 |
| Model keys (MailRight; HeardRight mobile; CutRight) | Move to `rightkit-ai-keys`, or record the mobile boundary | mailright#96, heardright#651; CutRight could not be attached from this session |
| Approvals and scheduling (PostRight, MailRight) | Record the boundary reasons (likely justified) | postright#446, mailright#96 |
| Grants | Two grant systems inside RightKit: the `rightkit-agent-gateway` registry (pairing keys, levels, scopes, audit) and the M22 owner `rightkit-agent-tools` (owner allowlist, journal). Proposed entry contract: `rightkit-agent-tools` stays the M22 owner, and `rightkit-agent-gateway` is the add-on gate for paired remote agents (W6 boundary). Owner decision; unchanged until then | #2099 |
| Device-link product names | `DEFAULT_VAULT_SERVICE = "pulse.device-link"` | held to SERVICE-HOSTING H-1 (device-link*) |

## Decisions, 7 December 2026, 23:43 Bangkok

Adrian, in the RightKit audit chat:
- "Grants: rightkit-agent-tools stays the one grant owner and record. rightkit-agent-gateway keeps pairing, keys and transport for paired remote agents; its permission levels and scopes become views of agent-tools grants, with no second grant store."
- "Publish @rightkit/lint 0.2.3 through qualify-direct, qualified first, the same way as the earlier 11."
- "Make the two-line fix in #2121 yourself and publish @rightkit/logs 0.1.8."
- "The \"release agent\" for scripts/ci and packages/release is now the GPT RightKit migration agent. I've handed it #2114, #2122 and wiring rightkit-lint admission into the gate. Don't wait on anyone else for those."
- "The CutRight model-key item: file it in RightKit, naming CutRight, until a session can attach that repo." Filed as #2125.

Grants entry contract (W5): `rightkit-agent-tools` is the one grant owner and the one grant record (allowlist and journal). `rightkit-agent-gateway` keeps pairing, the hashed pairing keys and the transport for paired remote agents. Its `profile` level, `scopes`, `tools` and enabled skills stop being stored rows: they become views computed from agent-tools grants. Consumers: `rightkit-mail-gateway` (MailRight) and `rightkit-remote-gateway` (Pulse). The work order is in #2126.

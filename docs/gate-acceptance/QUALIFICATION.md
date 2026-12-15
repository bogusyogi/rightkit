# Gate candidate qualification

This document describes the concrete candidate and its acceptance boundary. It is not a release certificate. A source check, a synthetic verifier test, or a process-only run cannot authorize installation.

The engine candidate is [`acbdad618f2c127a2d72324aace78da5885bb453`](https://github.com/bogusyogi/rustright/commit/acbdad618f2c127a2d72324aace78da5885bb453). This RightKit tree pins that revision in the public launcher, workflow generator, qualification workflow and retained Go CLI policy. The staged pair is `@rightkit/release@0.6.103` and `@rightkit/ci@0.5.4`. Versions `@rightkit/release@0.6.102` and `@rightkit/ci@0.5.3` were already published; their bytes are not overwritten.

## System and public entry

Apps and agents enter through `rightkit-gate`. App declarations are inputs to the same gate; the generated declaration must preserve required checks, producers, tests, inputs and outputs. The generator refuses a declaration it cannot preserve or classify. Product-specific executable tests still belong to that product, and a gate pass cannot invent their results.

| Route | Preflight | Local producers and required Go QA | Bound hosted conclusion |
| --- | --- | --- | --- |
| `rightkit-gate --to preflight` | Required | None | None |
| `rightkit-gate --to compile` | Required | Required for selected capabilities | None |
| `rightkit-gate --to ci` | Required | Required before dispatch | Required |
| `rightkit-gate --to ci-only` | Required | None | Required |

`check` remains a compatibility alias. Public JSON records the canonical route, actual engine identity and actual request result. Internal packaging remains part of the existing release path and is not a fifth public route. A missing toolchain can fail a preflight check but must not cause preflight to install it. A compile request may prepare the declared toolchain under the installation lock.

```mermaid
flowchart TD
  C[Apps and agents] --> D[One packaged entry]
  D --> P[Preflight on selected source]
  P -->|preflight| R[Bound result]
  P -->|compile or ci| L[Shared compile lane]
  P -->|ci-only| H[Exact hosted request]
  L --> S[Shared Cargo intermediates]
  L --> T[Required runtime tests]
  P -->|local routes| G[Independent Go QA]
  T --> Q[Local outcome]
  G --> Q
  Q -->|compile| R
  Q -->|ci| H
  H --> R
```

The diagram shows work ownership, not a second scheduler. Rust runtime tests release compile capacity but retain protection for shared inputs. Direct Go QA follows successful preflight and does not take the Rust lane. One active Rust compilation workload may use Cargo's own internal parallelism.

Cargo intermediates, compile ownership, local-source identity records and unit-use metadata have account scope across gate homes. Final products and source snapshots remain private to their gate home. `gate paths --json` is the authoritative path interface used by the shipped cache generator. Shared trimming refuses while another home has a live usage pin.

## Historical requirements and evidence

The [215-observation matrix](README.md) retains its historical dispositions: 119 Active, 27 Revised, 15 Unresolved and 54 Outside. Its historical Replay/Source/Partial/Gap labels remain historical. They are not upgraded because new source code exists. Six of the eight Gap rows (L55, L81, L131, L156, L197, L212) became Partial on 14 December 2026, when each gained a test of its own that runs. L28 and L80 stay Gap: they cite only journeys that existed while they were gaps.

The [53-group design](TESTS.md) defines expected behavior. The engine's [acceptance implementation map](https://github.com/bogusyogi/rustright/blob/acbdad618f2c127a2d72324aace78da5885bb453/testkit/ACCEPTANCE-MAP.md), machine-readable map and flat CSV preserve all 215 IDs, source anchors and remaining proof boundaries. The runner checks the map's structure and actual test declarations before building, then records its digest. That integrity check does not establish assertion strength or behavioral coverage.

Ten compact engine journeys contain 63 named phases. Independent process journeys run in parallel and reuse the candidate binaries. Dependent cold/warm/edit/refusal/recovery phases reuse their own fixture state. Fresh homes are used where an initially empty state or cross-home ownership is the behavior being tested. The packaged native adapter currently serializes launcher requests; it does not establish parallel launcher throughput. Distinct retained compiler, lifecycle and mutation checks remain until equivalent assertions are independently established. The recurring Cargo speed race is absent.

## Required real witnesses

| Requirement | Actual execution | Required observation |
| --- | --- | --- |
| Complete engine outcomes | All process and native manifest journeys on Windows and macOS | Clean exact engine source, every required phase, no selected skips, and exact binary/manifest/map identities |
| Existing packed consumer | Original package through the pinned standard, stale nested Cargo lock, repair, cold/warm native work and stored release reader | Real test and executable output; no new warm job; invalid selectors refused; an output-free failed required test revokes admission |
| Generated mixed plan, B02 | Actual packed app-sync/parser, stable whole-plan generation, Rust/frontend/Go work, malformed source and recovery | Every capability executes, Go consumes actual products, isolated parser bytes match the locked dependency, and repaired native work remains reusable |
| Parser transition, B04 | Previous real parser reconstructed from qualified source, then current packed entry | Specific old Node-capability refusal, candidate success/refusal/repair, unchanged old binary/floor/config; explicitly no claim of executing installer promotion |
| Toolchain recovery, C05 | Two packed consumers, separate gate homes, one empty real Rustup root | Preflight starts zero installers; interruption after actual progress; one successor succeeds; only one active installer; a later request reuses it |
| Local bypass, CI-only | Real packed launcher on each native host while another home holds the compile lane | Successful preflight, zero local broker jobs/Go compilation, exact live dispatch, terminal hosted success, and repeated request reuses the same bound run |
| Hosted cache, D06 | Three fresh Linux runners use original parent packages and one built set of Linux gate/checker/observer binaries | A builds/saves; B restores A, changes Rust, builds/saves B; C restores B and makes Cargo run with unchanged Rust, reporting fresh units and zero compiler starts |
| Mixed source invalidation | Native Rust/frontend/Go journey | Frontend-only changes preserve unchanged Rust; real embedded/build-script inputs invalidate the Rust work that actually reads them |
| Publication | Trusted workflow verifier consumes the original successful producer/native artifacts | Source/run/attempt/pins match, exact original archive hashes match, no repack or missing-evidence waiver |

The D06 child uses the packed generator's path and changed-work helpers and actual `actions/cache` restore/save operations. It authenticates saved cache IDs/sizes, restored content inventories and distinct runner boot IDs. It measures Rust reuse; it does not claim Go cache benefit or a live test of default-branch cache pruning. C05's authenticated witness checks ordered installer events before emitting aggregate counts and a ledger digest; the pure artifact validator does not reconstruct event ordering from that digest.

Targeted synthetic verifier controls are necessary to reject altered or incomplete proof. They are explicitly test data, not evidence that a native command ran.

## One candidate, one original archive pair

The manual `r22-qualification-proof.yml` workflow has one producer, parallel Windows/macOS consumers and one join. Its producer packages both distribution units once through the gate and retains stored admission and output records. The native legs extract those exact archives. The join copies the original archives and native engine/checker bytes; it neither compiles nor repacks them.

```mermaid
flowchart TD
  P[Exact RightKit and engine source] --> A[Original archive pair]
  A --> W[Windows packed consumer]
  A --> M[macOS packed consumer]
  W --> WC[Bound live child and cache proof]
  M --> MC[Bound live child and cache proof]
  WC --> J[Strict joined qualification]
  MC --> J
  A --> J
  J --> V[Trusted publication verifier]
  V --> N[Publish original archives]
```

Each native CI-only request uses an immutable canonical fixture branch. The fixture contains the exact parent commit, engine pin and its own ref; no arbitrary runtime workflow is accepted. The parent and child compare the complete expected file set, modes and bytes. The child authenticates the active parent and its successful original package producer. Child compilation receives no API credential. The parent live step alone receives the write-capable token needed by the existing immutable dispatch binding.

The qualified bundle has fixed paths:

```text
qualification.json
packed/manifest.json
packed/rightkit-release.tgz
packed/rightkit-ci.tgz
stored-admission.json
stored-outputs.json
testkit-manifest.json
proofs/{windows,macos}/{summary,native,dispatch,dispatch-child}.json
receipts/{windows,macos}/receipt.json
engines/windows/{gate.exe,gate-standard.exe}
engines/macos/{gate,gate-standard}
```

`publish-direct.yml` uses the gate source profile to authenticate the original successful qualification and its artifacts. The verifier runs from the trusted publication workflow revision. Candidate files are data, not executable verifier code. A qualified branch is reusable only after its exact commit is an ancestor of trusted main; a rebased or altered candidate does not inherit that proof. Product publication retains its existing independent profile. The previous release version's `allow_missing_assets` dispatch exception is retired rather than carried into this candidate; the gate source profile requires complete native evidence without that waiver.

## Launch and completion

1. Commit and source-check the engine candidate. Qualify its exact SHA/tree through the existing manual engine workflow.
2. Pin that exact engine in one RightKit candidate and source-check the exact RightKit commit.
3. Materialize the [canonical live fixture](live-fixture/README.md) with those two commits. Commit only its canonical bytes to the named immutable fixture branch.
4. Start the paired qualification at the candidate ref with `admission_commit` and `ci_only_fixture` set to those exact full commits.
5. Read every native/job result and retain failed-step diagnostics. A red run requires a named cause and its regression protection before another candidate attempt.
6. After matched required evidence passes, land the exact candidate without rewriting its ancestry and publish only its qualified original package pair.
7. Provide the exact commits, package versions, hashes and run links for installation. Installation and native application verification follow qualification.

The parent jobs are bounded to 15 minutes for production, 35 for each parallel native leg and 5 for joining. The live child has three sequential eight-minute job caps; the local wait is bounded to 25 minutes. C05 has its own eight-minute bound. These are failure limits, not measured completion promises.

Interactive Windows no-visible-console behavior still needs an actual interactive session; headless CI cannot establish it. Product-specific signing, installed product journeys and private distribution dry runs retain their stated scope. Neither a successful compact manifest nor this document certifies every historical assertion.

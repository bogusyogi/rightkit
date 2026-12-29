# rightkit-code-audit-engine: stage 2, cutting the dependency cycle

Stage 1 split files and moved `wf_port` (except `wf064::runtime`) and nine security modules into their own crates. The engine `src/` is about 145,700 lines, over the 20,000 cap.

## What blocks the split

A scan of `crate::` and `super::` references (tests left out) finds one cycle of 46 modules, about 64,000 lines: `plan`, `integrity`, `execution`, `assurance`, `inventory`, `snapshot`, `next`, `continuation`, `review_runtime`, the reasoning providers and the legacy providers, among others. A crate cannot be cut through it.

## Back-edges to remove first

Core modules that reach up into providers or the runtime:

| From | To | Cut |
| --- | --- | --- |
| `integrity` | `native_providers::reasoning::ingest` | move the shared type or constant down into core |
| `plan` | `native_providers::legacy`, `legacy_checks` | move provider ids and specs into a core registry table |
| `host_owner` | `native_providers::code::{android, gradle_model}` | core defines a trait, the code providers implement it |
| `runtime_obligations`, `artifact_evidence` | code, legacy and security providers | same: trait or data type in core |
| `continuation`, `next` | `reasoning`, `review_runtime` | move them above the providers, with the runtime |

## Order

1. Cut the back-edges above, one at a time, running the Linux compile loop after each.
2. Extract `core` (plan, DAG, scheduler, execution, assurance, journal, snapshot, report).
3. Extract the providers: code, architecture, legacy, and reasoning as two crates (about 25,000 lines without tests).
4. Extract `review_runtime`, `next` and `continuation` into `rightkit-code-audit-review-runtime`.

Public paths stay as `pub use` re-exports in the engine. Line counts need at least eight sub-crates.

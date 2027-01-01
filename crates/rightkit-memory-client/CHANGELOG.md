# Changelog

## 0.6.0

- New `secret_check` (`detect`, `find_spans`, `SecretSpan`): what a pushed memory may not hold, the same code, classes and offsets as `rightkit-context-store`'s push check, here so a host needs no engine crate for it. It is not `screening::screen`.
- Breaking (feature `transcript-host`): `TranscriptSources::sync_protected` and `sync_local` take one more argument, `account`, which names the Codex sessions folder and the Claude `sessions` folders (`AccountFolders`). The host finds them; `rightkit-chat-bridge` is no longer a dependency. `account` is not asked when the protected settings cannot be read or the lane is off.
- Breaking: `MemoryTier`, `MemoryEntry` and `default_scope` are declared in this crate, at the same paths and with the same JSON, and `rightkit-memory-core` is no longer a dependency. A client no longer pulls in the engine. Code that handed this crate a `rightkit_memory_core::MemoryTier` or `MemoryEntry` value must convert it: the two are now different Rust types with one wire shape.

## 0.5.0

- Breaking: needs `rightkit-agent-coding-tools` 0.4, whose types this API shows.

## 0.4.0

- Breaking for dependents: needs `rightkit-context-protocol` 0.4, `rightkit-context-client` 0.3, `rightkit-memory-core` 0.4, and types of at least one of them are in the public API.
- Additive (feature `host`): `HostClient::embed`.

## 0.3.0
- `MemorySaveTool::without_provenance`, for a host that keeps no provenance table; `rightkit-agent-server` uses it in place of its own copy. Not compiled.
- Security, not compiled: screening also rejects what `rightkit_logs::secrets` finds; `rightkit-logs` is now always a dependency.
- **Breaking** (not yet published): `enrolment::ClientCommand` takes `binary: Option<&Path>` and `captured`, and `ClientTexts` has `off`. `run` does `context-hook` and `context run` itself and exits 2 without the memory program. Moved from a host, not compiled.
- Additive, moved from a host, not compiled (feature `transcript-host`): `transcript_host::{TranscriptSources::sync_protected, ProtectedSync}`, the manifest sync under the host's protected settings.
- Feature `transcript-host`: `transcript_host`, with `TranscriptSources::sync_local`: this computer's Codex and Claude transcript folders and the rule for an ended pairing, from the app. Written, not compiled.
- Fixed: a turn got no memory context when the message started with `-` (a bullet list) or was too long for a Windows command line (a pasted log). Prompts and search queries are passed so a leading `-` is read as text, and one over 12,000 characters is sent as its first and last 6,000. Not compiled.

- **Breaking** (`transcript_sources`): the free functions `sync` and `manifest` are no longer public; call `TranscriptSources::sync`, which takes a `SyncInput`. `ManifestChange::Removed` is gone (switching off writes a disabled manifest, `SwitchedOff`), `Written` carries `left_out`, and the enum derives `Debug`, `PartialEq` and `Eq`. Written, not compiled.
- `transcript_sources::TranscriptSources` keeps a record of known and revoked sources: a missing folder stays listed, a refused or unpaired device goes to the manifest's `revoked` list until the engine has nothing of it, and at most `MAX_SOURCES` are listed. `HostClient::transcript_revocations_pending`. Written, not compiled.
- Fixed before its first release: a revoked computer's leftover mirror folder could be listed as a source again. A revoked id is forgotten only when the engine has nothing of it and its folder has been seen gone, `revoke_peer` takes the mirrors folder and records every refusal whose folder is there, a missing record is taken from the manifest, and no new peer is listed while the registry cannot be read. Written, not compiled.
- `transcript_sources` (the ledger's source manifest, from the app) and `membrane::LocatorRoots::installed_with`. `membrane::verify_artifact`: the owner and artifact checks of `verify_payload`, without running the payload. Written, not compiled.
- Feature `host`: `host_client` (resident status and build, CLI views) and `auto_enrol` (the enrolment queue), from the app. Written, not compiled.
- `enrolment::{ClientCommand, ClientTexts, registry_file}`: the enrol and unenrol command flow and the project registry path, from the app. Written, not compiled.

- A save whose exact text another memory already holds (`already-stored`) is reported as already submitted, with that memory's id. Not compiled.
- New `enrolment` module: which repository and clone names each git root is enrolled under, which roots are never enrolled, and the locked mapping file. The host passes the state directory, the lock label and the project-registry path. Not compiled here.
- `MembraneMemoryBackend::put`/`try_put` keep the memory's name, scope and tier (`memory push --name --scope --tier --json --stdin`, coderight#218), accept the id Membrane assigns, and refuse a tier other than semantic before storing; `memory_save` reports the stored scope and tier, a repeat, or an older memory kept instead (new `MemoryBackend::save`). A `membrane` without those flags refuses the save. Memory text is no longer passed as a push argument. New `MembraneBackend::memory_push_placed`.
- New `MemoryBackend::recall_for_repository`: `memory search --repo`, scoped by Membrane with no client-side filter (coderight#120).
- New `MembraneBackend::context_pull_receipted` and `receipts_mark` record a request id and confirm delivery (coderight#265).
- `AdaptClient::status` and `adjudicate_taste` call Membrane, and new `AdaptClient::mine_session`, with the matching `MembraneBackend` methods (coderight#395).
- New `ContextPull::sources()` returns each delivered item's id, source ref and source hash (coderight#67).
- `ContextSource` carries each item's `trust_class` and `instruction_policy` when the pull sends `trustClass` and `instructionPolicy` in `detail.sources`, and `None` otherwise (coderight#67).
- Requires `rightkit-agent-coding-tools` 0.3.0.

## 0.2.1
- The process-wide `MembraneHandle::shared()` is no longer found once and kept (rightkit#1985, coderight#267). While no payload is on the machine it looks again on each call, so a Membrane installed after the process started binds without a restart.
  - New `MembraneHandle::refresh()` looks again and rebinds when the payload or its refusal changed; `MembraneHandle::epoch()` and `shared_with_epoch()` give the binding's epoch, which rises on each rebind.
  - New `BindingState` (`Unbound`, `Bound`, `Refused`) and `MembraneHandle::binding_state()`.
  - Concurrent `refresh()` calls cannot put back an older handle or lower the epoch, nor install a result found under roots that `use_locator_roots()` has since replaced: a rebind commits only if the binding and the roots are still the ones it started from, and otherwise looks again (a few attempts, then it returns the current binding).
  - `blueprint_search` goes through the shared handle (refreshed on each call) instead of `MembraneCli::backend()`.
- New `MembraneHandle::use_locator_roots()` lets an embedding host set where the payload is looked for; `locate` and `locate_verified` follow it. A payload replaced at the same path is verified again on `refresh()` when its size or modification time changed; a replacement with the same size and the same modification time is not detected.
  - The check also covers the runtime manifests stored beside the binary (`manifest.json`, `runtime-artifact.json`): a manifest-only change rebinds and verifies again. A refusal is identified by the payload paths it was found at as well as its text, so two different roots that fail with the same words replace the handle and raise the epoch.

## 0.2.0

- **Breaking.** The Membrane locator is neutral and verified (R20, R21, rightkit#2101 #2102). The `pulse`-named lookup is gone: `BIN_ENV`, `OFF_REASON`, `Unavailable` and `locate_with` are removed.
  - Locating Membrane answers typed outcomes instead of an off reason.
  - On Unix, a payload's owner is checked against the effective user id (new dependency: `libc`, on Unix only).
- Linux has a trust rule (orthic#27 P5, Adrian, 9 December 2026: Linux carries the same context). R20 as first written read every Linux machine as `untrusted`, because no OS code signature exists there. Now a platform with no OS code signature trusts a payload when the owner check passes and the payload is the shared runtime's copy whose SHA-256 and size are the ones the signed runtime-artifact manifest beside it (`runtime-artifact.json`) records.
  - The host verifies that manifest against its pinned runtime-artifact key: `HostChecks` gains `signed_manifest`. Without host checks, Linux stays `untrusted`.
  - Any other binary on Linux is `untrusted`, including one a resident names. No environment variable, argument or build switch names a payload or skips the check. The test seam CodeRight asked for is declined (same ruling).
  - Windows and macOS are unchanged: the OS code signature is the rule there.
  - Membrane's state root on Linux is `$XDG_DATA_HOME` (when absolute) or `~/.local/share`, then `Orthic Labs/Membrane/state`, as Membrane resolves it. It was read from the macOS path.
- CTX-2, LNK-2 and MBR-3 code paths, written behind options that are off (#2025).
- The resident host is behind an option that is off by default (R26, rightkit#2104).

## 0.1.2

- `memory_save` (feature `agent_host`) asks for approval for anything that did not come from the user's own session (`rightkit_agent_policy::memory_write_is_authorized`), tool output included. It asked only for content from outside (web or MCP). Stricter for every host.
- The `agent_host` feature builds against `rightkit-agent-coding-tools` 0.2 and `rightkit-agent-policy` 0.2.4. The 0.1.1 on crates.io was published while the requirement was still 0.1, so a host on coding-tools 0.2 got two copies of the tools crate; this release is the first published with the 0.2 requirement.

## 0.1.1 (2026-11-16)

- Requires rightkit-agent-coding-tools 0.1.8 and names its `os-keyring` feature for `agent_host`, so the build is unchanged (coding-tools no longer implies the OS keyring). No behaviour change.

## 0.1.0 (renamed from `rightkit-memory` 0.1.1)

- Renamed from `rightkit-memory` (library `rightkit_memory_client`): the crate is the client of the memory engine, and the `rightkit-memory` name now belongs to the engine (0.2.0, a facade over `rightkit-memory-core` and `rightkit-memory-store`). Replace `rightkit_memory::` with `rightkit_memory_client::`.
- `backend::MemoryTier`, `backend::MemoryEntry` and `default_scope` are the engine's types from `rightkit-memory-core` 0.1.1, re-exported; the second declaration is gone. Same wire shape; `backend::types::default_scope` is now public (the engine's).
- Builds without the embedding stack: `rightkit-memory-core` 0.2 keeps embedding and retrieval behind its `embed` feature, which this crate leaves off, so `rightkit-embed` (ONNX inference, SQLite vectors) is no longer in its graph or in the graphs of `rightkit-agent-engine-mobile-runtime` and `rightkit-agent-server` through it.
- `src/retriever.rs`, a second retrieval router that was never compiled (not declared in `lib.rs`) and duplicated `rightkit-memory-core`'s routing, is deleted.
- Taken on the recommended option of the 2026-11-11 shape review, pending the owner's confirmation.
- `MemoryCausalOrigin::UntrustedWorkspace` (`untrusted-workspace`, risk rank 2) maps the new `rightkit-agent-policy` `ContentOrigin::UntrustedWorkspace`.

## rightkit-memory, unreleased changes carried into 0.1.0 above

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.
- Removed the `fake-membrane` test-double binary and `tests/membrane_fake_binary.rs` (fake, not end to end).

## rightkit-memory 0.1.1

- Add `agent_host` feature: modules api_memright, blueprint_tools, memory, memory_provenance, memory_save_tool (moved from an agent host binary).

## rightkit-memory 0.1.0 (unreleased)

- Synced with CodeRight: the adaptive retrieval router (`retriever`: bandit, tier router, `RecallCandidate`, `curate_recall_candidates`) and `MemoryStore::as_recall_candidates` are removed; the membrane owns retrieval and this crate ships no embedder.
- First RightKit release, moved from `coderight-memory` (engine).

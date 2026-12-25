# For whoever does the RightKit work: the shared intelligence service

6 December 2026, R11 (every ruling given; R8 to R11 change none; the items marked R9 and R11 are proposals awaiting Adrian's approval). One document, to commit beside `docs/DECISION-SERVICE.md`. Nearly all the code the service needs is RightKit's, and there is no RightKit agent. Adrian, 4 December: "even though it goes to WriteKit, the Pulse will own its bit, you know, and publish WriteKit. There's no WriteKit agent for it to go to." So each ask below names the agent that does it.

It does not change RightKit's role or rules. It is not permission to build, run, publish or push: publication stays through CI after qualification, and gate or broker work follows `docs/GATE-CONTRACT.md`. Everything asked is a generic shared piece, so it belongs in RightKit under `docs/APP-BOUNDARY.md`. Adrian's answers quoted in the common file were typed in claude.ai, not in a Pulse-linked chat; confirm them with him. A document carries no approval.

Read at: RightKit `f86e3203`. Section numbers are the common file's.

## Commit

| Pack file | Commit as |
|---|---|
| Common architecture (canonical) | `docs/DECISION-SERVICE.md` |
| Common evidence (canonical) | `docs/DECISION-SERVICE-EVIDENCE.md` |
| Binding with Membrane (canonical) | `docs/INTELLIGENCE-CONTEXT-BINDING.md` |
| This file | `docs/DECISION-SERVICE-HANDOFF.md` |

RightKit is the only repository that holds the three canonical files. Every other repository's handoff pins their RightKit commit and the SHA-256 in the pack `README.md`. A change is a new revision here and a new pin there.

## What RightKit has today

| Piece | Where | State |
|---|---|---|
| Bounded local inference seam | `crates/rightkit-agent-local-models/src/lib.rs` | No backend; `infer_local_model` returns `NoLocalModelAvailable` |
| Model store, fit verdicts, single-load lease | `crates/rightkit-models` (`suite/lease.rs`, `suite/catalog.rs`, `hardware.rs`) | The lease makes a second process wait; the OS releases it on exit or crash. It does not share |
| Local service convention with takeover | `crates/rightkit-daemon` | Lower rank wins. Used by the shared speech service |
| Embedder in three builds, vector store, resident index, rank fusion | `crates/rightkit-embed` 0.7.1 | In use by five crates and by MailRight and Membrane |
| ONNX runtime owner | `crates/rightkit-onnx` | In use |
| Mail semantic index job | `crates/rightkit-mail-store/src/db/semantic/` | In use by MailRight |
| Voice command catalog and matcher | `crates/rightkit-voice-commands` | In use by HeardRight |
| One "is this a command" classifier | `crates/rightkit-dictation-command-host/src/command_classify.rs` | In use by HeardRight |
| Slash-command table | `crates/rightkit-agent-skills/src/commands.rs` | In use |
| Tool spec and exposure table | `crates/rightkit-agent-tools` (`spec.rs`, `exposure.rs`) | Prana's TGW-1 extends it |
| Launcher core and Windows launcher services | `crates/rightkit-launcher`, `crates/rightkit-launcher-win` | In use by Pulse |
| Export route for the embedder | `scripts/embed-export/eg2-directml/` | Scripts only |

`INDEX.md` and `docs/CAPABILITY-MAP.md` list no decision capability. That is the gap; nothing else here is rebuilt.

## Asks

Each is additive. A crate another app pins is never changed in a breaking way.

### RK-D1. Contract types (section 8)

In `rightkit-agent-local-models`: the common request fields (`caller`, `priority`, `deadline`, `domain`); the typed-questions `kind` on `DecisionRequest`, with per-question `answers` in the result; `SuggestRequest` with `pinned_slots`, and `SuggestResult`; `EmbedRequest` and `EmbedResult` with `pipeline_id`; the backend descriptor; the calibration record with `suggest`, `act` and `hand_up`; the shadow row; the errors `busy`, `deadline_exceeded`, `host_handoff`, `unavailable`. Publish JSON Schemas and fixtures that Legion (Python) can pin.

Doer: the Prana lead. Rides Prana's LMD-1, same write set.

### RK-D2. Capability manifest on the tool spec (section 8)

In `rightkit-agent-tools/src/spec.rs`: `aliases`, `examples`, `slots[]`, `option_source`, `domain`. `rightkit-voice-commands` and `rightkit-agent-skills` expose their existing tables in the same shape; they do not gain a second table.

Doer: the Prana lead for the tool spec (Prana's TGW-1). HeardRight's agent for `rightkit-voice-commands`, in its own window.

### RK-D3. Hosted backend and guided-input assembly (sections 4, 9)

New files in `rightkit-agent-local-models`: `src/hosted.rs` and `src/suggest.rs`.

- `hosted.rs` speaks the typed-questions shape to a provider chosen by configuration, over `rightkit-http`. Before any network call it refuses a request whose `domain` is not general or whose question family is not on the opened list, then builds the outbound body from allowed fields only, caps its size, and runs `find_secrets` from `rightkit-agent-engine-protocol`, refusing on any hit. Refusals fall back to rung 0 and are counted, never logged with content. The key comes from `rightkit-credentials` at the moment of the call and is never held in an environment or a file.
- `suggest.rs` assembles suggestions from manifest words only, honours `pinned_slots`, and drops stale revisions.
- The client side of suggest debounces on the pause, keeps one request in flight per surface and cancels the older one, and stops at a per-session cap. On cap, timeout or offline it returns rung 0 alone, without an error.

Doer: the Prana lead. Prana's proposed LMD-6. In CW2a it runs inside Prana's engine through the library; it needs neither RK-D5 nor RK-D10. Ships only after the pills gate (OD8).

### RK-D4. Local decider backend (section 7)

New file `src/backend.rs`: the first real implementation behind the bounded seam. Which runtime it uses is the spike's answer, not this document's. Check `docs/CAPABILITY-MAP.md` before adding any runtime crate, and add one only if the spike shows `rightkit-onnx` and the embedder's existing export route cannot carry the chosen arm.

Doer: the Prana lead. Prana's proposed LMD-5.

### RK-D5. The resident and the broker (section 5)

A named service on `rightkit-daemon`'s convention, hosted by an open app that holds the lease, and only while that app is open.

- Methods: `embed`, `embed_query`, `embed_batch`, `decide`, `suggest`, `status`. Each calling app is on the allowlist by name.
- Rank, lower number wins, and only a strictly lower number takes over: Pulse 0, HeardRight 1, CodeRight 2, MailRight 3, other Right apps 4 and above. Takeover follows the crate's existing rule; callers use `call_retrying`.
- The host verifies each caller's executable for every method but `status`, and each caller verifies the host. "Same user" alone is not accepted. `embed` is never served to an unverified caller, because embedded text is private.
- One queue with three classes: `voice`, `interactive`, `background`. Background runs in small batches and yields between them.
- The host never receives a caller's grants. A caller sends only the state and the questions it is itself allowed to see.
- No listener beyond the crate's local transport. `remote-loopback` stays off.

Doer: the Prana lead. With RK-D4.

### RK-D6. Catalog rows and lease families (section 7)

In `rightkit-models`: catalog entries for each admitted arm, pinned by file size and SHA-256 as the embedder's are; a lease family per model; the fit rule from Prana's LMD-2. Keep the previous admitted revision installed for rollback. No download route is added for an arm that has not passed admission.

Doer: the Prana lead. Prana's LMD-2.

### RK-D7. Calibration, shadow and promotion (sections 8, 11)

In `rightkit-agent-local-models/src/decision.rs`: load a calibration record per backend, build and question family; refuse to act for a family with none; write shadow rows through the host's journal interface; select the admitted revision, with one switch back to the previous one.

Doer: the Prana lead. Prana's LMD-3.

### RK-D8. The tagger seam (section 5)

U runs in the voice host's own process, not through the broker. The seam is a second backend kind, `tagger`, with its own lease family. HeardRight's 7 November order holds: nothing touches the KWS or recogniser paths before its step 4.

Doer: HeardRight's agent, in the RightKit dictation crates.

### RK-D9. Training and evaluation harness (section 10)

Shared scripts beside `scripts/embed-export/`: the row format, with a `synthetic` flag and its source; the four-way split by date with grouping by session, workflow and near-duplicate; the threshold fit on the calibration split only; the sealed run; the export step; the promotion check across every family's record. Products contribute rows and bars; the harness is one. Recordings and personal data never enter this repository.

Doer: the Prana lead, after the spike.

### RK-D10. The client (sections 5, 16 OD6)

One client for every caller: a Rust library, and a small CLI that speaks JSON on stdin and stdout for non-Rust callers such as Legion. Every host app bundles the CLI. It finds a resident through discovery and asks it; with none, it runs the one-shot: takes the lease within the request's deadline, loads, answers, releases and exits. It follows the race rules in section 5 and returns `busy` or `deadline_exceeded` rather than waiting without limit.

Doer: the Prana lead.

### RK-D11. Mail store through the resident (section 11)

`rightkit-mail-store`'s semantic index job asks the resident for `embed_batch` at `background` priority when one answers, and embeds in process when none does. Vectors still carry `pipeline_id`. Only after the section 11 gate.

Doer: MailRight's agent.

### RK-D12. A lease on every load (section 5)

`rightkit-embed`'s loader and `rightkit-mail-store`'s in-process path take the embedder's lease family, as `rightkit-agent-local-models` already does for its own loads. The resident and every one-shot take it from the start. Membrane's and MailRight's own embedders join when they migrate (section 11); until then they are the recorded exception, because taking it now would make each block the other.

Doer: the Prana lead for `rightkit-embed`; MailRight's agent for the mail store.

### RK-D13. Records

Add the capability to `docs/CAPABILITY-MAP.md` and the crate rows in `INDEX.md` when each ask is published. Record written, compiled, installed and journey passed separately.

### RK-D14. The family registry (sections 8, 9; binding section 3)

Data in `rightkit-agent-local-models`, reviewed like manifests: per question family its id and version, input schema version, `content_class`, allowed backends, `hand_up_to`, owner and calibration record reference. `hosted.rs` refuses by registry entry, never by the caller's `domain` claim; a caller's claim stricter than the registry wins. Membrane's eleven families are registered local-only.

Doer: the Prana lead, with LMD-1.

### RK-D15. Contract additions for memory (binding section 4)

`family`, `content_class`, typed `assertions`, pre-resolved `candidates`, `temporal`, `evidence_refs`, spans with evidence references, per-answer `escalation`, `processing`. Additive; JSON Schemas and fixtures published with RK-D1.

Doer: the Prana lead. Rides LMD-1.

### RK-D16. Provenance and forgetting in the harness (binding section 8)

RK-D9's row format gains source IDs and revisions, owning app, content class, consent basis, labeller. A purge command removes rows by source ID from every split, teacher export and shadow journal and reports counts. The promotion record marks a revision trained on since-purged rows. Sealed sets carry a version; the runner refuses a second admission of one build on the same sealed version.

Doer: the Prana lead, with RK-D9.

### RK-D17. The whole pipeline in `pipeline_id`; shadow-index upgrades (section 11; binding section 7)

`rightkit-embed` already computes `pipeline_id` over the model id, file hashes, prompts, pooling, normalisation, dimension and maximum length, excluding the provider once parity passes (its README). Asks:

- An index-upgrade helper: embed once under a claim, build a shadow index, compare on held-out queries, swap atomically.
- A stored form beside the `pipeline_id`: dimensions and encoding stamped on each vector, and an index that refuses a mixed set. The proposed shared form is 512 dimensions as 8-bit codes with a scale per row (`ResidentIndex` already ranks on 8-bit codes in memory); it is adopted only after Membrane's held-out comparison against 768 four-byte numbers.
- A cross-machine comparison: the parity prompts embedded with the Q4 bundle on the Mac, the Dell and the always-on computer, pairwise, with the same floor as the accelerator check (0.995). Binding journey B-J7 depends on it.
- A way to admit a faster build (E40, the Core ML package) into the circle's shared vectors: a cross-build parity check against the Q4 bundle that, when it passes, lets the faster build stamp the Q4 `pipeline_id`. Until then the circle uses the Q4 bundle everywhere (binding section 7).

Doer: the Prana lead for `rightkit-embed`; each index owner adopts the helper.

### RK-D18. The always-on computer as a host

The always-on computer runs `pulse-engine` (Linux, CPU-only). It needs no local decision model (OD9 withdrawn): its agent uses its model route. Two checks:

- **The server spike.** Can it load the Q4 embedder on demand within its memory and time limits? If yes, it embeds the records it writes; if not, the first eligible desktop embeds them once and the vectors sync back.
- **Service-user plumbing.** `rightkit-models`' lease and `rightkit-daemon`'s discovery work for a system service user (`/var/lib/pulse`) with no desktop session, and `rightkit-credentials` can hold the hosted key there (the ME-4 page notes the credential store fails closed without a session bus).

Doer: the Prana lead.

### RK-D19. The sync service on Cloudflare (ruling, 4 Dec)

The Worker in Adrian's own Cloudflare account (`rightkit-sync`'s HTTP backend and `packages/sync-worker`, D1 and R2) becomes RightKit's sync service and Prana's sealed carrier, usable by every Right app (HeardRight transcripts included). It sees ciphertext only. Close what is missing before deployment:

- deployment itself;
- the account and token piece;
- `pulse` on the Worker's allowlist;
- approval of a new device's key;
- the real per-account size and record limits checked against the expected volume (RightKit's config sets 50 MiB and 40 records per save on the free plan), including synced vectors.

The Drive app folder stays the carrier until the Worker passes a two-device test. The agent deploys; spending is Adrian's (OD-45).

Doer: the Prana lead.

### RK-D20. What the work side needs from the noticing loop and the task contract (R8)

Prana's standing decisions and recurring duties are built on RightKit's existing records (Pulse `docs/architecture/intent-and-work/`). Read in `309b6173`, these are the gaps, each additive:

- **`rightkit-assist`: a repository signal source.** `Source` is `mail`, `calendar`, `schedule`, `ask`. Add a source for a new revision on a watched branch; the host supplies it from Blueprint's watcher.
- **`rightkit-assist`: checks with typed arguments.** `CHECKS` is a compiled-in list of four checks over mail and calendar facts. Add a check that takes a check id and typed arguments, with a registry, so one check serves many standing decisions.
- **Duties between computers.** `Responsibility` and `ResponsibilityLedger` exist; `responsibility` is not one of the journal's twelve replicated collections. Decide with AST-2 how duties and their outcomes replicate.
- **Fields the records lack**, as a contract revision or one new collection (the choice is RightKit's): the originating decision's receipt id; entity ids; a typed check reference beside `success_condition`; a due date; for a recurring duty a period key and watermark; a progress basis; blocking edges across days.
- **Nothing replaces what exists.** No new task record, status list, rule engine, effect state or scheduler.

The first slice (Pulse `docs/architecture/intent-and-work/05` section 3) needs only the first two.

Doer: the Prana lead, for RightKit.

## Not this service

The sync service (RK-D19) is RightKit code but not part of this service. It carries sealed data and decides nothing; no duty lease remains to host (C17).

## Not asked

- A new crate for the service. It extends `rightkit-agent-local-models`, with the client as a small binary target.
- Any change to `rightkit-embed`'s weights or pipeline.
- A second catalog, index or crawler, or any context ranking.
- Removal of anything a consumer pins.

### RK-D21. Origin, evaluation outcomes and links on the records (R9, proposed)

From the research review (Pulse `docs/architecture/research/`; binding section 4b). All additive; none is built, and none starts before Adrian approves R9.

- **Origin on records that cross the seam.** `rightkit-assist` already records a signal's provenance (owner, known sender, untrusted) and whether a fact came from code or a model. Carry that label on every typed fact, finding and occurrence made from the signal, and expose it to hosts. A record made from several inputs takes the lowest origin among them.
- **An evaluation outcome on an occurrence.** Today an occurrence runs or does not. Record one of five outcomes each time a rule or duty is evaluated: act, wait, look for more, satisfied, no longer valid (Pulse intent-and-work `01` section 8). `wait` and `satisfied` are stored, so quiet is visible.
- **A required link to what created a duty or rule.** `Responsibility` and `StandingInstruction` gain a reference to the originating decision or observation; creation without one is refused. This is the same field A7 asks for, made mandatory.
- **A liveness read.** A helper that confirms a task or duty is still open at its current revision before an action runs from stored state.
- **A deferred finding.** The attention Inbox accepts a finding raised already `snoozed` to a stated time, with a reason.
- **Tests.** The joint journeys B-J11 and B-J13, and unit fixtures for inheritance of origin through a summary, a tool echo and a repeated claim.

Not asked for: a content classifier for poisoned text (measured as ineffective against plain false statements), a trust weight in ranking (measured as no better than nothing at a normal setting), or a learned wake trigger (needs labelled data from real use).

### RK-D22 to RK-D28. What R11 adds (proposed)

From the consolidation of 6 December (pack `CHANGELOG.md`). All additive; none is built, and none starts before Adrian approves the R11 set. At RightKit's head (`d2e5eaee`, read on 6 December for paths only) none of this pack's documents is committed. `docs/UNIFIED-AGENT-ARCHITECTURE.md`, with its evidence and handoff files, is a different document (agents, skills, tools and packages); this pack does not replace or amend it. Beside this file, R11 adds three documents to commit in `docs/`: `NATIVE-APP-CONTRACT.md`, `QUALIFICATION.md` and `SHARED-MODEL-RESEARCH.md` (the last is a research note and binds nothing).

- **RK-D22. Work classes and budgets** (service section 5). A class (reflex, tactical, strategic, maintenance), a cost ceiling and a deadline on each request, enforced by the scheduler that exists: admission before load, bounded queues, cancellation, jobs for one revision merged. No new scheduler. Doer: the Prana lead.
- **RK-D23. Installed means verified** (rule S24, D-J16). `rightkit-models` records a hardware profile and marks a model installed only after one verification request passes inside the machine's budget. Inference stays out of the installer: it calls the runtime that already executes the model. Doer: the Prana lead.
- **RK-D24. The embedding path is isolated** (rule S23, D-J17). Three checks in DS-1 part A, read-only: whether the Q4 export exposes token states; whether the ONNX Runtime version `rightkit-onnx` pins can activate an adapter for one run on that export; whether a two-output export for a split trunk is possible. Then a fixture that shows the canonical path returns stock vectors with every head, adapter and branch loaded. Doer: the Prana lead.
- **RK-D25. Two vector keys** (binding section 7, B-J16). `VectorStore` keeps the vector under its identity (content hash, `pipeline_id`, stored form) and a separate association from record id and revision to that identity; deduplication stops at a scope partition; a purge removes the association and then the orphaned vector. The run's execution identity (backend, binary, accelerator, parity result) is stored beside it. Doer: Membrane's owner with the Prana lead.
- **RK-D26. Prove the claim path** (binding section 5; B-J15 and B-J20). On two computers with Drive as the carrier: a partition, a restart, a returning holder. Two things are recorded apart. Safety: whether two computers ever hold a valid claim at once, and whether the former holder stops at its lease bound during the partition without contact. Availability: whether eligible work resumes once the computers and the authority can see each other, and how long it takes. No owner at all during the partition is a pass. If safety fails, bring Adrian one coordinator to approve; build nothing first. Doer: the Prana lead.
- **RK-D27. Map the native shapes** (`docs/NATIVE-APP-CONTRACT.md` section 2). At G0, map `Capability`, `Invocation`, `Result` and `ArtifactRef` field by field onto the tool spec's manifest, `HandoffEnvelope`, `Effect` and the Ledger source reference. Add only what no record has. Doer: the Prana lead, with each app's agent for its own methods.
- **RK-D28. An approval names what was approved** (Pulse intent-and-work `01` section 10; B-J17, B-J19). Today `OwnerApproval` in `rightkit-assist/src/instruction.rs` carries a source, a revision and a time, and a rule is active when the approval's revision equals the rule's. Add the digest of the rule's canonical content (trigger, condition, action, scope), the scope and the approving authority; `is_active` compares the digest, not only the revision. The crate's `digest.rs` already exists. Doer: the Prana lead.
- **RK-D29. Inventory the cryptography, then fix key agreement** (added on 6 December; amended the same day after GPT's and Gemini's reviews; Membrane `03` section 3b; Pulse research note 55). (a) At G0, list every use of public-key cryptography by crate: purpose, algorithm, library, provider and whether it crosses a path others can record. With it: a suite field on every sealed message, bound into the exchange with the wire version, the key's epoch and the recipient's identity; TLS 1.2 off where nothing needs it; and the rule that an account key is handed over only on a direct local path until (b) exists. (b) Before an account key crosses the relay or the internet, and before a second person's data syncs: a second wire version of the `rightkit-sync-keys` transfer and of vault sync that combines X25519 with a standard post-quantum method, then one rotation of the account key. Old versions are refused after cut-over, and a computer returning from offline pairs again. (c) After G0 shows clean Windows and macOS builds with a provider that supports it: post-quantum key exchange in TLS, and whatever `rightkit-mesh` can negotiate at its pinned iroh version. Signatures follow later. Standard, reviewed mechanisms only; no primitive and no combiner is written here. A second agent reviews each step (OD-45).
- **RK-D30. One command to find a capability or a skill** (added on 6 December; amended the same day after review; Membrane `memory/02` section 9; Pulse research note 54). Over `AppContract` and the skill catalog: list, search by name and description against a local snapshot, show one tool's schema, call it. A caller sees only what it may discover; entries carry a revision and an expiry; the snapshot is rebuilt when an `AppContract` or a skill's digest changes; authority is checked again at the call; an advert cannot take a registered capability's name. Every call goes through the caller's own scope, never a shared credential. Files are checked at use as that section's table says, through the handle that is then read, against an authenticated list of digests. No mount, no new runtime, no second registry.

Not asked for: a new gateway, bus or plugin runtime; a claim coordinator before RK-D26 shows one is needed; any training run for the research stages in `docs/SHARED-MODEL-RESEARCH.md`.

## Rulings that shape this work (Adrian, 4 December)

OD1 (ownership and rank, ratified) shapes RK-D5. OD3 (EmbeddingGemma 2, one embedder per machine after measurement) shapes RK-D11 and RK-D17. OD6 (a client every host app bundles) shapes RK-D10. OD8 (p95 at or under 300 ms) gates RK-D3. OD9 is withdrawn (RK-D18). The carrier ruling is RK-D19. One-shot callers are always allowed (OD2, OD10). No ruling is open; confirm the rulings with Adrian before acting, because they were given in a claude.ai chat.

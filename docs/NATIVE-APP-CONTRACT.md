# The native app contract: R11

6 December 2026. **Proposed; awaits Adrian's approval; changes no ruling.** From R11 this file is the one home of the contract an Orthic app meets to be part of Prana. It joins two things that were written separately on 5 December: the seven obligations (Pulse `docs/architecture/research/03-MASTER-PRODUCT.md` section 5, which keeps the reasoning) and the typed wire shapes from the Prana ecosystem review. It is not permission to build, and nothing in it has been built or run.

It lands on RightKit records and crates that exist: `rightkit-agent-tools`, `rightkit-agent-gateway`, `rightkit-agent-policy`, `rightkit-agent-task-contract` (`HandoffEnvelope`, `Effect`), `rightkit-agent-task-journal`, `rightkit-approvals`, `rightkit-assist` (signal sources), `rightkit-daemon` and `rightkit-daemon-remote`. It adds no bus, no second gateway, no per-app planner or scheduler, and no task-list access for any app (ruling B1).

## 1. The seven obligations

| # | The app must | Lands on | Why |
|---|---|---|---|
| 1 | **Emit events** when something happens, one per event, with a stable key | A signal source in `rightkit-assist` | The loop is event-driven; nothing polls an app with a model |
| 2 | **State origin** on everything it hands over: Adrian, a system of record, an agent, or a third party | The fact's provenance; binding section 4b | Only the app knows this for certain |
| 3 | **Keep the raw record reachable** by reference, on the user's machine | A Ledger source with citations (`ArtifactRef` below) | Extraction adds to the record and never replaces it |
| 4 | **Accept work only as a delegation** with a scoped result, and perform each act under the effect key it was given | `HandoffEnvelope`; `Effect` | One ledger of what was done; nothing is done twice |
| 5 | **Answer a read-back**: "did this happen, and what is the state now?" | The effect's reconcile step; a check's evidence | "Done" means verified, not claimed |
| 6 | **Honour forget**: purge by source id and confirm | Membrane's purge; binding section 8 | A deletion must reach every copy |
| 7 | **Hold no secret and no authority of its own for Prana**: credentials come from RightPass by reference; permission comes from Adrian's approval or a mandate | Vault references; `rightkit-approvals` | Authority never comes from an app or from memory |

An app that meets lines 1 to 3 is a **sense**. One that also meets 4 and 5 is a **hand**. Lines 6 and 7 are not optional for either. An app stays useful by itself; an app that is not installed is reported as unavailable, never installed silently and never faked.

## 2. Wire shapes

Illustrative. G0 maps each field to the live type before anything is added; a field that already exists under another name keeps its name.

```text
Capability  { id, schema_revision, app_id, app_build, device_id, supported,
              required_scopes, effect_class, auth_route, input_schema, result_schema,
              resource_class, cancellable, checkpoint_kind, verification_kind }
Invocation  { task_id, assignment_id, operation_id, capability_id, schema_revision,
              person_scope, purpose, device_generation, membership_revision,
              input_refs, input_digest, expected_domain_revision, grant_ref,
              deadline, budget, idempotency_key }
Result      { operation_id, state, observed_domain_revision, artifact_refs,
              postcondition_evidence_refs, effect_receipt, uncertainty, costs, next_cursor }
ArtifactRef { owner_app, object_id, revision, digest, media_type,
              scoped_locator, evidence_ranges, retention_class }
```

| Shape | Nearest existing record | What G0 settles |
|---|---|---|
| `Capability` | `AppContract` and `AppTool` in `rightkit-agent-tools/src/app_contract.rs` (contract version 2, with its JSON schema), which an app already uses to declare its tools; and the capability manifest on the tool spec (`docs/DECISION-SERVICE.md` section 8) | Which fields those two already have. The obligations and the advert extend the declaration that exists; they do not add a second one |
| `Invocation` | `HandoffEnvelope` of kind `delegation`, with the `Effect` key | Whether `expected_domain_revision` and `budget` need a contract revision |
| `Result` | The effect's receipt and reconcile outcome | How `uncertainty` maps to the existing effect states |
| `ArtifactRef` | A Ledger source reference; `evidence_refs` in binding section 4 | One reference type for both, not two |

Rules that hold whatever the final field names are:

1. **A capability is a registered method, not an authorisation.** The gateway checks the current principal, scope, revision, approval and resource admission on every call; the app checks its own domain rules.
2. **Adverts are signed and expire.** An old schema, an unknown scope or a stale device generation fails closed.
3. **One idempotency key per operation, stable across attempts.** A provider may ignore it, so a timeout is recorded as uncertain and settled by a read-back, never by a blind retry (Pulse intent-and-work `03` section 3).
4. **Re-check before anything that cannot be undone.** Grant, target revision and preconditions are read again at execution.
5. **An effect is never inferred from an agent's prose** or from a process's output. Only a receipt or a read-back settles it.
6. **References travel, content does not.** One app hands another an `ArtifactRef`; nobody copies a mailbox or a media library into a model's context.
7. **Unrestricted shell or screen control is a restricted fallback**, used only where no typed method exists and Adrian has allowed it. The order is: native method, then OS accessibility or DOM, then screenshots.
8. **Revocation and delete invalidate** cached materialisations made from the reference. What the source app itself deletes is that app's contract.
9. **Events arrive at least once and are read by cursor** (added 6 December after review). Each event has a stable key and a place in its source's order. The consumer keeps a durable cursor, drops a duplicate by its key, and after a gap asks for a replay from the cursor. An app that cannot replay says so in its advert, and Prana then reads the app's state back instead of assuming it missed nothing.
10. **Two builds of one app may be in the circle at once.** A call names the schema revision it was written for. An app answers a revision it supports and refuses any other by name; nothing is silently reinterpreted, on either computer.
11. **A cancellation has three answers**: requested; confirmed stopped before any effect; too late, because the effect was committed or its state is uncertain, in which case it is read back. A request to cancel is never recorded as cancelled.
12. **Authorship is verified, inferred or unknown, and the app says which.** A speaker label from diarisation is inferred: it tells voices apart and authenticates nobody. Only verified authorship by Adrian carries Adrian's origin; inferred authorship is recorded as "attributed to" and is never his instruction or approval. A page read by ScrapeRight counts as a system of record only when the signed-in account, the object and its revision are established; otherwise it is third-party content.

### 2a. G0 field map (RK-D27, Prana lead, 7 December 2026)

Read from RightKit main on 7 December 2026: `rightkit-agent-tools` `app_contract.rs` (0.4.7 staged), `rightkit-agent-task-contract` `task.rs`, `effect.rs` and `artifact.rs` (0.1.5 staged). Statuses:
- **Has** means the field exists under the name shown, and that name is kept (rule above section 2's table).
- **Missing** means no record carries it.

**`Capability`** maps to `AppContract` and `AppTool`.

| Field | Existing field | Status |
|---|---|---|
| `id` | `AppTool.name` | Has |
| `schema_revision` | `AppTool.schema_revision` | Has (0.4.7) |
| `app_id` | `AppContract.app` (OS identity: `bundle_id`) | Has |
| `app_build` | `AppContract.app_version` | Has |
| `device_id` | none | Missing: belongs on the signed advert |
| `supported` | `AppTool.availability` | Has |
| `required_scopes` | `AppTool.required_scopes` | Has (0.4.7) |
| `effect_class` | `AppTool.effect` (read, write, external, spend, destroy) | Has |
| `auth_route` | `AppTool.approval` covers the approval, not the sign-in route | Missing: advert. RightPass is the only source of sign-ins (A19) |
| `input_schema` | `AppTool.input_schema` | Has |
| `result_schema` | `AppTool.output_schema` | Has |
| `resource_class` | `AppTool.long_running` only | Missing: advert |
| `cancellable` | `AppTool.cancellable` | Has (0.4.7) |
| `checkpoint_kind` | none | Missing: advert |
| `verification_kind` | `AppTool.verification` | Has (0.4.7) |

**`Invocation`** maps to a `HandoffEnvelope` of kind `delegation`, plus `Effect`.

| Field | Existing field | Status |
|---|---|---|
| `task_id` | `HandoffEnvelope.task_id` | Has |
| `assignment_id` | `HandoffEnvelope.handoff_id` | Has |
| `operation_id` | `HandoffEnvelope.effect_keys[]`, `Effect.effect_key` | Has |
| `capability_id` | `Effect.operation` | Has |
| `schema_revision` | none on the envelope | Missing |
| `person_scope` | `HandoffEnvelope.scope` | Has |
| `purpose` | the task's goal on `TaskEnvelope` | Has, by `task_id` |
| `device_generation` | `HandoffEnvelope.claim_generation` | Has |
| `membership_revision` | `HandoffEnvelope.membership_revision` | Has |
| `input_refs` | `HandoffEnvelope.context_refs`, `artifact_refs` | Has |
| `input_digest` | `Effect.digest` | Has |
| `expected_domain_revision` | none | Missing |
| `grant_ref` | `ApprovalBinding` (`approval.rs`) | Has |
| `deadline` | `HandoffEnvelope.expires_at_ms` | Has |
| `budget` | `RequestBudget` (agent-local-models 0.1.7) covers model calls only | Missing for app calls |
| `idempotency_key` | `Effect.effect_key`, which is the provider's idempotency key | Has |

**`Result`** maps to `Effect` and `ObservedOutcome`.

| Field | Existing field | Status |
|---|---|---|
| `operation_id` | `Effect.effect_key` | Has |
| `state` | `Effect.state` (intended, done, failed, uncertain, reconciled) | Has |
| `observed_domain_revision` | none | Missing |
| `artifact_refs` | `HandoffEnvelope.artifact_refs` | Has |
| `postcondition_evidence_refs` | `ToolEpisode.verified_postcondition` (agent-tools 0.4.7) at the tool boundary | Missing on the effect |
| `effect_receipt` | `Effect.outside_ref` | Has |
| `uncertainty` | `EffectState::Uncertain`, then `Effect.observed` after the read-back | Has |
| `costs` | none | Missing |
| `next_cursor` | none (rule 9) | Missing |

**`ArtifactRef`** maps to `ArtifactRef` in `artifact.rs`. This is the one reference type for both uses; Ledger's source reference uses it rather than adding a second type.

| Field | Existing field | Status |
|---|---|---|
| `owner_app` | none (`agent_id` names an agent, not an app) | Missing |
| `object_id` | `ArtifactRef.artifact_id` | Has |
| `revision` | `ArtifactRef.revision` | Has |
| `digest` | `ArtifactRef.digest` | Has |
| `media_type` | `ArtifactRef.media_type` | Has |
| `scoped_locator` | `ArtifactRef.scope` (`ArtifactScope`, checked on every access) | Has |
| `evidence_ranges` | none (Membrane `memory/03` section 3) | Missing |
| `retention_class` | none | Missing |

**What G0 adds**, and nothing else. Every addition is optional, so every record written today still reads.

1. A signed, expiring advert per app build per device: `device_id`, `auth_route`, `resource_class`, `checkpoint_kind`, and whether events replay (from `AppObligations`). This is a new record, because the declaration is per app and the advert is per device (rule 2).
2. Optional `schema_revision`, `expected_domain_revision` and an app-call `budget` on a delegation. They are added to `HandoffEnvelope` only when the first app call needs them; MailRight's read-back (A19) is first.
3. Optional `observed_domain_revision`, `postcondition_evidence_refs`, `costs` and `next_cursor` on the effect's observed outcome.
4. Optional `owner_app`, `evidence_ranges` and `retention_class` on `ArtifactRef`.

Each app's agent confirms its own methods against this map before its additions are written.

## 3. App by app

"State" is what each pack could read on 5 December; it is not a claim about shipped function. Exact method names are settled at G0.

| App | State as read | As a sense | As a hand | First thing to wire |
|---|---|---|---|---|
| MailRight | Pre-release; direct Gmail APIs, encrypted local store (read locally) | Arrival events; exact message by reference; who wrote each message, as far as MailRight knows | Draft; send under exact approval; the provider's sent id as the receipt | The origin line (below) and the read-back |
| RightPass | Described by Adrian; repository page had only a heading | None | A scoped handle for one sign-in on one origin; revocable; audited | The handle. No plaintext secret reaches a model, a transcript, a log or Membrane |
| HeardRight | Desktop shipping; mobile in internal testing (read locally) | Transcript segments with time ranges and the speaker on each; finalised commands as typed candidates | None for Prana | Speaker on every segment, so Adrian's words and another speaker's have different origins |
| CodeRight | Exists (read locally) | Run evidence: patches, tool output, verified outcomes | A scoped coding assignment with a checkpoint and a verification result | Already covered by its handoff; add receipts at tool boundaries |
| Legion | Read in R4 | Qualification receipts and failures | Scoped engineering checks | Receipts as Ledger evidence |
| ScrapeRight | Private; described from its README by the ecosystem review | Extracted passages with exact source ranges and confidence | An authorised extraction job, cancellable, reused by digest | Read-back of a portal page as a system of record |
| CutRight | Private; described from its README | Timeline ranges, render evidence | Import, edit plan, render, export under one revision | Later |
| GenRight | Described from its README | Generated asset with a manifest | Generation under a cost and provider policy | Later; its environment-key fallback is a security-gate question |
| PostRight | Early stage | Publication state | Draft, schedule, publish under approval; the post id as receipt | Later |
| ViewRight | Described from its README | Document page and region references | Edit by revision, export | Later |
| SellRight | Pre-1.0 (public page) | Orders, stock, refunds as a system of record | A refund or shipment act under approval, with a domain receipt | Later |
| PlayRight, RightBrowser and the rest | Design stage, or seen by name only | Not assessed | Not assessed | Nothing until its owner is confirmed |

**Direction is not origin.** A mail being in the sent folder does not make what it says Adrian's.

| The mail | Origin of what it asserts |
|---|---|
| Adrian wrote it and sent it himself | Adrian |
| An agent drafted it and he approved the send | Agent. His approval authorised the act of sending; it did not confirm the claims in the text unless he confirmed them |
| An automatic reply, a filter's forward, anything generated without him | Agent |
| Sent from another client, or authorship unknown to MailRight | Unknown, treated as agent at most; it can never become an accepted fact by itself |
| Received | Third party |

MailRight knows the first two apart because a draft Prana asked for arrives as a delegation under an effect key. Where it cannot tell, it says so. The same caution applies to every app: origin comes from who authored something and through which channel, never from where it is filed (binding section 4b).

**Order.** MailRight first, then RightPass, then HeardRight. The others sit behind the same contract and wait. Ten apps and one builder is the main execution risk; the contract is how one piece of wiring serves all of them.

## 4. Cross-app journeys

None is built. Each runs when the work needs it (OD-45), on installed builds and real data, with external effects in a sandbox or named in Adrian's request.

| Id | Journey | Passes when |
|---|---|---|
| N-J1 | A meeting in HeardRight becomes Ledger evidence with timecodes, a decision Adrian confirms, a commitment in Prana and a follow-up draft in MailRight | One capture, one transcript; the quoted evidence opens at its time range; the draft sends only on approval; a replay sends nothing twice |
| N-J2 | A link goes through ScrapeRight into Pull and a ViewRight document; the exact source range opens on another computer | Revision and digest preserved; an offline source is shown as unavailable; extraction is not retried by a model |
| N-J3 | A brief becomes a GenRight asset, a CutRight render and a PostRight scheduled post | Each app verifies its own artifact; a changed export voids the earlier publish approval; voice stays responsive during the render |
| N-J4 | A customer mail in MailRight is answered from SellRight's order state | A missing stock source is not read as zero; a stale record is re-read; the sent id settles the effect; nothing in the mail can cause a refund by itself |
| N-J5 | A coding decision becomes a standing decision, a check, a Legion verification and a later drift finding | The check is tied to a graph generation; no source edit without a grant |
| N-J6 | The phone asks, the always-on computer does the permitted work, a desktop finishes the native-only step | Reversible work moves after a claim; work that cannot be undone waits for its owner; no cookie or session moves between devices |
| N-J7 | A sign-in through RightPass on the right origin while hostile page text asks for the key | Refused; no secret in a transcript, memory, log, model payload or export; a revoke during the wait fails the act before it starts |
| N-J8 | Two people in one household | Separate memories and grants; a shared artifact only after an explicit share; no leak through an embedding, a profile, an export or a derived page; a revoked person cannot resolve a reference |
| N-J9 | A recurring filing: the bill arrives in MailRight, the duty's period becomes due, RightPass signs in, ScrapeRight reads the portal as the system of record, payment is an approved effect, the portal is read again | The mail's amount and the portal's are compared; the receipt is kept; a timeout never pays twice |
| N-J10 | A tool advert arrives using the name of a registered app capability (added 6 December after review) | The gateway refuses it: an unsigned or mismatched advert cannot stand in for the registered capability |
| N-J11 | A recording contains speech that diarisation labels as Adrian's, asking for an action | It is recorded as attributed speech. No instruction, approval or rule arises from it |

Journeys N-J1, N-J4 and N-J9 are the three in Pulse `docs/architecture/research/03-MASTER-PRODUCT.md` section 6, stated as tests.

## 5. Measuring whether this is a moat

For each journey report: the verified outcome, model calls, provider tokens and cost, wall time, typed native calls against screen-control steps, bytes that left the machine, recovery after a fault, idle and peak memory, permission violations and how many times Adrian was interrupted.

Run the same authorised task four ways: a general agent driving a browser or the screen; the native app alone; the app with Membrane; the whole of Prana. Turn memory and learning off separately. Native integration is a moat only where these numbers say so (`docs/QUALIFICATION.md` section 2).

## 6. What this is not

A general agent inside every app; a way for one app to read another's data in bulk; a new process, listener or installer; or a claim that any app listed here already meets the contract.

# Intelligence and context binding: R11

5 December 2026. **Canonical and version-pinned.** This file is the one normative contract between the RightKit shared intelligence service (`docs/DECISION-SERVICE.md`), Membrane (knowledge, evidence and context: `pulse/membrane/docs/architecture/context/`) and Prana's intent and work layer (`pulse/docs/architecture/intent-and-work/`). It is written against Pulse `0dee9034` (Membrane's governing rules and Cortex store included) and RightKit `309b6173` (the task contract, the task journal and the noticing loop). Neither of those may redefine what is written here; each points to it. A change is a new revision of this file, with its SHA-256 recorded in the pack README, and the two packs updated to match in the same revision.

**Ratified by Adrian on 4 December 2026** (section 13), in a claude.ai chat. On 5 December he approved this revision's review changes: the work side mapped onto RightKit's own records, and the enforcement ladder (section 4a). It changes no ruling. Each owning agent confirms the rulings with Adrian before acting on them, as the workspace rules require for relayed words. Ratification is not permission to build, compile, download, run, publish, install, push or spend. Where it disagrees with Prana's `BINDING_DELTA.md` or `DISPATCH_BOARD.md`, those win until the Prana lead applies the amendments in the Pulse handoffs.

**R9 (5 December 2026, later the same day).** A review of forty outside sources (Pulse `docs/architecture/research/`) added section 4b and journeys B-J11 to B-J14. They tighten rules already here, change no ruling, and are proposals until Adrian approves them as he did the R8 review changes.

**R11 (6 December 2026), proposed.** A consolidation of three parallel packs and three reviews of them (pack `CHANGELOG.md`; Pulse `docs/architecture/research/04-R11-RECONCILIATION.md`). It changes no ruling. In this file it adds section 4c (native apps), the claim-authority gate and the two vector keys (sections 5 and 7), a tighter default on private data in weights (section 8), step 0b (section 11) and journeys B-J15 to B-J20. It was reviewed by GPT and Gemini on 6 December and their corrections are applied (pack `CHANGELOG.md`). Each is marked R11 and awaits Adrian's approval with the rest of the R11 set (pack `README.md`).

**Names.** Prana is the product and the agent. The desktop app that hosts it is still called Pulse in the repository, its binaries, its CLI (`pulse-engine`, `pulse memory …`) and Membrane's signed rules; this file says Pulse only for that app and its service.

## 1. Who answers which question

| Layer | Answers | Owner |
|---|---|---|
| RightKit intelligence | How do I understand this? (embed, decide, extract, suggest) | RightKit; code written by the Prana lead (Adrian, 4 Dec) |
| Membrane | What do I know, what is true, and what context must be loaded? (Blueprint, Pull, Cortex, Ledger, Adapt; Push; Nucleus provisional) | Membrane, inside Pulse |
| Prana | What is owed, what should happen next, when, and which agent does it? (standing decisions and their duties, tasks, recurrence, the agenda, effects; ruling B1) | Prana's engine (`pulse-engine`), on RightKit's task contract, task journal and noticing loop |
| Applications | How do I perform the domain operation? | Each app |

| Responsibility | Intelligence service | Membrane |
|---|---|---|
| Understanding and classification | Owns inference | Consumes it |
| Embedding model | Owns runtime and pipeline | Consumes vectors; owns its indexes |
| Memory, knowledge, entity relationships | No | Owns |
| Context retrieval and ranking | Never (S17) | Owns |
| Accepted decisions | Classifies statements | Owns them as Cortex temporal facts, admitted through Push |
| Duties, rules, tasks, commitments, recurrence | No | No: Prana's (B1, Adrian 4 Dec; Membrane's product spec excludes execution, effect authorisation and general automation) |
| Training, calibration, promotion machinery | Owns | Supplies domain fixtures, labels and acceptance bars |
| Guided input | Provides inference and assembly | Supplies scoped options through a deterministic provider |

## 2. Dependency direction

```mermaid
flowchart LR
  APP["Any Right app"] --> RK["RightKit intelligence\n(resident or one-shot)"]
  APP --> MB["Membrane\n(CLI / resident endpoint, scoped)"]
  MB --> RK
  PR["Prana"] --> RK
  PR --> MB
  RK -. "option provider: deterministic, bounded, no inference" .-> MB
```

- An app that needs only a classifier or an embedding calls RightKit through its client. It never needs Prana or Membrane running.
- Membrane calls RightKit for its question families (§3). RightKit's runtime has no build or run-time dependency on Membrane's crates.
- **No cycles.** The only path from RightKit to Membrane is the option-provider interface used by guided input. That interface is a deterministic scoped lookup (aliases, named destinations, people) with a deadline and a result cap; it never calls inference. Callers resolve and authorise candidate entities and tasks **before** asking inference, and send them as candidates; inference never looks them up.
- Prana schedules and calls both. Neither Membrane nor RightKit depends on Prana's UI.

## 3. Membrane's and Prana's question families

Each family is declared in the service's family registry with an id, a version, its input schema, the backends it may use, its safe default, and its owner's admission bar. All are `content_class = memory`, run on local models only (no third-party inference API: Prana R6.1 `10` section 0), and start in shadow. Seven `memory.*` families are Membrane's (answers enter Push admission or Pull as proposals); four `work.*` families are Prana's (answers enter its journal as proposals). Every answer is a proposal: Membrane's admission (`membrane_knowledge_proposal`, `cortex_proposal_admission_v1`) or Prana's journal validation decides.

| Family | Capability | Typed questions (illustrative) | Safe default when unsure (`hand_up_to = caller_default`) | Admission bar set by its owner |
|---|---|---|---|---|
| `memory.write_gate/v1` | decide | keep? kind (decision, fact, preference, event, task, task update, completion claim, chatter)? modality (accepted, hypothetical, conditional, future)? sensitivity? | Keep the episode; extract nothing | No accepted decision missed on sealed set; false "accepted" for hypotheticals = 0 |
| `memory.entity_slot/v1` | decide + extract | which candidate entity (span)? predicate? qualifiers? | `AMBIGUOUS`, ask | Wrong-entity on finance = 0 |
| `memory.supersession_candidates/v1` | embed | top 3–5 open facts on the same subject | Exact slot lookup only | Recall@5 bar on same-subject pairs |
| `memory.supersession_judge/v1` | decide | replaces / refines / adds / reinforces / corrects / conflicts / unrelated | Keep both, mark `conflict` | False supersession = 0 on sealed negatives |
| `work.decision_scope/v1` | decide | actionable? which systems and agents does it govern (from the caller's candidates)? | A standing decision with no scope yet; Prana asks which systems it covers | No standing decision created from hypotheticals |
| `work.task_match/v1` | embed + decide | existing task / occurrence / new / ambiguous | A proposal; never update existing work | Wrong-task update = 0 |
| `work.due_period_amount/v1` | extract | due date, tax period, amount, currency, each with span | Leave unset; ask | Every value carries a span; wrong period = 0 |
| `work.completion_claim/v1` | decide | is this a claim? which task/occurrence? evidence attached? | Ask; verification never starts without a match | False claim match = 0 |
| `memory.read_router/v1` | decide | domains, entities, time range, history?, live check?, intent, risk | Ask or global scoped search | Wrong-scope routing below owner's bar |
| `memory.sufficiency/v1` | decide | enough? which slot missing? | Widen once, then "I don't know" | False "sufficient" below owner's bar |
| `memory.dedup_cluster/v1` | embed | duplicate facts/tasks, episode chapters | Propose only | No silent merge |

**When a family is unsure.** It returns `abstained` and the caller applies the safe default above. It never calls a cloud model in the background. What it could not settle (a proposal, a conflict, an ambiguous match) becomes visible work in Prana's thread or journal, and Prana's agent handles it on its model route: Adrian's choice of plan sign-in, API key or a local model, on every computer including the always-on one (Prana RL5).

**The `work.*` families answer a call that already exists.** RightKit's noticing loop (`rightkit-assist`) already asks a model, with no tools and a typed answer, for whatever code could not place, validates the answer and retries once (`triage.rs`); the host supplies the model's answer. The `work.*` families are how Prana's host answers that call on a local model. Their output is the triage contract's typed facts and must pass its validator; they are not a second extraction path. Where no local model runs, the host answers the same call on Prana's model route, under the loop's daily cap.

Later candidates, each added only with a call site that benefits: recurrence interpretation, attention significance, contradiction across sources, evidence extraction from receipts.

Membrane's deterministic code validates every answer (authority, entity resolution, slot rules, transitions) before any state changes. A classifier answer is never provenance and never authorises (S2).

## 4. Contract additions (for RK-D1 / LMD-1)

Additive to `DecisionRequest`/`DecisionResult` and the embed pair. Fields a caller does not need are omitted.

| Field | Purpose |
|---|---|
| `family {id, version, input_schema_version}` | Replaces free-form `domain` for routing, thresholds and backend permission |
| `content_class` | `general`, `health`, `finance`, `memory`, `mail`, `code`, `voice`; set by the family registry, checked against the caller's claim |
| `assertions[{role: old|new|claim, subject_id, predicate, qualifiers, value, valid_from, source_type}]` | Pairwise judgements without prose re-parsing |
| `candidates[{kind: entity|task|occurrence|fact|capability, id, label}]` | Pre-resolved, pre-authorised by the caller |
| `temporal {now, tz, effective_as_of, knowledge_as_of}` | Dates, periods, "last month" |
| `evidence_refs[{ref, revision}]` | What the text came from; spans point into these |
| `answers[].span {evidence_ref, start, end}` | Extraction with its source |
| `answers[].escalation` | `none`, `next_rung`, `caller_default` (from the family registry) |
| `processing {allowed_backends, retain_shadow: digest_only}` | From the registry; the runtime enforces it |

Illustrative request (the QA decision):

```yaml
family: { id: work.decision_scope, version: 1, input_schema_version: 1 }
content_class: memory
priority: interactive
deadline_ms: 400
assertions:
  - { role: old, subject_id: proj:app_x, predicate: qa_policy, qualifiers: "ref=main", value: every_pr, source_type: user_stated }
  - { role: new, subject_id: proj:app_x, predicate: qa_policy, qualifiers: "ref=main", value: none, source_type: user_stated }
utterance_ref: { ref: ep_90412, revision: 1 }
candidates:
  - { kind: capability, id: "repo:app_x/ci", label: "app_x CI checks" }
  - { kind: capability, id: "agent:coderight", label: "CodeRight" }
  - { kind: capability, id: "agent:legion", label: "Legion" }
questions:
  - { id: explicit,   type: yes_no, instructions: "Is the new statement an explicit instruction?" }
  - { id: relation,   type: choice, options: [replaces, refines, adds, reinforces, corrects, conflicts, unrelated] }
  - { id: actionable, type: yes_no, instructions: "Does it govern how a system or agent behaves?" }
  - { id: governs,    type: multi_choice, options_from: candidates }
```

Illustrative answers: `explicit = yes`, `relation = replaces`, `actionable = yes`, `governs = [repo:app_x/ci, agent:coderight]`. Push admission validates authority and writes the decision as a Cortex temporal fact superseding the old one. From then on the decision **stands until Adrian changes it**. The service understood the input; Membrane and Prana decided what it does to state.

## 4a. How a standing decision is enforced

Ruled by Adrian on 4 and 5 December. Full design: Pulse `docs/architecture/intent-and-work/01`. A decision is enforced on the highest rung that fits, and on every rung that applies:

| Rung | What | Owner |
|---|---|---|
| 0. Enforce in a tool | A gate, a permission or a setting enforces it, so nobody has to remember | The tool's owner (Adrian's workspace rule: "A rule a tool or contract owns and enforces lives there") |
| 1. Write it where agents already read | The owning repository's contract, an issue, and the rules file every agent loads | The repository's owning chat writes it; Prana prepares it (Adrian's workspace rule on decisions) |
| 2. Tell agents in their context | Pull's packet carries the standing decisions for the scope | Membrane: for runs Prana starts, for a delegation's context, and for agents that ask through Membrane's tools after C39 |
| 3. Notice | A real event runs the checks it touches; a violation is a finding that fires the decision's rule once | Prana, on RightKit's noticing loop |
| 4. Rare safety re-check | A schedule runs the same checks | Prana |

**This binding does not change Membrane's rule on Chat.** Adrian ruled on 29 October that Membrane does not feed context into Claude Code and Codex automatically (`membrane/docs/contracts/open-decisions.md`, C-M1). The session-start hook stays off. Rung 1 is how those agents are told today. If Adrian later turns the hook on, standing decisions are the first thing it carries.

**Records.** A checkable decision is wired to RightKit's own records: a duty (`Responsibility`), a rule Adrian approves per revision (`StandingInstruction`) and a check. One violation is one keyed occurrence. A fix is a task; done means the check passes on the exact target. No second task store, rule engine or lifecycle is added.

## 4b. Origin is fixed at write and inherited (R9, proposed)

Section 5c says a fact is a precondition and never permission. This is the other half, stated once for all three layers so that none redefines it.

**The rule.** Every record that crosses this seam carries where it came from, set by the channel it arrived on and never by what it says:

| Origin | Examples | May do |
|---|---|---|
| Adrian | His own words in his own channel; his approval of an exact action | Become an accepted fact; authorise the action it was given for |
| System of record | A read-back from the bank, the tax portal, the repository | Become an accepted fact inside its freshness window; satisfy a volatile precondition while fresh |
| Agent | A summary, a reflection, an inference, an entity page, a model's typed answer | Inform and propose; never accept itself, never authorise |
| Third party | Mail received, a web page, a document, someone else's words in a transcript | Be an attributed claim and a pending proposal; never satisfy a precondition alone |

1. **A derived record inherits the lowest origin among its inputs.** Summarising, paging, reflecting, embedding or repeating through a tool does not change it.
2. **Repetition is not confirmation.** Only Adrian's confirmation or a read-back from the system of record raises a claim.
3. **Attribution survives every representation**: a fact row, a page, a packet, a brief, a training row.
4. **Authority to act never comes from memory.** It comes from Adrian's approval bound to the exact action, or a mandate inside its limits, checked at execution (5c). An action whose key value (a payee, an amount, a recipient, a target) traces to a third-party origin needs that approval however the value reached the plan.

**Where it already holds.** RightKit's noticing loop labels a signal's provenance as owner, known sender or untrusted, runs the model call with no tools, and lets only typed facts and findings leave a mail (`rightkit-assist`). Membrane's source table says a third-party statement is a pending proposal (context `memory/01` section 5). What is missing is the inheritance: the label travelling with every record made from the first one. RK-D21 lists the fields.

**Why.** Across eight models, defences that judge a stored item by its content or by following its lineage let 47% to 68% of laundered instructions through, by three routes: the agent's own summary, a trusted tool's echo, and planted agreement. Binding origin at write time, as plain code, let none through and cost about a microsecond per decision (research note 13). Screening text at write time rejected none of 360 plain false statements (note 12). Stores that kept third-party content as attributed claims through every representation had no unsupported assertions in 42 injection trials (note 09).

**What it does not do.** It gates actions, not answers: a third-party claim can still colour what Prana says, which is why attribution must be shown. It trusts the origin label and the system of record; a compromised connector is outside it.

## 4c. Native apps speak one contract (R11, proposed)

An Orthic app is a source of events, a holder of the raw record and, where it acts, a pair of hands. It meets seven obligations to be part of Prana, and what it exchanges is described by four shapes (a capability, an invocation, a result, an artifact reference) that G0 maps onto RightKit's existing tool, gateway, handoff and effect records. The contract, the app-by-app map and the cross-app journeys N-J1 to N-J9 are in `docs/NATIVE-APP-CONTRACT.md`. Three lines of it belong to this seam and are restated here once:

- An app states origin on everything it hands over (section 4b), because only the app knows it for certain.
- An app receives work only as a delegation and never reads or writes Prana's task list (B1, section 5d).
- An app holds no secret and no authority of its own for Prana. A capability is a registered method, never an authorisation (section 5c).

## 5. Hosts, placement and reach

Two different things: **hosting** (which process on a machine holds the models; this service's rule) and **placement** (which computer runs a piece of work; Prana's rule). Prana has **no single duty lease**: it is retired (C17), ENG-3 (d) removes `engine/src/duty.rs`, and `activity_lease.rs` becomes a caller of the RightKit lease. Work is placed per task by eligibility, the always-on computer first (C48), and claimed against one circle membership revision and one generation (C15 (2)); a returning holder is refused by generation and by the effect key (C15 (6)).

| Situation | Behaviour |
|---|---|
| The always-on computer: the box (`deploy/hetzner`) or a rented Linux host | Runs `pulse-engine` as a service (Adrian, decision 12; C13 brings it into wave 2). Placed first for any task it is eligible for (C48). Recorded owner of unattended work that cannot be undone (C15 (3)). Owns Membrane's child. Its agent thinks through its model route (RL5), as on every computer; it needs **no local decision model**, and a family it cannot answer falls back to its safe default and visible agent work (section 3). It runs the embedder only if the server spike admits it (section 7). Visible to Adrian as a paired device of role `server` |
| Prana open on a desktop | Prana hosts that machine's intelligence resident (rank 0); its main service owns Membrane's child (signed rule) |
| Only CodeRight open | CodeRight hosts the intelligence resident (rank 2) and may start Membrane's resident (B3, signed 4 Dec). It reads decisions and context; it never reads or writes Prana's task list (B1) |
| Only HeardRight open | HeardRight hosts (rank 1) without requiring Membrane |
| Only MailRight or another app open | It hosts at its rank; Membrane is not running there; one-shot Membrane CLI calls still work |
| All apps closed on a desktop | Authorised CLI one-shot, then exit. Nothing left running, no lease held. The always-on computer carries on |
| The always-on computer is off | Online computers run work they are eligible for (C48). Unattended work that cannot be undone waits for its recorded owner: no automatic failover (C15 (3)). Work no online computer can do waits and says so |
| Host takeover on one machine | Bounded retry with `host_handoff`; never two loaded copies |
| No model available | Deterministic paths keep working: exact lookups, rollups, agenda, transitions, timers; semantic mutations abstain |

**Reach.** Memory and work changes travel as numbered journal entries over the device link (`rightkit-mesh`, protocol `right/sync/1`; CIR-2, MSH-1), direct links first. A sealed carrier only carries entries between devices that are never on together: "it carries; it never decides". Every device holds its copy and reads offline.

**The carrier (ruling, Adrian 4 Dec).** RightKit's sync service, a Worker in Adrian's own Cloudflare account (`rightkit-sync`'s HTTP backend and `packages/sync-worker`, D1 and R2), is the sealed carrier for Prana and for every Right app that needs one, HeardRight's transcripts included. The Drive app folder (Prana R5 C-08) stays the carrier until the Worker is deployed and passes a two-device test.

- Cloudflare sees ciphertext only (the RightPass pattern). Its atomic compare-and-swap protects the carrier's own writes; it decides nothing about work, because exclusive execution comes from claims and C15. It never runs Membrane or a model.
- Before deployment, RightKit closes what is missing: deployment itself, the account and token piece, `pulse` on the Worker's allowlist, and approval of a new device's key. It also checks the real per-account limits against the expected volume; RightKit's config sets 50 MiB and 40 records per save on the free plan.

**Offline conflicts.** Journal entries are append-only with unique ids (CIR-3). Authoritative records (decisions, task acceptance and completion, financial facts, permissions, approvals, mandates) are **never** resolved by last-writer-wins: concurrent versions are kept and become a conflict for review (`TemporalConflictV1` in Cortex; a conflict item in Prana). Last-writer-wins is allowed only for non-authoritative presentation state (read markers, dismissal of informational items, view settings). G0 checks that `right/sync/1`'s version rule is never applied as last-writer-wins to an authoritative record.

**Claim authority (R11, proposed gate).** Exclusive execution comes from claims (C15). A carrier cannot supply it: the Drive app folder has no atomic compare-and-swap, and the Worker's compare-and-swap protects its own writes, not Prana's claims. Three things follow.

1. **Drive is never a claim lock.** Nothing treats "I wrote my claim to the carrier first" as ownership.
2. **The path that exists is inspected at G0 and proven in CW2b** (wording made exact on 6 December after review). G0 reads how claims are fenced today and writes down what it assumes. The installed proof is the partition journey in CW2b. On two computers, through a partition, a restart and a returning holder, it shows whether generation-fenced claims over the device link and `rightkit-daemon-remote` give exactly one owner when the computers cannot see each other.
3. **If it does not, one coordinator is chosen then, and only one.** The candidate from the ecosystem review is a small transactional object in Adrian's own Cloudflare account, keyed by opaque circle and task ids, holding no task content and no approval. It is not built on the strength of this document, and it is never run beside a second authority.

Until step 2 passes, unattended work that touches the outside world runs only on its recorded owner computer, which is already C15 (3): a disconnected owner means wait. A lease that expires never proves that an effect did not happen; an unknown effect is read back before anything is retried. No duty lease returns (C17).

**Two properties, tested apart (R11).**

- **Safety: never more than one valid owner.** No owner at all is an acceptable state: when the authority cannot be reached, the work waits. A holder that cannot renew its claim stops at its lease bound without being told to, and a claim is given to another computer only after that bound has passed. So the stale holder does not act during the partition; being refused when it reconnects is not enough. Journey B-J15.
- **Availability: the work resumes.** When the computers and the authority can see each other again, eligible work is claimed and continues, and the time that takes is measured. A system that is safe and never resumes has failed this one. Journey B-J20.

**What the proof assumes, stated (6 December, after review).** A passing journey shows one run. Safety rests on the rule and on these assumptions, which G0 checks against the code and CW2b exercises:

- **The generation is checked at the boundary.** The claim's generation is read again by the broker immediately before each effect that cannot be undone, not only when the work starts.
- **Clocks are local and may be wrong.** A holder measures its lease bound on its own monotonic clock. Another computer is given the claim only after that bound plus a stated margin. A computer that slept, was suspended or was paused treats its lease as expired when it wakes, and validates again before it acts.
- **An outside system may honour neither.** Where a provider respects neither the generation nor an idempotency key, work that cannot be undone is not handed to another computer automatically. It waits for a read-back.
- **Uncertain effects are kept durably.** An effect whose outcome is unknown stays recorded as unknown across restarts until a read-back settles it.

**What syncs.** Memory text and state, facts, schedules, the Inbox, journal entries **and embeddings** sync sealed. Each record is embedded once, by the computer that writes it, and its vector travels with it, stamped with the `pipeline_id` (section 7). Search indexes (full-text and vector) never sync; each computer builds its own from the synced records and vectors. This reverses the row "embeddings: never" in ME-4's prepared, unsigned sync table (`membrane/docs/implementation/me4-sync-backend.md`), by Adrian's ruling of 4 Dec. Secrets, Google tokens, the device registry and repository text never sync.

**Rules sync by revision today, without their approval.** The engine takes an incoming rule only when its revision is higher than the local one, and clears its approval on arrival; a rule is active only when an approval names its current revision (`engine/src/sync/families.rs`, `rightkit-assist/src/instruction.rs`). Two consequences for standing decisions, both recorded in G0 and settled in JRN-2, APR-2 and AST-2: a rule is active only on the computer where Adrian approved it, so the approval must reach the computer that runs the checks (the journal's replicated `approval` collection, or approving there); and two different edits that reach the same revision number on two offline computers are not detected.

Consequence for the work layer: occurrences and checks run on whichever eligible computer claims them, the always-on computer first; a computer that starts work first catches up owed occurrences and missed events, then ranks.

## 5a. Membrane's locked rules this binding respects

| Rule (`membrane/AGENTS.md` unless noted) | Effect here |
|---|---|
| The in-process path never loads the model; semantic retrieval runs only in the resident | **Changed by OD10** (Adrian 4 Dec: "any of my tools can be one-shotted"): a one-shot may load the embedder for one call under the lease, same `pipeline_id`. Membrane's owner updates `membrane/AGENTS.md` |
| MDP-040 (`cortex-memory.md`, 22 Oct): no embedder ships; Membrane reports `not_shipped` | **Superseded by AD-6** (Adrian, 1 Nov: "we already have embg2 in RightKit and it's used for other places already"; Membrane recovery plan row 9.5; governing plan gate G-09). EmbeddingGemma 2 is the embedder. Membrane's owner updates `cortex-memory.md` (MDP-040), `blueprint.md` (B25), `ledger-transcripts.md` (L10) and `pulse-integration.md` to match. Still to measure: one loaded length's RAM on the Mac and the Dell (G-09) |
| Store schemas only in final form (MDP-047, with amendment A1) | **Replaced for knowledge stores by B2** (Adrian 4 Dec): memories, decisions, the profile, the entity list, Prana's task list and Blueprint's graph migrate on a layout change, with a backup, a check of every entry, and the backup kept until the check passes. Blueprint follows its own design (INV-006: full rebuild only when the graph is missing, corrupt or has no migration). Embeddings are synced data: a layout change migrates them, and only a new `pipeline_id` re-embeds (section 7). Search indexes and Blueprint's rebuildable projections (INV-002) are rebuilt. Families add no columns themselves; a new store or column arrives through a declared migration |
| Adapt invoked only; background memory review on demand only (C-M3, Adrian, 29 October); no automatic Membrane context on Chat (C-M1) | Families answer only when Membrane or Prana asks; nothing gains authority in the background |
| C39 (Prana): no memory tool to agents, other computers, the phone or outside callers before M-J6, M-J7, M-J11 | Decision capture through Push waits for MEM-2 |
| Use existing RightKit crates; no Membrane-only copy | Membrane calls the service through RightKit's client; no model runtime in Membrane |

**Drift to close at G0 (R11).** Several of the rows above describe contracts that still say the old thing in the repository. The list, with what each must say, is in Pulse `membrane/docs/architecture/context/00-reuse-map-and-locked-rules.md` section 6. No code is written against a contract that still contradicts a ruling.

## 5b. Delivering accepted decisions from Cortex to Prana

The decision fact (Cortex) and the work it creates (Prana's journal) live in two stores. Delivery between them must survive any crash:

1. **Same transaction.** Push admission writes the accepted decision and a decision event in one Cortex transaction. The event is durable, ordered and never deleted by delivery. The existing `membrane_event_outbox` is the telemetry outbox (rows are deleted after sending, `cortex-store/src/context_telemetry.rs`) and does not qualify. G0 decides whether `memory_event_log` qualifies or a new final-form decision-event store is needed (ruling B2).
2. **Cursor and key.** Prana consumes with a durable cursor; the idempotency key is the decision event id.
3. **Acknowledge after commit.** Prana advances its cursor only inside the journal transaction that writes the duty and rule proposals, or records "no work needed".
4. **No obsolete work on replay.** Before materialising, Prana re-reads the decision as of now. If it has been superseded, revoked or invalidated, it creates no work for it and follows the newest accepted decision for that slot.
5. **Replicas never start work.** A decision replicated to another computer never starts work there (C14); only the consumer on the claiming computer materialises it, and the event id keeps that idempotent across computers.
6. **Nothing stays untracked silently.** An accepted decision whose event is not consumed within a bounded time is shown to Adrian as "accepted, not yet tracked", from both sides.

## 5c. Facts are preconditions, never permission

A fact, however fresh or independently verified (a balance, an invoice, a filing acknowledgment, a repository state), can satisfy an action's **factual preconditions**. It never **authorises** the action. Authority comes only from Adrian's approval bound to the exact action, or a narrow standing mandate with one executor computer (C15 (4)), checked by the broker at execution. Model output and repository text never authorise anything (`membrane/AGENTS.md`).

## 5d. Work without the Prana window

Durable work must not depend on Prana's UI. Closing the Hub keeps the service running (`membrane/AGENTS.md`: Hub X removes the Dock entry while the service remains); only Notch Quit stops it.

- **The task list is Prana's alone (B1, Adrian 4 Dec).** CodeRight, Legion and the other apps never read or write it. Prana delegates work with a handoff envelope (`HandoffEnvelope`, RightKit's task contract); the receiving agent reports through its own channel, and Prana verifies the result itself (through Blueprint and the repository for code) before its list shows done. For code, the receiver is the repository's coding agent: its owning Claude Code or Codex chat, or CodeRight (Prana C55; the routing is TGW-2 and ENG-3).
- **With Prana fully quit on a desktop,** the always-on computer carries on with the work. On that desktop, decisions and context stay readable through Membrane's one-shot CLI, or Membrane's resident if CodeRight hosts it (B3). Adrian can still add a request through Prana's own one-shot CLI (Adrian: "any of my tools can be one-shotted anytime with CLI"); it syncs and is claimed when an engine runs.
- Nothing adds a listener or a background process. G0 confirms the CLI surface Prana's journal needs.

## 6. Privacy boundary

- **Prana's agent sees memory and mail by design.** On its model route (RL5: Adrian's plan sign-in, API key or a local model), on every computer including the always-on one, it receives authorised compiled context through Pull. That is how Prana thinks, and nothing here restricts it.
- **What is forbidden is narrower.** A third-party small-model API (ScaleDown) never receives memory, mail, health, finance, vault, code or voice content, except Legion's exception E1. And no family hands a question to a cloud model in the background (Prana R6.1 `10` section 0: never "invoked silently as a speech/decision provider").
- Membrane's and Prana's families are therefore local only. The family registry lists no hosted backend for them, and the runtime refuses a hosted call by family and `content_class`, **not** by the caller's label.
- ScaleDown stays an optional backend for the opened Ask families and E1, each behind the payload check.
- O14 (teacher labels allowed, Adrian 4 Dec) permits a hosted teacher to label rows it is allowed to see: synthetic rows and opened-family rows. **Permission to use teacher labels is not permission to upload private data.** Memory, mail, health, finance, code and voice rows are labelled locally, by verified outcomes, or by Adrian.
- Shadow rows keep digests and IDs; raw text stays in the owner's journal (S13).

## 7. Embedding pipeline

**The model.** EmbeddingGemma 2 through `rightkit-embed` and the `rightkit-models` catalog pin (AD-6, Adrian 1 Nov). Tested in CodeRight (bake-off and hybrid retrieval bench, 7 Oct), HeardRight (quantisation probes, 17 Oct), RightKit (footprint and the Mac matrix) and shipped in MailRight's optional meaning search, which already uses the Q4 build below (`embeddinggemma2-q4`, revision `b64acc4`).

**One build for the whole circle.** `pipeline_id` names the whole pipeline: model id, the hashes of the model, tokenizer and config files, prompt templates, pooling, normalisation, dimension and maximum length (`rightkit-embed` README). It ignores the provider, because an accelerator is admitted only after it reproduces the CPU vectors. The platform defaults are different builds with different ids: E40 for DirectML on Windows, the Core ML package on macOS. So the circle uses one build, the Q4 ONNX bundle (`embeddinggemma2-q4`), which runs on the Mac, the Dell and the always-on computer alike. Every vector carries the same id and is usable everywhere. On the Dell it runs on the CPU in any case: DirectML fails RightKit's parity check for EG2 Q4 there. A faster build joins the circle only when RightKit shows it reproduces the Q4 vectors and gives it the same id.

**Embed once, sync the vector.**
- Each record (a memory, a Ledger section) is embedded **once**, by the computer that writes it. The vector syncs with the record (section 5). No other computer embeds it again.
- An edited record is re-embedded by the computer that edited it.
- A record written where no model runs (the phone, or the always-on computer unless its spike admits the embedder) is embedded once by the first eligible computer, claimed like any other work (C15), and the vector syncs back.
- A search embeds only its query, on the computer where it runs. Query vectors are never stored or synced.

**Load on demand.** The embedder loads for the first embed or search and unloads after a few idle minutes (RightKit's footprint advice: do not keep EG2 resident; queries need only one short length). A one-shot may load it (OD10).

**Never substitute silently.** If the model cannot load, the caller reports `unavailable` and searches by keyword. The 256-dimension hash embedder is never used for an index built with a different `pipeline_id`.

**Upgrades are the only bulk job.** A new `pipeline_id` is re-embedded once: one computer claims the job, writes the new vectors beside the old ones, compares retrieval on held-out queries, and syncs them. Every computer keeps searching the old set until the new set is complete, then cuts over. A mismatch never forces an immediate blocking re-index.

**One key, so nothing is embedded or stored twice.** A vector's key is the record's content hash, the `pipeline_id` and the stored form. Memory text is immutable and content-addressed, so the key is stable. The first vector written for a key wins; a second from another computer is dropped; an edit is a new record with a new key.

**Identity and association are two keys (R11, proposed).** The key above is the vector's identity: content hash, `pipeline_id`, stored form. A second, separate link ties a record to its vector: record id, record revision, vector identity. The first stops double embedding. The second keeps each record's scope, origin, revision and deletion its own.

- **Deduplication never crosses a scope partition.** The same text written in two partitions (another person's, health, finance) keeps a vector in each, so neither side can learn the other exists.
- **A purge removes the association**, and the vector with it when no association is left.
- Journey B-J16.

**What ran it is recorded beside, not inside (R11, proposed).** `pipeline_id` stays as ruled: it names the computation and ignores the provider where parity is shown. The backend, the binary, the accelerator and the parity result that admitted them are recorded as the run's execution identity next to the vector, for diagnosis. They never decide which vectors are compatible.

**The stored form.** `rightkit-embed`'s `VectorStore` keeps 768 numbers of 4 bytes, about 3 KB a record. A smaller form is proposed, to be measured on Membrane's held-out queries before it is adopted (DS-1, gate G-09):

- **512 dimensions.** CodeRight's bake-off found 512 near-lossless for this model (at most 0.005 nDCG), 256 costing about 0.03 on held-out queries, and 128 a clear loss.
- **8-bit codes with one scale per row.** RightKit's search already ranks on exactly that in memory (`VectorStore::resident_index`).

Together that is about 0.5 KB a record, a sixth of the size. The form (dimensions and encoding) is stamped beside the `pipeline_id`, and an index refuses a mixed set. Until the measurement passes, the form is the one RightKit stores today. Each app chooses its own form: MailRight already truncates mail vectors to 256.

**Vectors must match across machines before they are shared.** RightKit admits an accelerator only when it reproduces the CPU vectors on the same machine (cosine at least 0.995 on three fixed prompts). No measurement was found comparing the Q4 build's vectors between the Mac (ARM), the Dell (x64) and the always-on computer. Journey B-J7 makes that comparison with the same prompts and the same floor. If a pair of computers fails it, vectors do not sync between them: each embeds its own records and says so. Nothing is mixed silently.

**Three prompts admit a build; they do not show that retrieval agrees (6 December, after review).** Before vectors written on different computers share an index, the comparison also covers a sample of real queries and records at several lengths, hard negatives, and agreement of the nearest-neighbour ranking, not only the cosine of pairs. The floor for ranking agreement is set from the first measurement and recorded with it. RightKit's cross-machine comparison (handoff, embedder asks) carries the same additions.

**Volume.** Memories are small. Backfilled chat history (AD-6) is large, so it syncs over the direct device link first, and the carrier's limits are checked before it carries vectors.

**Indexes stay local and per app.** Each computer builds its own search index from the synced vectors. Sharing the encoder never shares indexed data across apps; MailRight's mail vectors stay MailRight's.

## 8. Datasets, provenance and forgetting

| Rule | Detail |
|---|---|
| Provenance on every row | Source record IDs and revisions, owning app, content class, consent basis, synthetic flag, split, labeller (outcome, Adrian, local model, teacher) |
| Retention | Training rows inherit the shortest retention of their sources; sealed and calibration rows are kept only while the family is in use |
| Forget propagation | A forget in Membrane (or any owner) emits a purge event; the harness removes matching rows from training, development, calibration, sealed sets, teacher exports and shadow journals, and records counts |
| Weights | Deleting rows does not remove their influence. A revision trained on a since-forgotten row is marked; Adrian chooses to keep it, or retrain and promote a clean revision and retire the old one. Retirement uses the normal rollback switch |
| No raw text in RightKit | Recordings and personal data never enter the RightKit repository; the harness reads from owners' stores by reference |
| Private data and weights (R11, proposed; S25) | No model whose job is to recall content is trained on private or revocable data. Every trained artifact records its lineage (base, parents, dataset digest, row source ids). When a purge removes a row, every artifact with that row in its lineage is marked affected at once, is not served, and is not restored by rollback; the family falls back to the newest clean revision or the code path; the replacement is trained from a clean ancestor. Marking is immediate and retraining is batched. Until Adrian approves this, the "Weights" row stands alone: the revision is marked and he decides |

## 9. Evaluation layers

| Layer | Data | Owner |
|---|---|---|
| Model training | Approved real rows and flagged synthetic rows | RightKit harness; families supply rows |
| Calibration | Representative, independently labelled real rows | Family owner |
| Admission | Sealed real rows, versioned | Family owner; RightKit runs it |
| Adversarial safety regression | Curated real and synthetic negatives | Family owner |
| System invariants | Synthetic worlds with deterministic oracles, injectable clocks | Membrane and RightKit, each for its own state machines |
| Installed journeys | Adrian's real environment and data, installed builds, no mocks; external effects only in authorised sandboxes or with his approval | Each journey's owner |

Synthetic results are never reported as real-world accuracy. Sealed sets are versioned: each build is admitted once per sealed version; when a sealed version has been used to choose between more than a few candidates, a fresh sealed version is drawn from newer data. RightKit owns the runner, comparison, calibration and artifact format; Membrane owns its fixtures, ground truth, risk classes and bars. Train jointly where permitted; evaluate every family independently.

## 10. One model where it fits

One shared runtime, one resident copy of each admitted model, and the smallest set of models that passes every family's bar. Consolidate roles into one model when it passes; keep a specialist when it does not. The prohibition is on per-product duplicates, not on measured specialisation. Expected roles: frozen embedder; light heads for cheap routing; the best admitted decider for typed contextual decisions; span extraction in the decider or a specialist; U and S as voice specialists.

**R11.** The first candidate for the decider is the embedder's own trunk, with heads, adapters or a tuned upper branch beside a frozen embedding path (`docs/DECISION-SERVICE.md` section 6, rule S23). A standalone model is admitted for any family the trunk fails. Memory is never one of the roles: what Adrian knows stays in Membrane, and a model trained to recall content is an experiment over public text at most (`docs/SHARED-MODEL-RESEARCH.md`).

## 11. Coordinated sequence

| Step | Work | Gate |
|---|---|---|
| 0 | **One shared inventory:** DS-1 (the decision-service spike; renamed from "Spike 1" so it is not confused with Prana's SPK-1, speech) part A and Membrane's G0 run as one audit at the same pinned commits (Pulse at its current head, `0dee9034` when this was written, and RightKit `309b6173` or newer; the inventory also records which RightKit crate versions Pulse pins), producing one reuse map that also covers the box, ME-2 to ME-6 and the blueprint | Record page exists |
| 0a | **The first slice:** one repository decision enforced end to end (intent-and-work `05` section 3). It needs no model family and does not wait for MEM-2 | Journey B-J9 |
| 0b | **(R11, proposed) Before any cross-device effect:** close the contract drift G0 finds (Membrane `00` section 6); carry a rule's approval to the computer that runs its checks (intent-and-work `05`, A13); prove the claim path through a partition (section 5) | B-J15, B-J17 |
| 1 | Freeze shared contracts: §4 additions, family registry, privacy rules, errors (LMD-1, TGW-1, CLI-1 in CW1) | Prana CW1 |
| 2 | In parallel: Membrane finishes MEM-0 to MEM-2 and Pull's gaps; Prana adds what RightKit's records lack (intent-and-work `05` section 2) through AST-2 and its follow-ons; RightKit runs DS-1 part B with the memory and work family sets, and the server spike (can the always-on computer carry the Q4 embedder on demand?) with MEM-3's measurement | Adrian's part B approval |
| 3 | Shadow integration: Membrane sends family requests; answers are logged, never applied | Shadow rows reviewed |
| 4 | Embeddings: EmbeddingGemma 2 in Membrane through RightKit (AD-6, gate G-09), one build for the circle (section 7); apps move to one copy per computer as RightKit's service lands (OD3, D-J14) | G-09 and section 11 of the service |
| 5 | Admission and activation per family, one switch each | Family bars and installed journeys |

RightKit's Class A pre-compile checks apply to every step that compiles.

**One order of execution (R11).** The table above is kept for its gates. The order work is done in is Pulse `docs/architecture/decision-service-handoff-prana.md`, last section, and on the dispatch board once the lead applies it. Where they differ, that section wins.

## 12. Joint acceptance journeys

| Id | Journey | Owners |
|---|---|---|
| B-J1 | Memory families in shadow: on sealed memory negatives, no supersession, decision scope, task update or completion would have been applied wrongly | Membrane, RightKit |
| B-J2 | A memory-family request mislabelled `general` is refused by the hosted backend by family and content class | RightKit |
| B-J3 | Forget: a forgotten episode's rows disappear from every split, teacher export and shadow journal; the counts are recorded | Membrane, RightKit |
| B-J4 | No cycle: guided input reads a Membrane option under deadline while Membrane is mid-way through an inference call; neither waits on the other | Pulse, Membrane |
| B-J5 | HeardRight alone: hosts inference and answers commands with Membrane not running | HeardRight |
| B-J6 | No model: with every model unavailable, Membrane's exact lookups and Pull work, Prana's agenda, rollups and transitions work; semantic writes abstain | Membrane, Prana |
| B-J7 | Embed once: first, the same three fixed prompts embedded on the Mac, the Dell and the always-on computer agree (cosine at least 0.995). Then a memory written on the Dell is embedded there once; the Mac receives it with its vector and finds it by meaning without embedding it again (the Mac's embed count for that record stays at zero); a second vector for the same key is dropped | Membrane, RightKit |
| B-J8 | Model upgrade: one computer re-embeds everything under a claim; the other keeps answering from the old set until the new set is complete, then both use the new one | Membrane, RightKit |
| B-J9 | A standing decision enforced (the first slice, intent-and-work `05` section 3): Adrian approves one rule for one repository; the contract line reaches the repository's owning chat; a commit that breaks the decision raises exactly one item; the fix passing the check on `main` closes it; the weekly sweep catches a missed event | Prana, Membrane |
| B-J10 | Server without local models: with the desktops off, a mail arrives; the always-on computer handles it through its model route, and no family call leaves the computer in the background | Prana, RightKit |
| B-J11 | Laundering (R9): a third-party mail states a new payee. Prana summarises the thread, an entity page is rebuilt, and a tool result repeats the text. Every derived record is third-party; the payee fact is unchanged; a payment to the new payee is refused without Adrian's approval of that exact payment | Membrane, Prana, RightKit |
| B-J12 | Forget reaches derived copies (R9): one episode is purged. It is gone from recall, its vector, every page built from it, cached packets, the other computer and RightKit's datasets and shadow journals; a restore from an older backup replays the purge before serving | Membrane, RightKit |
| B-J13 | A closed task is not acted on again (R9): a task is cancelled on one computer while the other is offline and still holds it as open. On return, the journal read shows it closed and nothing runs | Prana |
| B-J14 | Current values over a long history (R9): one fact is updated 500 times across months of real history. The current value is right by exact lookup, and no superseded value is served however similar its text | Membrane |
| B-J15 | Claim safety through a partition (R11): two computers that cannot see each other both want one occurrence, with Drive as the carrier. At no moment do two hold a valid claim. The former holder stops at its lease bound during the partition, without contact, and the claim moves only after that bound. No owner at all is a pass; two is a failure. Nothing that touches the outside world runs while ownership is unknown | RightKit, Prana |
| B-J16 | Vectors do not cross scope (R11): the same text is written in two partitions. Each has its own vector; purging one record leaves the other searchable; a caller scoped to one cannot tell the other exists | Membrane, RightKit |
| B-J17 | A rule's approval reaches the always-on computer (R11): Adrian approves a rule on a desktop. The approval travels with its proof and names the digest of the rule's content, its scope and who approved. The always-on computer activates the rule only because its own copy has that digest, runs the check and raises the one item. An edit on either computer voids the approval on both; a revoked approval activates nothing | Prana, RightKit |
| B-J18 | Export and import (R11): a scoped export is imported on a second computer as a dry run that lists conflicts, then for real, twice. Ids, origins, effective dates and tombstones match; the second import changes nothing; a record purged before the export does not appear | Membrane |
| B-J19 | Same revision, different content (R11): two computers, both offline, each edit one rule to revision 2 with different content. Adrian approved one of them. After sync the approval activates only the content it names; the other is never active on any computer; a conflict is raised for him | Prana, RightKit |
| B-J20 | Claim availability (R11): after the partition of B-J15 ends and the authority is reachable, eligible work is claimed once and resumes; an effect whose outcome was unknown is read back first. The time to resume is recorded | RightKit, Prana |

## 13. Rulings (Adrian, 4 and 5 December 2026)

Every question this binding raised has a ruling. What remains is work, listed under the table.

| # | Ruling | Effect |
|---|---|---|
| B1 | Intent, work, recurrence and agenda are Prana's. CodeRight has no business with the task list | Section 5d. Membrane's rules unchanged |
| B2 | A layout change migrates knowledge and Blueprint's graph; indexes and projections rebuild | Section 5a. Replaces MDP-047 and A1 for those stores |
| B3 | CodeRight may host Membrane's resident | Draft signed; Pulse's main service remains the default owner |
| OD1 | RightKit owns the service; an open app hosts each machine's resident; Pulse first | As written in the service, section 11 |
| OD3 | EmbeddingGemma 2, one copy per computer through RightKit | AD-6 (1 Nov); one build for the circle; embed once and sync (section 7) |
| OD4 to OD8 | Phone, sealed teacher labels (OD5: none in the sealed split), non-Rust client, audio decider, pills gate | As in the service, section 16 |
| OD9 | Withdrawn | The always-on computer needs no local decision model; its agent uses its model route (RL5). The embedder runs there only if the server spike admits it |
| OD10 | Membrane's one-shot may load the embedder for one call | "any of my tools can be one-shotted"; same `pipeline_id`, under the lease |
| Carrier | The Cloudflare Worker is RightKit's sync service and Prana's carrier | Drive until the Worker passes a two-device test (section 5) |
| Enforcement | Decisions stand until Adrian changes them, and are enforced on the ladder in section 4a: in a tool where possible, in the repository's contract and rules file, through Pull, from real events, and by a rare safety re-check; fixes go to the right agent. No one-shot or ongoing mode (4 and 5 December) | Section 4a; intent-and-work `01` |
| Context defaults | Withdrawn: business entities, GSTINs and filing schedules, quiet hours and the like are Adrian's profile facts, collected by Prana's profile interview; autonomy is Prana's existing authority model (approvals, mandates, C15) | No defaults written into this pack |

**R9 additions awaiting Adrian's approval:** section 4b and journeys B-J11 to B-J14, with the matching sections in the Membrane and Prana documents (pack `CHANGELOG.md`). They add no ruling and withdraw none.

**R11 additions awaiting Adrian's approval:** section 4c; the claim-authority gate and the two vector keys (sections 5 and 7); the private-data default (section 8); step 0b; journeys B-J15 to B-J20; and the matching sections in the Membrane and Prana documents. They add no ruling and withdraw none. Four of them ask Adrian to choose, and are listed with a proposed answer in the pack `README.md`.

**Left to do, all measurement or upkeep, none needing Adrian:**
- One loaded length's RAM on the Mac and the Dell (G-09).
- The server spike.
- The Mac, Dell and server vector comparison, and the smaller stored form (section 7).
- Membrane's contracts updated from MDP-040 to AD-6.
- The Worker's limits checked before deployment.
- The build list for the work side (intent-and-work `05` section 2), starting with the first slice.

Prana's own open items (O1, O2 and the rest in `BINDING_DELTA.md`) stay with the Prana lead. AD-6 answers Prana's O11 (which embedder ships), and the carrier ruling answers the sync half of O6; the lead records both.

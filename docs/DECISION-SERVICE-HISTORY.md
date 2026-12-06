# Shared intelligence service: change history

This file holds what changed between revisions of `docs/DECISION-SERVICE.md`. It is history, not design: where a row disagrees with the current file, the current file is right. The current design is `docs/DECISION-SERVICE.md`; the contract with Membrane and Prana is `docs/INTELLIGENCE-CONTEXT-BINDING.md`.

## What changed in R11 (consolidation, 6 December; proposed)

Three packs had grown from R7 in parallel, two of them both called R10. R11 is one tree on this pack's line, with pieces taken from the other two and from two outside reviews (pack `CHANGELOG.md`, `TRACEABILITY.md`). No ruling changed.

| R10 said | R11 says | Why |
|---|---|---|
| Three priority classes order requests | Adds four work classes that bound what a request may cost (section 5) | From the ecosystem pack; a budget is a different thing from an order |
| A model is installed when its files are | Installed means it answered a verification request inside the machine's budget (S24, D-J16) | From pack R8.2 and Linger's practice |
| Arms A1, A2, A3 and C | Adds A4, a split trunk; A3 becomes checkable because ONNX Runtime documents per-run adapters | Section 6; evidence 17 |
| "The embedder's weights are never retrained in place" (S14) | Adds S23: the embedding path is isolated, and that is what is tested (D-J17) | GPT's review: heads, adapters and branches may change if the canonical path cannot see them |
| "Do not keep EG2 resident" | Warm or unloaded is decided by measurement once a decider shares the trunk (D-J18) | The advice and a shared decider pull opposite ways |
| A revision trained on a forgotten row is marked for Adrian | Proposes S25: no recall model on private data; lineage on every artifact; an artifact with a purged row in its lineage is not served and not restored by rollback (D-J19) | GPT's reviews. Binding section 8 stands until Adrian approves |
| One vector key | Two keys: the vector's identity, and a record's association to it; no deduplication across scope (binding 7, B-J16) | The two R10 packs each had one half |
| The carrier carries and never decides | Adds the gate that proves who does decide a claim, before any cross-device effect (binding 5, B-J15) | The ecosystem pack: Drive has no atomic compare-and-swap |
| B-J1 to B-J14, D-J1 to D-J15 | Adds B-J15 to B-J20, D-J16 to D-J19, the native journeys N-J1 to N-J9 and regression journeys R-J01 to R-J28 | `docs/NATIVE-APP-CONTRACT.md`, `docs/QUALIFICATION.md` |
| RK-D1 to RK-D21 | Adds RK-D22 to RK-D28 | The same |

New files in RightKit: `docs/NATIVE-APP-CONTRACT.md`, `docs/QUALIFICATION.md`, `docs/SHARED-MODEL-RESEARCH.md`.

## What changed in R9 (research review, 5 December; proposed)

`docs/DECISION-SERVICE.md` itself is unchanged in R9. The review of forty outside sources (Pulse `docs/architecture/research/`) touched the binding, the handoff and the evidence file:

| R8 said | R9 says | Why |
|---|---|---|
| A fact is a precondition, never permission (binding 5c) | Adds: origin is fixed at write and inherited by every derived record (binding 4b) | Laundering through summaries, tool echoes and repeated claims defeats content and lineage checks |
| Joint journeys B-J1 to B-J10 | Adds B-J11 to B-J14: laundering, forget reaching derived copies, a closed task not acted on again, current values over a long history | Failures the literature measures and the pack did not test |
| RK-D1 to RK-D20 | Adds RK-D21: origin, evaluation outcomes and required links on the records | The same review |

## What changed in R8 (review of 5 December)

| R7 said | R8 says | Why |
|---|---|---|
| Six stacked change tables at the top of the design file | Moved here | A fifth of the file was history |
| Prana's `work.*` families described on their own | They are how Prana's host answers the model call RightKit's noticing loop already makes (`rightkit-assist`, the triage contract); their output passes that contract's validator | RightKit's source, read for the work side |
| `work.decision_to_intent` | `work.decision_scope` | In RightKit, `Intent` already names where a task's authority came from |
| Synced vectors at 768 four-byte numbers, with no cross-machine check | One key per vector; a proposed 512-dimension, 8-bit form to measure first; a Mac, Dell and server comparison before vectors are shared (binding section 7) | Review of 5 December |

## What changed in R7 (Adrian's rulings, 4 December)

| R6.1 said | R7 says | Why |
|---|---|---|
| No embedder ships (MDP-040); OD3 waits on a measurement | EmbeddingGemma 2 is the embedder (AD-6, Adrian 1 Nov). It was tested in CodeRight, HeardRight and RightKit, and MailRight ships it. One build for the whole circle (the Q4 bundle); each record is embedded once, on the computer that writes it, and the vector syncs (binding section 7) | Adrian: the tests exist; vectors are not generated twice |
| Memory, mail and finance families hand up to the caller's safe default, "never to the cloud rung" | They still return `abstained` and the caller applies its safe default; nothing calls a cloud model in the background. What they could not settle becomes visible work for Prana's agent, which uses its model route (RL5) and sees memory and mail by design. Only third-party small-model APIs (ScaleDown) are barred from that content (section 4; binding section 6) | Adrian: Prana has always used a cloud model through its route |
| OD9: which arms run resident on the always-on computer | Withdrawn. That computer needs no local decision model; arms are chosen on the Mac, the Dell and the phone. The embedder runs there only if the server spike admits it | Adrian: nothing on the server makes decisions; it connects to a model |
| Drive app folder as the carrier; Cloudflare optional | The Cloudflare Worker (`rightkit-sync` HTTP backend, `packages/sync-worker`) is RightKit's sync service and Prana's carrier; Drive until it passes a two-device test | Adrian proposed it: reusable across the Right apps, transcripts included |
| Rulings still needed | None (section 16) | — |

## What changed from R6

From GPT's and Gemini's reviews of R6, each checked in Pulse `0dee903`.

| R6 said | R6.1 says | From |
|---|---|---|
| A "duty host" holds a duty lease; a desktop takes duty when it is off | Prana retired the single duty lease (C17; ENG-3 (d) removes `engine/src/duty.rs`). Work is claimed per task (C15) and placed by eligibility, the always-on computer first (C48); unattended irreversible work has one owner and no automatic failover (C15 (3)). Hosting the resident on the always-on computer is unchanged | Gemini (duty.rs); Claude, checked |
| Cloudflare's atomic lease as a reason to prefer it | No lease remains; the Drive app folder is a sealed carrier only (Prana R5 C-08). Cloudflare is an optional alternative carrier. *R7: Cloudflare is the carrier, by ruling; still not for fencing* | GPT, superseded by Prana's plan |
| Decision delivery keyed to a Push receipt | A durable decision event in the same Cortex transaction, consumed by cursor, acknowledged after the journal commits, re-checked against supersession on replay (binding 5b) | GPT; outbox checked |
| A system-of-record read "can authorise" | Facts satisfy preconditions; only bound approvals or mandates authorise (binding 5c) | GPT |
| — | Work reachable with Pulse's window closed or Pulse quit (binding 5d) | GPT |

## What changed from R5

From GPT's and Gemini's reviews against the Pulse repository, checked by Claude in Pulse `0dee903`.

| R5 said | R6 says | From |
|---|---|---|
| "Membrane embeds in its own resident" | Membrane depends on `rightkit-embed`, but **no embedder ships today** (MDP-040, `cortex-memory.md`: Membrane reports `not_shipped`; revisit after RightKit measures quantised RAM). OD3 is about the future, and DS-1's embedder timing is the same measurement as MEM-3's "measure embedders", done once. *R7: superseded by AD-6; see above* | Gemini; checked |
| Eleven memory families, all Membrane's | Seven `memory.*` families (Membrane: write gate, entity and slot, supersession candidates and judge, read router, sufficiency, dedup) and four `work.*` families (Prana: decision to intent, task matching, due date and amount, completion claims), under ruling B1 | GPT, Gemini; B1 |
| Membrane "may start" with CodeRight | The signed rule is that Pulse's main service owns Membrane's child; CodeRight hosting it is an unsigned draft (B3). *R7: signed 4 Dec* | GPT; checked |
| Family answers feed Membrane | They enter Membrane's existing proposal admission (`membrane_knowledge_proposal`, `cortex_proposal_admission_v1`) or Prana's journal validation; never durable truth directly | GPT, Gemini; checked |

## What changed from R4

From GPT's and Gemini's reviews of R4 against Membrane's context architecture R4. Both reviews recommended keeping the two packs separate and binding them; R5 does that.

| R4 said | R5 says | From |
|---|---|---|
| "Decision service" | Architectural name: shared intelligence service; file and crate names unchanged | GPT |
| Common files byte-identical in six repositories | Canonical in RightKit only; other repositories commit their handoff with a pinned commit and SHA-256 | Gemini |
| Membrane consumes embeddings and supplies scoped options; "decisions on what context matters" is not a use | Also memory and work question families as decide/extract/embed consumers, local-only and shadow first; context ranking still Membrane's (sections 3, 15; binding section 3). R6 splits them between Membrane and Prana | GPT, Gemini |
| `domain`: general, health or finance, declared by the caller | A family registry sets `content_class` and allowed backends; the runtime enforces them, whatever the caller claims (sections 8, 9) | GPT, Claude |
| Hand-up goes to the next rung | Per family: `next_rung` or `caller_default`; memory, mail and finance families hand up to the caller's safe default, never to the cloud rung (section 4). *R7: corrected; see above* | Claude, GPT |
| Contract carries state, candidates, questions | Adds family version and schema, typed assertions, pre-resolved candidates, temporal fields, evidence references and spans (binding section 4) | GPT |
| One shared decision model | One runtime, one resident copy per admitted model, the smallest set that passes every family's bar; specialists only when measured (section 6) | GPT |
| `pipeline_id` per model build; a mismatch re-indexes | `pipeline_id` covers tokenizer, prefixes, normalisation, dimension, quantisation and runtime; no silent substitution; upgrades by shadow index and atomic cutover (section 5; binding section 7) | GPT |
| Options from Membrane read under scope | The option provider is deterministic and bounded and never calls inference; callers resolve candidates before inference; no cycles (section 4; binding section 2) | GPT |
| Splits and synthetic rows | Plus provenance on every row, forget propagation into datasets and shadow journals, retirement of revisions trained on forgotten rows, versioned sealed sets, and a layered test model (section 10; binding sections 8, 9) | GPT |
| DS-1 data: commands, negatives, Ask, commits, mail | Adds Membrane's sets, local only (DS-1) | GPT, Gemini |
| Hosting only on desktops, while an app is open | Adds the **duty host**: the always-on Linux box (Pulse `deploy/hetzner`, agent blueprint rev 2 "Hosts, duty and copies", Adrian's decision 12). It runs `pulse-engine` as a service and hosts the resident on that machine. Desktops keep the visible-app rule (section 5). R4 had missed it: the box was not in the files R4 read | Gemini; checked in Pulse `0dee903` |
| Membrane's one-shot embedding: "for its owner to settle" | Ruling OD10 with a proposed default (binding section 13) | GPT |
| DS-1 part A and Membrane's audit separate | One shared inventory at the same pinned commits (section 13) | GPT, Gemini |

## What changed from R3

GPT and Gemini both approved R3 and recommended DS-1. R4 makes only the corrections they asked for, each checked in code where it touches code.

| R3 said | R4 says | From |
|---|---|---|
| The hosted backend checks `domain` and question family | It also checks the outbound payload itself: allowed fields only, a size cap, and RightKit's secret scan, refusing on any hit (section 9) | GPT |
| "The hosted backend never sees code", while Legion sends commit diffs to ScaleDown | One named exception, E1: Legion's commit classifier, payload and limits exactly as its C07-R14 says (section 9) | GPT |
| The lease stops a second copy | Every load takes the lease, including one-shots and in-process fallbacks. `rightkit-embed` and the mail store take none today; that is now an ask (section 5) | GPT, checked in code |
| One confidence and one abstain flag per decision | One answer, confidence and abstain flag per question (section 8) | GPT |
| Hosted pills in CW2a, the resident and client in CW3-V | CW2a runs the hosted backend inside Prana's engine through the RightKit library; it needs no resident and no client binary (section 13) | GPT |
| Admission: no false action | Also a minimum share answered and a minimum recall, set before the sealed run (section 7) | GPT |
| DS-1 measured each arm alone | It also measures training cost, latency under load from the other apps, and real resource use, and cuts arms with no shippable runtime before part B | GPT, Gemini |
| "Rank 2 or above" for CodeRight and MailRight | CodeRight 2, MailRight 3, others 4 and above | Gemini |

## What changed from R2

| R2 said | R3 says | From |
|---|---|---|
| The embedder is a library each process loads; Membrane keeps its own (OD3, option A) | The service also embeds. One loaded embedder per machine while a resident runs is the target. Library mode stays for one-shots. Membrane and MailRight move only after a measured migration gate (OD3) | GPT |
| Four round-one arms | Ten local arms plus the hosted and code baselines, each run untuned and, where it can be, trained on the same rows | GPT |
| Two data splits; arm A trained on the calibration split | Four splits, grouped so related rows never straddle a split. Labelled synthetic rows allowed in training only | GPT |
| Handoffs for four repositories | Six: CodeRight and MailRight added, from their code. The other Right apps are inventoried in DS-1, with no use assumed | GPT |
| Legion reaches the service through the `pulse` CLI | Through a RightKit client that every host app bundles. No product needs Pulse | GPT |
| One-shots allowed, details open | Lease waits, deadlines, races and crashes specified | GPT, Gemini |
| No priority between callers | Voice, then typed, then background | GPT |
| The hosted arm ran on every spike set | Only on the sets Adrian opened to it | GPT |
| An exact match always wins | Only for intent resolution. It never skips the gate | GPT |
| Offline means rungs 0 to 2 | Offline availability and offline parity are separate; until local models are admitted, offline means rung 0 | GPT |
| No promotion rule | Regression limits per consumer and one-step rollback | GPT |
| `SuggestRequest` re-parsed text on each keystroke | `pinned_slots` carries what the user already chose; `domain` lets the hosted backend refuse in code | Gemini |
| Act and hand-up thresholds | A third, lower, suggest threshold | Gemini |
| "Pulse lowest" | Numeric: lower rank wins, Pulse 0, HeardRight 1, others 2 and above | Gemini |
| Pills from ScaleDown in the first pass, ungated | Gated on the spike's round trip and spend, with debounce, one request in flight and a per-session cap | Gemini |

# One shared model family: research note (R11)

6 December 2026. **A research note. It binds nothing, admits no model and approves no download, training run or spend.** Binding text names roles, not models (Prana C33); the design that binds is `docs/DECISION-SERVICE.md` sections 6, 7, 10 and 11, and the work order is DS-1 (Pulse `docs/architecture/decision-service-spike-1.md`). This note records where the model side could go after DS-1, so the idea has one home and does not leak into the contracts.

GPT's review of 6 December called the shared family "Orthic Core". That is kept here as a working name only. It is not a product, a service, a repository or a daemon, and it adds no arm ids or tier names beyond DS-1's own.

## 1. Adrian's three questions

| Question | Answer |
|---|---|
| Can EmbeddingGemma 2 be the memory-as-a-model (MeMo) model? | No. MeMo's memory model is a generative model of 1.5 to 14 billion parameters that writes answers out of its weights. EG2 is a 270M text encoder that returns vectors. And for Adrian's own facts a memory in weights is the wrong tool whatever the model: no source, no exact current value, no deletion (section 8) |
| Can EG2 be the decision model? | Yes, as the trunk, and it is the first thing DS-1 should try. The embedding path stays frozen; decisions come from heads, adapters or a tuned upper branch beside it (sections 3 to 5) |
| Can one new model do embedding, decisions and memory for the whole ecosystem? | One **family on one trunk** can do embedding, decisions, extraction, tagging and the memory *judgments* (is this new, does it replace that, is there enough evidence). It cannot be made by merging existing models' weights, and it should never hold Adrian's memory. Memory stays in Membrane (sections 6 to 9) |

## 2. What is known about EG2, and what is not

Checked on 6 December 2026 against Google's developer guide and the public model cards (evidence file, section 17). None of it was run here.

| Fact | Source | Bears on |
|---|---|---|
| Text and code tower: 270M parameters, an adapted Gemma 4 decoder, 8,192-token context | Google's guide, 6 October 2026 | A long state (a diff, a mail) fits one pass |
| Vision tower about 170M, audio tower about 300M; 740M in all. Each tower can be left unloaded; all load from one checkpoint into one 768-dimension space; text vectors already stored stay valid when a tower is added | Same | Media evidence without a second embedder (Pulse `membrane/docs/architecture/context/memory/03-ledger-evidence-and-trajectories.md`) |
| Vectors can be truncated to 512, 256 or 128 | Same | The 512-dimension stored form is a supported setting, still to be measured on our queries |
| Apache-2.0 | Same | Heads and adapters we train carry no revenue cap |
| Public decision models are already built on the EG2 encoder: ARBITER-272M (the pack's arm B), and Rei v1 and j33-jev (the encoder plus a small scoring head); a fourth (mrm8488's typed-decision fine-tune) encodes state, question and option separately | Their cards; one secondary report | The pattern exists outside; none is on our data |
| ARBITER's own table: 91.33% on MASSIVE intent against 73.79% for plain EG2; 87.34% against 85.55% on Banking77 | Evidence file, section 6 | Adapting the trunk can matter a great deal for intent and little for topic. It does not show that a trained head on frozen features is not enough: that is what A1 and A2 measure |
| Rei v1 encodes each candidate together with the state: about 26 ms a result on an RTX 5090 and about 1.2 s on a 16-thread CPU | Its card | Joint encoding is too slow for voice or typing on the Dell's CPU. It may still suit a family that runs a few times a day, so DS-1 reports both variants of A2 apart, by family |

**Not known, and DS-1 part A must find out:** whether the Q4 ONNX export exposes token states (A2 and span extraction need them); whether the text tower's attention is bidirectional in the shipped export (the guide does not say); whether ONNX Runtime's per-run adapter switch works on the Q4 bundle (A3); how many labelled rows each family really has.

## 3. The stack by role

| Role | Direction | Standing |
|---|---|---|
| Embed | EG2 text tower, frozen, the Q4 circle build | Ruled (AD-6, OD3) |
| Decide, route, write gate, task match, sufficiency | Heads and adapters on the same trunk | DS-1 arms A1, A2, A3, A4 |
| Spans (due date, period, amount) | A token head on the trunk if the export allows; otherwise a specialist | DS-1 |
| Tagger U | A token head on the trunk only if voice latency passes; until then its own small encoder, as designed | Later qualification; HeardRight's bar decides |
| Long states, hard pairwise judgments | One standalone specialist (for example d1-2B or GLiDE), loaded on demand, for the families that fail on the trunk | DS-1 arms B to G |
| Step model S, local planner | Separate, later | Unchanged |
| Memory | Membrane. Never weights | Ruled by the architecture |
| Media evidence | EG2's vision and audio towers, on demand | A qualification track, not a claim about the installed text build |

One runtime, one resident copy of each admitted model, one lease, one training harness, one contract: that is what "all in one" should mean here. The prohibition is on per-product copies, not on a measured specialist (`docs/DECISION-SERVICE.md` section 6).

## 4. Stages

No stage blocks Prana, Membrane or any app. Each stage starts only when the one before has numbers.

| Stage | Work | Starts when |
|---|---|---|
| 0 | **DS-1 as written, with two arms added.** A1 pooled heads; A2 a candidate-aware head in two variants reported apart (the state encoded once against cached question and option vectors; each candidate encoded together with the state); A3 per-request adapters; A4 a split trunk (the frozen lower layers shared, a tuned copy of the top few layers for decisions); against the standalone arms | Adrian approves part B |
| 1 | **Joint heads across families.** Train each head alone first, then together, and measure interference family by family. A gain in one family that costs another is refused (section 11 of the service) | Stage 0 admits at least one trunk arm |
| 2 | **Distillation from several teachers.** Standalone deciders, an extraction model and verified outcomes teach a student on the same trunk. Teachers add to ground truth and never replace it; no teacher label enters a sealed split (OD5); each teacher's licence must allow it; nothing private goes to a hosted teacher | Enough verified rows exist, and stage 1 shows a ceiling that data from teachers could lift |
| 3 | **A hybrid that also generates** (one model with a representation mode and a causal mode, in the manner of GritLM and LLM2Vec). Research only. If it ever changes the embedding geometry it is a new `pipeline_id` and goes through the shadow-index path like any embedder change | Separately approved; never a dependency of the product |

Order of training methods inside any stage: supervised heads, then candidate-aware scoring, then adapters, then distillation. **Reinforcement learning on outcomes (the GRPO track R8.2 proposed) is deferred**: 150 to 300 rows a family does not rule it out, but it is no reason to start there. It returns only for a named problem the simpler methods failed on.

### Which families DS-1 covers, and which it does not

DS-1 qualifies the first families only. Passing it says nothing about the others, and nothing below is a reason to widen DS-1. A family joins when it has a call site that benefits, real rows that split four ways, and a bar set by its owner.

| Family | Rows in DS-1 | Owner's bar | Joins when |
|---|---|---|---|
| Ask and guided input | Ask requests with the tool then used | Pills gate; D-J1 to D-J3 | In DS-1 |
| Commands, with negatives | HeardRight's catalog and non-command set | No false action on sealed negatives (D-J3, D-J10) | In DS-1 |
| Commit classifier | Legion's labelled commits | Legion's accuracy test (D-J6) | In DS-1 |
| Mail triage | Mail already handled | Not set: MailRight has not asked for it | In DS-1 only as "is it answerable at all" |
| `memory.write_gate`, `work.decision_scope` | Messages with what was recorded | No accepted decision missed; none from a hypothetical | In DS-1 |
| `memory.supersession_candidates`, `memory.supersession_judge` | Old and new pairs Adrian adjudicated | False supersession zero on sealed negatives | In DS-1 |
| `work.task_match`, `work.completion_claim` | Messages about work with the verified outcome | Wrong-task update zero; false claim match zero | In DS-1 |
| `work.due_period_amount` | None named | Every value carries a span; wrong period zero | Rows exist, and the export exposes token states or a span specialist is admitted |
| `memory.entity_slot` | None named | Wrong entity on finance zero | The entity registry exists (after MEM-2) |
| `memory.read_router`, `memory.sufficiency` | None named | Wrong-scope routing and false "sufficient" below the owner's bar | Pull's receipts have produced labelled cases |
| `memory.dedup_cluster` | None named | No silent merge | After the embedder gate (G-09) |
| Attention relevance | None; a later candidate | Not set | The Inbox's handled, dismissed and snoozed records are enough to label |
| Procedure applicability | None; a later candidate | Not set | Trajectories exist (Pulse Membrane `memory/03`) |
| CodeRight's bounded classifier | None named | D-J15; a denial never reaches a model | CodeRight supplies its call sites (CR-D4) |
| Tagger U | Separate model and data | HeardRight's own | Only if a shared trunk meets HeardRight's latency |

## 5. The embedding path is isolated (rule S23)

Rule S14 says the embedder's weights are never retrained in place. R11 states the same thing more exactly: **what must never change is the admitted embedding computation.** A head, an adapter or a tuned upper branch may change as often as its family's bar allows, provided the embedding path does not see it.

- No adapter or branch is ever active on a call that produces a stored vector or a query vector.
- Adapter identity is per request. One request's adapter cannot affect another running beside it.
- The test is exact: with every head, adapter and branch loaded, the canonical path returns the same vectors as the stock build (journey D-J17).
- A head or adapter upgrade never forces a re-embed. Only a new `pipeline_id` does.
- If the runtime cannot switch adapters without a second resident copy of the trunk, use heads or a standalone model for that family.

## 6. Warm or unloaded: measure, do not mandate

Pulse's footprint audit said "do not keep EG2 resident": load for the first embed or search, unload after a few idle minutes. A decider on the same trunk is wanted many times an hour, which pulls the other way. Neither is a rule until it is measured. DS-1 measures, on the Mac and the Dell, one loaded length's memory at the lengths decisions need, the cost of a cold load against holding the trunk warm while a host app is open, and the effect on voice. RightKit then keeps or unloads by that measurement (journey D-J18). Voice always goes first.

## 7. What goes into weights, and what never does

| Belongs in weights | Belongs in a store |
|---|---|
| How to recognise a contradiction or a replacement | Adrian's address, accounts, balances (Membrane) |
| How to read an ambiguous command | Today's orders and stock (SellRight) |
| How to tell a commitment from chatter | What is owed and by when (Prana) |
| How to pick the procedure that applies | The procedure and the run that proved it (Ledger, Adapt) |

Teach how to process information, not the information. Proposed rule S25 follows from it (`docs/DECISION-SERVICE.md` section 12; binding section 8): no model whose job is to recall content is trained on Adrian's private, revocable data. Heads and adapters may train on private rows locally. Every one records its lineage, and one whose lineage includes a purged row is withdrawn at once and replaced from a clean ancestor.

## 8. Memory as a model, kept as an experiment

MeMo (arXiv:2605.15156) trains a small generative model on question and answer pairs made from a body of documents, and lets a larger model question it. It is strong work for stable knowledge. Three reviews of this pack agree on its place here:

- Never authoritative. Its output is an agent-origin hint (binding section 4b) that Pull resolves to current records or drops.
- Never trained on personal, financial, health, vault or other revocable content.
- A change to its corpus, or a revocation, retires the whole trained artifact until it is rebuilt. Nobody claims a single fact can be removed from weights.

**Experiment MEMO-N1** (not approved, not blocking). A fixed, public, non-sensitive corpus of many documents. Held-out questions split by source, relationship and time, including conflicting, unanswerable, changed and revoked items. Arms: keyword search; EG2 hybrid; Pull as it is; a small generative memory model (0.5 to 2 billion parameters); Pull with a checked hint. Same reader and context for all. Report answer and evidence recall, multi-step accuracy, freshness, unsupported answers, memory, load and query time, training and update cost. Admit only if the checked hint improves the end result.

**Does it pay?** With `Q` queries, a training cost `T`, `U` later full retrains, a retrieval cost `c_r` per query and a hinted cost `c_n` per query including the check:

```text
Q_break_even = T × (1 + U) / (c_r − c_n)        when c_r > c_n
```

Membrane's local hybrid retrieval is already cheap, so `c_r − c_n` is small and the break-even is far away. The more useful thing to take from MeMo is its training data recipe (questions that link several documents) as material for the trunk's sufficiency and routing heads, with evidence ids as the answer instead of prose.

A different paper with a similar name, MEMO (arXiv:2609.07471, on choosing evidence across text, image and audio under a budget), needs no training at all and is used directly in Ledger and Pull.

## 9. Why not merge weights

- Merging works, when it works, between fine-tunes of one base with matching shapes and tokenizer. EG2, the LFM-based d1, the GLiDE family and a MeMo-class decoder are different architectures.
- Any merge that touches EG2's weights changes its vectors, which is a new `pipeline_id` and a full re-embed across every index.
- Memory merged into shared weights means one "forget" retires the embedder, the decider and every index together.
- The MeMo paper's own merged models scored well below retrained ones (reported by the Prana ecosystem review from the paper's tables).

A merge between two fine-tunes of the same EG2 base is a controlled experiment at most, judged like any other candidate.

## 10. What would change this plan

- No trunk arm clears a family's bar: admit the best standalone model for that family alone and keep the trunk for the rest.
- The export exposes only pooled vectors and no runtime switches adapters: A1 for coarse routing, a standalone decider for everything else.
- Voice slows down with the trunk shared: U and the command path keep their own model.
- Fewer rows exist than any arm can use: no arm is trained on thin data; the code path and Prana's model route carry the load until real use produces rows.
- A larger local model proves usable on the always-on computer: revisit OD9 with Adrian; nothing here assumes it.

## 11. Sources for this note

Evidence file sections 6 and 17; Pulse `docs/architecture/research/notes/42`, `49`, `50`, `51` and `53`; Pulse `docs/architecture/research/04-R11-RECONCILIATION.md`.

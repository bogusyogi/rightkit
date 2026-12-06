# Orthic / RightKit master implementation plan — integrated R2 + R11 + R5.2

6 December 2026. Proposed integrated execution authority for Adrian's adoption. This is the single cross-repository sequencing and dependency plan, not another technical architecture or parallel runtime/task registry. It supersedes independent cross-program scheduling recommendations in the referenced handoffs once adopted. Existing approved repo work orders, locked contracts, approval and release rules remain authoritative for their own scope; this plan maps them, not silently replaces them. No design approval, build, push, spend, publication or installation permission is inferred.

## 1. Inputs and source state

| Source | Exact location / revision | Role |
|---|---|---|
| RightKit consolidation R2 | This PR, adjacent EXECUTION-HANDOFF.md, initial commit 9ce77e51f15d8f6239401a4a3529bb16b805d69a | Engineering standard, audit ledger, W0–W7, enforcement, retirement |
| Intelligence R11 | RightKit docs/r11-architecture-pack at 69bd15873656ea95d1d84f7d99a5cdb4615b9b5c, eight docs | Canonical intelligence, context, native app, qualification and RK-D1–D30 specifications; proposed additions remain pending |
| Unified Agent R5.2 | RightKit main docs/UNIFIED-AGENT-ARCHITECTURE.md (blob b6275769f18edabda2049cc0ce53031bf92098a0), section 16 UA-0–UA-6 | Agent catalog, skills, packages, admission, execution and delegation; section 18 decisions pending unless owner evidence says otherwise |
| Prana approved plan | Pulse docs/prana/DISPATCH_BOARD.md and work_orders, plus BINDING_DELTA | Existing Prana dispatch authority and compile windows; do not add a second local board |
| R11 Pulse addenda | Pulse #833, head c0513703414caac765e6bd9198786f94feb670e1, merged at read | r11-work-order-addenda.md, decision-service-spike-1.md, intent-and-work and Membrane context docs, APPROVALS.md; apply amendments to existing work orders only once approved |
| CodeRight | #835 head ea2648b5e8b4bc5e720389feaec3543729d60c89, open at read | Existing approved 2026-12-03-coderight-final plan, RL15 amendment and R1–R26 RightKit asks; no new Membrane store |
| MailRight | #95 head f59ff49913d42bf4b4560319fe32d24dac5faf6e, merged at read | MR-D1–D7 |
| HeardRight | #648 head 0247f6d2d0fc5728298d621f5e3893b68b844a4b, merged at read | HR-D1–D9; existing voice plan and first call on speech crates |
| Legion | R11 handoff in the local owner's ZIP, branch reportedly gone | LG-D asks and L00/L05/L07; exact local file and SHA still required |
| Historical audits | Three original archives listed in EXECUTION-HANDOFF.md | Retain raw evidence and hashes, regenerate current inventory |

GitHub state is a snapshot of this review, not a permanent truth. RightKit R11 is one commit ahead of common base d2e5eaee2dc80291f4e458b89f44a8ed0890c4c6 at read; it and R2 add disjoint paths. Bring R11 canonical documents into main without rewriting their content or breaking the pinned hashes in consumer handoffs. Verify each downstream pin to the actual commit/file SHA-256 before issuing a dependent order. The master plan is reviewed in PR #2098; it does not merge either branch or approve R11's proposed sections.

## 2. Ownership and architecture

RightKit owns reusable code, canonical tool/task/protocol schemas, primitive implementations, local intelligence runtime and model/catalog policy. Pulse/Prana owns agency, tasks, standing decisions, recurring duties, scheduler intent, UI composition and default intelligence hosting. Membrane (in Pulse) owns memory, ranking, retrieval, knowledge, Blueprint, skill library and data admission, with scoped CLI/resident access. Legion owns agent roles and verification methodology, not another skill library. CodeRight owns coding execution, effects and its host wiring; HeardRight owns voice workflow, command data and voice acceptance; MailRight owns mail operations and their receipts. No new authority for approvals, effects, context ranking, jobs, gateway, model catalog, installer or memory.

One integration coordinator maintains the global dependency map and resolves cross-owner collisions. Existing repository leads retain their Git indices, package write sets, qualification and publication responsibility. RK agent is gate/broker owner and cross-program coordination point if Adrian chooses; Pulse lead owns Prana/Membrane and their RightKit feature work; CodeRight and HeardRight leads retain their own RightKit work. This corrects the R11 handoff's shorthand "there is no RightKit agent": there is an RK gate/broker agent, not a substitute owner for app package work. No new agent chat without express approval; no requirement to choose a new lead session or a specific machine. Machine allocation follows native-host capability and existing approval contracts.

Use one global order ID per integration dependency, referencing existing local IDs. No duplicate work orders for the same source edit. The table below is the master integration overlay; execution state is recorded in the existing issue and repo work-order system. Local boards remain detailed executable projections, not separate competing priorities. Generate/check a global write-set/compile-window projection from them. If a planned path already exists, amend its existing order rather than create a second implementation.

## 3. Before source work: common read-only discovery

| ID | Work | Owners / existing orders | Exit / releases |
|---|---|---|---|
| O-00 | Reconcile approved decisions and doc pins; resolve R11 approvals list and R5.2 section 18; confirm CodeRight RL15 record and Legion ZIP | Integration + product leads; no fresh chat required | Each item approved, declined or held, with owner evidence. Unapproved work stays held, independent work proceeds |
| O-01 | One source inventory: R2 W0 + R11 G0 + DS-1 part A + UA format/admission discovery + CodeRight DOC-0 | Pulse INT-0, LMD-0, MEM-0; RK audit; CodeRight lead; app leads | Current SHAs, graph generation, all nine app pins, manifest units, raw audit hashes, current/potential consumers, existing type/field mapping, current build/runtime baselines. Reuse existing Wave 0 records where revision-valid; missing records ENG-0, QA-0, MEM-0 as documented must be completed as applicable |
| O-02 | Reconcile F01–F18, A01–A04; source verify CodeRight's R1–R26 and R11 gaps; map R11 D1–D30, UA-0–6 and app asks to existing write sets | RK gate/broker owner for its scope; relevant package leads | No silent findings; exact owner/path/symbol and disposition, dependency/feature graph, collisions and risk class |
| O-03 | Record security and contract prerequisites: native G0 field mapping, current claim path/lease/fencing, PQ inventory, privacy, local model availability, runtime and target constraints | Pulse CON/JRN/APR/TGW/MSH/LMD/MEM, CodeRight SBX/WIR, respective owners | Read-only decisions and proof plan; no model downloads/benchmarks or build implied by G0 |

Blueprint status/refresh/search/impact at exact revision; if unavailable, log reason and use direct source evidence. DS-1 A and G0 share inventory; DS-1 B is measurement, not an unconditional architecture prerequisite for unrelated deterministic work. Protect planned but not-yet-used packages in disposition ledger (not proof of current adoption). O-01 is not a global barrier: release each dependency when its evidence is ready.

## 4. Integrated sequence and release gates

| Stage | Existing work / cross-program order | Required outcome |
|---|---|---|
| I0 Discovery | O-00–03, R2 W0, Pulse Wave 0, CodeRight current baseline, UA-0 discovery | Revision-bound evidence, no duplicate audits |
| I1 Admission and safety | R2 W1 high-confidence enforcement; W2 correctness on affected paths; CodeRight SBX-2 security; R5.2 admission gaps mapped | Protected baseline, new-unit/final-tree validation, specific verified foundation fixes before dependent use. Unready checks report-only. No cross-product invocation before UA admission gate |
| I2 Contract freeze | Pulse CW1: CON-1, JRN-1, APR-1, ATT-1, TGW-1, MSH-1, VLT-1, HND-1, LMD-1, CLI-1, PPL-1, DOM-1; UA-0; RK-D1/2/14/15/22/27 | One shared schema freeze with every approved later requirement included. Check existing health/ledger/people owners before any "new" crate; preserve compatible old readers. Compile/repin in existing window after exact Class A. CW1-D independent |
| I3 Local first slice | CW2a (AST-2, ENG-2(c), JRN-2, APR-2, TGW-2, ATT-2, CLI-2, HUB-2, MAC-2, WIN-2, QA-1), alongside CW2-M (MEM-1/2); approved UA catalog/skills work UA-1/2 can proceed when formats frozen | S1 first journey of CW2a as recommended, not extra compile; deterministic repository checks and origin/digest evidence; Membrane G-01 and required memory security proof. R2 W3 internal cleanup and W4 pin catch-up may run on disjoint write sets, not on contract files concurrently |
| I4 Circle and hosting | CW2b: MSH-2/CIR-2/IOS-1/2/SRV-2; claim proof RK-D26, approvals RK-D28; CodeRight LNK-2 after CW2b, MBR-1/3 after owner/runtime contract readiness | B-J15 safety and B-J20 availability separate; B-J17/19 approval binding; G-02 and CJ-52 for CodeRight host. No multi-device irreversible act while authority uncertain. R11 intelligence residence is a distinct lease from Membrane residence |
| I5 Model and memory depth | DS-1 B after A and approved budgets, parallel to independent work; CW3-M MEM-3; CW3-V LMD-2/3/4 and SPK/VOX work; LMD-5/6/7 or amended named owner work orders as approved (see mapping); RK-D3–12,16–18,22–25 | Measured model/backend choice, canonical embeddings isolated, admission/lineage/purge, one resident and bounded one-shot, shadow-index parity, voice latency. HR existing order and migration gate stand. No forced single model or unqualified load |
| I6 Agent/runtime, native integration | UA-3 then UA-4/5 and UA-6 per their dependencies; CW3-A VLT-2/HND-2/ENG-3/CIR-3/CLI-3/ATT-3/MSH-3; RK-D19/20/21/27–30; app-native order below | One catalog/skill authority, typed native methods, effect receipts, scoped discovery, device security, no duplicate tools or private data leakage. CodeRight DEL-3 waits for CW3-A and UA admission; MailRight first, RightPass second, HeardRight third as R11 proposes |
| I7 Convergence and retirement | R2 W5 mandatory contract convergence, W6 add-on family decisions, W7 retirement; overlaps I3–I6 when independent | Consumer migrations complete, shims retained until supported versions removed, no planned approved dependency retired, measured boundary decisions |
| I8 Release | Existing CW4/REL-4 and CodeRight/app release gates | Installed per-app and cross-app receipts, security/performance budgets, rollback proof, no release claim from docs or build alone |

Stages represent dependency edges rather than a serial global barrier. I2 does not wait for all W2 fixes, only affected contract prerequisites. I5 measurement may start before I4 on one machine if approvals and prerequisites allow; no deployment until qualified. I7 internal work can start sooner; public retirement cannot. Preserve existing CP0–4/M0–5 and CodeRight checkpoints; never renumber them. At each stage mark written/compiled/installed/journey passed independently.

## 5. R11 RightKit work-order crosswalk (all 30)

The mapping below is an integration routing decision, not a claim that the current local board already contains every LMD package or that source paths have been verified at head. If a source order is missing, extend its owner component in the existing board, with an explicit write set; do not create a duplicate plan or engine.

| RK-D | Existing or assigned lane | Required predecessor / proof |
|---|---|---|
| D1, D14, D15, D22 | LMD-1, CW1 | O-01/03; typed questions, family registry/content policy, budget fields frozen once |
| D2 | TGW-1; HR-D2 speech owner's window; UA-0 | Existing AppContract/tool manifest and catalogs; no duplicate declarations |
| D3 | Prana LMD-6 proposal, CW2a-compatible library lane | D1/14, HTTP/credentials correctness, hosted approval; general-only allowlisted fields, OD8 pills gate, no private classes hosted |
| D4 | LMD-5 proposal | DS-1 A/B measurement and runtime admission; existing ONNX owner first |
| D5 | Prana LMD resident lane with D4 and D10 | Existing daemon/model lease correctness, identity and takeover; D-J4/11/12 |
| D6, D23 | LMD-2 | Fit/catalog/hardware verification, DS-1 admission; D-J16 |
| D7 | LMD-3 | D1/14 and measured candidate; calibration, shadow, rollback and family thresholds |
| D8 | SPK lane / HR-D3 | HeardRight owner and existing voice/KWS order, local tagger proof |
| D9, D16 | LMD training/evaluation lane after spike | Approval and lineage, frozen splits, no private data in repo, purge and promotion evidence |
| D10 | Prana LMD client lane | D1, D5 for resident; one-shot path bounded, no second service |
| D11 | MR-D1; MailRight | D5/10/12/17 plus section 11 gate, installed MR-D5 |
| D12 | LMD/MEM and MailRight owners | Lease every load; transitional exception tracked until embedding consumers migrate |
| D13 | Each package's owner | Update existing INDEX/CAPABILITY-MAP after source and qualification, not hypothetical adoption |
| D17 | MEM-3 with LMD | G-09, DS-1, parity and pipeline identity, shadow swap/rollback |
| D18 | SRV-0/2 + LMD/MEM | Server spike and service-user credentials/discovery; no default resident decider on box |
| D19 | MSH/CIR-3 sync lane | Carrier remains Drive until two-device Worker proof; deployment/spend approval; D29 gate before key transfer/multi-person |
| D20 | AST-2 + CON-1/JRN-1, ENG-2(c) | S1 typed checks, repository signal, existing scheduler/journal, no separate work authority |
| D21 | AST-2/CON/JRN/ATT and ENG-3 where mapped in R11 addenda | R9 approval; origin propagation, liveness, outcome, deferred attention; B-J11/13 |
| D24 | DS-1 A then LMD-3/5 | Verify export/adapter/split-trunk feasibility; D-J17/18; frozen embedding path |
| D25 | MEM-3 + LMD | Scope-separated vector identity and record association; B-J16, purge |
| D26 | CIR-2/MSH-2, CW2b | Existing claim proof; B-J15/B-J20; if safety fails propose coordinator, not automatic new service |
| D27 | TGW-1/G0 then native app owner windows | Map onto AppContract/HandoffEnvelope/Effect/ArtifactRef; N-J1–11 |
| D28 | CON/JRN/APR-1, AST-2, JRN/APR-2, CIR-2 | Digest, scope, authority; revision conflict and revoked approval; B-J17/19 |
| D29 | O-03 then MSH/vault-sync owner security lane | Inventory/suite authentication; direct local key handoff until hybrid revision; before relay key exchange or second-person sync; TLS/mesh only after platform proof |
| D30 | TGW-1 contract plus TGW-2/UA-2 discovery integration, native phase | Existing capability/skill authorities; authenticated digests, scope/expiry, recheck on invocation; no new registry |

RK-D21's unit fixtures are subject to the no-unit-test-without-written-approval rule. Data/contract examples and static probes do not replace journeys. All R11 proposal rows remain held until owner evidence; hosted inference is not implicitly authorized for HeardRight, code, mail, health, finance or memory.

## 6. Unified Agent R5.2 and CodeRight integration

| UA order | Integrated owner/work | Gate |
|---|---|---|
| UA-0 | CON/TGW contract owners, Legion L00, Membrane, CodeRight lead; CW1 | Section 18 rulings and one schema/manifest freeze |
| UA-1 | Legion L05/L07/L00 | UA-0, UA-2 for pinned skills copy |
| UA-2 | Membrane skill library and Legion transfer | UA-0; one library, scoped learned skills, deterministic projection |
| UA-3 | Existing RightKit agent-policy/orchestration/scheduler/workflow/models/server | UA-0–2; admission fixes, package loader, read-only verifier platform proof |
| UA-4 | CodeRight ORC-3, TSB-2, DLG-3 and onboarding/mobile orders | UA-3, existing CodeRight approved sequence |
| UA-5 | Pulse ENG-3/ENG-2/CLI-3/TGW-2/HUB-2/CON-1 | UA-3; direct catalog invocation only after admission |
| UA-6 | CodeRight DEL-3 + Prana ENG-3/CLI-3/approvals | UA-4/5, admission and CW3-A; CJ-42 |

CodeRight's own R1–R26 requests stay on its approved board; do not reimplement them as R11 tasks. R1/R9/R10/R25 security -> SBX-2 before exposed code mode; R2 -> OUT-2; R3 -> TSB-2 (coordinate UA-4 and D30 but keep stable model-tool schema); R4/R19 -> ORC-3; R5/R7 -> EFX-2/KRN-2; R6/R24 -> KRN-2; R8 -> CCH-2; R11 -> DLG-3; R12 -> WIR-2; R13 -> CTX-2; R14 -> TUI-2; R15 -> LNK-2 after CW2b; R16 -> AND-3; R17 -> APR-3 only for gaps left by APR-2; R18 -> WIR-3; R20/21/22 -> existing MBR/context discovery owners; R23 -> DEL-3 after CW3-A; R26 -> RL15 MBR-1/3 and Pulse G-02. Verify exact mapping from CodeRight's handoff at current SHA. The handoff does not list an R-number for every integer (R20–22 are Membrane items; retain its actual list, do not fabricate).

RL15: Membrane source/payload stays in Pulse; CodeRight ServiceHost may host only with visible attached client, verified payload, owned pipe, first use, single owner lock, feature off until CJ-52. Existing host is not preempted mid-call when Pulse opens. One-shot CLI remains interface. This is not R11 intelligence host rank/takeover (Pulse 0, HeardRight 1, others) and must not share a lease or policy accidentally. R11 D5 and CodeRight WIR-3 both touch daemon contracts: freeze common transport identity/failure semantics once, retain separate service behavior and owners. CodeRight R26 maps to rightkit-agent-server/src/membrane_binding/ and rightkit-memory-client/src/membrane.rs; no private runtime/store or second memory ranking.

## 7. App adoption and critical collisions

MailRight MR-D1–7: inventory/hosting/windows and installed embedding migration; mail source origin, reference, read-back and exact send approval; first native app after CW2a/contract. RightPass second after vault/credential authority and key-transfer gate where relevant; no invented implementation plan for unassessed repo. HeardRight HR-D1–9: inventory/catalog/tagger/shared decider/hosting/datasets/journeys/local families/native transcript origin; preserve existing voice acceptance and KWS separation; third native integration. CodeRight CR-D1–7 via its amendment and existing board, classifier only after PL-010 deterministic denial/resolution and shared model gate; receipts/folding and host status separately. Legion LG-D1–7 as defined by owner ZIP (exact items not inspected in this review); do not issue unknown work; UA catalog ownership and local classifier/receipts with existing lead. Later apps: capability only if actual call site and owner; ScrapeRight acquisition follows shelf approval and MEM-2; other app adoption as R11 native contract, no blanket mandatory intelligence.

| Shared write set | Consolidated treatment |
|---|---|
| rightkit-agent-tools, policy, gateway, skills | TGW contract freeze with UA-0 + CodeRight R3/SBX and R11 D2/D27/D30; later separate fixed-tool runtime and scoped discovery, no duplicate schema |
| task-contract, journal, approvals, assist | CON/JRN/APR/AST unified field map and digest; R2 API changes and R11 additions in one owner window; avoid separate approval store |
| rightkit-models, local-models, embed, ONNX | LMD and MEM joint measurement, separate pipeline identity from residency, migration shims and no duplicate load; R2 cleanup does not retire a planned backend |
| daemon, child-process, job-queue, agent-server | Separate lease domains; verify F06 concerns job queue, not every lease. CodeRight host and inference use canonical process/transport where justified, do not conflate lifecycle policies |
| rightkit-control/qa | R2 clone removal must preserve all existing journey drivers before expanding R11/UA suite |
| HTTP/credentials/crypto/sync/mesh/vault | R2 owner corrections and R11 D3/D19/D29 coordinated; security fixes precede affected use, no blanket direct-dependency bans |
| rightkit-health/ledger/people | Current manifests and actual authority decide reuse; historical "new" label is stale until confirmed. Distinguish health/finance shared domain from Membrane evidence ledger |
| Pulse engine/src/sync/families.rs | Prefer CIR-3 change in CIR-2 only if no Wave 3 dependency and approved; otherwise explicitly record second touch, not premature rewrite. No remote active rules until B-J17 |
| dictation/voice | HeardRight first call, no shared crate breakage or speech window duplication |
| Blueprint/repo graph/context | G0 choose existing owner path (MEM-2); engineering discovery and runtime capability discovery separate projections of authoritative data |

The integration coordinator settles overlap before issuing a source work order. One writer per path at any point; a shared work order has one owner and the other is consumer/reviewer. New contract requirements after freeze use explicit revision/migration. Regenerate actual touch matrix and compile schedule from local boards at W0/G0; do not treat the above high-level lane map as a verified per-file schedule.

## 8. Unified acceptance and approvals

R2 W1 Class A high-confidence controls, trusted baseline and final-tree scan apply to all lanes. Existing gate/broker/cross-approval and package publication procedures take precedence over R11 kickoff's shorthand "no CI": RightKit CI publication is governed by its own AGENTS.md and CI contract. Do not bypass approvals. No separate qualification runner. Declare R11 S1, D-J1–19, B-J1–20, N-J1–11, R-J01–28 plus late SH/PQ/VU/CE journeys, existing UA acceptance and CodeRight CJ journeys in their existing manifests/owners. Distinguish static check, benchmark/evaluation and installed behavior. Track each by stable ID and actual artifact receipts; no duplicated run when artifact/contract evidence still valid under existing rules. Real-data snapshot/restore; no dummy fixtures standing in for installed acceptance; external effects subject to exact approval. Record budgets for startup, idle/peak memory, p95 under voice/embedding load, cost, build cache/invalidation, security and recovery; derive numeric ceilings from approved contracts or measured baseline, not invented limits.

Approval register references Pulse R11 APPROVALS.md items 1–15 (including 15 file-touch choice), and UA R5.2 section 18's five rulings. Preserve decisions on scope, lesson admission, provisional Nucleus, purge/weights, claim safety/availability, S1 placement, shelves/study, key agreement, discovery, checked-at-use and cache invalidation; do not equate merge of docs with approval. R5.2 checker profile must not move to verifier until macOS/Windows enforcement proven. No global halt waiting for an unrelated approval. For code, builds, paid resources, model downloads, pushes, publication, installs, destructive changes, approvals follow existing owner contracts.

## 9. How the execution lead starts

1. Read this master plan and exact source docs (no need to reconcile architecture again); verify doc merges and pins.
2. Apply approved R11 addenda and UA/CodeRight mapping to existing work-order pages and boards, preserving IDs. Close O-00–03 by evidence; add R2 audit work IDs to existing issue/dispatch system. Generate one cross-repo dependency/write-set view, not a second scheduler or hand-maintained registry.
3. Return the first releasable work order(s), held items and their exact reasons, owners, conflicts and planned compile windows. Begin read-only work now if otherwise authorized; issue source work only under existing rules.
4. Each subsequent window: source verification -> change set -> independent review -> Class A exact commit -> existing approved compile/publish/pin path -> installed qualification -> record evidence. Keep independent lanes moving; never make the Dell agent reinterpret the architecture or resolve product decisions without evidence.

## 10. What this consolidation establishes and does not

This is one integrated scheduling/dependency plan and full R11 D1–D30/UA-0–6 crosswalk, with R2 waves, CodeRight amendment and app handoffs mapped. It is not a replacement for the 61 Prana work-order pages, CodeRight's full approved plan, all original audit CSVs, Legion's unavailable ZIP, or actual current source evidence. Those remain inputs, and local exact path/feature/dependency verification is mandatory before dispatch; do not claim a complete per-file execution graph until generated from them. No production code changed, no tests/builds/installed journeys run. All proposed approvals remain outstanding unless separately verified. The intended effect is that the local leads execute a single agreed cross-program direction, not conduct another design reconciliation.

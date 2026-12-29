# Shared intelligence service: evidence (R11)

4 December 2026. Companion to `docs/DECISION-SERVICE.md`. From R5 it lives only in RightKit; the pack's `README.md` gives its SHA-256. Sections 17 and 18 are what R11 read. Paths are relative to each repository's root at the commits in the common file. Nothing here was run: every repository line is from reading source, and every model line is from a page opened on 4 December.

## 1. RightKit

| Claim | Where |
|---|---|
| No local inference backend: the bounded seam returns `NoLocalModelAvailable` | `crates/rightkit-agent-local-models/src/lib.rs`, header and `infer_local_model` |
| The model lease allows one process to hold a family; a second waits or gives up | `crates/rightkit-models/src/suite/lease.rs`, header |
| Local service convention: `service.json` discovery, current-user-only socket or named pipe, per-app allowlist, rank-based takeover, retryable `host_handoff` | `crates/rightkit-daemon/README.md`, "Convention" |
| Lower rank wins: a process requests takeover only when its rank number is smaller than the incumbent's | Same file, "Ranking"; `crates/rightkit-daemon/src/discovery.rs`, `should_request_takeover` |
| A service record is stale when its endpoint does not answer | Same file, "Discovery" |
| The OS releases a model lease when its holder exits or crashes; a second process polls every 250 ms | `crates/rightkit-models/src/suite/lease.rs`, header and `POLL` |
| The local-models crate already takes the residency lease before loading | `crates/rightkit-agent-local-models/src/lib.rs`, `try_acquire_residency` |
| No lease is taken by `rightkit-embed` or by the mail store's semantic job | Search of both crates and of MailRight's `semantic_job.rs` for the lease API |
| A secret scan exists: `find_secrets` finds API keys, tokens, private keys and `NAME=value` credential assignments; it is used to redact transcripts at the model boundary | `crates/rightkit-agent-engine-core/src/secret_redaction.rs`; `rightkit-agent-engine-protocol`'s `secret_scan` |
| No RightKit detector for financial details or private correspondence was found | Search of `crates/` for scanners by name |
| The shared speech service already uses that convention | Same file; `crates/rightkit-speech-client/README.md` |
| The only built-in check is "same user"; a same-user impostor passes it; host and peer executable checks exist | `crates/rightkit-daemon/README.md`, "Verifying the host" and `verify_peer_executable` |
| EmbeddingGemma 2 is loaded by `rightkit-embed` 0.7.1 in three builds: Q4 ONNX on CPU, E40 on DirectML, Core ML on macOS 15+ | `crates/rightkit-embed/README.md` |
| `pipeline_id` tells an index when its model changed; `ResidentIndex` and reciprocal rank fusion exist | Same file |
| EmbeddingGemma 2 Q4 fails the DirectML parity check on the hardware measured, so `Auto` resolves to CPU on Windows | Same file, "Known limits" |
| Crates that depend on `rightkit-embed` | `rightkit-mail-store`, `rightkit-repo-graph`, `rightkit-context-runtime`, `rightkit-memory-core`, `rightkit-agent-coding-tools` (each `Cargo.toml`) |
| Mail is embedded by a resumable, throttled background job in batches of 16, inside the app; a search embeds its one query | `crates/rightkit-mail-store/src/db/semantic/index.rs`, `mod.rs` |
| The Q4 bundle is described as MailRight's local embedder | `crates/rightkit-models/src/suite/catalog.rs`, `embedding_gemma_q4_spec` |
| No decision capability is listed | `INDEX.md`, `docs/CAPABILITY-MAP.md` |
| The voice command catalog and matcher | `crates/rightkit-voice-commands/src/lib.rs` |
| One classifier for "is this transcript a standalone command" | `crates/rightkit-dictation-command-host/src/command_classify.rs` |
| The one command table for slash commands | `crates/rightkit-agent-skills/src/commands.rs` |
| A classifier score is not provenance | `crates/rightkit-agent-task-contract/src/intent.rs`, header |
| The launcher core and the Windows launcher services | `crates/rightkit-launcher`, `crates/rightkit-launcher-win` |
| An existing export route for EmbeddingGemma 2 | `scripts/embed-export/eg2-directml/` |

## 2. Pulse and Prana

| Claim | Where |
|---|---|
| `DecisionRequest` and `DecisionResult` are frozen in LMD-1; `decision.rs` is LMD-3's; `step.rs` is LMD-4's | `docs/prana/DISPATCH_BOARD.md`, sections 6 and 7 |
| The proposed wire for both types | `docs/prana/source/R6.1/10_Local_Voice_and_Decision_Models.md`, section 4 |
| The ladder and its fixed rules | `docs/prana/source/R5/09_Local_Models.md`, section 4 |
| No model is named in governing text (C33); one resident copy (C35); the ladder serves the whole product and never approves (C36) | `docs/prana/BINDING_DELTA.md`, section 5.7 |
| No memory tool is exposed before M-J6, M-J7 and M-J11 pass (C39) | Same file, section 5.9 |
| The activation path and the label sentence (C42) | Same file, section 5.9, "From the first review" |
| One reviewed registry; a tool description is untrusted (C49); a credential is fetched at the moment of the call (C50) | Same file, section 5.10 |
| Health and finance have their own keys and indexes (C57) | Same file, section 5.11 |
| The Mac is the 24 GB Mac mini; the 8 GB tier stays in RightKit for other users (C65) | Same file, section 5.8 |
| O14, default "No": "May a large cloud model write and answer made-up practice examples once, during training of the small models? Nothing personal is sent, and nothing is sent in use" | `docs/prana/source/R5/06_Decision_Register.md` |
| L-04, the picker in shadow, covers Ask, voice and mail triage | `docs/prana/source/R5/09_Local_Models.md` |
| What exists today in the local-model crates, and the gap | `docs/prana/records/LMD-0.md` |
| Voice decisions VOICE-D1 to D4 and decision 5 | `docs/contracts/voice.md` |
| Decisions live in contracts as numbered rules with their source line | `docs/contracts/launcher.md`, "Authority" |

## 3. Membrane

| Claim | Where |
|---|---|
| One binary, CLI only; no MCP server, HTTP listener, hub, tray, updater or installer | `membrane/AGENTS.md` |
| It uses RightKit's crates for embeddings, ONNX Runtime, model files and the daemon endpoint, and adds no copy of one | Same file |
| The in-process path never loads the model; semantic retrieval runs only in the resident | Same file |
| "Chats, Hub, CodeRight, hooks & CLI clients never create another planner, store owner, watcher, embedder or subsystem runtime" (Adrian, R023, MDP-019) | `membrane/docs/contracts/resident-runtime.md` |
| One resident per machine, only while Pulse or CodeRight is open; the app that starts it owns it; nothing runs with both closed. Adrian's words quoted in the common file | `membrane/docs/decisions/2026-12-04-membrane-resident-hosting.md` (draft for his signature) |
| The runtime depends on `rightkit-embed` 0.7.1 | `membrane/engine/crates/membrane-runtime/Cargo.toml` |
| The CLI works with or without the resident and leaves nothing running | `membrane/docs/product-specification.md`, as cited in the 3 December decision |

## 4. HeardRight

| Claim | Where |
|---|---|
| One decision platform on a ModernBERT-class encoder, two models: U per utterance, S per step | `docs/LOCAL_DECISION_MODEL_ARCHITECTURE_2026-09-29.md`, section 0 |
| U's heads: intent, polish route, keep, punctuation, case, break, replace, slot | Same file, section 3 |
| App names never reach a model; only an app class | Same file, section 3 |
| Untuned small decision models scored near chance; "a fine-tuned encoder is the fastest and most controllable local picker, but only with our own training data" | Same file, section 1.4 |
| Measured on the Mac on 29 September: MiniLM-L6 scored 100 candidates in 43 ms; ModernBERT-base one pass over 100 candidates in 349 ms; Apple Foundation Models 1.5 to 3.5 s warm | Same file, section 1.5 |
| A cloud model may be an offline teacher at training time only | Same file, section 8 |
| HeardRight keeps theme, copy, composition, configuration, exceptions and journeys; logic moves to RightKit | `AGENTS.md`, "Canonical sources" |
| Nothing touches the KWS or recogniser paths before step 4 of the 7 November order | `docs/plans/2026-11-07-kws-to-local-intelligence.md`; Prana C27 |

## 5. Legion

| Claim | Where |
|---|---|
| `lg-decide` sends typed questions (yes or no, pick one, ordered score) and gets probabilities back | `library/core/decide/SKILL.md`; `bin/lg-decide` |
| Backends: `off`, `auto`, `scaledown`, `subq`, `typesafe`, `openrouter`, `scaledown-or`, `cloudflare`, `systemone` | `core/lib/lg.py`; `contracts/C08-config-and-policy.md` |
| The `systemone` backend defaults to a loopback address | `core/lib/lg.py` |
| ScaleDown serves the commit classifier only, opt-in, shadow first (C07-R07, R13, R14) | `contracts/C07-router-and-catalog.md` |
| When on, the commit classifier sends the commit's diff, cut at a stated size, and the matching corpus rows to ScaleDown; it is a tool a person or run tool starts, never a hook (C07-R14) | Same file |
| No model call on any hook event except three opt-in paths (C07-R06) | Same file |
| The accuracy test has not run; the 40 labelled commits are not Legion's | Same file, open items |
| The code and ScaleDown's docs name different hosts | Same file, open items |

## 5a. CodeRight

| Claim | Where |
|---|---|
| Membrane lives in Pulse as its own process; CodeRight consumes context only through its CLI and runs visibly degraded without it | `AGENTS.md`, "Locked invariants"; `docs/contracts/context-membrane-memory.md` |
| No second production context, memory or ranking authority | `AGENTS.md`, "Locked invariants" |
| PL-010: a typed `MechanismResolver` that settles by explicit binding, exact capability match and structured signals, with a bounded classifier last; `Denied` never escalates to a model; capability descriptors come from the existing tool registry | `docs/canon/daemon-master-canon-atoms.md`, PL-010 |
| PL-010 is BROKEN: its journey fails, product work required | `docs/pending/canon-closure-ledger.md`, PL-010 |
| Skill triggering by path is a code router, not a model | `engine/crates/engine/src/skill_catalog.rs`, `skill_matches_path_affinity` |
| CodeRight depends on `rightkit-daemon`, `rightkit-agent-skills`, `rightkit-agent-tools`, `rightkit-speech-client`, `rightkit-repo-graph`, `rightkit-llm` and others | `Cargo.toml` files across `engine/` and `apps/` |

## 5b. MailRight

| Claim | Where |
|---|---|
| Semantic search uses EmbeddingGemma through `rightkit-embed`, rank-fused with keyword search | `docs/ARCHITECTURE.md`, section 6.8 |
| The indexing job starts at app start, after unlock, when the switch turns on and after the model installs; embeds in small batches, pauses 50 ms between batches so user writes go first, and checks for new mail every 60 s | `src-tauri/src/semantic_job.rs` |
| It runs only while semantic search is on, Pro is active and the app is unlocked; where ONNX Runtime is not available, "the Windows case today", it logs once and ends | Same file, header |
| A changed embedding pipeline re-embeds an account once | `docs/ARCHITECTURE.md`, schema v20 |
| AI actions and translation are bring-your-own-key calls to outside providers, behind a power-user switch | `docs/ARCHITECTURE.md`; `src-tauri/src/ai.rs`; `src-tauri/src/translate.rs` |
| No triage or classification feature was found | Search of `src-tauri/src` and `src` for triage, categorise and classify |

## 6. Models

Figures are each maker's unless marked. Board scores are from different editions and suites and do not rank the arms.

| Model | Size | Kind | Score as published | Speed as published | Training | Licence | Source |
|---|---|---|---|---|---|---|---|
| Liquid d1-2B | 1.92B | LFM3 hybrid; typed answers with spans, no tokens | 51.1, Decision Index (one source: public suite 0.3) | 18.6 ms one question, 753 ms for a 5K-token state, M5 Pro | Template and adapters; GPU need not stated | LFM Open License | https://huggingface.co/LiquidAI/d1-2B |
| GLiDE-0.4B | 0.40B | Encoder with a 0.26M readout; text only | 51.10, public suite 0.3.1 | 6.9 ms median on a workstation GPU; one pass per question | Not documented | Fastino Community | https://huggingface.co/fastino/GLiDE-0.4B |
| ARBITER-272M | 272M | Derived from EmbeddingGemma 2; choice, yes or no, score | 91.33% MASSIVE intent, 87.34% Banking77; plain EmbeddingGemma 2 scored 73.79% and 85.55% in the same table | 15.36 ms median on an RTX 5090 | A typed fine-tune on 5,410 decisions moved its Typed Decisions score from 65.50% to 76.45% | Code Apache-2.0; weights under Gemma terms, per its card | https://huggingface.co/spectral-ai-lab/arbiter-272m |
| EmbeddingGemma 2 | 270M text | Embedder, 768 dimensions | Not a decision model | 2.3 to 3.0 ms p50 up to 128 tokens on Core ML (RightKit issue #81) | Frozen | Apache-2.0 | https://developers.googleblog.com/embeddinggemma-2-the-developer-guide/ |
| Laya | 421M and 322M classic; 0.8B to 27B reader since 0.5 | Classic: encoder with an option-marker head. Newer: a small engine on a frozen reader | Classic 9.21 on Decision Index 0.4.1; 0.36 untuned and 0.77 tuned on its own benchmark | 66 ms for three questions on a laptop CPU (classic) | Open pipeline | Apache-2.0 | https://huggingface.co/convaiinnovations/laya |
| GLiDE 2B | 2B | Same family as GLiDE 27B | 43.22, Decision Index 0.4.1 | Not read | Terms carry to fine-tunes | Fastino Community | https://pinggy.io/blog/best_open_source_jev_alternatives_self_hosted_decision_models/ |
| pplx-decider Flash | 4B | Qwen3.5-4B based | 55.14, same board | Not read | Not stated | Apache-2.0 | Same |
| d1-Omni-2B | 2.17B | d1-2B plus audio | 49.0 | Not read | As d1-2B | LFM Open License | https://huggingface.co/LiquidAI/d1-2B |
| d1-omni-600M | 0.6B | Experimental | 18.3 | Not read | Not read | LFM Open License | Same |
| GLiDE-0.8B | 0.8B | Same family as GLiDE-0.4B | Not read | Not read | Not read | Fastino Community | https://pinggy.io/blog/best_open_source_jev_alternatives_self_hosted_decision_models/ |
| GLiNER2.5-Decide | 340M | Encoder with spans | 10.14, same board | 167 ms p50 on a 48-vCPU server CPU | Full or LoRA | Apache-2.0 | https://fastino.ai/blog/gliner-2-5-decide-open-weight-decision-model |
| Beveridge-Large-C | 398M | ModernBERT-large with a 3.5M decision network | Not on the board read | About 60 ms on an M4 Pro CPU | Training data not released | Apache-2.0 | https://arxiv.org/pdf/2611.18655 |

Other sources: LFM3 sizes and licence, https://benchclaw.io/lfm3/ ; calibration ranking, https://systemonemodels.org/compare/best-ai-decision-models/ ; ScaleDown's Decisions shape, https://docs.scaledown.ai/api-reference/decisions-overview ; ScaleDown on retention and training (company posts), https://tinyml.substack.com/p/zero-data-retention-at-scaledown and https://tinyml.substack.com/p/no-model-training-on-your-data-at .

## 7. Where the label ban came from

| Text | Where | Who wrote it |
|---|---|---|
| "Labels come from verified outcomes and your adjudication, never from what the cloud agent did" | Prana C42, section 5.9 of the delta | The first architectural review; no words of Adrian's are cited for it. R5 L-04 as first written scored the picker against the cloud agent |
| O14, a cloud teacher at training time, "No" | R5 `06` | A default waiting for him |
| "Jev or Claude may be the teacher; cloud is used at training time only, never at runtime" | HeardRight's 29 September design, section 8 | HeardRight's own plan |

His recorded words are narrower: D17, "We're 100% not using Apis", then "it's for stt and tts". Unchanged because they concern audio: HeardRight's designated recordings stay evaluation-only (C29), and no recording goes to a rented GPU (recorded on HeardRight issue #82).

## 8. What the other reviews changed

| From GPT's reviews | Disposition |
|---|---|
| ARBITER-272M and GLiDE-0.4B as candidates | Taken. Both are round-one arms |
| A lease is not sharing; a broker is needed; no app should need Prana | Taken, and checked in `rightkit-daemon` and `lease.rs` |
| Owning, hosting and consuming are separate; Pulse supervises by default | Taken |
| A frozen embedder with trained heads as the first experiment | Taken as option A and a fourth arm |
| The daemon's allowlist is not an isolation boundary | Taken, with the crate's own executable checks named |
| Membrane's embedder needs a contract amendment to move | Taken as OD3, with a decision draft |
| Laya's newer engine uses a frozen reader | Taken. The reader's family was not confirmed on its card |
| Exclude a hosted backend from the built-in path | Not taken. Adrian opened Ask's general requests to it |
| Verified labels only as training truth | Not taken. Adrian allowed teacher labels |
| Qualify on the 8 GB tier first | Not taken. C65: the Mac is the 24 GB Mac mini |
| d1-omni-600M as an arm | Not taken. Its published board score is 18.3 |
| A service that any consumer starts and that stops when all quit | Taken. Adrian's clarification of 4 December adds that a one-shot call is always allowed, with every app closed |

GPT's review said it could not find Legion's ScaleDown plan or the embedder's call sites. Both were read here: sections 1 and 5.

## 9. What the reviews of R2 changed

| Point | From | Disposition |
|---|---|---|
| The service should embed; one embedder per machine is the target | GPT | Taken as the target, with a measured migration gate (common section 11) |
| Keep Membrane's embedder until measured | Gemini | Taken as the interim step |
| Expand round one: Laya's newer engine, Laya classic, GLiNER2.5-Decide, GLiDE-0.8B, a candidate-aware head, adapters separately | GPT | Taken. Adapters are qualified for runtime support first |
| Compare arms untuned and trained on the same rows | GPT | Taken |
| Four splits, grouped against leakage; labelled synthetic training rows | GPT | Taken. Synthetic rows in training only |
| Cover every Right app | GPT | CodeRight and MailRight read and given handoffs. The rest go to the spike's inventory; GPT's per-product uses were not adopted because no code was read for them |
| CodeRight context ranking as a use | GPT | Not taken. CodeRight's rules forbid a second ranking authority |
| Legion through a RightKit client, not the `pulse` CLI | GPT | Taken |
| Legion through the `pulse` CLI | Gemini | Not taken: it makes Legion need Pulse |
| One-shot concurrency, deadlines, crashes, startup races | GPT, Gemini | Specified. Crash release confirmed in `lease.rs` |
| Priority: voice, typed, background | GPT | Taken |
| Keep private sets away from the hosted arm in the spike | GPT | Taken |
| Exact match limited to intent resolution | GPT | Taken (S3, D-J2) |
| Offline availability versus parity | GPT | Taken (S5) |
| Regression limits and rollback | GPT | Taken (common section 11, D-J13) |
| `pinned_slots` and `domain` on requests; `hosted.rs` refuses in code | Gemini | Taken |
| A third, suggest, threshold | Gemini | Taken |
| Numeric rank | Gemini | Taken. Direction confirmed in `rightkit-daemon` |
| Gate ScaleDown pills on the spike's round trip and spend | Gemini | Taken as OD8 |
| Check that C65 exists | Gemini | Confirmed at Pulse `dbdc9a3b`, delta section 5.8 |
| Local phone decider where feasible | GPT | Not the default: no phone runtime is measured. A later arm |

## 10. What the reviews of R3 changed

| Point | From | Disposition |
|---|---|---|
| Check the outbound payload, not only labels | GPT | Taken. RightKit's existing secret scan is named; its gap for financial and private detail is stated, and the hosted family stays limited to Ask until a detector covers it |
| Reconcile Legion's commit classifier with "never code" | GPT | Taken as exception E1, worded from C07-R14 |
| Every load, fallback and one-shot takes the lease | GPT | Taken. Confirmed that the embedder and mail store take none today; RK-D12 |
| Per-question answers, confidence and abstention | GPT | Taken |
| Which path CW2a uses | GPT | Taken: the library inside Prana's engine, hosted only |
| Minimum coverage and recall | GPT | Taken; numbers set by each family's owner before the sealed run |
| Training efficiency, load from other apps, real resource use | GPT | Taken into DS-1 |
| Cut arms with no shippable runtime before part B | Gemini | Taken. Arms with no training route still run untuned, so GPT's earlier point holds |
| Distinct ranks for CodeRight and MailRight | Gemini | Taken: 2 and 3. Confirmed that only a strictly lower rank takes over |
| Ratify every default; start DS-1 part A | GPT, Gemini | For Adrian |

## 11. What the reviews of R4 changed, and what R5 read

GPT and Gemini each reviewed decision service R4 beside Membrane's context architecture R4 (4 December). Both recommended two packs bound by one contract. Claude's own review reached the same conclusion.

| Point | From | Disposition |
|---|---|---|
| Keep the packs separate; bind them with one canonical contract | GPT, Gemini, Claude | Taken: `INTELLIGENCE-CONTEXT-BINDING.md` |
| Rename to shared intelligence service | GPT | Taken in prose; no file, crate or method renamed |
| Stop copying the common files into six repositories | Gemini | Taken: canonical in RightKit; handoffs pin commit and SHA-256 |
| Membrane is a large decide consumer; add its families and sets to DS-1 | GPT, Gemini, Claude | Taken: binding section 3; DS-1 sets |
| Enforce hosted restrictions by family, not by the caller's label | GPT, Claude | Taken: family registry, `content_class`, S22 |
| Hand-up target per family; no cloud fallback for memory | Claude, GPT | Taken: `hand_up_to` |
| Contract additions for memory | GPT | Taken: binding section 4 |
| One model as target, specialists when measured | GPT | Taken: section 6 |
| Full `pipeline_id`; no silent substitution; shadow-index upgrades | GPT | Taken: section 11, S20 |
| No circular dependency between suggest and Membrane | GPT | Taken: S19, binding section 2 |
| Forgetting reaches datasets, exports, shadow journals and trained revisions | GPT | Taken: binding section 8, S21 |
| Layered test model; versioned sealed sets | GPT, Gemini | Taken: section 10, binding section 9 |
| One shared inventory with Membrane's G0 | GPT, Gemini | Taken: section 13 |
| Teacher-label permission is not upload permission | GPT | Taken: section 9 |
| An always-on headless node runs background work | Gemini | **Confirmed in Pulse `0dee903`** (below); R4 had missed it. Taken as the duty host |

Read for R5 in Pulse at `0dee903` (4 Dec 2026), which the six-repository read at `dbdc9a3b` did not cover:

| Claim | Where |
|---|---|
| Pulse runs as unprivileged user `pulse` on the Hetzner box, as a systemd service, engine socket only, no loopback ports | `deploy/hetzner/README.md` (written, not run) |
| An iroh relay with admission and mailbox on the box; Cloudflare used for DNS (grey cloud) and DNS-01 certificates only | `deploy/relay/README.md` |
| "The agent is one always-on host on duty, a copy of its data on every device"; duty is a lease with an epoch; an always-on host outranks a desktop; with nobody on duty, signals wait | `docs/architecture/2026-11-24-agent-blueprint/02-architecture.md`, "Hosts, duty and copies" |
| Adrian, decision 12: "If there's a box, then of course the box has to be the primary agent because it's like always on". Decision 14: "it can work on a laptop it can work on vps … and they all sync data especially memories" | `membrane/docs/implementation/me4-sync-backend.md`, header |
| ME-4 sync backends: Drive app folder (recommended, no atomic claim) or RightKit's hosted `packages/sync-worker` on Cloudflare (D1, R2, atomic compare-and-swap; not deployed, no token mint, `pulse` not allowed); embeddings never sync | Same file, sections 1, 3, 4; `me4-sync-decisions.md` |
| "Pulse holds Membrane … an always on agent needs memory" | `membrane/docs/decisions/adrian-decisions-2026-10-28.md` |

## 12. What R6 read in Membrane (Pulse `0dee903`)

| Claim | Where |
|---|---|
| Five peers Blueprint, Pull, Cortex, Ledger, Adapt; Push writes into Cortex; Nucleus a provisional sixth peer, switched off, unsigned | `membrane/AGENTS.md`, "Purpose" |
| One binary, CLI only; Pulse's main service owns one engine and its Membrane child; no independent resident, autostart or login item | `membrane/AGENTS.md`, "Boundaries" |
| In-process path never loads the model; store schemas only in final form, mismatch fails closed; Adapt invoked only; no automatic Membrane context on Chat | `membrane/AGENTS.md`, "Invariants" |
| Membrane does not own agent execution, authorisation of external effects or general automation | `membrane/docs/product-specification.md`, "Product boundaries & exclusions" |
| `membrane_temporal_fact` with valid and recorded time, `supersedes`/`superseded_by`, `revoked`, authority, veracity; `memory_relation` (supports, contradicts, supersedes, derived_from, enriches); event log and outbox | `membrane/engine/crates/cortex-store/src/memdb.rs` |
| Temporal types re-exported from `rightkit-memory-store` | `cortex-store/src/temporal.rs` |
| Proposal admission tables `membrane_knowledge_proposal`, `cortex_proposal_admission_v1` | `membrane-runtime/src/cortex_lifecycle.rs`, `adapt_service.rs` |
| Pull modules: federation, publication, delivery state | `membrane-runtime/src/pull/` |
| Representation handles and compaction decisions not exposed on the public CLI | `membrane/README.md`, "What the runtime does not expose" |
| MDP-040: no embedder ships; Membrane reports `not_shipped` (*stale: superseded by AD-6, section 14*) | `membrane/docs/contracts/cortex-memory.md` |
| CodeRight hosting Membrane's resident is a draft for signature (*signed by Adrian on 4 Dec; R7*) | `membrane/docs/decisions/2026-12-04-membrane-resident-hosting.md` |
| Prana already plans the task journal (ENG-2), human requests (ATT-2), the responsibility engine with occurrence claim ids and catch-up (AST-2), the noticing loop and duty | `docs/prana/DISPATCH_BOARD.md`; `engine/Cargo.toml`; `engine/src/` |
| C39 blocks memory tools before M-J6, M-J7, M-J11; MEM-0 holds G-01 (#594) and the footprint (#635) | `docs/prana/BINDING_DELTA.md`; `DISPATCH_BOARD.md` |

## 13. What R6.1 read (Pulse `0dee903`)

| Claim | Where |
|---|---|
| C13: one agent, no home, any computer that is on can run it; the always-on computer moves into wave 2 | `docs/prana/BINDING_DELTA.md` 5.3 |
| C14: synced history is never input; applying a replicated record never starts a run | Same |
| C15: stable effect keys; claims against circle membership revision and generation; unattended irreversible work has one recorded owner computer and no automatic failover; mandates name one executor; unknown outcomes held; a returning holder is refused | Same |
| C17: Pulse stops using the duty lease once P-06 passes; shared lease code stays only "authorising nothing that cannot be undone" | Same |
| C48: placement by eligibility, always-on computer first, then the one in use | Same |
| ENG-3 (d): remove `engine/src/duty.rs`; `activity_lease.rs` becomes a caller of the RightKit lease. AG-5 "replaced by claims" | `docs/prana/DISPATCH_BOARD.md` |
| CIR-2: claims over the device link; CIR-3: the sealed folder carries append-only journal entries between devices never on together; MSH-1 names the sync collections, memory included | Same |
| "A sealed folder (your Drive app folder today) may carry records between devices that are never on together. It carries; it never decides." | `docs/prana/source/R5/03_Implementation_Guide.md` (background, not binding) |
| `membrane_event_outbox` is the telemetry outbox; rows are deleted after sending | `cortex-store/src/context_telemetry.rs`; `membrane-runtime/src/runtime_receipt.rs` (`TELEMETRY_OUTBOX_TABLE`) |
| The CLI's contradiction check counts more than one `valid_until IS NULL` supported fact per slot, so a future-effective decision beside the current one would be reported as a contradiction | `membrane-runtime/src/cli.rs` |
| The resident-hosting draft exists in Pulse and is included in the pack unchanged | `membrane/docs/decisions/2026-12-04-membrane-resident-hosting.md` |

## 14. What R7 read (Pulse `0dee903`, CodeRight `c4436c1`, HeardRight `68d185f`, MailRight `8278dbc`, RightKit `309b6173`)

| Claim | Where |
|---|---|
| AD-6, Adrian 1 Nov: "we already have embg2 in RightKit and it's used for other places already"; R147's condition is met (`rightkit-models` 0.5.2 published 31 Oct, MailRight uses its pins, footprint measured); EG2 in scope as row 9.5; status of the plan: final | `membrane/docs/history/then-vs-now/recovery-plan.md` (AD-6, row 9.5) |
| Gate G-09 of the governing plan includes "EmbeddingGemma 2 hybrid search and chat backfill (#432)" | `membrane/docs/implementation-plan.md` |
| Membrane's contracts still cite MDP-040 as current (no model ships) | `membrane/docs/contracts/cortex-memory.md` MDP-040; `blueprint.md` B25; `ledger-transcripts.md` L10; `pulse-integration.md` |
| RL5: "On every computer, the always-on one included, the agent's route is your choice of plan sign-in, API key or a local model" | `docs/prana/BINDING_DELTA.md` |
| SRV-2: the engine joins the circle as an always-on computer "with its vault and a model route under RL5" | `docs/prana/DISPATCH_BOARD.md` |
| No third-party model inference API in Prana's speech, decision or polish path; an explicitly selected external agent session is allowed but "must never be invoked silently as a speech/decision provider"; local decision models also triage mail and route work | `docs/prana/source/R6.1/10_Local_Voice_and_Decision_Models.md`, sections 0 and 4 |
| Prana's SPK-1 is the speech work order (hence DS-1 for the decision-service spike) | `docs/prana/work_orders/SPK-1.md` |
| ME-4's prepared, unsigned sync table: "Derived data: embeddings (`embedding_q`), the full-text index: Never; recomputed per host" | `membrane/docs/implementation/me4-sync-backend.md` |
| One copy of EG2 per computer, loaded by RightKit's shared service; a query is one vector compared with stored vectors; a changed pipeline id discards and rebuilds stored vectors | `docs/launcher-search-design.md` |
| EG2 footprint: Mac 1.9 to 2.4 GB with all five lengths; one short length enough for queries; "Do not keep EG2 resident"; about 2 s of compute for 100 new documents | `docs/architecture/2026-10-22-polling-audit/eg2-footprint.md` |
| `pipeline_id` covers model id, file hashes, prompts, pooling, normalisation, dimension and maximum length, and excludes the provider because an admitted accelerator reproduces CPU vectors; Windows defaults to E40 on DirectML, macOS to the Core ML package; DirectML fails parity for EG2 Q4 on the RTX 4070 and Iris Xe laptop (cosine 0.58 to 0.72) | RightKit `crates/rightkit-embed/README.md` |
| EG2 against the 300M model on Membrane's corpus: quality within noise; Q4 on CPU 580.2 MiB peak working set, 136.4 ms median query | CodeRight `docs/pending/embeddinggemma2-bakeoff-2026-10-07.md` |
| Embeddings fused with Ledger's and Blueprint's search: Ledger nDCG@10 +0.106 (pilot) and +0.087 (held-out); Blueprint native recall 0.435 to 0.826 | CodeRight `docs/pending/membrane-hybrid-retrieval-bench-2026-10-07.md` |
| EG2 early-exit exports fail; Core ML 6-bit and 8-bit palettes pass the quality gate | HeardRight `docs/experiments/2026-10-16-asr-optimization/latency-and-size-probes-2026-10-17.md`, `model-push-plan-2026-10-17.md` |
| MailRight ships optional meaning search with EG2 through `rightkit-embed` (model id `embeddinggemma2-q4`, revision `b64acc4`; vectors truncated to 256), Pro-gated and off by default; it embeds the query before searching; a changed pipeline re-embeds an account once | MailRight `docs/contracts/search.md`; `docs/ARCHITECTURE.md` |

## 15. What R8 read for the work side (RightKit `309b6173`, Pulse `0dee9034`, CodeRight `c4436c12`)

| Claim | Where |
|---|---|
| The task contract holds serde types and pure functions: task, device, principal, intent, approval, effect, voice, thread, claim, human request, responsibility, artifact | `rightkit-agent-task-contract/src/lib.rs` |
| `intent` is "`intent.source` provenance": direct, delegated, unavailable pointer, revoked, out of scope, grant, engine. An engine source is built only by the engine, is accepted only while its rule is active at exactly that revision, runs with the unattended tool set, and "every hard-to-undo step still asks the owner" | `rightkit-agent-task-contract/src/intent.rs` |
| `TaskEnvelope` (schema 2) and ten statuses: accepted, leased, running, waiting-user, waiting-device, cancel-requested, succeeded, failed, cancelled, uncertain. Authority is "rechecked after waits and before execution" | `task.rs` |
| `TaskLinks`, `RunProfileRef`, `HandoffEnvelope` (kinds delegation and owner-move; least-privilege context references; result scope; effect keys carried) | `task.rs` |
| `Responsibility`: "a standing duty an agent is accountable for", with goal, success condition (text), trigger (schedule rule, signal rule, manual), budget, quiet hours, owner computer; states proposed, active, paused, fulfilled, retired. "Not a second scheduler" | `responsibility.rs` |
| Effect classes reversible, irreversible-destruction, spend, publication; `effect_key(task_id, operation)` is the provider's idempotency key; states intended, done, failed, uncertain, reconciled; intended and uncertain block retry | `effect.rs` |
| Claims against one membership revision and generation; ties go to the always-on computer; an unconfirmed claim permits only reversible effects; one owner computer for unattended work that cannot be undone; no automatic failover | `claim.rs` |
| Human requests: "a durable task dependency, not a chat message"; eleven kinds, four protected until the vault passes; thirteen states; a delivery policy with channels, bounded reminders and quiet hours | `human_request.rs` |
| The journal is schema 3 with a migration list and a rollback; `pulse_records` holds the shared records with a rising version and a tombstone; twelve replicated collections (thread, message, task, claim, human-request, approval, mandate, effect, schedule, instruction, device, grant); "applying a replicated record only stores it" | `rightkit-agent-task-journal/src/schema.rs`, `records.rs` |
| The noticing loop: one signal per event; sort and extract in code; a model with no tools only for what code could not place; typed facts with provenance; checks after each fact; findings to the Inbox. Sources: mail, calendar, schedule, ask | `rightkit-assist/src/lib.rs`, `signal.rs`, `pipeline.rs`, `triage.rs` |
| Facts: booking, party, commitment, money, event, bill (biller, amount in minor units, currency, due). "A date is a local date plus a zone" | `rightkit-assist/src/facts.rs` |
| Checks are "rules over facts, in code"; "a mismatch is a candidate, not a verdict"; four checks compiled in | `rightkit-assist/src/checks.rs` |
| A standing instruction is "the owner's rule: a trigger, a condition, an action, a revision", inert until that revision is approved; triggers mail, schedule, check; actions notify and run-recipe; the occurrence key makes the same firing one occurrence; `ResponsibilityLedger` records outcomes | `rightkit-assist/src/instruction.rs` |
| The engine exposes `rule.list`, `rule.propose`, `rule.approve`, `rule.disable`, `rule.remove`, and syncs instructions: an incoming rule replaces the local one only at a higher revision, and its approval is cleared on arrival (`instruction.approval = None`) | Pulse `engine/src/rules.rs`, `engine/src/sync/families.rs` |
| The engine does not use `ResponsibilityLedger`; Pulse pins `rightkit-assist` 0.1.1 and `rightkit-agent-task-journal` 0.1.1 (RightKit head: 0.1.2 and 0.1.3) and does not depend on `rightkit-approvals`, `rightkit-agent-recipes`, `rightkit-agent-policy`, `rightkit-agents` or `rightkit-people` | Pulse `engine/src`, `engine/Cargo.toml` |
| Missed-run policies `skip`, `coalesce`, `catch_up`; under coalesce "everything missed runs once, on the latest minute" | `rightkit-scheduler/src/profile.rs`, `runner.rs` |
| A standing mandate: Adrian's words, action, target, currency, a limit per act and per period, an expiry, one executor computer; compared in code, "never read by a model" | `rightkit-approvals/src/mandate.rs` |
| Inbox states open, snoozed, dismissed, handled, expired; `urgent_bypasses_quiet_hours` defaults to false | `rightkit-agent-engine-attention/src/inbox.rs` |
| Accelerator parity floor 0.995 cosine on the 768-dimension vector; `VectorStore` keeps four-byte numbers in SQLite; `ResidentIndex` is an in-memory 8-bit snapshot | `rightkit-embed/README.md` |
| 512 dimensions near-lossless for this model (at most 0.005 nDCG); 256 costs about 0.03 on held-out queries; 128 is a clear loss | CodeRight `docs/pending/embeddinggemma2-bakeoff-2026-10-07.md` |
| Automatic context for Claude Code and Codex: resolved 29 October, Adrian: "as of now membrane will not feed context into claude and code decks automatically". The plugin hooks call `membrane hook` on SessionStart and UserPromptSubmit and can return `additionalContext` | Pulse `membrane/docs/contracts/open-decisions.md` (C-M1), `membrane/README.md` |
| "Engineering is Claude Code and Codex calling in" | Pulse `docs/prana/BINDING_DELTA.md` (C55) |
| "File every Adrian decision, request and bug as an issue in the owning repository and write each decision into its contract"; "A rule a tool or contract owns and enforces lives there"; "only a repository's owner writes to it" | The workspace rules in CodeRight's, HeardRight's and MailRight's `AGENTS.md` |
| Blueprint is "maintained by one resident watcher thread per Pulse-hosted engine"; incremental updates run from watcher events | Pulse `membrane/docs/contracts/blueprint.md` |
| An architect decision store per repository, tied to a graph generation; not a dependency of Pulse or CodeRight | `rightkit-evidence-decisions/src/model.rs` |
| CodeRight depends on `rightkit-memory-client`, `rightkit-agent-policy` and `rightkit-agents` | CodeRight `engine/Cargo.toml` |

## 16. What R9 read: outside research (5 December 2026)

No repository was re-read for R9. It read forty outside sources and wrote one note for each in Pulse `docs/architecture/research/` (`README.md` is the index; `00-SYNTHESIS.md` maps each change to its sources). Twenty-two were read in full or nearly so; eighteen rest on an abstract, an excerpt or a secondary report, and each note says which. No figure was reproduced.

| Claim used in R9 | Source | Note |
|---|---|---|
| Content and lineage defences let 47% to 68% of laundered instructions through; origin bound at write let none through | Louck, arXiv:2606.24322 (read in full; single author, machine-checked bounded model) | 13 |
| Write-time screening rejected 0 of 360 plain false statements; an additive trust weight was no better than no defence at the shipped setting | Karunanidhi, arXiv:2608.21230 (read in full; one run of 120 questions) | 12 |
| Third-party content kept as attributed claims: no unsupported assertions in 42 injection trials; flattened summary and wiki each failed 2 of 14 | Spencer, arXiv:2607.21962 (read in full; synthetic corpus) | 09 |
| A model's self-kept memory loses current values as history grows (68% to 28%) | Patel, arXiv:2606.27472 (read in full; small samples) | 08 |
| Four memory layers; review output kept separate and checked against the record; one writer per page | Anthropic, "The components of agent memory", 6 November 2026 (read in full) | 02 |
| Five outcomes per stored intention; evidence links; once-only retirement | Bei and colleagues, arXiv:2611.05731 (read in full) | 07 |
| Timing is the weak skill; prepared help is accepted far more than interrupting help | Oh and colleagues, arXiv:2609.37267 (read in full) | 11 |
| Over-proactivity is 61.20% of rejected responses | Pei and colleagues, arXiv:2610.39086 (read in full) | 22 |
| Building memory with a model usually costs more than answering; none of ten systems forgets by default | Omri and colleagues, arXiv:2606.06448 (read in full) | 23 |
| Forgetting needs a model only at the moment of change; recall-only scoring does not test derived copies | Yang, arXiv:2606.15903 (read in full; single author) | 24 |
| Three of four memory systems lost a conflict during extraction in a third to a half of cases | Yang and colleagues, arXiv:2608.13921 (read in full) | 18 |
| ICM does not suit concurrent work or automatic branching | Van Clief and McDermott, arXiv:2603.16021, and the `icm-architect` skill (read in full) | 01 |

## 17. What R11 read (6 December 2026)

No repository was re-read for R11. It read three packs of this design side by side (the context and intelligence pack R10, the Prana ecosystem pack R10 and the context pack R8.2), two outside reviews of them (GPT's and Gemini's, 6 December), and the public pages below. How the three packs differ, and what was taken from each, is in Pulse `docs/architecture/research/04-R11-RECONCILIATION.md` and the pack `TRACEABILITY.md`. Nothing was downloaded, loaded or run.

| Claim used in R11 | Source | Read |
|---|---|---|
| EmbeddingGemma 2: a text and code tower of 270M parameters (an adapted Gemma 4 decoder, 8,192-token context), a vision tower of about 170M and an audio tower of about 300M; 740M in all; one 768-dimension space; towers can be left unloaded; all load from one checkpoint; stored vectors need no recomputing when a tower is added; truncation to 512, 256 or 128; Apache-2.0 | Google, "EmbeddingGemma 2: The Developer Guide", 6 October 2026, https://developers.googleblog.com/en/embeddinggemma-2-the-developer-guide/ | Page read through a summarising fetch. It does not state the layer count, whether attention is bidirectional, the pooling, or anything about token-level outputs |
| Rei v1: 271M parameters, EG2's text encoder with a small scoring head (the 134M vocabulary table frozen); each candidate encoded together with the state; trained on 74,855 of 82,511 decisions labelled by another model; 76.7% agreement with that labeller on 3,968 test items; about 26 ms a result on an RTX 5090 and about 1.2 s on a 16-thread CPU; Apache-2.0 | https://huggingface.co/gnukeith/rei-v1 | Card read through a summarising fetch. The agreement is with its teacher, not with ground truth |
| j33-jev: EG2's encoder plus a small scoring layer, one sequence per question with a marker before each option and a fitted temperature per question type, after Laya's design; its labels are an AI labeller's, whose self-agreement is 73.5% | https://huggingface.co/J33-AI/j33-jev | Search excerpt of the card |
| A typed-decision fine-tune of EG2 that encodes state, question and option separately and mean-pools | A news write-up of `mrm8488/embeddinggemma-2-ft-typed-decision` | Secondary report only; the card was not read |
| ONNX Runtime can activate a LoRA adapter for a single run (`RunOptions::AddActiveLoraAdapter`; the `.onnx_adapter` format) | https://onnxruntime.ai/docs/api/c/struct_ort_1_1_run_options.html and the runtime's adapter documentation | API pages read as excerpts. Not tried on the Q4 EG2 bundle, and not checked against the ONNX Runtime version `rightkit-onnx` pins |
| MeMo's memory model is a generative model of 1.5 to 14 billion parameters that answers sub-questions from its weights | https://github.com/arunv3rma/MeMo ; arXiv:2605.15156 | Repository page excerpt; see also Pulse research note 42 |
| MeMo's merged memory models scored below retrained ones (15.81 against 26.85 with one reader, 34.47 against 53.58 with another, on one benchmark) | The Prana ecosystem pack's reading of the paper's tables | Not re-read for R11 |

**Details from the reviews that the pack's own evidence does not support, so they are not copied forward unchecked.**

| Said | What the evidence shows |
|---|---|
| GLiDE-0.8B is built on Qwen3.5 | Section 6 ties Qwen3.5-4B to pplx-decider Flash. GLiDE-0.8B's row says "not read" |
| GLiDE-0.4B has a 255-way readout | Section 6 says an encoder with a 0.26M-parameter readout |
| EG2's Q4 build is about 191 MB | No pack gives that figure. The measured figure is a peak working set of 580.2 MiB on a CPU (section 14) |
| Blueprint is also called GraphRight | That name appears only in pack R8.2. Membrane's subsystem is Blueprint; there is no second graph |
| A frozen trunk with heads "will not be enough" | Not shown. ARBITER's gain over plain EG2 (section 6) compares a fine-tune with an untrained embedder, not with a trained head on frozen features. DS-1 arms A1 and A2 measure it |
| O-07 is an open question about Adapt | O-07 was the background-review question, and Adrian resolved it on 29 October as C-M3: on demand only (Pulse `membrane/docs/architecture/context/00-reuse-map-and-locked-rules.md` section 3) |

On the first three rows: Gemini's second review says the details came from primary pages it read (Google's EmbeddingGemma 2 post for a phone memory figure, GLiDE's own documentation, and arXiv:2611.26509). This pack has not read those pages, so the rows say only that section 6 does not carry them. DS-1 part A records each arm's architecture and footprint from its publisher (items 3 and 4), which settles it. The desktop budget stays anchored on the measured 580.2 MiB.

**Reported by the ecosystem review from the live repositories, to confirm at G0.** The first context pull (G-01) fails; Membrane's footprint issue (#635) is open; `membrane/AGENTS.md` still describes a Pulse-only resident lifetime and forbids migrations; CodeRight's contract carries a 3 December one-shot amendment and not blanket resident hosting; several Prana packages are written and not yet proven. This pack did not read those files again and repeats the report only so that G0 checks it.

## 18. What R11's review round checked in the repositories (6 December 2026)

After two reviews of R11, Pulse and RightKit were cloned at their heads and read for paths and a few definitions, so that the addenda to the dispatch board name files that exist. Nothing was built or run, and no other repository was opened.

| Checked | Found | Where |
|---|---|---|
| Pulse's head | Still `0dee9034` (4 December), the commit this pack was read at | `bogusyogi/pulse` |
| RightKit's head | `d2e5eaee` (5 December), ahead of `309b6173` | `bogusyogi/rightkit` |
| Crates Pulse pins behind RightKit's head | `rightkit-assist` 0.1.1 (head 0.1.2); `rightkit-agent-task-journal` 0.1.1 (0.1.3); `rightkit-agent-engine-attention` 0.2.2 (0.2.4); `rightkit-scheduler` 0.3.1 (0.3.2); `rightkit-sync` 0.4.4 (0.4.5); `rightkit-mesh` 0.2.3 (0.2.5) | Pulse `engine/Cargo.toml`; each crate's `Cargo.toml` |
| What an approval names | `OwnerApproval` has a source, a revision, a time and a host reference to the proof. A rule is active when the approval's revision equals the rule's. No content digest | RightKit `crates/rightkit-assist/src/instruction.rs` |
| What happens to a synced rule | Taken when its revision is higher than the local one; its approval is set to none | Pulse `engine/src/sync/families.rs` |
| Signal sources | `Mail`, `Calendar`, `Schedule`, `Ask` | RightKit `crates/rightkit-assist/src/signal.rs` |
| Replicated collections | Twelve, including `approval` and `instruction`; `responsibility` is not one | RightKit `crates/rightkit-agent-task-journal/src/schema.rs` |
| An app contract type | `AppContract` and `AppTool`, contract version 2, with a JSON schema; it validates declarations, not behaviour | RightKit `crates/rightkit-agent-tools/src/app_contract.rs` |
| The dispatch board | 61 work orders with write sets; rules for every package; wave 0 records for INT-0, LMD-0, SPK-0, SRV-0 dated 4 December | Pulse `docs/prana/` |
| Who writes `engine/src/sync` | CIR-3, in window CW3-A | Board section 6 |
| Files in no write set that R11's items need | `rightkit-assist/src/signal.rs`, `checks.rs`; `rightkit-agent-tools/src/app_contract.rs`; any Blueprint path beyond `graph_health.rs` and `freshness.rs` | Board section 6 |
| Files the board marks new that exist at RightKit's head | The task contract's `claim.rs`, `responsibility.rs`, `human_request.rs`, `artifact.rs`, `thread.rs`; the journal's `records.rs`, `record_store.rs`; `rightkit-approvals/src/mandate.rs`; `rightkit-agent-local-models/src/decision.rs` | RightKit `crates/` |
| Whether this pack is committed | No, with one exception. Neither repository has a `decision-service` file, `intent-and-work/` or Membrane's `architecture/context/`. Pulse has `membrane/docs/decisions/2026-12-04-membrane-resident-hosting.md`, identical to this pack's copy except its status line, which still reads "draft, for Adrian's signature" | Both |
| A document that is not this pack | Pulse `docs/architecture/unified-agent-architecture.md` (R5.2, 4 December), with an evidence file and a Prana handoff, and the same three in RightKit `docs/`: the Unified Agent Architecture, on agents (Legion), skills (Membrane), tools, packages and CodeRight's presets. Five rulings are listed as still needed in its section 18. This pack neither replaces nor amends it | Both |
| Pulse's rules that bear on how work is issued | The primary agent alone owns the Git index; no CI, builds and journeys run locally on each native host; a test sits at the lowest layer that can reproduce the bug (OD-44, 23 December 2026, which replaced the end-to-end-only rule) | Pulse `AGENTS.md`; board section 1 |

What follows from these is in Pulse `docs/architecture/r11-work-order-addenda.md`. One consequence for this file's own section 16 and the RightKit handoff's RK-D21: a "unit fixture" sits at the lowest layer that reproduces the bug (OD-44); the laundering cases are journeys B-J11 and R-J23.

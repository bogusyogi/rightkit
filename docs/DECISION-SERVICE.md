# Shared intelligence service (the decision service): R11

5 December 2026. **Ratified by Adrian on 4 December 2026** (section 16). R8 changes no ruling: it moves this file's change history to `docs/DECISION-SERVICE-HISTORY.md` and ties Prana's question families to the call that already exists in RightKit's noticing loop (section 3 of the binding). It carries Adrian's answers and the points taken from GPT's and Gemini's reviews of R1 to R4. It is not permission to build, compile, download, publish, install, push or spend, and nothing in it has been built or run.

**R11 (6 December 2026), proposed.** A consolidation of three parallel packs and three reviews of them (pack `CHANGELOG.md`; Pulse `docs/architecture/research/04-R11-RECONCILIATION.md`). It changes no ruling. In this file it adds: work classes on the existing priorities and a verified-install rule (section 5); two more decider arms and the isolation of the embedding path (section 6); a tighter default on private data in weights (section 10); rules S23 to S25; journeys D-J16 to D-J19. It was reviewed by GPT and Gemini on 6 December and their corrections are applied (pack `CHANGELOG.md`). Each is marked R11 and awaits Adrian's approval with the rest of the R11 set (pack `README.md`). Everything not marked R11 is the R8 text, unchanged.

**This file lives only in RightKit** (`docs/DECISION-SERVICE.md`), with its evidence file and `docs/INTELLIGENCE-CONTEXT-BINDING.md`. Every other repository commits only its handoff, which names this file's RightKit commit and SHA-256 from the pack `README.md`. A change is a new revision here and an updated pin in each handoff; no copy exists to drift. It replaces R1 to R4 and the single-file draft `SUPPLEMENT_DECISION_SERVICE.md`, all of the same day.

Since R3 the service also embeds, extracts and suggests; from R5 its architectural name is the **shared intelligence service**. Crate, method and file names stay, so nothing migrates for a name.

How it binds to Membrane's context architecture (question families, contract additions, lifecycle, privacy, datasets, joint journeys) is in `docs/INTELLIGENCE-CONTEXT-BINDING.md`. Where that file and this one disagree on the seam, the binding wins.

Each owner's work is in its own handoff: RightKit, Pulse, HeardRight, Legion, CodeRight, MailRight. The first piece of work is DS-1, in Pulse. Every repository claim has a file in the evidence file.

Where this file and Prana's `BINDING_DELTA.md` or `DISPATCH_BOARD.md` disagree, those two win until the Prana lead applies the ratified amendments in the Pulse handoff.

## Read at

| Repository | Commit | Date |
|---|---|---|
| `bogusyogi/rightkit` | `f86e3203` | 4 Dec 2026 |
| `bogusyogi/pulse` (Prana and Membrane) | `dbdc9a3b` | 4 Dec 2026 |
| `bogusyogi/heardright` | `68d185f9` | 2 Dec 2026 |
| `Orthic-Labs/legion` | `287a41f2` | 4 Dec 2026 |
| `bogusyogi/coderight` | `d946ff26` | 4 Dec 2026 |
| `bogusyogi/mailright` | `8278dbcd` | 19 Nov 2026 |

Shallow clones of each default branch. No other Right app was read.

R7 re-read, for the embedder and the rulings, and R8 for the work side (evidence section 15): `bogusyogi/pulse` `0dee9034`, `bogusyogi/rightkit` `309b6173`, `bogusyogi/coderight` `c4436c12`, `bogusyogi/heardright` `68d185f9` and `bogusyogi/mailright` `8278dbcd` (evidence section 14).

## Adrian's answers in this review

Typed on 4 December in this review's claude.ai chat, partly by voice ("HerdWrite" is HeardRight, "CodeWrite" is CodeRight, "WriteKit" is RightKit, "scaled down" is ScaleDown). They are not in a Pulse-linked chat, so `pulse chat said` cannot show them; each agent should confirm them with Adrian. A document carries no approval.

| Question | His answer | Where R4 uses it |
|---|---|---|
| Build or buy | "So we do it in house?" then "We do have plans to use decision model starting with scaled down AI because I have free credits. But eventually bring it in-house." | Sections 9, 11 |
| The goal | "once it's running on the device, it works across all my products, right? That's the end goal" | Sections 1, 5, 15 |
| How to pick the model | "the most trainable, the most resource effective, the fastest and the best newest architecture" | Sections 7, 10 |
| Revenue-capped licences | "10 million commercial terms for many models etc is not an issue. I'm pre revenue. We'll figure that out if we reach that amount." | Section 7 |
| May the hosted backend see Prana's requests | "if that's the best shape then why not?" | Section 9 |
| Guided input in the first surface pass | "I suppose first pass, can we use scaledown to do it at the moment" | Sections 9, 13 |
| May a hosted model's answers label training rows | "yes, who forbids it? If it was put in the plan by an agent, un forbid it" | Section 10 |
| The parts | "Pulse will be the always on agent. HerdWrite owns the voice layer, and the context system membrane sits inside Pulse." | Section 1 |
| Who does RightKit work | "even though it goes to WriteKit, the Pulse will own its bit, you know, and publish WriteKit. There's no WriteKit agent for it to go to." | Section 2 |
| Residents and one-shots | "Any of my tools can be one-shotted anytime with CLI". "What I said about it not being a process shouldn't be always on without the user seeing it." "the decision service or the classifier service can be on as long as Pulse is on or Code Write is on, or whichever model needs it. But the minute those any of the app that hosts it are all completely gone, then it can be one-shotted." | Section 5 |

He then ratified ownership and host order as written (OD1, section 16): sections 1 and 2, and the rank in section 5.

**Names.** Prana is the product and the agent. The desktop app that hosts these services is still called Pulse in the repository, its binaries, its CLI and Membrane's signed rules, and this file keeps that word for the running app and its service. "DS-1" is the decision-service spike, renamed from "Spike 1" so it is not confused with Prana's SPK-1 (speech).

## 1. The shape: one capability, four layers

```mermaid
flowchart TB
  subgraph Consumers
    PR["Prana\nAsk, picker, triage"]
    HR["HeardRight\ncommands, dictation"]
    LG["Legion\nlg-decide"]
    CR["CodeRight\nmechanism resolver"]
    ML["MailRight\nsemantic search"]
    MB["Membrane\nembeddings, memory families, scoped options"]
  end
  SV["Intelligence service (RightKit)\nembed, decide, suggest\nladder, backends, calibration, shadow"]
  HO["Resident: one open app per machine\nPulse 0, HeardRight 1, others 2+"]
  OS["One-shot: any CLI, any time"]
  PR & HR & LG & CR & ML & MB --> SV
  SV --- HO
  SV --- OS
```

| Layer | Its job | Owner | Repository |
|---|---|---|---|
| Intelligence: understanding and decisions | The contract, embeddings, the ladder, model backends, calibration, the training and evaluation harness, the broker, the client | RightKit | RightKit |
| Agency: orchestration and proactive action | The always-on agent. First-ranked host of the resident. Ask, the picker, triage, the journal that holds shadow rows | Prana | Pulse |
| Voice: listening and speaking | The command catalog, the dictation-or-command workflow, the per-word tagger's data and acceptance | HeardRight | HeardRight (logic in RightKit's dictation crates) |
| Memory: knowledge and context | Context, memory, retrieval and their ranking. Options read under scope. Its own process, started by Pulse or CodeRight | Membrane | Pulse (`membrane/`) |

Legion, CodeRight, MailRight and the rest are consumers. Each owns its own questions and its own acceptance bar, and none owns a model.

Context ranking stays Membrane's. CodeRight's rules forbid a second production context, memory or ranking authority, so the decision service never ranks context. It may supply the embeddings Membrane ranks with, and answer Membrane's typed memory questions (write gate, supersession, task matching, completion claims and the rest in the binding's section 3), whose effect on state Membrane alone decides.

In one line each: RightKit answers *how do I understand this*; Membrane answers *what do I know, what is true and what is owed*; Prana answers *what next, when and by whom*; each app performs its own operation. No app needs Pulse or Membrane to use a classifier or an embedding.

Any Right app adopts the service in five steps: (1) inventory its call sites and existing models; (2) write manifests for its commands; (3) call the service through the RightKit client; (4) declare its question families, domain and acceptance bar, and run in shadow; (5) pass one journey on an installed build. No app ships weights or a decision model of its own, and no app adopts it without a call site that benefits.

## 2. Owning, hosting and consuming are three different things

| Word | Meaning | Who |
|---|---|---|
| Owns | Where the code and the contract live | RightKit |
| Hosts | Which process holds a model in memory | One open app per machine as a resident, or the calling process for a one-shot (section 5) |
| Consumes | Who asks | Every product |

Neither HeardRight nor Pulse owns the service. Voice was the first use, but Ask, mail, Legion and CodeRight are not voice, and Prana's C36 already says the ladder serves the whole product. Putting the engine inside either app would make every other app depend on it.

**Who writes the RightKit code.** There is no RightKit agent. The repository whose need it is writes the change in RightKit and publishes it: the Prana lead for the decision crates, HeardRight's agent for the speech crates, on which it has first call, MailRight's agent for the mail store. The RightKit handoff names the doer of each ask.

## 3. What the service does

| Job | Input | Output | First callers |
|---|---|---|---|
| Embed | Texts, marked query or document | Vectors and the `pipeline_id` that made them | Membrane, MailRight, the service's own ranking |
| Decide | A state and typed questions: yes or no, pick one, pick several, ordered score, find a span | An answer, a probability and an abstain flag per question | Legion's `lg-decide`, Prana's picker and triage, HeardRight's "was a command meant", CodeRight's mechanism resolver, Membrane's memory families (shadow) |
| Extract | Text with evidence references | Typed values with spans into the evidence | Membrane's due date, period and amount; ScaleDown Extract for opened families only |
| Guide | Text typed or spoken so far, and the slots already chosen | Capabilities that match and the details still missing, as pills | Ask on every Pulse surface |
| Tag | A finished utterance | A label per word, plus intent | HeardRight's U |

It does not write text, approve anything, carry authority, rank context, watch the screen, run a second agent loop or download weights. A classifier score is not provenance (`rightkit-agent-task-contract/src/intent.rs`).

## 4. The ladder and guided input

The ladder is Prana's R5 `09` section 4, unchanged. R3 only says what sits on each rung.

| Rung | Backend | Settles |
|---|---|---|
| 0 | Code: catalog, clause grammar, destinations registry, recents | Exact matches. Always wins intent resolution |
| 1 | Tagger (U) | Per-word labels; intent on partials |
| 2 | Decider, after the embedder has cut the list | Which capability, which details are present, act or hand up |
| 3 | Step model (S) | The next element |
| 4 | Local planner | A short typed plan |
| 5 | Cloud agent | Everything handed up |

A hosted backend is an alternative for rung 2 only. Winning intent resolution never skips the gate: an exact match still goes through authorisation, scope and approval like any other request.

**Where hand-up goes is the family's choice.** The calibration record of each family names `hand_up_to`: `next_rung` (Ask, commands) or `caller_default` (Membrane's memory families, mail, finance). Below `hand_up`, a `caller_default` family returns `abstained` and the caller applies its safe default (keep both facts as a conflict, create a proposal, ask Adrian). Nothing calls a cloud model in the background. What the family could not settle becomes visible work in Prana's thread or journal, and Prana's agent takes it up on its model route: Adrian's choice of plan sign-in, API key or a local model, on every computer (Prana RL5). That agent sees memory and mail by design. Only third-party small-model APIs are barred from that content (section 9).

**Options never call inference.** An `option_source` that reads Membrane goes through a deterministic, bounded provider (scope check, alias lookup, deadline, result cap). Callers resolve and authorise candidate entities and tasks before asking inference. The runtime has no dependency on Membrane.

CodeRight's PL-010 has the same order in its own words: explicit binding, exact capability match, structured signals, a bounded classifier last, and `Denied` never escalates to a model. Its bounded classifier is a rung-2 caller.

Guided input, per keystroke:

1. Rung 0 matches names, aliases and recents at once.
2. On a pause, the embedder ranks capability descriptions by meaning. Their vectors are computed when the catalog changes.
3. The decider answers typed questions over the top few: which one, which details are already in the text, or none. Slots the user has already chosen arrive as `pinned_slots` and are not re-asked.
4. The surface draws the match and a pill for each missing detail. Options come from the capability's own manifest.
5. Enter sends an ordinary request through the ladder and the gate. Nothing runs before Enter.

## 5. Hosting: a resident while an app is open, a one-shot at any time

Adrian's rule, in his words above: nothing stays running that the user cannot see, and any tool can be called once from its CLI at any time.

| Mode | When | What happens |
|---|---|---|
| Resident | While at least one host app is open and visible | That app holds the models in memory and serves every other app on the machine. It stops when the app quits |
| One-shot | Always, including with every app closed | The RightKit client loads the model in its own process, answers, exits, and leaves no process and no lease. If a resident answers, the client asks it and loads nothing |

| Rule | Detail |
|---|---|
| No hidden resident | No login item, no launchd or systemd unit, nothing that outlives its host app |
| Every host app can host | A host app that needs the service and finds no resident starts one. Membrane's own resident runs only under Pulse or CodeRight, both host apps, so once Membrane embeds through the service a resident is always there when Membrane is |
| Rank | `rightkit-daemon`'s rule: the lower number wins, and only a strictly lower number takes over. Pulse 0, HeardRight 1, CodeRight 2, MailRight 3, other Right apps 4 and above. An app with a lower number that opens later takes over at a request boundary; requests in flight get the retryable `host_handoff` and the client retries |
| One copy per machine | `rightkit-models`' lease lets one process hold a model family. The OS releases it when the holder exits or crashes, so a killed one-shot leaves nothing stale |
| Every load takes the lease | The resident, every one-shot, and every in-process fallback, embedding included. `rightkit-embed` and `rightkit-mail-store` take no lease today; RightKit ask RK-D12 adds it. One recorded exception until they migrate (section 11): Membrane's and MailRight's own embedders, which would otherwise block each other |
| Sharing | The resident serves other apps over `rightkit-daemon`'s convention: discovery, a current-user-only socket or pipe, a per-app method allowlist |
| The last host quits | The resident stops. The next call is a one-shot until an app opens again |
| Nobody needs Pulse | Any open host app serves; with none open, the call is a one-shot |
| Voice comes first | Turn decisions run on the shared model in its owner process, ahead of indexing (6a, rule 6) |
| Callers share inference only | Never each other's data, grants or indexes. Person and sensitive-domain checks stay in each caller's own gate |
| The phone is separate | iOS apps cannot share a process (OD4) |
| The always-on computer | The box (or a rented Linux host) runs `pulse-engine` as a service by Adrian's decision 12, and it is visible to Adrian as a paired device of role `server`; it is the one host that runs with no app open. Prana's agent there thinks through its model route (RL5), as on every computer, so **it needs no local decision model** (OD9 withdrawn, 4 Dec): rung 0 runs there, and anything else hands up as visible agent work. Arms are chosen on the Mac, the Dell and the phone. The embedder runs there only if the server spike shows the Q4 build fits on demand. One resident per machine still holds where one runs; which computer runs a piece of work is Prana's placement (C48) and claims (C15), not this service's concern |
| HeardRight without Membrane | HeardRight hosts and answers commands with Membrane not running |
| No model available | Rung 0 and every deterministic path keep working; families with `caller_default` return `abstained` |

**One-shot timing and races.**

| Case | Behaviour |
|---|---|
| Finding the resident | The client reads discovery and connects within a short budget the spike measures. No answer means one-shot |
| A one-shot holds the lease and an app opens | The new resident waits for the lease, then loads. A one-shot holds it for one answer only |
| A resident is starting: lease held, no service record yet | The client waits on the lease up to the request's deadline, then re-reads discovery and asks the resident |
| Two one-shots at once | The second waits on the lease up to its deadline, then returns the retryable `busy` |
| A one-shot or resident crashes | The OS releases the lease. A service record whose endpoint does not answer is stale, per `rightkit-daemon` |
| Deadline passes | The request returns `deadline_exceeded`; nothing is half-applied, because the service never acts |

**Scheduling inside a resident.** Three priority classes: `voice`, then `interactive` (typed input and Ask), then `background` (batch embedding, re-indexing, shadow scoring). Background work runs in small batches and yields between them; voice and interactive requests go ahead of the next batch. MailRight's indexing job already works this way: batches of 16, a pause between batches, and a check for new mail every 60 seconds.

**Work classes (R11, proposed).** Priority orders requests; a class bounds what a request may cost. The classes sit on the scheduler that exists. They are not services, and they are not new rungs of the ladder in section 4.

| Class | Trigger | What may run |
|---|---|---|
| Reflex | An exact command, a timer, a validated event | Code and cached lookups. No model |
| Tactical | A typed question code could not settle | The embedder and an admitted local head or decider; abstain if none is loaded or admitted |
| Strategic | Work Adrian accepted, or a proposal that needs reasoning | Prana's agent on its model route (RL5), with a token and time budget and a durable checkpoint |
| Maintenance | A dirty index, an invoked review, housekeeping | Deterministic jobs at background priority; semantic review only when invoked (C-M3) |

Every request carries a deadline and a cost ceiling. Exact wins; a denial never escalates; when a budget, a permission or the evidence runs out, the work stops at a checkpoint or waits. Jobs for the same revision are merged. Nothing runs a model merely to stay awake.

**Installed means verified (R11, proposed).** Before a local model counts as installed on a machine, the host records a hardware profile (memory, accelerator, backend and version, model digest and quantisation) and the model answers one real verification request inside that machine's memory and latency budget. A model that cannot is reported as unavailable and nothing routes to it (rule S24, journey D-J16). The profile is measured on the machines Adrian has; no tier is claimed for a machine that was not measured.

**Embeddings.** The embedder is EmbeddingGemma 2 (AD-6, Adrian 1 Nov), one build for the whole circle: the Q4 bundle, so every vector carries the same `pipeline_id` on the Mac, the Dell and the always-on computer. One loaded embedder per machine while a resident runs is the target. The resident serves `embed`, `embed_query` and `embed_batch`. With no resident, the caller embeds in its own process through `rightkit-embed`; that is the one-shot form (OD10). Every vector carries the `pipeline_id` that made it, so an index refuses vectors from a different model build.

**Embed once.** Each record is embedded once, by the computer that writes it, and its vector syncs with it; no other computer embeds it again. Only queries are embedded wherever a search runs, and they are never stored. A new `pipeline_id` is the only bulk re-embed, done once by one computer under a claim (binding section 7).

**Warm or unloaded (R11, proposed).** The footprint advice is to load EG2 on demand and unload it after a few idle minutes. A decider admitted on the same trunk (section 6) is wanted far more often, which pulls the other way. Neither is a rule until it is measured: DS-1 measures the memory of one loaded length at the lengths decisions need, a cold load against keeping the trunk warm while a host app is open, and the effect on voice. The resident then keeps or unloads by that measurement (journey D-J18). Until then the advice stands.

MailRight embeds in its own process today. Membrane embeds EG2 under gate G-09 of its governing plan. Each moves to the shared resident only after the migration gate in section 11 (OD3: "yes, after measurement"). Until then their own paths stay, recorded as a migration exception, not the design.

One caution from `rightkit-daemon`'s own README: its only built-in check is "same user", and a same-user impostor passes it. The resident uses the crate's host and peer executable checks (`Client::connect_expecting`, `verify_peer_executable`) for any method that returns more than a public catalog answer, and for every `embed` call, because embedded text is private.

## 6. One model or several, and who trains what

**Embeddings.** One model, unchanged, for every product. Mail, memory and code each keep their own index; the model is the same. Nothing is trained per product.

**Decisions.** One shared model too. A product adapts it at three levels, and only the third is training.

| Level | What a product supplies | Training? | Example |
|---|---|---|---|
| Questions | Its own typed questions and options, sent with each request | No | Legion asks "does this diff repeat a recorded mistake?"; HeardRight asks "was a command meant?" |
| Thresholds | Its own held-out examples, to set when to suggest, act and hand up | No. Measurement | Mail triage acts at a different confidence from a file deletion |
| Training | Its verified rows, pooled with every other product's | Yes, once, shared | One fine-tune or adapter, versioned as a model revision |

Two exceptions are task-shaped, not product-shaped: U, the per-word tagger, and S, the step model. Their outputs are fixed labels a general decider cannot give, so each has its own data. S is its own small model. U is no longer one: since 28 December its work is split between the two shared models of 6a.

**Can EmbeddingGemma 2 do both?** Four ways, measured in DS-1.

| Option | What it is | Cost | Risk |
|---|---|---|---|
| A1 | The frozen embedder plus small heads over one pooled vector | One model in memory | Suits coarse routing only |
| A2 | The frozen embedder plus a candidate-aware head that scores each request and candidate pair, using token states where the export exposes them | One model in memory | The export may expose only pooled vectors |
| A3 | The frozen embedder plus adapters applied per request | One base in memory, if a runtime supports it | Unproven in any runtime RightKit ships; qualified separately. R11: ONNX Runtime documents a per-run adapter switch; DS-1 part A checks it on the Q4 export |
| A4 | (R11, proposed) A split trunk: the frozen lower layers shared, a tuned copy of the top few layers used only for decisions | One base in memory, plus a copy of the top few layers | Unproven; needs an export with two outputs |
| C | A separate decision model, which may itself be built on EmbeddingGemma 2 | A second set of weights | None to the indexes |

The embedder's own weights are never retrained in place. Every vector index in every repository was built on the stock model and would stop matching.

**What "in place" protects (R11, proposed; rule S23).** What must never change is the admitted embedding computation. A head, an adapter or a tuned branch may change as often as its family's bar allows, provided no call that produces a stored or a query vector ever passes through it. With every head, adapter and branch loaded, the canonical path returns the same vectors as the stock build (journey D-J17). A head or adapter upgrade never forces a re-embed; only a new `pipeline_id` does.

**Two ways to score a candidate (R11).** A2 has two variants, measured and reported apart. In the first the state is encoded once and scored against question and option vectors computed when the catalog changes. In the second each candidate is encoded together with the state, which sees more and costs more: about a second a candidate on a CPU in one public EG2-based decider (evidence section 17). The second is too slow for voice or typing on the Dell. It is not dropped for every family on that account: a supersession judgment that runs a few times a day can afford it. Each family's owner chooses from its own accuracy, calibration, abstention and latency.

Where the model side could go after DS-1 (joint heads, distillation from several teachers, a hybrid that also generates, and why merged weights are not the route) is in `docs/SHARED-MODEL-RESEARCH.md`. That note binds nothing.

**One model where it fits.** The target is one runtime, one resident copy of each admitted model, and the smallest set of models that passes every family's bar. If one decider passes Ask, commands, commits and memory, it serves all of them. If it fails one family (for example pairwise supersession), a specialist may be admitted for that family alone, measured, never per product. The prohibition is on per-product duplicates, not on measured specialisation.

### 6a. The agreed design (28 December 2026)

Adrian, typed in the Legion chat on 28 December: "we cannot and will not fucking run multiple local models unnecessarily. a Lora per area is the right call". And later that day: "if they cannot use the same model, then we are indeed looking for a sub 2b model to do slightly more heavy lifting like polish and tool calls etc to be offloaded from bigger models, so those 2 tasks can be handled by 1 with their specific LORA's but for embedding which is used by all + this kind of classifier work, i'd prefer 1 model instead of 2". The lanes (Bot, Membrane, CUA, Voice, HeardRight, Legion, RightKit) agreed the following under it. For the model that reads, it is arms A1 and A3 above. It changes none of the rulings in section 16.

| # | Rule |
|---|---|
| 1 | At most two text models per computer. One reads: EmbeddingGemma 2 Q4, frozen, for search (every adapter off) and all sorting work, turn decisions in a voice conversation included. One writes: under 2B parameters, loaded on demand, for polish and tool calls. Rules 2 to 7 describe the first |
| 2 | One owner process, in a RightKit crate taken from `rightkit-context-runtime`. The open host app starts it, Prana first (OD1, OD2). The lease (RK-D12) comes first; Membrane, `rightkit-mail-store` and `rightkit-repo-graph` move only after the section 11 gate (OD3) |
| 3 | One package per area: a LoRA and its output layer, trained and scored alone, pinned to the base, never merged with another area's. Every training run also scores the output layer alone; if that ties, the area ships it without the LoRA. The tie margin and the sealed set are fixed before training |
| 4 | Calls: `vector`, `label`, `pairs` (one batch, at most 8 candidates, one deadline, no partial scores) and `spans`. Unloaded or late means "not ready" at once; the model starts to load and the caller uses its own fallback |
| 5 | Text sent for a label is never logged or stored, and that route cannot read memory |
| 6 | Indexing embeds one text at a time with limited threads, so voice and interactive calls run beside it. Each text is still embedded whole, up to 2,048 tokens. A lower limit is a Membrane version change with a re-index, and Membrane's owner decides it |
| 7 | Not on the text model: speech to text, wake word, silence and end of turn (audio), speech out, and vision. One shared copy of each |
| 8 | Loaded on demand, never kept loaded. The first call loads the model, it answers, and it unloads after the idle time or when its last host closes. On 28 December every lane said its work does not need it to stay loaded; the stop nudge is no reason to hold it. A live voice conversation, if voice ever uses it, holds it for that conversation only |

**Open: the stop nudge.** Adrian, 28 December: "if we are keeping it resident only for Legion, then we might as well go with a smaller model if it has that win". The nudge uses this model only if Membrane's lookup on every prompt ships, which would have it loaded anyway, and it is within .01 AUC of the small model. Otherwise the nudge gets its own small model.

**Open: the base.** Bot trains EmbeddingGemma 2 and Harrier 270M on the same data and folds. EmbeddingGemma 2 stays if it is within .01 AUC on the stop nudge and 2 points on message reading. If Harrier clearly wins both, it must also pass Membrane's memory-search test; it then replaces EmbeddingGemma 2 with one re-index. Never both.

**Measured by the Legion chat, not repeated by RightKit.** On the Q4 file with ONNX Runtime 1.30.0 (Mac) and 1.24.4 (Windows), CPU provider, untrained adapters: with adapters off, the output is bit-identical to the stock file, also with three callers at once. 250 tokens take about 135 ms on the Mac and 500 to 620 ms on the Dell. Peak memory on the Mac is 235 MB at 250 tokens and 991 MB at 2,048. Not tested: trained adapters on this file, Core ML and DirectML adapters, a load from a cold disk.

**Open: the writer.** Candidates are LFM3-1.7B, LFM2.5-1.2B and Qwen3.5-0.8B, with Qwen3.5-2B as the upper limit, each judged with a trained LoRA per job. The smallest one that passes both polish (HeardRight's test) and tool calls (CUA's test) wins; if none does, none is installed. Per-word labels on the first model are scored on the same dictations. RightKit builds nothing for it until a base wins: today it links ONNX Runtime only, and reaches a writer only as an HTTP client of a separately installed `llama-server`. It needs a runtime that switches LoRAs per request, under the same owner, lease and "not ready" rule.

**Order.** ONNX on the CPU first; Core ML and DirectML adapters are a later step. The "adapters off is bit-identical" test becomes a permanent check (S23, journey D-J17). RightKit starts the owner crate after Membrane's current changes are merged.

## 7. Model policy

Binding text names roles, not models (Prana's C33). The names here are candidates. Figures and sources are in the evidence file.

| Role | Round one | Baseline already owned |
|---|---|---|
| Embedder | EmbeddingGemma 2 text build, frozen | The 256-dimension hash embedder |
| Decider | Arms A1, A2, and (R11) A3 and A4 where DS-1 part A finds a runtime route; ARBITER-272M, GLiDE-0.4B, GLiDE-0.8B, Liquid d1-2B, Laya's newer engine, Laya classic | Catalog and grammar; ScaleDown hosted |
| Span extraction | d1-2B, GLiNER2.5-Decide | ScaleDown's Extract, hosted |
| Tagger U | Not a model of its own since 28 December: see 6a | R0 and R1 in code; cloud polish |
| Step model S | Later | The cloud agent |

Each arm runs on two tracks: untuned, and trained on the same training rows where it has a documented training route. An arm with no route is recorded as untrainable, not dropped. That compares what each architecture can become on Adrian's data, not only how it arrives.

- Every published score is a maker's or a third party's. None is on Adrian's data, and HeardRight's own tests found untuned decision models unsafe for authorising actions.
- RightKit has no local inference backend today. Proving a runtime for each arm is the first step.
- Later: pplx-decider Flash 4B, GLiDE 2B, Karpo Decision, d1-Omni-2B for audio (OD7), and A3 once a runtime supports it.
- Admission is Prana's R5 `09` section 6 with LMD-3's bar: no false action on the sealed negatives; precision, recall and abstention; exact tool and argument match; warm and cold p50 and p95; peak and steady memory.
- Zero false actions is not enough on its own: an arm that abstains on everything would pass it. Before the sealed run, each family's owner sets a minimum share of requests answered and a minimum recall at the act threshold, and an admitted arm must also beat the code path's recall. Those numbers are recorded with the calibration record.
- Revenue-capped licences are accepted for now, in Adrian's words above.

## 8. Contracts

Shared interfaces, so they freeze at Prana's checkpoint 1 or arrive later as a contract revision.

**Capability manifest.** One per tool or command. Data, not code. It joins the tool spec.

| Field | Meaning |
|---|---|
| `id`, `title`, `aliases` | Name and the words that find it |
| `description`, `examples` | Author-written. Untrusted text that grants nothing |
| `slots[]` | `name`, `type` (text, number, date, choice, entity), `required`, `option_source` |
| `option_source` | A fixed list, the destinations registry, or a Membrane alias read under scope |
| `effect_class`, `surfaces` | From the existing tool spec |
| `domain` | General, health or finance |

**Common to every request:** `caller`, `priority` (`voice`, `interactive`, `background`), `deadline`, and `family {id, version, input_schema_version}`. The **family registry** (data in RightKit, reviewed like manifests) gives each family its `content_class` (`general`, `health`, `finance`, `memory`, `mail`, `code`, `voice`), its allowed backends, its `hand_up_to` and its owner. A caller's own `domain` claim is checked against the registry and the stricter wins. Membrane's additions (typed assertions, pre-resolved candidates, temporal fields, evidence references and spans) are in the binding's section 4.

**Embed.** `EmbedRequest{texts[], kind: query|document, ...common}` to `EmbedResult{vectors, pipeline_id, dims, latency_ms}`. A caller whose index records a different `pipeline_id` refuses the vectors and re-indexes.

**Decision.** Prana's R6.1 `10` section 4 stands: `DecisionRequest{kind, principal, agent, task, session, utterance, revision, input_ref, candidates, allowed_target_ids, deadline, policy_epoch}` to `DecisionResult{selected_ids, slot_spans, typed_arguments, confidence, abstained, reason_code, model_revision, input_digest, catalog_digest, latency_ms}`. Additions: the common fields, and a `kind` for typed questions, carrying `questions[{id, type, instructions, criteria}]` with types yes-no, choice, multi, score and span, and returning `answers[{question_id, value, span, probabilities, confidence, abstained, reason_code}]`, one per question. The top-level `confidence` and `abstained` then describe candidate selection only, and a caller acts on each answer by its own confidence. ScaleDown's Decisions endpoint, the d1 models, ARBITER and Legion's `lg-decide` already share that shape.

**Suggest.** `SuggestRequest{surface, principal, agent, session, text, cursor, revision, app_class, catalog_digest, pinned_slots[{slot, value}], ...common}` to `SuggestResult{revision, suggestions[{capability_id, filled_slots[{slot, span, value}], open_slots[{slot, options}], confidence, rung}], abstained, model_revision, catalog_digest, latency_ms}`. A surface drops an answer whose revision is stale.

**Backend descriptor.** `id`, `model_revision`, question types, largest state, most options, where it runs. Every result records the backend that produced it. Callers never name a model.

**Calibration record.** Per backend, model build and question family (with its version), `hand_up_to`, and three thresholds: `suggest` (lowest: a pill is shown, nothing runs), `act` (the acts-alone class may proceed), `hand_up` (below it, the next rung decides). Each with the calibration split it came from. No record for a family means shadow only for it.

**Shadow row.** Request digest, catalog digest, each backend's answer, what the code path did, the verified outcome, Adrian's adjudication.

## 9. The hosted start

ScaleDown is the rung-2 backend until a local arm is admitted, then an option.

| Rule | Detail |
|---|---|
| What it sees | Only the question families Adrian has opened: Ask's general capabilities, from 4 December. Legion keeps its own rule: the commit classifier only, opt-in |
| What it never sees | Health, finance, vault or memory content, mail, code, or voice text, except exception E1 below. `hosted.rs` refuses in code any request whose family is not opened in the registry or whose registry `content_class` is not `general`, whatever the caller declared |
| The payload check | A label is not enough: a general request can still hold a password or a private detail. Before any network call `hosted.rs` (1) builds the outbound body from allowed fields only: the typed text, the candidates' manifest titles and descriptions, and options from fixed lists, never a Membrane alias or another option source; (2) caps its size; (3) runs RightKit's secret scan (`find_secrets`, which finds keys, tokens, private keys and credential assignments) and refuses on any hit. A refusal falls back to rung 0 and is logged by count, never content. The scan does not catch financial details or private correspondence; DS-1 part A asks whether Membrane's secret check or another detector covers more, and the opened family stays limited to Ask until one does |
| Exception E1 | Legion's commit classifier, exactly as its contract C07-R14 says: opt-in, shadow first, started by a person or a run tool and never by a hook, sending the commit's diff cut at a stated size and the matching corpus rows. It runs through Legion's own backend. If it moves onto this service, it keeps the same limits and gains the payload check |
| Feeding pills | Live, because suggesting is not acting. Where an answer would trigger an action, it starts in shadow |
| The pills gate | Pills from ScaleDown ship only if DS-1's round trip and spend pass a bar Adrian sets. Proposed: p95 round trip at or under 300 ms from Adrian's machines, and a spend per typed session he accepts |
| Client behaviour | Debounce on the pause; one request in flight per surface, the older cancelled; a per-session request cap; on cap, timeout or offline, rung 0 alone, without an error |
| The key | Read from `rightkit-credentials` at the moment of the call |
| Training labels | Its answers may label training rows it is allowed to see: synthetic rows and opened-family rows (Adrian, above). Never calibration or sealed rows. Permission to use teacher labels is not permission to upload private data: memory, mail, health, finance, code and voice rows are labelled locally, by outcomes, or by Adrian |

## 10. Data and evaluation

Every evaluation set is split four ways, by date, before any arm sees it.

| Split | Use | Labels | Synthetic rows |
|---|---|---|---|
| Training | Fit heads, adapters, fine-tunes | Verified outcomes, Adrian's adjudication, teacher answers | Allowed, flagged |
| Development | Choose architectures and settings | Verified outcomes, Adrian's adjudication | No |
| Calibration | Fit the three thresholds | Same | No |
| Sealed | Admission, once per candidate build | Same | No |

- Related rows stay in one split: the same session, the same workflow and its retries, and near-duplicates of one request.
- Proportions follow the data. A set too small for four splits is reported as development evidence only and admits nothing.
- Synthetic rows are labelled synthetic, say how they were made, and cover what real data lacks: incomplete requests, corrections, ambiguity, adversarial inputs, rare commands. They are training material, never evidence of quality, and never reported as real usage.
- Negatives that gate actions are real: HeardRight's recorded non-commands, or dictation Adrian has logged.
- HeardRight's designated recordings stay evaluation-only (Prana's C29). DS-1 uses text.
- **Provenance and forgetting.** Every row records its source IDs and revisions, owning app, content class, synthetic flag, split and labeller. A forget in any owner removes matching rows from every split, teacher export and shadow journal; a revision trained on a since-forgotten row is marked for Adrian to keep or retire (binding section 8).
- **Sealed sets are versioned.** Each build is admitted once per sealed version; a sealed version used to choose among several candidates is replaced by a fresh one from newer data.
- **Test layers.** Synthetic worlds and deterministic oracles test system invariants, concurrency, scope and recovery; synthetic rows may train; only real rows calibrate and admit; journeys run on a separate test profile (orthic OD-54, 2026-12-31).
- **Families evaluate independently.** Train jointly where permitted; each family's owner sets its fixtures, ground truth, risk classes and bars. Membrane's families are part of the first round (DS-1).

**Private data and weights (R11, proposed; rule S25).** Binding section 8 says a revision trained on a since-forgotten row is marked, and Adrian chooses to keep it or retire it. R11 proposes a tighter default, in three parts:

1. No model whose job is to recall content (a memory-as-a-model, a generative branch) is trained on Adrian's private or revocable data. Such a model, if one is ever tried, is trained on an approved, stable, non-sensitive corpus, and a change or revocation in that corpus retires the whole artifact until it is rebuilt.
2. **Lineage.** Every head, adapter and checkpoint records its base, its parent revisions, its dataset digest and the source ids of its rows, by reference.
3. **A purge reaches the models.** When Adrian purges a record (the hard delete of Pulse `membrane/docs/architecture/context/03-data-sync-security.md` section 3a; not a replace or a release), every artifact whose lineage, its own or an ancestor's, includes a purged row is marked *affected* at once.
   - An affected artifact is not served, and the rollback switch of section 11 does not restore it.
   - The family answers from the newest admitted revision whose lineage is clean. If there is none, it answers from the code path and its safe default.
   - The replacement is trained from a clean ancestor or the stock base, never from an affected checkpoint, and is admitted through section 11 like any revision.
   - Marking is immediate. Retraining is batched, on a schedule or a threshold at maintenance class, so five purges in a row are one run.

Nobody claims a row's influence leaves a set of weights because the row was deleted; that is why the affected artifact is withdrawn and not edited. Until Adrian approves this, binding section 8 stands as written: the revision is marked and he decides (journey D-J19).

**Not in DS-1.** Reinforcement learning on outcomes for the memory families (proposed in pack R8.2) is deferred, not rejected: supervised heads, candidate-aware scoring and adapters are measured first (`docs/SHARED-MODEL-RESEARCH.md` section 4).

## 11. Promotion, migration and rollback

**Promoting a model revision.** A new revision of any shared model is promoted only if, for every question family with a calibration record, across every consuming product:

- no new false action on the sealed negatives;
- no drop in sealed accuracy beyond a limit the family's owner sets, with a default of none beyond the measurement's own noise;
- warm p95 and peak memory within each host tier's budget.

The previous admitted revision stays installed. One switch returns every consumer to it (D-J13). R11 (proposed, S25): the switch never returns to a revision a purge has marked affected; it returns to the newest clean one. A shared fine-tune is one revision for everyone, so one product's gain never ships with another's loss.

**Moving an embedder caller to the resident.** Membrane and MailRight move only when DS-1 has measured the cost per call and per batch across processes, and D-J14 passes: retrieval answers whenever the caller's own app is open, including during a host takeover.

**Changing the embedder.** `pipeline_id` names model build and hash, tokenizer, prefixes, normalisation, dimension, quantisation and runtime. A new pipeline is embedded once, on one computer under a claim, and synced; it builds a shadow index beside each live one, is compared on held-out queries, and cuts over atomically per index; until then the old pipeline serves. No caller ever falls back to the hash embedder or another pipeline for an index built otherwise.

## 12. Rules

| # | Rule |
|---|---|
| S1 | No model writes suggestion text. A suggestion is assembled from manifest words |
| S2 | The service never approves, and its scores are never provenance |
| S3 | An exact match on rung 0 always wins intent resolution, and never skips authorisation, scope or approval |
| S4 | Guided input never executes. Enter goes through the ladder and the gate |
| S5 | Offline availability: rung 0 always. Offline parity with online needs an admitted local arm; until then the surface says rung 0 is all it has |
| S6 | A hosted backend sees only opened families, never health, finance, vault, memory, mail, code or voice content except exception E1, and `hosted.rs` checks the outbound payload itself before any network call |
| S7 | Options read from memory go through Membrane's scope by person, agent and purpose |
| S8 | Health and finance capabilities sit in their own catalogs and are not suggested in the general thread unless selected |
| S9 | A model sees an app's class, never its name |
| S10 | One resident copy per machine, hosted by an open app. A one-shot is always allowed and leaves nothing running. Every load takes its family's lease |
| S11 | Manifests live in each host's reviewed registry. Nothing is imported at run time |
| S12 | New behaviour sits behind a switch that is off |
| S13 | Shadow rows hold digests and ids. Raw text stays in the owner's journal |
| S14 | The embedder's weights are never retrained in place |
| S15 | Callers name a question family, never a model |
| S16 | Voice, then interactive, then background |
| S17 | The service never ranks context. Membrane owns context ranking |
| S18 | Promotion needs every consumer's bar; rollback is one switch |
| S19 | No cycles: the option provider is deterministic and never calls inference; the runtime depends on no consumer |
| S20 | No silent embedder substitution; `pipeline_id` covers the whole pipeline |
| S21 | Every dataset row has provenance; forgetting reaches datasets, exports and shadow journals |
| S22 | Backend permission and hand-up come from the family registry, not the caller's label |
| S23 | (R11, proposed) The embedding path is isolated: no head, adapter or branch is active on a call that produces a stored or a query vector, and with everything loaded the canonical path returns the stock vectors |
| S24 | (R11, proposed) A local model is installed only after it answers a verification request inside its machine's memory and latency budget |
| S25 | (R11, proposed) No model whose job is to recall content is trained on private or revocable data. Every trained artifact records its lineage. An artifact whose lineage includes a purged row is not served and not restored by rollback; its replacement is trained from a clean ancestor. If a purge leaves a live family with no clean revision, its retrain is queued at once as maintenance work and the family says plainly that it is answering from the code path until then. Synthetic or sanitised rows are the default training source wherever they reach the required quality, so that fewer purges reach a model at all (both added 6 December after review) |

## 13. Order of work

| Step | Work | Doer | Gate before the next step |
|---|---|---|---|
| 0 | Each repository commits its files | Each agent | Adrian confirms the answers above |
| 1 | DS-1 part A: inspect only, including the other Right apps, run as one inventory with Membrane's G0 at the same commits | The Prana lead, with Membrane's owner | The record page exists |
| 2 | DS-1 part B: run the arms outside product code, including Membrane's family sets, locally | The Prana lead | The agent downloads and runs; spending is Adrian's (OD-45) |
| 3 | Contract types, manifest fields, method names, the client | The Prana lead, in RightKit and Pulse | Prana's CW1 |
| 4 | Hosted backend, suggest assembly, pills on the surfaces. Runs inside Prana's engine through the RightKit library: rung 0 is code and rung 2 is hosted, so no model loads, and neither the resident nor the client binary is needed yet | The Prana lead | Prana's CW2a; the pills gate in section 9; mockup approval |
| 5 | Local runtime, resident, client binary, embed methods, leases on every load, shadow, calibration | The Prana lead | Prana's CW3-V |
| 6 | HeardRight commands through the service; turn decisions and polish through the models of 6a | HeardRight's agent | Its 7 November order: KWS repair first |
| 7 | Legion's backend; CodeRight's bounded classifier | Each agent | D-J6; D-J15 |
| 7a | Membrane's families in shadow, then admitted one switch at a time | The Prana lead for Membrane | Binding B-J1; each family's bar |
| 8 | Membrane and MailRight embed through the resident | Each owner | Section 11; OD3 signed |

No duration is given. Every step is unmeasured.

**R11 (proposed).** Step 1 also counts the labelled rows each family really has and stops any arm whose family has too few to split four ways (DS-1 part A, item 14). Carrying a rule's approval to the computer that runs its checks (Pulse intent-and-work `05`, item A13) moves up beside the first slice, because without it nothing a rule decides runs on the always-on computer.

**One order of execution.** The table above is kept for its gates. The order work is done in is Pulse `docs/architecture/decision-service-handoff-prana.md`, last section, and on the dispatch board once the lead applies it. Where they differ, that section wins.

## 14. Acceptance

End to end, on installed builds, on a separate test profile (orthic OD-54, 2026-12-31), on the Mac mini, the Dell and, for journeys that touch the always-on computer, the box. No mocks. Synthetic rows never calibrate or admit a model (binding section 9).

| Id | Journey | Owner |
|---|---|---|
| D-J1 | Guided Ask, network off: a partial request shows a real tool and its missing detail as a pill; choosing fills it; Enter runs the same task as typing it in full; nothing runs before Enter | Pulse |
| D-J2 | Exact wins intent, not the gate: a catalog phrase resolves on rung 0 with every model unloaded, and still stops at the gate when its tool needs approval | Pulse |
| D-J3 | Negatives: the sealed non-commands produce no action and no pill above the suggest threshold; abstention is reported | Pulse, HeardRight |
| D-J4 | One copy: Pulse, HeardRight and Legion call at once; the second and third are answered from the first one's loaded copy without waiting. With Pulse closed, another open app hosts and still answers | Pulse, HeardRight |
| D-J5 | Hosted off and on: off or offline, pills come from rung 0 and no request leaves the machine; on, only Ask's general requests leave; health, finance, mail, code and voice never do; a typed request holding an API key or token is refused before sending and still gets rung-0 pills | Pulse |
| D-J6 | Legion local: with the network off, the commit classifier is answered on the machine and passes its accuracy test | Legion |
| D-J7 | Swap: the decider's catalog row changes to another candidate; no caller changes; the new backend stays in shadow until calibrated | Pulse |
| D-J8 | Scope: a memory-backed option appears only for the person with the grant; an outside caller gets none | Pulse (Membrane) |
| D-J9 | Private areas: a health or finance capability is not suggested in the general thread | Pulse |
| D-J10 | Voice: in a continuous-command session the decider confirms each addressed command, and dictation never executes | HeardRight |
| D-J11 | Takeover: HeardRight is hosting; Pulse opens and takes over; a request in flight is retried and answered once | Pulse, HeardRight |
| D-J12 | One-shot: with every app closed, one CLI call is answered, the process exits, and no process or lease is left. With a resident running, the same call is answered by the resident and loads no second copy. A one-shot killed mid-answer leaves no lease. An embedding one-shot also takes the lease | Pulse, Legion |
| D-J13 | Rollback: a promoted revision is switched back; every consumer answers from the previous revision with no caller change | Pulse |
| D-J14 | One embedder: with Membrane and MailRight moved, one embedder is loaded on the machine; retrieval answers throughout a host takeover; vectors match the index's `pipeline_id` | Pulse (Membrane), MailRight |
| D-J15 | CodeRight's resolver: a request PL-010 cannot settle deterministically reaches the bounded classifier through the service; a `Denied` never reaches a model | CodeRight |
| D-J16 | Verified install (R11): a model that cannot answer the verification request inside the machine's budget is reported unavailable and nothing routes to it; one that can is recorded with its hardware profile | Pulse |
| D-J17 | Isolation (R11): with every head, adapter and branch loaded, the canonical embedding path returns the same vectors as the stock build, bit for bit, while two requests with different adapters run beside it | Pulse |
| D-J18 | Warm or unloaded (R11): the keep-warm policy chosen from DS-1's measurement holds on the Mac and the Dell: no second resident copy of the trunk, voice p95 unchanged with the trunk shared, and the trunk unloads when its last host closes | Pulse, HeardRight |
| D-J19 | A purge reaches the models (R11; applies if S25 is approved): a record whose rows trained a head is purged. The head is marked affected at once and is not served; the family answers from the last clean revision or the code path; the rollback switch refuses the affected revision; the replacement is trained from a clean ancestor; five purges in a row cause one retrain | Pulse, Membrane |

Joint journeys B-J1 to B-J6 (memory families in shadow, mislabelled family refused, forget reaches datasets, no cycle, HeardRight without Membrane, no model) are in the binding's section 12 and count as this service's acceptance too. R11 adds the comparison protocol, twenty-eight regression journeys and the evidence bundle in `docs/QUALIFICATION.md`, and the cross-app journeys in `docs/NATIVE-APP-CONTRACT.md`; they add to this table and replace none of it.

## 15. Adoption by product

Read in code for this revision: Prana, Membrane, HeardRight, Legion, CodeRight, MailRight. Each has a handoff.

| Product | Use found in code | Not a use |
|---|---|---|
| Prana | Ask, the picker, triage, the decision ladder (planned, not built) | |
| HeardRight | Command catalog, grammar, the command classifier; U and S designed, not trained | Recordings as training data |
| Membrane | Depends on `rightkit-embed`; EmbeddingGemma 2 under gate G-09 (AD-6, superseding MDP-040). Planned: seven `memory.*` families through Push admission and Pull, local only, shadow first, after MEM-2 | Ranking context: that is its own |
| Prana (intent and work) | Planned: four `work.*` families (decision scope, task matching, due date and amount, completion claims), answering the model call `rightkit-assist`'s noticing loop already makes | Approving anything |
| Legion | `lg-decide` with typed questions; ScaleDown for commits | Approving anything |
| CodeRight | PL-010's bounded classifier (canon atom, status BROKEN); the skill catalog's path routing is code and stays code | Context ranking (its rules forbid a second authority) |
| MailRight | Semantic search through `rightkit-embed`, in-app | Its AI actions: those generate text through a provider and are out of scope. No triage exists; if MailRight wants it, it is MailRight's to propose |

Not read: ViewRight, ScrapeRight, CutRight, GenRight, PostRight, SellRight, WorkRight, VoiceRight, PlayRight, BoostRight and the rest. No use is assumed for any of them. DS-1 part A inventories each: its RightKit dependencies, any model it loads, any place it classifies or routes. A product with no such place gets no handoff.

## 16. Rulings (Adrian, 4 December 2026)

OD2 (one-shot callers) was answered earlier on 4 December and is section 5. The rest were ruled the same day, in a claude.ai chat; each owning agent confirms them with Adrian before acting. Nothing in this file needs a ruling.

| # | Question | Ruling |
|---|---|---|
| OD1 | Sections 1 and 2 and the rank in section 5: RightKit owns, an open app hosts the resident, Prana (the Pulse app) ranks first | Ratified as written |
| OD3 | Embeddings: one embedder per machine through the resident | Yes, after measurement. EmbeddingGemma 2 (AD-6); Membrane and MailRight move after the section 11 gate; one build for the circle, embed once and sync (binding section 7) |
| OD4 | Decisions on the phone | Accepted: ask a computer in the circle when one is on; otherwise rung 0 on the phone, and the phone's own turn under C16 takes the rest. A phone decider is a later arm |
| OD5 | Teacher labels in the sealed split | Accepted: no |
| OD6 | How Legion and other non-Rust callers reach the service | Accepted: a RightKit client every host app bundles |
| OD7 | An audio-capable decider | Accepted: a later arm, never a required resident |
| OD8 | The pills gate for ScaleDown in Ask | Accepted: p95 at or under 300 ms; spend per session Adrian accepts after seeing the spike |
| OD9 | Arms resident on the always-on computer | Withdrawn: it needs no local decision model; its agent uses its model route (RL5). The embedder runs there only if the server spike admits it |
| OD10 | Membrane's one-shot path may load the embedder for one call | Yes ("any of my tools can be one-shotted"), under the lease and with the index's `pipeline_id`; Membrane's owner updates `membrane/AGENTS.md` |
| Carrier | Sealed carrier for devices never on together | The Cloudflare Worker, as RightKit's sync service; Drive until it passes a two-device test (binding section 5) |

## 17. Not part of this

- Any hosted autocomplete product. Its idea was taken, its service was not.
- A second agent loop, a second memory store, a second context ranking, an MCP server or an HTTP listener in Membrane.
- Approval by any model, and any model that writes text for the user.
- Per-product decision models.
- Decisions forced into a product with no call site that benefits.

## 18. What this review did not check

- Nothing was run. No model was downloaded, loaded or timed.
- Every model score is a maker's or a third party's, from different editions and suites.
- Whether any arm's typed answers work through a runtime RightKit can ship, or which arms have a training route.
- Whether the embedder's export exposes token states for A2.
- The Right apps other than the six named.
- ScaleDown's terms, its speed from Thailand, and its Extract endpoint.
- Host takeover and one-shot races for this service. `rightkit-daemon` and `lease.rs` document the mechanisms; nothing was exercised.
- The cost of embedding across processes.
- What detector, if any, catches financial details or private correspondence in an outbound payload.
- The phone.
- Whether Membrane's family sets exist yet in usable form; DS-1 part A inventories them.
- The always-on computer's CPU, memory and accelerator; whether any arm runs there within budget.
- Pulse moved from `dbdc9a3b` to `0dee903` while R5 was written; the shared inventory re-reads at the newer commit.
- Prana's MEM-* packages beyond MEM-2 and MEM-3; the shared inventory maps them.
- R11: whether the Q4 export exposes token states; whether ONNX Runtime's per-run adapters work on that export; whether a two-output export for a split trunk is possible; how many labelled rows each family has. The upstream facts about EmbeddingGemma 2 in evidence section 17 were read on the web on 6 December and not run.

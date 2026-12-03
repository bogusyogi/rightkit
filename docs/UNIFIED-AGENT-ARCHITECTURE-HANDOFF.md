# For the RightKit agent: the shared machinery for one agent setup

4 December 2026. One document for the RightKit agent, to commit beside `docs/UNIFIED-AGENT-ARCHITECTURE.md`. Most of the code this architecture needs is RightKit's: CodeRight's orchestration crate is a one-line re-export of `rightkit-agent-orchestration`, and the roles, role packs, spawn path, bots, admission, skill discovery and the shared install all live here.

It does not change RightKit's role or rules. It is not permission to build, run, publish or push: publication stays through CI after qualification, and gate or broker work still needs the GO packet in GC-A36. Everything asked is a generic shared piece, so it belongs in RightKit under `docs/APP-BOUNDARY.md`. Adrian's answers quoted in the common file were typed in claude.ai, not in a Pulse-linked chat; confirm them with him. A document carries no approval.

Read at: RightKit `d79a03d`, CodeRight `d50acfa`, Pulse `4c486d3`, Legion `ac994eb`. Section numbers are the common file's.

## Commit

`UNIFIED_AGENT_ARCHITECTURE.md` to `docs/UNIFIED-AGENT-ARCHITECTURE.md` (RightKit has no `docs/architecture/`), byte-identical; the pack's `README.md` gives its SHA-256. Do not edit it in place.

## What RightKit has today

| Piece | Where | Read by |
|---|---|---|
| `AgentDefinition` v2, `InvocationGrant` v1 | `crates/rightkit-evidence-contracts/src/agent.rs:31-122` | Evidence application, policy rules |
| `AgentProfile::authorize` | `crates/rightkit-agent-orchestration/src/profile.rs:37-85` | Evidence application only |
| `AgentDescriptor`, 28 built-ins | `coding/registry.rs`, `coding/builtins/roster/` | Conductor routing |
| `RolePackV2`, `PersonaContract`, three role-pack files | `coding/role_pack.rs`, `coding/personas.rs`, `data/coding/role-packs/` | Agent server spawn path (`rightkit-agent-server/src/orchestrator/router.rs:63-82`) |
| The same three files again | `crates/rightkit-agent-server/data/role-packs/` | Byte-identical copy |
| `RolePackV1`; agent-policy `RolePack` | `coding/router.rs:13`; `crates/rightkit-agent-policy/src/role_pack_resolver.rs:15` | Tests only; no outside caller |
| `AgentOverride` | `crates/rightkit-agent-config/src/types.rs:628` | Per-role model, effort, toolset, `spawnable_roles` |
| `BotProfileV1`; `AuthorityFreeBotPackage` | `crates/rightkit-scheduler/src/profile.rs:34`; `crates/rightkit-workflow/src/control_plane/import_export.rs:129` | CodeRight's bots |
| Skill discovery and format | `crates/rightkit-agent-skills` (`.agents/skills`, activation by digest in trusted workspaces) | CodeRight; planned for Prana |
| Skills lane for context | `crates/rightkit-context-federation/src/providers/skills.rs` | Membrane |
| Runtime artifacts and shared install | `crates/rightkit-models`: signed envelopes, `<root>/tools/<tool>/<version>`, `tools/refs/<app>.json`, `register_shared`, `unregister_shared`, `gc_shared` (`crates/rightkit-models/src/store.rs:641-722`, `crates/rightkit-models/src/suite/paths.rs:12-13`) | Model and runtime kinds; proposed for Membrane (P1) |
| App and kind lists | `crates/rightkit-models/src/rightapps.rs:16-34`: no `pulse` or `legion`; no agent or skill kinds | |
| Suite root | `crates/rightkit-roots/src/suite.rs:7-11`: `Orthic Labs/shared` | HeardRight, ScrapeRight, CutRight |
| Legion policy adapter, pinned to `6fec4bb`, behind feature `legion` | `crates/rightkit-agent-policy/src/legion/mod.rs:4`, `Cargo.toml:36` | No consumer enables it |
| Spawn, wait, interrupt, `followup_task` | `crates/rightkit-agent-coding-tools/src/spawn_subagent.rs`, `send_message.rs` | Steering supervisor not wired (`send_message.rs:1-14`) |

## Asks

### RK-1. Formats (UA-0, with Legion, Membrane, Prana CON-1, CodeRight)

- **Agent:** `AgentDefinition` schema 3, additive (section 3.2): namespaced ids, `kind`, `extends`, `revision`, `digest`, `soul` and `doctrine` with digests, `required_skills` and `conditional_skills` by library id and version, `model_requirements`, `output_contract`, `modes`, `lifecycle`. Keep reading schema 2. No concrete model in an agent.
- **Model requirements** use the fields `rightkit-llm`'s model metadata already rates per model (`crates/rightkit-llm/src/agent_providers/model_metadata.rs`): reasoning depth 0 to 3, tier, vision, context window, tool-schema class. A host may assign only a model that meets them; CodeRight's benchmark results are recorded against the same metadata so Prana sees the same qualification.
- **Precedence and inheritance** (section 3.2): security policy, then the role's fixed rules, then identity and intent, then skills and retrieved content. `extends` may add skills and narrow tools, never remove a required skill, weaken verification or widen the ceiling; the base is pinned by revision; cycles are refused. The compiler enforces this, not the prompt.
- **Lifecycle objects:** definition, preset, enrollment, session, invocation (section 2). An invocation records the agent revision, preset, catalog and library versions it started with; an enrollment keeps identity and memory across sessions.
- **Preset:** an agent reference plus skill ids, a model setting, effort, a tool profile that only narrows, resource scopes, and a benchmark id. Today's `AgentOverride` fields become preset settings.
- **Package manifest:** kind, version, source commit, supported host and schema versions, every file's SHA-256 and size, and per entry: id, path, digest, kind, declared effects, required host tools, phone-safe.
- Publish JSON Schemas and fixtures that Legion (Python) and Membrane pin.

### RK-2. One loader and compiler (orchestration)

Read the agent catalog package, user agents and presets; check digests; produce what each runtime reads today: `RolePackV2` and `PersonaContract` for the spawn path, `AgentDescriptor` entries for the conductor, and compact identity text for prompts, with full doctrine loaded on demand. Keep one copy of the role-pack data, and update `coding/personas.rs`'s header, which still says nothing consults it. Before an invocation starts, check that the required skills and doctrine fit the chosen model's window; if not, report it unavailable or use an owner-authorized larger qualified model. Never truncate required text.

### RK-3. Retire duplicate role-pack formats

After parity fixtures pass, remove `RolePackV1` and either remove agent-policy's `RolePack` or make it the single resolver in place of `RolePackV2`. One resolution path remains.

### RK-4. One admission path

In `AgentProfile::authorize`: enforce `tools.deny`; make empty lists grant nothing; check expiry, revocation, resource scopes (paths, network destinations) and approval binding, reusing the existing approval and policy-rule crates. Route the spawn path (today the role-pack toolset and `spawnable_roles`, `daemon_state.rs:403-430`), bots, presets and the evidence application through it.

Admission also enforces independence per invocation: a reviewing invocation is refused when the work comes from its own lineage.

This is a gate (section 11): no cross-product invocation goes live until these fixes are built and qualified.

### RK-5. Built-ins generated from presets

Generate the built-in roster from Legion's agents and CodeRight's presets (section 7), with parity fixtures for every old name. Model slugs become preset settings, not identity. Presets on Oracle and Scout run under the existing `verifier` profile (`crates/rightkit-agent-server/src/api_toolsets.rs`: `git_read`, `git_diff`, no write tools), waiting on ruling 2. `memorizer` resolves to a typed retired outcome and spawns nothing. security-engineer becomes security-auditor (Oracle deep) plus a new security-fixer (Alchemist Specialist). No preset widens a ceiling.

### RK-6. Bots and sharing

Split `BotProfileV1` into an agent or preset reference plus an enrollment (grants, permissions, triggers, budget, enabled). Extend `AuthorityFreeBotPackage` into the one sharing package for agents and presets: definition files with digests, skill and tool references, provenance, schedules paused on import, never grants or credentials.

### RK-7. Shared install for the new kinds (models)

Add the kinds `agent-catalog` and `skill-library`, beside `membrane-runtime` from P1, and add `pulse` to the app list (P1 already names it). Whichever app installs first stages and activates the package; the other registers a reference. Then pin versions (common file, section 6):

- each manifest states supported host and schema versions, and a host refuses an incompatible package;
- every invocation holds a lease on the versions it started with;
- activation stays atomic with one kept previous version for rollback, as `activate_shared_runtime` already does;
- `gc_shared` removes a version only when no app reference and no active lease uses it.

The Legion plugin carries its own pinned copy for harnesses and does not use the shared install.

### RK-7b. Enforce the verifier shell on macOS and Windows

`crates/rightkit-agent-coding-tools/src/shell/tools.rs:854-890`: with the verifier option on (CodeRight turns it on), only Linux's Landlock path withholds workspace writes, keeping temp paths writable; macOS and Windows refuse the shell. Add the same withheld-workspace, writable-scratch behaviour to Seatbelt (whose write-only profile already lists the system temp paths, `crates/rightkit-sandbox/src/seatbelt.rs:331-336`) and to AppContainer, with a scratch directory per invocation. Checker presets move onto `verifier` only after this passes on all three systems.

### RK-8. Requalify the Legion adapter

Against Legion 1.0.1's C04 table when Legion publishes it, and decide whether the unused `legion` feature stays.

### RK-9. Wire steering

The live supervisor for `followup_task`, acknowledging a steer only at a safe boundary as accepted, queued, applied, rejected or unsupported. A steer that changes an approval-bound payload voids the approval.

### RK-10. Invocation binding (agent-task-contract, with Prana's CON-1)

Add the agent id, revision digest, expiry, origin and parent correlation to invocation and task records, additively, with `#[non_exhaustive]` enums and unknown arms. A change that cannot be additive takes a new minor version, named in the window's version list.

### RK-11. One skill format

`rightkit-agent-skills` and Membrane's library share one `SKILL.md` format, including declared effects, required host tools and phone-safe. `rightkit-agent-skills` keeps discovering and activating project skills; library skills reach hosts through Membrane, not through a second catalog.

### RK-12. Index and capability map

Update `INDEX.md` and `docs/CAPABILITY-MAP.md` for every crate whose public surface changes, and list each window's published versions so CodeRight and Pulse repin together.

## Not to do

No second registry or roster. No resident daemon. No new crate where an existing one fits. No app-shaped wrapper. No release from a unit in `ci/known-red.json`.

## Waits on

- Adrian: section 18, rulings 2, 4 and 5.
- Legion and Membrane: freezing the formats with RightKit (UA-0).

## Consumers to coordinate

| Consumer | Pins today | Needs |
|---|---|---|
| CodeRight | agent-orchestration =0.1.8, agent-policy =0.2.4, scheduler =0.3.1, agent-config =0.1.6, agent-server =0.3.3 | One window's version list to repin together |
| Pulse | agent-task-contract =0.1.2, scheduler =0.3.1 | The same list; CON-1 moves with RK-10 |
| Legion | None (Python) | Pinned schemas and fixtures |
| Membrane | Context crates, through Pulse | The package format and the skill format (RK-1, RK-11) |

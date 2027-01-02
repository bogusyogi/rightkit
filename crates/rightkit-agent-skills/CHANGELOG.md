# Changelog

## 0.3.2

- The command catalog lists `/warm`.

## 0.3.1

- The output of an inline command is put in without the `\r\n` a Windows shell ends it with; `inline_shell::without_line_end`.

## 0.3.0 (unpublished)
- Additive. Feature `skill-library`: `library` checks a packaged skill library against the format rules and builds its manifest, `library::package` builds its deterministic `.tar.gz` and release record, `manifest::strict` reads the strict frontmatter, and the program `rightkit-skill-library` runs `manifest` and `package`. The host passes its name lists (`LibraryNames`). Moved from a host's Python tools. New optional dependency `flate2` on C zlib. Not compiled or run.
- Fixed: a rejected skill was left out of the triggered and listed skills in silence, its deny list with it. The file and the reason are now written to standard error. Not compiled.
- Fixed: a limit key written `disallowed-tools` or in another letter case did not set the limit. It does now; in a `+++` manifest a spelling or place that is not read rejects the skill. Not compiled.
- Fixed: a tool or path limit on a later line of a `{…}` mapping was ignored, so a deny list was lost. Such a skill is now rejected. Not compiled.
- Fixed: tool names separated by spaces, or by commas inside one list item, were read as one unknown name, so a deny list blocked nothing. Each is a name now, in a `+++` manifest too; unpaired or detached parentheses reject the skill. Not compiled.
- Fixed: a quoted tool list written over several lines was read as one unknown name, so a deny list blocked nothing; a `#` after a quoted limit could do the same. Not compiled.
- Fixed: a value such as `argument-hint: [pr] or all` took in the lines below it, the deny list included. Lines are joined only while a quote or bracket is open, and never a tool or path limit; a limit that is only partly readable now rejects the skill. Not compiled.
- **Breaking:** a tool or path limit must be a plain or quoted list of names, written once. A quoted or repeated limit key, a merge, anchor, alias, tag, nested value, block scalar, escape, a path pattern starting with `*` or `[` without quotes, or an indented `---` line now rejects the skill instead of loading it with an empty or partial limit. Not compiled.
- Fixed: a `path_affinity` such as `secrets/**` did not match an absolute or `./` path, so the skill's tool limits were skipped. Paths are now matched as the tool spells them and relative to the workspace. Not compiled.
- Fixed: a `SKILL.md` saved with a byte-order mark was not seen as having frontmatter, so a disabled, quarantined or retired skill could be invoked as active and was missing from discovery. Not compiled.
- Fixed: a `SKILL.md` list written as `- item` lines, the deny list included, was read as empty. Such lists are read now; a tool or path limit that cannot be read rejects the skill with a message naming the key. Not compiled.
- Fixed: the `!` ending a macro name in backticks (`` `println!` ``) was read as a shell command marker, so prose was run or replaced. A marker now has to start the text or follow whitespace. Not compiled.
- Fixed: the first skill folder that has a skill decides about it. One the user edited or retired no longer fires, with its tool limits, from a later folder. Not compiled.
- `/tree` answers on the daemon's slash API like every other interactive command: it says the command runs in the terminal session. Before, the API did not know it.

- **Breaking:** requires `rightkit-agent-config` 0.2. The names a host sets are read from that copy; a host that sets them on 0.1 gets the defaults.
- Additive. `host_catalog::install_skill_catalog()` installs the `rightkit-agent-host-traits` `SkillCatalog` over this crate (manifest parsing, triggered skills, catalog listing), moved from CodeRight. New dependency `rightkit-agent-host-traits`. Not compiled or run.
- Requires `rightkit-agent-config` 0.2.0.

## 0.2.3

- `/side` (`/btw`) describes what it now does: a read-only question about the chat, answered on its own request prefix and not added to it. The help no longer speaks of a throwaway fork.

## 0.2.2

- Changed: `SkillManifest::validate` refuses a manifest whose `path_affinity` holds a pattern that does not compile as a glob (`SkillError::Frontmatter`, naming the pattern). Before, such a pattern passed validation and a router skipped it, so the skill silently never matched that path (bogusyogi/coderight#771). A manifest with only valid patterns validates as before.

## 0.2.1

- Additive, Breaking: none.
- Added: `draft`, skill drafts saved from a finished task's receipts. `SkillDraft::from_receipts` accepts only receipts that succeeded, from one task, and keeps their order; `SkillLibrary` holds pending drafts, immutable reviewed `SkillVersion`s (a digest over steps and tools) and what each agent has enabled. `review`, `enable` and `disable` are owner actions (`Actor::Owner`); `enable` pins the version and digest and reports the tools the agent has not been given (`EnableReport::missing`) without adding any, so a skill grants nothing. `resolve` recomputes the digest before a run.
- Written, not compiled.

## 0.2.0

A superset of the CodeRight private crate `coderight-skills` (its HEAD), with product names taken from the host at use. Breaking: the crate had no consumer, so the command table, the fail-closed parser rules and the metadata key changed in place. The unit tests of `coderight-skills` are not carried over (end-to-end tests only).

**Host names.** The crate depends on `rightkit-agent-config` (0.1.6, no features). The command table, its handler texts and the generated goals carry no product name: `{cli}` stands for `rightkit_agent_config::host_slug()` (the command-line name: `rightkit` for the default host, `coderight` for a host named `CODERIGHT`), `{app}` for `rightkit_agent_config::app_name()` (`Agent` by default, `CodeRight`) and `{state_dir}` for `rightkit_agent_config::state_dir_name()` (`.rightkit`, `.coderight`). They are read at every use, never cached, so a host that names itself at start-up is honoured.

**Metadata key.** A `SKILL.md` carries the host's fields under `metadata: <key>:`. The key is `host_slug()`, resolved at parse time: `coderight` for a host named `CODERIGHT`, exactly as `coderight-skills` read it. The default host (slug `rightkit`) reads `rightkit` and, as 0.1.0 did, `rightkit-agent`. A native `+++` TOML manifest reads `[metadata.<key>]` the same way; an explicit `[metadata.host]` wins.

Public changes:
- `CommandSpec`: `summary: &'static str` and `usage: &'static str` become `summary_template` and `usage_template` (the text with `{cli}` / `{app}` placeholders); new `CommandSpec::summary()` and `CommandSpec::usage()` return `Cow<'static, str>` with the names filled in.
- New `commands::render_host_names(template: &str) -> String`.
- `CommandInfo`: `description` and `usage` are `String` (were `&'static str`), filled in when `CommandRegistry::list` runs. `CommandDefinition` is unchanged; its `description` and `usage` may carry the placeholders.
- `CommandAction::CompactContextWith(String)` added; `/compact [instructions]` returns it for non-blank text.
- The command table is CodeRight's: new rows `/preset`, `/side` (`/btw`), `/tree`, `/browser-consent`, `/observability` (`/obs`), `/raw`, `/ci`, `/changes`, `/reload`, `/recap`, `/skill-doctor`, `/pwd`, `/ps`, `/statusline`, `/experimental`, `/debug-config`, `/warnings`, `/daemon`, `/rollout`, `/feedback`; aliases `/title` (`/rename`) and `/subagents` (`/agents`); `/fork back [N]`; `/permissions [mode]`; `/clone` at Daemon scope without arguments (was Session scope with arguments); `/commit` is one approval-gated turn (`CommandAction::SubmitMessage`, no push) instead of a conductor audit-and-push goal; `/diff` summary says it opens the diff viewer; `/plugin` and `/plugins` no longer mention a marketplace (`/plugins [ui [slot]]`).
- The `/install` guidance no longer names a development command of one product.
- New `manifest::read_bounded_skill_source(path) -> Option<String>`.
- New module `shared_roots` with `SHARED_SKILL_DIR`, `PROJECT_SKILL_DIRS`, `ActivationStore`, `ProjectSkillCandidate`, `user_shared_skill_dir`, `user_claude_skill_dir`, `project_skill_roots`, `project_shared_skill_dir`, `skill_digest`, `discover_project_skill_candidates` and `materialize_activated_project_skills` (all re-exported at the crate root). New dependency `rightkit-fs` 0.5.0 (feature `digest` only).
- New `trigger::parser::MAX_TRIGGER_TOKENS` (1024) and `MAX_TRIGGER_NESTING` (64).

Unconditional hardening (stricter for every host):
- Skill discovery reads a file only when it is a regular file no larger than `MAX_SKILL_SOURCE_BYTES`; FIFOs, devices and oversize files are skipped. Discovery visits directory entries in name order, so the 256-candidate cap keeps the same files on every run.
- `enabled` is true only for `true`, `yes`, `on` or `1` (any case); anything else, including a typo, disables the skill. It was enabled for anything but `false`.
- `lifecycle` with an unrecognised value is `Quarantined` (was `Active`). The `status` key, which other ecosystems use for their own meaning, changes nothing when its value is not a lifecycle name, and never overrides a `lifecycle` line in the same manifest (a later `status: active` re-activated a skill that governance had quarantined by rewriting `lifecycle`).
- A project `SKILL.md` is opened without following a link at the final component (`rightkit_fs::open_read_nofollow`, feature `fs` of `rightkit-fs`), so a symlink swapped in after the file-type check is not read.
- YAML block scalars (`>`, `|`) and quoted values that span lines are folded before the line reader sees them.
- `allowed-tools` is accepted as a spelling of `allowed_tools`.
- A trigger with more than 1024 tokens, or nested deeper than 64 levels of `(` and `not`, is a parse error instead of a stack overflow.
- `materialize_activated_project_skills` returns the error when it cannot clear its output folder (it ignored it), so a de-activated skill is never left staged.

Fixes: the module attribute `#![allow(clippy::empty_line_after_doc_comments)]` is gone; the `SkillManifest` doc comment sits on `SkillManifest` (it was on `SkillEffects`); the `PathAffinityRouter` doc example names the crate.

## 0.1.0

- First RightKit release, moved from `coderight-skills` (CodeRight).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

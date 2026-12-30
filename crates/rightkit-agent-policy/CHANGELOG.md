# Changelog

## 0.2.7

- Deny-glob sets are compiled once per list of patterns and shared, instead of once per session and tool call.
- A process is recognised by the name it actually runs under as well as by the configured base name, so a copy installed under another name is found.
- On Windows a project's own state folder can be listed by its full path after a change of folder, as elsewhere.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.2.6

- Feature `legion` now turns on `serde_json/preserve_order`, which a consumer's build then has everywhere. Not compiled. (RightKit audit C9)
- **Changed:** with feature `legion`, the effect, operation, trust, enforcement, decision, contract-version and capability-ceiling types are `rightkit-policy-rules`' (same names, fields and wire form). Not compiled. (RightKit audit C9)
- **Security:** a Deny or Ask such as `**/app/private/**` or `./private/*` passed when the path held `.`, `//` or `..`; the collapsed path and the rule as written are compared too. Not compiled.
- **Security:** on Windows a catch-all Deny was skipped for `src\a` because an earlier Allow for `src/` shielded it; only a rule that names the raw text shields now. Not compiled.
- **Security:** `evaluate_with_evidence` let an Allow that matched only another spelling of a path beat an Ask for the text as written; it asks now. Not compiled.
- **Security:** through a linked folder, an earlier Allow for the file that opens hid a later Deny or Ask for what the call wrote, so it ran without a question. That Deny or Ask now holds, also an ABAC Deny of everything; an ABAC Allow written another way than the call (`./`, absolute) does not lift it. Not compiled.
- **Security:** an ABAC Deny with a "not equal" exception was missed for a call through a link, such as `src/l` under a Deny on `src/`. It now holds. Not compiled.
- An ABAC Deny or Ask on `src/` caught a link inside an earlier rule's `src/public/`. The earlier rule now comes first, as for other files. Not compiled.
- **Security:** a Deny rule on a file was missed when the call wrote the file another way (`..`, `//`, `\`, another letter case, absolute for a relative rule or the reverse), and an approval rule that matched one way could hide it. File rules and ABAC `path`/`file` conditions are now judged on the spellings of the file that opens, first match once; what the call wrote can only make the answer stricter. New `PathNames`, `PolicyRequest::with_path_names` and `RuleStore::effective_match_for_file`. Not compiled.
- **Security:** an Allow such as `src/*` covered `src/../secrets/key`. It now covers only the file that opens, however that file is written. Not compiled.
- A relative rule or `contains` value such as `**/private/**` no longer counts folders above the workspace for a path written relative. Not compiled.
- **Security:** the text of a `file_edit(secrets/*)` or `**/.env*` Deny covers the top folder, and `**/.env*` covers `.env.local` there. Not compiled.
- **Security:** on Mac and Linux a Deny glob missed `x\y/../secrets/key`, where `\` is part of a folder name. It is now also read that way. Not compiled.
- **Security:** `.env.local`, `.env.*.local`, `.env.development`, `.env.staging`, `.env.production` and `.env.test` could be read and written without a question. They are now denied like `.env`. Not compiled.
- Ordinary Node, Python, Ruby and Perl programs were refused in every mode when their code looked like a shell command (`shutdown();`) or was over 1 MiB. `exec_reason` now skips a file only when it is run as another language, or its `#!` line names one; an empty or unknown `#!` line, one behind a byte-order mark, and a shell `#!` handed to `perl` are still read. Not compiled.
- Security: after `set -o keyword`, `ls PATH=./x` or `git diff GIT_EXTERNAL_DIFF=./x` ran a project file unasked; `set` now runs unasked only with `e`, `f`, `u`, `x`, `-o pipefail`, `errexit`, `nounset` or `xtrace`, and words after `--`, sandboxed or not, and assigning `SHELLOPTS` asks. Not compiled.
- Security: on macOS `cd sub && GIT status`, `FIND *` and `SED -n p src/x*` ran unasked past the checks for the lower-case names; a program name with a capital now asks. Not compiled.
- Security: `zsh -c` and `ksh -c` scripts ran unasked although those shells run commands hidden in arithmetic subscripts; both now ask. Not compiled.
- Security: `git log --format=%+G?` (also `%-G` and `% G`) ran the configured `gpg.program` unasked; it now asks. Not compiled.
- Security: `yarn list` and the other `yarn` queries ran the file a project names in `yarnPath` unasked; `yarn` now asks. Not compiled.
- Security: AutoSafe ran a command unasked when quoting, backslashes, braces, wildcards, heredoc backticks or unusual blank characters hid a deletion or a command (`find . \-delete`); it now asks. Not compiled.
- Security: a command after or inside a here-document ran unasked when the shell and AutoSafe ended it at different places (an odd delimiter, a line that only starts with it, two on one line) or it held `$[`; only a delimiter of letters, digits and `_` with its own closing line is accepted now, and the rest asks. Not compiled.
- Security: `bash --rcfile -c ls` ran a file named `ls` unasked; before `-c` only short options that take no value are accepted now. Not compiled.
- Security: `bash \  -c ls` ran a file named by the escaped space unasked; a backslash before a space or tab now asks. Not compiled.
- Security: `nice -n * ls` or `timeout * ls` could run a file name as a program; a leading wildcard after `nice`, `timeout`, `stdbuf`, `ionice`, `chrt` or `env` now asks. Not compiled.
- Security: `printf '%n' PATH` changed a variable unasked; `%n` now asks. Not compiled.
- Security: `find . -size -*`, `test -* x` or `printf a* PATH` ran unasked although a file name could become an option or a `%n` format; a wildcard in a word that starts with `-` after `find`, `test`, `git` and the other programs with such options, and any unquoted wildcard after `printf`, now asks. Not compiled.
- Security: `ionice -c 3 -p 123 ls` changed a running process unasked; `ionice` with `-p`, `-P` or `-u` now asks. Not compiled.
- Security: `sed` wrote a file unasked through a delimiter inside `[...]`, an unknown `s` flag or a wildcard that brings in a second script; each now asks. Not compiled.
- Security: `tree -Lo 1 out` wrote `out` unasked; `I`, `L` or `P` inside a cluster now asks unless it is last or `L` has its number attached. Not compiled.
- Security: `cd sub && git status` could run a program named by a bare repository in `sub`; `git` after `cd` or `pushd` now asks outside the sandbox. Not compiled.
- Security: `diff -ul` ran `pr` unasked; it now asks. Not compiled.
- Quoted words such as `grep "a\|b"` and `--include="*.rs"` are judged as the shell reads them, so they run unasked when nothing in them can expand. Not compiled.
- Security: listed programs ran options that write files, change settings or run programs (`sed -e'w out'`, `git grep -lOsh`, `sort --co=`, `printf -v`); each program now has a list of allowed options, and any other option, or one before the subcommand, asks. Not compiled.
- Security: `./env ls` or `./bash -c ls` was judged as `ls` although the project's own file ran; only bare names and `/bin`, `/usr/bin` paths are unwrapped now. Not compiled.
- Security: the injection scanner stayed silent after a negation in an earlier sentence, checked only the first phrase of a kind, misplaced matches after non-ASCII text and could panic on it; all four are fixed. Not compiled.
- Additive, moved from a host, not compiled: `assert_runtime_deny_in_effect`. (bogusyogi/coderight#567)
- Security: new `names_other_computer(path)` tells a path like `\\server\share` (any mix of slashes, long and device forms) by its text. `exec_reason` on Windows refuses a script or program on another computer instead of opening it from outside the sandbox (bogusyogi/coderight#567).
- Compatible number kept on purpose: AutoSafe asks before it reads a credential path. This is a security fix that existing hosts should get without a change of requirement.
- AutoSafe now asks before a shell command that names a credential or key path (`.env`, `.ssh`, `.aws`, `.npmrc`, `.netrc`, `*.pem`, `*.key` and the rest of the read-deny list, less `*secret*` and `*credential*`), including `cat`, `grep`, `ls` and input redirects, sandboxed or not; before, `cat ~/.aws/credentials` ran unasked (bogusyogi/coderight#557, POL-03). Wildcard and recursive reads that never spell the name are not seen.

- Requires `rightkit-agent-engine-protocol` >=0.4.0, <0.6.0.

## 0.2.5

- Daemon self-protection: `set_daemon_self_protection`, `daemon_self_protection`, `register_protected_state_path`, `daemon_self_protection_reason` and `daemon_self_protection_exec_reason` (SBX-2, written behind a switch that is off by default, #2025). `sandbox_denial_prompt` and `SandboxDenialPrompt` (DLG-3, same). Additive: with the switch off, behaviour is that of 0.2.4. `rightkit-agent-coding-tools` 0.2.2 calls the new functions, so it needs this release.
- Released because `main` carried these changes unpublished under the 0.2.4 version number, and `rightkit-agent-server` 0.3.4 uses them: its package verify against crates.io failed (qualify run 48271050836).

## 0.2.4

- New `exec_reason(program, args, cwd)` checks what is about to be executed (the script file an interpreter will run, or the program file itself) with the destructive guard, so write-then-run forms through `split` or an interpreter are refused at launch (CodeRight #457 item 3, decision D6).
- Additive (RK-5, blueprint AG-9): `hard_to_undo`, the one list of hard-to-undo steps from the permissions table. `HardToUndo` (send, reply, forward, move to Trash, change a shared event, submit, pay, publish, buy over the limit, sign in, open a site not on the list, run a terminal command, write outside approved folders; `ALL`, `as_str` for the approval kind, `task_scope_may_cover`: never for send, pay, publish or delete), `NeverClass` (show a secret to a model, delete permanently, change settings or approvals, act on the app or a security prompt, approve its own request, follow an instruction found in content, trade or move money), `StepFacts`, `OwnerLimits`, `PurchaseFacts`, `StepClass` and `classify_step`. A purchase under the owner's limit from a listed merchant acts alone; an unreadable amount, another currency, no limit or an unlisted merchant asks. The never class is decided first and reads no setting. `refuse_if_never` is the check a host runs before it files any approval. No version bump; no existing item changes.
- End-to-end test `tests/hard_to_undo_e2e.rs` (not run: written without a build).

## 0.2.3

Safety fixes to `destructive::catastrophic_reason`, the write-then-run guard (CodeRight #457 items 1, 2 and 4). Each command below passed 0.2.2 and is refused now:

- Groups: a redirection after a `( ... )` subshell or `{ ...; }` brace group applies to every command in the group, so the text the group prints is a write to that file: `( echo 'rm -rf /*' ) > x.sh && sh x.sh`, `{ echo 'rm -rf /*'; } > x.sh && sh x.sh`.
- Shell code strings: the clauses of a shell's `-c` string (`sh`, `bash -lc`, ...; behind wrappers too) are linked in sequence with the clauses around it, so a file written inside the string and run after it is caught: `sh -c "echo 'rm -rf /*' > x.sh" && sh x.sh`.
- Wrappers: behind a wrapper (`flock`, `su`, `timeout`, `nice`, `sudo`, ...) any word naming the file just written counts as the program run, since which word a wrapper runs depends on the wrapper: `echo 'rm -rf /*' > x.sh && su builder x.sh`, `... && flock /tmp/lock x.sh`. Before, only the word after numeric arguments counted. Trade-off: a wrapper that only reads such a file (`sudo cat x.sh` after writing a catastrophic command into it) is refused too.
- Still a listed limit (item 3): a name the guard cannot see (`split`'s derived output files) and a program that prints the command itself (`awk 'BEGIN{print "rm -rf /*"}' > x.sh`). Those need the check at the exec boundary.
- New end-to-end test `tests/destructive_nested_e2e.rs`: eight write-then-run forms refused, seven ordinary commands of the same shapes allowed. Fails on 0.2.2 (seven of the eight are allowed), passes here. The private `wrapped_program` helper is gone.

## 0.2.2 (2026-11-16)

- The package no longer ships `src/auto_approval.rs`, a tool-call approval classifier (`AutoApprovalClassifier`, `AutoApprovalCache`) that `src/lib.rs` never declared and nothing called. No public item, feature or behaviour changes; the compiled library is unchanged.

## 0.2.1

Additive: every setting below is once per process, set by the host at startup, and the default behaviour is unchanged for hosts that set none. They let CodeRight's `crates/policy` copy be replaced by this crate with byte-identical decisions.

- New `set_state_dir_name(name) -> bool` (default `.rightkit`, `DEFAULT_STATE_DIR_NAME`), `state_dir_name()`, `default_read_deny()` and `default_write_deny()`. Safety: the runtime-folder deny glob `**/<state-dir>/runtime/**` (the folder holds the daemon discovery file with the API token) was hard-coded to `.rightkit`; it now follows the setting in `DenyGlobSet::new`, `with_additional_patterns`, `PermissionEngine::new`, `PermissionEngine::with_pdp` and `shell_withholds_read`. `DEFAULT_READ_DENY` and `DEFAULT_WRITE_DENY` stay as they were (default state folder); the two functions return the lists in effect. The setting is separate from `rightkit-agent-config`'s `set_state_dir_name` (this crate cannot depend on it), so a host using both sets both. CodeRight calls `set_state_dir_name(".coderight")`.
- New `set_host_product_name(name) -> bool` (default `host`, `DEFAULT_HOST_PRODUCT_NAME`): wording of the owning-process denial reasons. Reasons read "the <name> runtime itself", "<name lower-cased> stop/serve/restart/service control" and "target is the <name lower-cased> process by name". The outcome is unchanged and the protected set still comes from `set_protected_process_name`. CodeRight calls `set_protected_process_name("coderight")` and `set_host_product_name("CodeRight")`.
- New `set_fail_closed_hint(hint) -> bool` (default none) and `fail_closed_hint()`: `PolicyDecisionPoint::fail_closed` appends the hint to the deny rule's text after one space. CodeRight calls `set_fail_closed_hint("Run `coderight doctor` to check it")`, which gives its text "...(the policy is read only when a session starts). Run `coderight doctor` to check it".
- Not changed: CodeRight's policy has no `list_mcp_sources` capability class (this crate classes it read-only); a host with no such tool is unaffected.

## 0.2.0

- Depends on `rightkit-agent-engine-protocol` 0.4.0 (additive events and fields, see its changelog). Breaking for dependents: the crate exposes protocol types in its public API, so those types are now the 0.4 ones.
- Synced with CodeRight's newer engine code (CodeRight `crates/policy`, `crates/coderight-legion-policy`), so CodeRight can use this crate instead of its copy. `auto_approval.rs` is not part of CodeRight and stays as it was. The `legion` feature needed no change: its files match CodeRight's apart from names.
- `destructive::catastrophic_reason` is the nested-shell guard: it parses the command into clauses and checks the code a clause hands to a shell, `eval`, `xargs`, `find -exec`, wrappers (`sudo`, `timeout`, ...), here-documents, and text a clause writes to a file that a later clause runs or copies. Safety fix: many catastrophic spellings the old substring guard missed are refused regardless of mode or trust.
- `PolicyDecisionPoint::from_yaml_like` is strict (safety fix): an unknown or misspelt key, unknown effect or condition operator, malformed `- id:` line, rule without `effect:` or `tool:`, repeated key or rule id, and a text with no rule are errors instead of being skipped or turned into `Ask`/`Eq`. Tool names in rules and requests compare case-insensitively and `bash` matches the `shell` tool.
- New `PolicyDecisionPoint::fail_closed` and `POLICY_INVALID_RULE_PREFIX`: the deny-all policy a host installs when a configured policy cannot be loaded (recovery paths ask instead of deny).
- `PermissionEngine`: an ABAC Allow no longer skips the destructive and test-file escalation outside Bypass (safety fix; `source` stays `abac:<id>`). A Deny reason says what to do next (Plan mode names `exit_plan_mode`).
- `DenyGlobSet` construction refuses an absolute glob (new `DenyGlobError::AbsolutePattern`, with a `**/<name>` suggestion), since deny globs match workspace-relative paths and an absolute one protected nothing (safety fix). New `shell_withholds_read` (state folder `.rightkit`) and `shell_withholds_read_in(rel, is_dir, state_dir_name)`; CodeRight calls the latter with `".coderight"`.
- `net_guard`: `resolve_browser_target_with_trust_and_allowlist` returns the validated addresses, so a caller connects to exactly what was checked (no second resolution that a TTL-0 rebinding answer could change).
- Provenance: new `ContentOrigin::UntrustedWorkspace` (content of a workspace trusted for one run only; a durable-sink origin that asks), `ContentOrigin::is_remote`, and `shell_durable_write_is_authorized` (only remote content makes a shell command a durable sink). Breaking for exhaustive matches on `ContentOrigin`.
- Shell command classification: `bash -c` is recognised only for options before the first operand; the `/dev/null` sink check needs the whole target to be the sink; `sed` and `sort` are routine only when they cannot write or run a program (`sed_is_read_only`; `sort --output`/`--compress-program`) (safety fixes). Under the `sandboxed` argument of `evaluate_shell_command_in` the shell's own composition (variables, substitutions, subshells, loops, conditionals, redirects to files) and ordinary file/text tools and checkers are routine; the default (`sandboxed = false`) is unchanged except for the fixes above and multi-piece double-quoted literal strings.
- Unit tests are not ported (end-to-end tests only).

## 0.1.4

- Breaking for dependents: a dependency requirement was raised to a semver-breaking version.

## 0.1.3 (unpublished)

- `PayloadDigest::of` is the `rightkit-approvals` 0.2.0 core's `bind_of` over the tool name and the payload, byte for byte the digest it computed itself (each part length-prefixed, SHA-256, lowercase hex); the private copy is deleted. Decision 3 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Approvals") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/approvals-core-design.md.
- Requires `rightkit-agent-engine-protocol` 0.2.0, whose approval records carry the approvals core's `Binding` (mandatory digest) instead of an optional `payload_digest`. Decision 4 of the 2026-11-11 shape review (docs/audits/2026-11-11-shape-matrix/README.md, "Agent engine") taken on the recommended option, pending the owner's confirmation; design note: docs/audits/2026-11-11-shape-matrix/reports/agent-engine-contract-design.md.

## 0.1.2

- Publishes the source changes made since 0.1.1 was published under the same version number (src/capabilities.rs, src/denial_tracking.rs, src/engine.rs, src/lib.rs, src/provenance.rs, src/shell_command.rs, src/trust.rs).

## 0.1.1 (unpublished)

- `parse_capability`: `list_mcp_sources` is a read-class tool like `list_mcp_tools` (rightkit#1245), so the new tool is not treated as an unknown, gated class.
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- Synced with CodeRight: literal session command grants (`Rule::session_command_grant`), `EffectClass` / `ApprovalClass` / `effect_class_for_tool`, `TrustPolicy::bypass_refusal`, `evaluate_shell_command_in` / `classify_shell_command` (interpreters and test runners are routine under an enforcing OS sandbox), memory writes from any non-session origin ask, an ABAC Allow no longer relaxes the untrusted-workspace clamp; the auto-approval classifier and cache are removed and `transcribe` is no longer a media capability alias.
- Feature `legion`: effect adapter and authorization receipts binding agent policy decisions to sandbox effects, moved from CodeRight `coderight-legion-policy`.
- First RightKit release, moved from `coderight-policy` (engine).

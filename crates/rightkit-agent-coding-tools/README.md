# rightkit-agent-coding-tools

The coding agent's host tools: file read, write, edit and patch, shell and PTY, background shell, git, browser, MCP sources, LSP, tasks, scheduling, checkpoints, worktrees and sandboxing. They sit behind an async `Tool` trait (`tool_trait::Tool`) and are registered in `registry::ToolRegistry`.

This is a different surface from `rightkit-agent-tools`, which is the synchronous tool contract, gate and `right-ctl` CLI every app uses over its control service. The two do not depend on each other.

```toml
rightkit-agent-coding-tools = "0.2"
```

```rust
use rightkit_agent_coding_tools::registry::ToolRegistry;
```

## Features

| Feature | Adds |
|---|---|
| `os-keyring` | The OS credential store for the MCP and provider secrets (`rightkit-mcp` `agent_mcp-os-keyring`, `rightkit-llm` `agent_providers-os-keyring`). Off by default |
| `host` | Browser, OCR, media, plugin and PTY tools (the PTY half of `rightkit-sandbox` and `portable-pty`) and host-environment overrides (implies `code-mode` and `os-keyring`). Without it the crate links neither `rightkit-pty` nor `portable-pty`, and still scales images when the host option `images_downscaled` is on |
| `code-mode` | The QuickJS code-mode tool |
| `embeddings` | Local embedding inference |
| `test-support` | Test doubles for dependents |

A host that must not let the environment choose a program, an endpoint, a data folder or weaken a control turns the read off once at start-up: `tool_options::{set_node_env_disabled, set_browser_no_sandbox_env_disabled, set_context7_api_base_env_disabled, set_web_search_url_env_disabled, set_skills_dir_env_disabled, set_resource_profile_env_disabled, set_workspace_trust_store_env_disabled, set_send_message_fixed_dir}` and `shell::set_sandbox_tier_env_disabled`. The variable is then not read at all. Each setter returns `false` when a choice was already made. See CHANGELOG 0.2.1 for every environment name the crate can read.

## Language servers

The `lsp` tool starts a language server only after the user allowed it, because such a server runs code: rust-analyzer builds the project's `build.rs`, and an entry in the workspace's `lsp.json` can name any program.

- A server named in `lsp.json` needs the user's approval of exactly its path, arguments and extensions. A changed entry asks again.
- A server found on `PATH` needs the user's permission for the workspace.
- Both are stored outside the workspace, through `lsp_tool::save_lsp_settings`. Call it for the user only, never for a tool call.
- An approval does not cover the content of the files it names: a program or script that lies in the workspace can change after it was approved.
- Without a server the tool uses its symbol index, and `status` says why.

## Git discard and undo

`git_write` `discard` overwrites working-tree files with their staged content, so it destroys uncommitted work unless a restore point exists. The rule:

- Before the forced checkout, a restore point is stored for every file the discard overwrites (a tracked file that is edited or deleted in the working tree), in the session's history store (`rightkit-agent-engine-history`), where file writes keep theirs. The tool stores it itself, so the rule holds for a caller that is not the engine's write path.
- With no restore point, nothing is discarded: the call fails with `history_unavailable`, or with a refusal that names the file when it is not a regular file.
- The checkout is limited to exactly the files that got a restore point. Untracked files are never touched.
- `undo_edit` on a discarded path writes the uncommitted bytes back exactly, under its usual checks (it refuses if the file changed since the discard). A session rewind restores every discarded file and removes again a file the discard brought back.
- The discard has an effect receipt stored before the first file is touched, like a file write.

## Typed input guard

A shell reads what is typed into it as commands, so `process` `input` refuses catastrophic commands in every permission mode. It is a guard rail; the sandbox and the approval of process input are the walls.

- A key is never refused by itself. The bytes of each call are judged alone. When they hold a line end (CR, LF) or an end of input (Ctrl-D, or `eof`) they are also judged with what came before them, and input held while a person types is judged again when it is written.
- Judged is what the agent typed into that process since its last line end (the last 4 KB), followed by the new bytes. A line end after an odd number of backslashes continues the line, and Ctrl-C drops it. What a person types is not read.
- It is refused when any reading is catastrophic: with control keys removed; with Backspace, Ctrl-U and Ctrl-W applied; with what is typed after Ctrl-A or Home moved to the front of the line; or starting right after a control key, or at one of the first three characters of a line (a pager or a prompt may have taken the ones before). A line that begins with a program that only prints or searches its arguments (`echo`, `grep`, `git`, ...) or with a word that runs one (`sudo`, `env`, ...) is not read from inside that word.
- A reading that starts inside the text looks for catastrophic commands only. A script file, or a kill of the host, is found when one call holds the whole command, or when the unshifted line names it.
- `reboot`, `shutdown`, `halt` and `poweroff` are judged only in command position: at the start of a line, or after `;`, `&`, `|`, `&&`, `||` or `sudo`. Prose and code that name them inside a line pass, and so does one used as a name, with `(` before it or `(`, `)` or `=` after it (`register(shutdown)`, `shutdown = True`).
- A later line of a quoted message of several lines that starts with such a command (`remove rm -rf /`) is refused.
- A refused call writes nothing. Send the command as one line.

It never covers: variables, aliases, script files (beyond the checks the host turns on for the shell tool), completion or history; arrow keys, Delete, Ctrl-K, Ctrl-O or any other line-editor key not named above; a command split by a line end inside an open quote; what a person typed; more than two characters taken by another program ahead of a command; or text older than the last 4 KB.

## Sandbox read and execute grants

`SandboxConfig` lists three kinds of path. Reading a path does not grant running programs from it.

- `allow_read`: read only. On Linux a program under a read path cannot be started (`EACCES`), under the crate's own Landlock ruleset and under `shell::set_sandbox_policy_confinement` alike.
- `allow_exec`: read and execute. The local shell config names `/usr`, `/bin`, `/lib` and `/lib64` for execute; the launch paths name the program's own folder and the host executable.
- `allow_write`: everything, execute included.

On macOS the Seatbelt Strict profile gives a read path `file-read*` only and an exec path `process-exec*` plus read; the shell's write-only tier (`sandbox-exec`, default-allow) does not restrict execution. On Windows the AppContainer grants every read path `FILE_GENERIC_READ | FILE_GENERIC_EXECUTE`, so a read path stays executable there.

Moved from `rightkit-agent-tools::coding_tools` (see CHANGELOG).

License: MIT OR Apache-2.0.

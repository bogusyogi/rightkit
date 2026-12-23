---
name: pulse
description: Message AI chats on paired machines through Pulse chat; use when the user mentions another machine, the Dell/Mac, a chat elsewhere, or asks to tell/ask a session on another computer.
---

# pulse

Drive `pulse` from the shell with the Bash tool. Read results from stdout and treat a non-zero exit as failure.

## Before you run it

1. Check it is installed: `command -v pulse` (Windows: `where pulse`). If it is missing, tell the user the app is not installed; do not try to install it.
2. Learn the interface from the binary, not from memory: `pulse --help`, then `pulse <command> --help` for the command you need.

## Rules

- Prefer a machine-readable flag (such as `--json`) when the command's `--help` lists one.
- Pass user content as arguments or on stdin; never build a shell string from untrusted text.
- Report the command you ran and its exit status when something fails.

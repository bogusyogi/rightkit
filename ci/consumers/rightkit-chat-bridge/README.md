# rightkit-chat-bridge 0.2.16 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-chat-bridge =0.2.16` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed check.

## What it proves

That the published crate keeps a neutral default brand with the wire identifiers existing installs use, reads the old and new link keys, and strips markup from chat labels.

It also runs the hidden Codex delivery end to end through the public API: the message body waits in the hook inbox, the chat's rollout holds only the one-line wake, and the hook is run as its own process with the payload Codex sends. A run whose output the harness does not take (no message header in the transcript, though the wake line carries the id) leaves the body readable through `codex_hook::unconfirmed`, hands it over again on a later run once the bound has passed, and leaves the sender's receipts at `seen`. A run after the output is in the transcript gives the sender `picked-up`, and the body is not handed over again.

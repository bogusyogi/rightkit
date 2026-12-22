# rightkit-vault-cli 0.1.1 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-vault-cli =0.1.1` exactly. It installs the crate from the sealed archive through the offline directory registry and runs `src/main.rs`, which exits non-zero on the first failed assertion.

It proves, with a scripted engine and made-up values: a profile splits plain values from secret references and refuses names that load code; one approved request returns the values in order; a denied one returns none; a template is filled once and a value is never read as a placeholder; completions name the commands.

It does not prove a real engine, a real approval, or starting a program.

State: none. No files, no network, no process, no user data.

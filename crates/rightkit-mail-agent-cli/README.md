# rightkit-mail-agent-cli

The command-line client of a running mail app's agent service. An agent runs the app's small binary once per request; it prints one JSON document on stdout and exits 0 on success, 1 on a refusal and 2 on bad usage. `--help` and `--version` go to stderr with exit 0.

It opens no database and holds no mail account token. Its only secret is the pairing key, read from the OS credential store. The key is sent only after the OS has shown that the listener is one of the app's named executables beside the client. The service folder comes from the OS, never from the environment or an argument.

Catalog capability: `mail-agent-cli`.

## When to use it

Use it when a desktop mail app hosts an agent service over `rightkit-daemon` that speaks the `rightkit-mail-gateway` verbs, and agents need a command line for it. The app's binary is one call:

```rust,ignore
fn main() {
    let code = rightkit_mail_agent_cli::run(CONFIG, std::env::args_os());
    std::process::exit(code);
}
```

`CONFIG` is an `AgentCliConfig` of constants: app identity, product name, binary name and version, service and caller names, host executable stems and the credential names. Pass `env!("CARGO_PKG_VERSION")` from the app's own crate as the version.

Commands: `doctor`, `accounts`, `search`, `thread`, `labels`, `draft`, `send`, `forward`, `delete`, `label`, `archive`, `move`, `attachment`, `approval`. `--dry-run` prints the request and sends nothing. The app must be running.

`contract(&CONFIG, &ContractApp { .. })` returns the client's app contract, for the app's read-only `contract` answer (`rightkit_agent_tools::contract_entry`). `ContractWording::default()` supplies the text.

## Why not an existing crate

- `rightkit-agent-tools` is the calling side: it registers tools and gates the calls an agent makes. It is not the client binary of one app's service, with its pairing key and host check.
- `rightkit-engine-host` gives an engine a JSON command line, but its `--data-dir` flag redirects the data folder, which would let whoever starts the client point it at another service and receive the pairing key. Its error envelope also has no `reason` field, which callers of this client read.

Both are candidates once those gaps close.

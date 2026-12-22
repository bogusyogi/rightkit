# Changelog

## 0.1.0

- First release: the command-line client of a mail app's agent service, moved out of the app and configured by `AgentCliConfig`. `run` prints one JSON document and returns the exit code (0 success, 1 refusal, 2 bad usage).
- `contract` returns the client's whole `rightkit-agent-tools` app contract from `AgentCliConfig` and a `ContractApp` (bundle id, platforms, licence tier, wording with defaults).

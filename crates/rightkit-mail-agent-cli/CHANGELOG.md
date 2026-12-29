# Changelog

## 0.1.2

- Use the read-only entry helper from rightkit-agent-tools 0.5. Mail verbs are unchanged.

## 0.1.1
- Add `run_app`: answers the read-only `contract` first, then runs the request, so an app's `main` only supplies its names. (bogusyogi/mailright#81)

- The private service link boxes its error, so the crate passes the lint gate. Error codes, messages and the public interface are unchanged.

## 0.1.0

- First release: the command-line client of a mail app's agent service, moved out of the app and configured by `AgentCliConfig`. `run` prints one JSON document and returns the exit code (0 success, 1 refusal, 2 bad usage).
- `contract` returns the client's whole `rightkit-agent-tools` app contract from `AgentCliConfig` and a `ContractApp` (bundle id, platforms, licence tier, wording with defaults).

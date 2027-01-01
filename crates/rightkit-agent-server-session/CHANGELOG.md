# Changelog

## 0.2.0

- Breaking: takes in `rightkit-agent-server-live` and `rightkit-agent-server-launch`. Their modules keep their names at the crate root (`live_session`, `session_reader`, `session_config`, `prompt` and the rest), and the `benchmarks` feature comes with them. Both crates are retired.
- Follows the merge of `rightkit-agent-server-provider` into `rightkit-agent-server-config` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.
- Takes in `archives` and `permission_rules` from the dissolved `rightkit-agent-server-services`.

## 0.1.1

- Own the context fold request, its timeout and the live or stored archive read, with a typed error.
- Own the side question request and its timeout, with a typed error.

## 0.1.0

- Extracted from `rightkit-agent-server`. Session transcript recovery, interrupted tool effects, prompt reminders and live turn commands.

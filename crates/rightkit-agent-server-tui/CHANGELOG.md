# Changelog

## 0.2.0

- Set-up wizard for a provider of one's own: name, address, protocol, hidden key, the server's models with ticks, save.
- Breaking: `TurnHost::add_server` takes a `ServerDraft`; `TurnHost` gains `check_server_name` and `server_models`; the server steps of `PickAction` carry the draft.
- The footer shows `warm`; `TurnHost` gains `keeps_warm`, off by default.

## 0.1.0

- First release: the terminal UI modules moved out of `rightkit-agent-server` 0.7.0.

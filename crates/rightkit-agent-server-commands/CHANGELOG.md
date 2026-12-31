# Changelog

## 0.1.4

- `/status` names the route that works when the default model's cannot.
- New `/warm [off]`: keeps one chat's prompt cache alive while idle, and says what each idle request costs.

## 0.1.3

- `composition` builds the access, collaboration and extension contexts.

## 0.1.2

- Add `composition`: builds the route crates' contexts from the daemon state, for commands, the console and the server.
- Requires the 0.2.0 route crates and `rightkit-agent-server-runtime` 0.3.0.

## 0.1.1

- Requires `rightkit-agent-server-extensions` 0.2.0 and `-runtime` 0.2.0.

## 0.1.0

- Extracted from `rightkit-agent-server`. Command execution, slash command rendering and instruction discovery.

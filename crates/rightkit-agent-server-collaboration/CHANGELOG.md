# Changelog

## 0.1.1

- The context fold routes take a `SessionReader` in place of the whole daemon state.
- No longer depends on `rightkit-agent-server-access`.
- The side question route takes a `SessionReader`, and `api_side_question::answer` takes it too.

## 0.1.0

- Extracted from `rightkit-agent-server`. Session handoff, teams, peer coordination and workspace collaboration routes.

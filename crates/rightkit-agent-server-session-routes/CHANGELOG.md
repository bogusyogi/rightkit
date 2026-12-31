# Changelog

## 0.1.1

- Deleting a session ends its guest links.

## 0.1.0

- Extracted from `rightkit-agent-server`. Session lifecycle, messages, approvals and driver routes.
- Rewind, redo and the rewind points take a `SessionControl` in place of the whole daemon state; their routes are `api_sessions::rewind_routes`.

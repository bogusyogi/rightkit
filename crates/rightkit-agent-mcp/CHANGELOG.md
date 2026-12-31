# Changelog

## 0.1.1

- A server the person restricted no longer has its own `readOnlyHint` taken as proof: its tools are still listed by it, and each call goes through the reviewer and the ordinary rules. `McpToolDef` has `restricted_server` and `is_vouched_read_only`.

## 0.1.0
- Split out of `rightkit-mcp` 0.11.2; no API change.

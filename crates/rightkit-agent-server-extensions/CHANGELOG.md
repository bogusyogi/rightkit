# Changelog

## 0.3.1

- Follows the merge of `rightkit-agent-server-live` and `rightkit-agent-server-launch` into `rightkit-agent-server-session` 0.2.0.
- Follows the merge of `rightkit-agent-server-provider` into `rightkit-agent-server-config` 0.2.0.
- Follows the merge of `rightkit-agent-server-stores` into `rightkit-agent-server-contract` 0.1.4.

## 0.3.0

- Breaking: the extension routes hold `ctx::ExtensionsCtx` in place of the whole daemon state; `render_memory_command` takes a `MemoryCtx`.

## 0.2.1

- The account logic moved to `rightkit-agent-server-launch::accounts`; the items other crates used are re-exported from `api_accounts`. The routes stay here.

## 0.2.0

- The memory routes hold a `MemoryCtx` instead of the daemon state.
- `local_model_routes` is generic over the router state: it reads none.
- `lsp_routes` is generic over the router state: it reads none.
- Breaking: `memory_routes()` returns `Router<MemoryCtx>`.
- The execution-workspace record, its loader and the three session lookups moved to `rightkit-agent-server-launch` and are re-exported here.

## 0.1.2

- `read_mcp_config_file` moved to the tools crate and is re-exported here.

## 0.1.1

- No longer depends on `rightkit-agent-server-access`.

## 0.1.0

- Extracted from `rightkit-agent-server`. Agent settings, providers, plugins, model and execution routes.

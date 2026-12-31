# Changelog

## 0.1.2

- The memory routes hold a `MemoryCtx` instead of the daemon state.
- `local_model_routes` is generic over the router state: it reads none.
- `lsp_routes` is generic over the router state: it reads none.
- `read_mcp_config_file` moved to the tools crate and is re-exported here.

## 0.1.1

- No longer depends on `rightkit-agent-server-access`.

## 0.1.0

- Extracted from `rightkit-agent-server`. Agent settings, providers, plugins, model and execution routes.

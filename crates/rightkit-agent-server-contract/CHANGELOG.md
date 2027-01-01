# Changelog

## 0.1.5

- Requires the task journal and attention releases that no longer link a product's device link (`rightkit-agent-task-journal` 0.3.0, `rightkit-agent-engine-attention` 0.3.0). Not compiled.

## 0.1.4

- Takes in `rightkit-agent-server-stores`: the modules `api_stores` and `skills_ctx` and the feature `state-store-env`. `rightkit-agent-server-stores` is retired.
- Takes in `notifications` and `project` from the dissolved `rightkit-agent-server-services`.

## 0.1.3

- Add `WorkspaceQuery`, moved from `rightkit-agent-server-access`.

## 0.1.2

- Share the existing message attachment wire type between the HTTP client and server.

## 0.1.1

- The rewind data types (`rewind`), moved out of `rightkit-agent-server`.

## 0.1.0

- First release: modules moved unchanged out of `rightkit-agent-server` 0.6.1.

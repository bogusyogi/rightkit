# @rightkit/agent-ui-approvals npm consumer (npm.@rightkit/agent-ui-approvals)

Packed-archive consumer for `@rightkit/agent-ui-approvals` (the workspace version, from `RIGHTKIT_CONSUMER_EXPECTED_VERSION`). The unit is installed only from the sealed `file:` archive; the reviewed closure is pinned in `package.json`. Declared-only dependency: `@tauri-apps/api`.

Surface: the 3 entry points in `entries.mjs`, each with the names it exports.

Scenarios (3): (1) the installed manifest is the reviewed package and its export keys match; the root entry imports and exposes `setHostAppName`, `hostAppName`, the approval and agent-settings models, `agentScopes`, `auditScope`, and no app screens; `agentScopes` and `auditScope` read both agent wires (gateway 0.3.0 `scopes`/`scope`, older `accounts`/`account_id`); (2) every entry point resolves in the installed package and exports exactly its reviewed names and types; (3) `rules.mjs` runs the pure rules with real inputs. Entry points that need React, a browser or the network are covered by (2) only.

Required environment: `RIGHTKIT_CONSUMER_ARTIFACT`, `RIGHTKIT_CONSUMER_ARTIFACT_SHA256`, `RIGHTKIT_CONSUMER_EXPECTED_VERSION` and `RIGHTKIT_CONSUMER_RESOLUTION` (`packed` or `fetched`). `provenance.mjs` is the shared byte-identical helper that binds every installed file to the supplied archive. No network, no credentials. Output is one JSON line; `nativeHostQualified` is always false.

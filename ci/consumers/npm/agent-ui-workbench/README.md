# @rightkit/agent-ui-workbench npm consumer (npm.@rightkit/agent-ui-workbench)

Packed-archive consumer for `@rightkit/agent-ui-workbench` 0.1.1 (the workspace version). The unit is installed only from the sealed `file:` archive; the reviewed closure pins `react` 19.3.1, `react-dom` 19.3.1, `@rightkit/doc-render` 0.2.2, `@rightkit/platform-ui` 0.4.0, `@rightkit/react-shell` 0.7.2. Declared-only dependencies: `@rightkit/agent-ui-core`, `@rightkit/agent-ui-hooks`, `@tauri-apps/api`.

Surface: the 87 entry points in `entries.mjs`, each with the names it exports.

Scenarios (3): (1) the installed manifest is the reviewed package and its export keys match; the root entry imports and exposes `setHostAppName`, `hostAppName`, `scoreColor`; (2) every entry point resolves in the installed package and exports exactly its reviewed names and types; (3) `rules.mjs` runs the pure rules with real inputs. Entry points that need React, a browser or the network are covered by (2) only.

Required environment: `RIGHTKIT_CONSUMER_ARTIFACT`, `RIGHTKIT_CONSUMER_ARTIFACT_SHA256`, `RIGHTKIT_CONSUMER_EXPECTED_VERSION` and `RIGHTKIT_CONSUMER_RESOLUTION` (`packed` or `fetched`). `provenance.mjs` is the shared byte-identical helper that binds every installed file to the supplied archive. No network, no credentials. Output is one JSON line; `nativeHostQualified` is always false.

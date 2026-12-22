# @rightkit/workspace-ui npm consumer (npm.@rightkit/workspace-ui)

Packed-archive consumer for `@rightkit/workspace-ui` (the workspace version, from `RIGHTKIT_CONSUMER_EXPECTED_VERSION`). The unit is installed only from the sealed `file:` archive; the reviewed closure is pinned in `package.json`. No declared-only dependencies.

Surface (exact `exports` keys): `.`, `./client`, `./host`, `./lib/avatar`, `./lib/calendarUtils`, `./models`, `./package.json`.

Scenario (1): the installed manifest is the reviewed package and its export keys match; the root entry imports and exposes the vCard helpers, the host contract (`WorkspaceHostProvider`, `useWorkspaceHost`, `useWorkspaceState`, `HostAccountSwitcher`), `escapeHtml`, the avatar helpers, `WEEKDAYS`, the models and `MISSING_WORKSPACE_HOST_PROVIDER`; `HostAccountSwitcher` rendered outside a `WorkspaceHostProvider` refuses with exactly that message; `lib/avatar` gives the same colour as the root export.

Required environment: `RIGHTKIT_CONSUMER_ARTIFACT`, `RIGHTKIT_CONSUMER_ARTIFACT_SHA256`, `RIGHTKIT_CONSUMER_EXPECTED_VERSION` and `RIGHTKIT_CONSUMER_RESOLUTION` (`packed` or `fetched`). `provenance.mjs` is the shared byte-identical helper that binds every installed file to the supplied archive. No network, no credentials. Output is one JSON line; `nativeHostQualified` is always false.

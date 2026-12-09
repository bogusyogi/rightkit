# @rightkit/agent-ui-approvals npm consumer (npm.@rightkit/agent-ui-approvals)

Packed-archive consumer for `@rightkit/agent-ui-approvals` (the workspace version, from `RIGHTKIT_CONSUMER_EXPECTED_VERSION`). The unit is installed only from the sealed `file:` archive; the reviewed closure pins `react` 19.3.1, `react-dom` 19.3.1, `@rightkit/app-update` 0.4.9, `@rightkit/ci` 0.3.2, `@rightkit/legal` 0.6.3, `@rightkit/legal-ui` 0.4.2, `@rightkit/license` 0.3.6, `@rightkit/logs` 0.1.6, `@rightkit/mail-ui` 0.2.2, `@rightkit/onboarding` 0.6.13, `@rightkit/outdated` 0.3.1, `@rightkit/pdf-ui` 0.3.1, `@rightkit/platform-ui` 0.4.6, `@rightkit/react-shell` 0.7.10, `@rightkit/release` 0.6.52, `@rightkit/settings-ui` 0.7.9, `@rightkit/system-ui` 0.2.2, `@rightkit/theme` 0.3.5, `@rightkit/workspace-ui` 0.2.1 (the transitive closure: every pin satisfies the range the unit or a pinned package declares). Declared-only dependencies: `@tauri-apps/api`, `lucide-react`.

Surface (exact `exports` keys): `.`, `./*`, `./*.css`, `./*.json`.

Scenario (1): the installed manifest is the reviewed package and its export keys match; the root entry imports and exposes `setHostAppName`, `hostAppName`, `AgentApprovalCard`, `agentScopes`, `auditScope`; `agentScopes` and `auditScope` read both agent wires (gateway 0.3.0 `scopes`/`scope`, older `accounts`/`account_id`).

Required environment: `RIGHTKIT_CONSUMER_ARTIFACT`, `RIGHTKIT_CONSUMER_ARTIFACT_SHA256`, `RIGHTKIT_CONSUMER_EXPECTED_VERSION` and `RIGHTKIT_CONSUMER_RESOLUTION` (`packed` or `fetched`). `provenance.mjs` is the shared byte-identical helper that binds every installed file to the supplied archive. No network, no credentials. Output is one JSON line; `nativeHostQualified` is always false.

# Changelog

## Unreleased
- Security fixed, not compiled: the text shown for a shell approval was the command alone, so a person approved without seeing that it keeps running in the background or in which folder it runs. The settings the call asks for (`run_in_background`, `workdir` and the others) are now listed above the command. Not compiled.
- `useAgentsSettingsModel()` gives `limits`, the file limits in megabytes.
- Written, not compiled. The agent settings model gives `pairing.nameMaxLength`, the agent registry's limit of 80.
- Added `approvalPolicySource`, moved from the desktop app. Not compiled.
- Written, not compiled. Additive: `useQueuedApprovalCardModel`, the card model's `dialog` policy (`APPROVAL_DIALOG`), `AGENT_EXPORT_FILE_MAX` and `AGENT_EXPORT_DIR_MAX`, the agent settings model's `canManage`, `tone` and `searchText` (words: `agentSearchText`, `accountSearchText`); `setProfile` ignores a value that is not a profile.

## 0.3.1

- Added `vendorApprovalWords`, `approvalCardTitle`, `approvalChangesFact` and `approvalHunkText` to `approvals/lib/toolApproval`. Not compiled.
- The `@rightkit/mail-ui` peer is `>=0.3.0 <0.6.0`.
- Added middlewareDecisionOutcome, which reads a middleware decision as deny, allow or neutral.
- Security: `approvalDisplayDetail` goes by the tool's true name. A `command` the model added to `write_file` was shown instead of the path; a tool that is neither a shell nor a file tool now shows all its arguments, and `apply_patch` shows its patch, not a `path` beside it.
- Fix: a second click on "Load more" in the agents audit no longer adds the same page twice. (bogusyogi/mailright#81)

- Add `describeApprovalRequest` to `approvals/lib/toolApproval`.

- Add `approvals/lib/toolApproval`: classify a coding tool's approval request (`approvalKind`), pick the text to show (`approvalDisplayDetail`) and list the paths it names (`approvalRequestPaths`).

## 0.3.0

- Add `useApprovalCardModel` and `useAgentsSettingsModel` for hosts that draw their own approval card and agent settings.
- **Breaking:** `AgentApprovalCard`, `AgentApprovalThread`, `SettingsAgentsSection` and `SettingsAgentsAudit` are removed; the app draws its own. `@rightkit/react-shell` is no longer a peer.
- Mount the caller of `useApprovalCardModel` only while the app is unlocked.
- **Breaking:** the remote-device screens (approvals, devices, guests, monitor, overview, owner PIN, phone pairing, secure box, settings and onboarding) and `styles.css` are removed. They were Pulse's own views, which Pulse now keeps (bogusyogi/rightkit#1674). `@rightkit/app-update`, `@rightkit/system-ui` and `lucide-react` are no longer dependencies.
- **Breaking:** `@rightkit/mail-ui`, `@rightkit/platform-ui` and `@rightkit/settings-ui` are peers now, so the host resolves one copy of each.

## 0.2.2

- Customization points on the three remote views Pulse copied (pulse#838, rightkit#2099 W5), so an app composes them instead of copying:
  - `RemoteApprovals({ strings, transport, classNames })`: `strings` takes any subset of `RemoteApprovalsStrings` (English defaults from `defaultRemoteApprovalsStrings()`, which reads `hostAppName()`); `transport` replaces the four calls (`pending` returns parsed requests, `decide`, `unlockPinStatus`, `unlockDecide`) for a host whose commands take another argument shape (Pulse sends the approval's fields nested under `item`) or that reads the pending list more strictly; `classNames` replaces `ck-set`, `ck-set ck-stack`, `ck-approval-summary`, `ck-text`, `ck-ctl`, `ck-sub` and `ck-input`. The poll does not restart when a host passes a new transport object each render.
  - `PhonePairing({ ..., strings, classNames, setSetting, children })`: `PhonePairingStrings`, group, rows and row class names, `setSetting` for turning on Accept device links (a host whose save reports a refusal passes its own), and `children` after the paired phones. The send countdown uses `secondsLeft` from `@rightkit/platform-ui/countdown`. `PhonePairingProps` is exported.
  - `DevicesSection({ ..., strings, classNames, setSetting, ownerCheck, phonePairing, guests, browserLogins })`: `DevicesStrings`, group and rows class names, `setSetting`, `ownerCheck` (`"pin"` skips Touch ID and Windows Hello; default `"both"`), props passed to the embedded `PhonePairing`, and replacements for the embedded guests group and browser logins list.
- Product names in the defaults of these three views come from `hostAppName()` instead of the hard-coded "Pulse"; with `setHostAppName("Pulse")` the text is unchanged. The pairing URI scheme (`pulse://pair`) and the join prefix placeholder (`pulse-join:1:...`) are wire formats and are unchanged.

- Settings hotkey recorders (`Settings.tsx` clipboard strip shortcut and settings hotkey rows, `LauncherSettings.tsx` shortcut line) capture keys through `useNativeShortcutCapture` from `@rightkit/react-shell/react` instead of the local `keydown` listener.
- Removed the now-unused `windowShortcutFrom` helper from `remote/views/settingsKit.tsx`.
- The QR encoder (`remote/lib/qr.ts`, deleted) and the countdown helpers come from `@rightkit/platform-ui/qr` and `@rightkit/platform-ui/countdown` (0.4.4). `PhonePairing`, `Guests` and `Devices` keep their rounding, ceiling and expiry copy; `approvalQueue` uses the shared countdown clamp. Existing countdown exports of this package are preserved.

## 0.2.1

- Fix: Settings · Agents read the pre-0.3.0 agent wire only (`a.accounts.join`, `r.account_id`); rightkit-agent-gateway 0.3.0 renamed them `scopes` and `scope`, so the agent list threw and the activity log showed no account with a 0.3.0 host. New `approvals/lib/agentWire` (root export): `agentScopes` (`scopes ?? accounts`) and `auditScope` (`scope ?? account_id`); `SettingsAgentsSection` and `SettingsAgentsAudit` read through them, so both gateway versions work. Needs `@rightkit/mail-ui` 0.2.1 (its rows carry both names).

## 0.2.0 (unpublished)

Follows the `@rightkit/system-ui` 0.2.0 redraw (recommended option of the shape review, pending the owner's
confirmation).

- BREAKING: the Monitor and Overview screens call system-ui's host-supplied clients, so the app must call
  `configureSystemHost` from `@rightkit/system-ui` before rendering them.
- Moved here from `@rightkit/system-ui`, whose only users these screens are: the device-link, remote-approval,
  remote-unlock, browser-login, secure-box and notch-setting clients and types (`src/remote/api.ts`, still over
  Pulse's hub commands), the launcher and nearby settings sections, `settingsKit`, `qr`, `chatKind`,
  `membrane.css` and `settings.css`. `SHOW_ONBOARDING` is defined by the Settings screen that fires it.
- Requires `@rightkit/mail-ui` 0.2.0 and `@rightkit/system-ui` 0.2.0.
- Not changed, recorded for its own redraw: `src/remote` is Pulse's hub (Settings, Overview, Monitor, Devices,
  pairing, remote approvals, browser logins, secure box) and still names Pulse and its commands.

## 0.1.0

- First release. Agent approval queue and cards, agent settings, remote approvals, owner PIN and secure-box settings views.

# @rightkit/vault-ui

Headless logic for a password-vault client: the secret clipboard with a verified clear, the timed reveal hook, pairing
and join sequencing, the sync severity and what may be done now, the workload enrollment rules, agent approval rules,
the item edit builder, the captured-login plan, and typed clients for every vault engine call a window makes.

No markup, no copy and no colours. Labels and wording come in from the app, and the app supplies every host call
through injected functions:

- `createEngineCall(transport)` turns a host transport (for Tauri, one engine-call invoke) into the typed call.
- `createSecretClipboard({ text?, concealed?, clearMs? })` takes the page clipboard (`navigator.clipboard` when omitted) and, when the host has one, a
  concealed clipboard. With `concealed`, a failed copy fails and nothing falls back to the page clipboard.
- Each client takes that call and returns the typed engine calls for one capability. The app passes its own command
  union, so its allowlist still applies: `createVaultClient`, `createTemplateClient`, `createAgentClient`,
  `createMigrationClient`, `createSyncClient`, `createWorkloadClient`, `createRecordClient` (secret reveal, one-time codes,
  earlier versions, attachments, recovery codes), `createRecoveryClient` and `createBackupClient`,
  `createGeneratorClient` and `createKeptClient`, `createHealthClient`, `createTravelClient`, `createTrashClient`,
  `createOwnerClient`, `createBrowserClient`, `createEventsClient`, `createSearchClient` and `createDefaultsClient`.
- Words that belong to the app are parameters: `explainRefusal(e, words, fallback)` takes the app's refusal words,
  `runAction(guard, work, setNote, explain)` takes the app's guard and explain, `secretLabel(field, passwordLabel)` and
  `kindLabel(kind, names)` take the app's names. So do `fieldLabel`, `templateName`, `recordTypeOptions` and
  `itemSubtitle`; `spanText` and `timeLeftText` take the app's time words.

Controllers hold one flow each and draw nothing; each has a hook of the same purpose: the vault session, the guard,
unlock and create, one-time codes, the generator, search, pairing, join, workload enrollment, the item form, import and
the request queues. `reset` does nothing while `issue` or `pairFinish` is running, so disable Cancel during those calls.

Further controllers cover the sync status, settings, conflicts and devices, health, recovery, backups and restore, travel
mode, the security settings, agents and approvals, workloads, an item's recovery codes and the exports. Where a call is
irreversible the view asks the person first.

Pure decisions are exported as functions: `joinNext`, `pairNext`, `classifyPairingError`,
`classifyEnrollError`, `syncSeverity`,
`syncNowAllowed`, `issueReady`, `approveOnceDecision`, `receiptOutcome`, `buildItemEdit`, `planCapturedLogin`,
`shownSecrets`, `primarySecretField`, `hostOf`, `scopeFor`.

The engine remains the authority for every check. These rules mirror it so the window can show the right state; they
never widen what the engine allows.

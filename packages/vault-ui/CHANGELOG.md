# Changelog

## 0.6.7

- Fixed: changing the type of a new item kept the empty boxes of the type before, so a secure note showed an empty detail `password_rules`.

## 0.6.6

- The session says whether the sync status could be checked (`syncCheck`) and keeps `lastSyncedAt`.
- `VaultConflict.fields`: the engine's field comparison (`rightkit-password-vault` 0.4.8).
- `createItemForm` and `useItemForm` take `generateFor`, to open with the generator showing.

## 0.6.5

- `createNeverSites` and `useNeverSites`: the settings list of sites the browser never offers to save on; `neverSites` and `allowSite` in the browser client. Needs `rightkit-vault-engine` 0.8.3.

## 0.6.4

- `createSetAside` and `useSetAside`: for a removed device or a restored vault, ask, move the vault aside, then the usual account form; `setAside` in the vault client. Needs `rightkit-vault-engine` 0.8.2.

## 0.6.3

- Fixed: `recoveryReady` asked for a stored sync token, which a device that signed in at the site never has. A recovery code could not be made there.

## 0.6.2

- `useAccountForm` serves the lock screen for a forgotten master password: `resetPassword`, the `reset` step and `haveNewPassword`; `accountResetPage` in the client. Needs `rightkit-vault-engine` 0.8.1.

## 0.6.1

- `extensionDecide` and `extension_approvals` in the status.
- `extension_open` in the status, `EXTENSION_OPEN` and `isExtensionOpen` for the refusal of recovery and joining.
- `extensionUnlock`, `extensionRefuse` and `extension_requests` in the status.
- `keepUnlocked`, `setKeepUnlocked`; `keep_unlocked` in the status and `method` in `device_unlock`.

## 0.6.0

- Breaking: `useAccountForm` goes to the browser first (`start`, with `true` for a new account) and asks for the master password after it (`open`). `step` is `start`, `browser`, `password` or `opening`. Needs `rightkit-vault-engine` 0.7.0.

## 0.5.0

- Breaking: `useAccountForm` signs in through the person's own browser (`open`), with the master password only. The form for an address, an account password and a new account is gone, with `accountCreate`, `accountSignIn` and `AccountEntry`: accounts are made at the site. Needs `rightkit-vault-engine` 0.6.1.

## 0.4.0

- `syncIssues` names `missing_items`: items this device has no content for.
- Removing a device takes the master password; `password_required` has its own message.
- **Breaking:** follows vault file format 3: no Secret Key or emergency-kit secret anywhere (unlock, create, join, restore, backup check), `changePassword(current, next)`, and `revoke(device, password?)`.

- Added the extension pairing calls to the browser client (`pairings`, `decide`, `unpair`) and `useBrowserPairings`, which looks again while the view is open.

## 0.3.0
- `contentView` (which view fills the window) and `revealKeys` (what drops a revealed value). Moved from RightPass.
- Security, not compiled: `shownSecrets` never lists the secrets the vault uses itself.
Additive. Moved from RightPass's views; the app still supplies every word.
- Approvals: `APPROVAL_DURATION_SECONDS`, `APPROVAL_USES`, `spanText`, `timeLeftText`, `approvalLifetime`, `canRevokeAgent`.
- Generator: `DEFAULT_GENERATOR_SETTINGS`, `PASSWORD_LENGTH_LIMITS`, `PASSPHRASE_WORD_LIMITS`.
- Names and forms: `identifierWords`, `fieldLabel`, `templateName`, `recordTypeOptions`, `fieldInputType`, `fieldInputMode`, `collectionName`.
- Display: `itemSubtitle`, `shortId`, `spacedCode`, `attachmentSizeKb`.
- `BACKUP_EXTENSION`, `joinNeedsAccount`.
- Screen rules: `useConfirm`/`createConfirm`, `syncSettingsReady`, `canRevokeDevice`, `canRevokeWorkload`, `canRemoveAgent`, `canRemoveService`, `serviceOffers`, `codesLeft`, `canTakeCode`, `recoverySeverity`, `staleReasons`, `workloadSeverity`, `syncRetryAt`, `syncShownState`, `ownerDisclosure`, `unlockOffers`, `vaultNameReady`, `pairingRefusal`, `sourceLabel`, mode lists, `SEALED_EXPORT_FORMAT`, `shellTransport`, `useQuickAccessSearch`.
- `pollMs` and `settleMs` are optional.
- Changed: `saveToken` ignores an empty token, `addVault` an empty name, the last agent or service is not removed, and an enrollment's `ready()` follows the step.

## 0.2.0
- Security: the owner queue reads the action `inject-file` with `target` and `overwrite`: a window must show both before it offers to allow it. (audit 021-1)

- Fixed: after a captured login was saved, `useCaptureConfirm` stayed busy, so the next captured login could be neither saved nor dismissed.
- `EngineCommand`: every command of the package's clients as one union, plus `doctor`; `createDoctorClient`, `useDoctor`.
- View controllers and their hooks: `useVaultList`, `useItemForm`, `useTrash`, `useOwnerEvents`, `useBrowsers`, `useItemVersions`, `useItemAttachments`, `useItemAgents`, `useSecretField`, `useCopyAction`, `useHotp`, `useCaptureConfirm`, `quickAccessCommands`, `keepRanked`, `formatTotpCode`, `totpExpiring`.
- `VaultSessionProvider` and `useVaultGuard`. `useVaultSession` also returns `phase` and `activeCapture`, and takes a `clipboard` that it clears on every drop.
- `createSecretClipboard`: `text` is optional and defaults to the page clipboard.
- The generator hides and drops its value when no character class is selected.
- The generator returns `secret`, `usable` and `clearAsk`; `useUnlock` returns `creating`, `deviceOffered`, `mechanism` and `canSubmit`. `MAX_SEPARATOR_CHARS`, `isSecretMode`.
- Controllers and hooks for the sync status, settings, conflicts and devices; the health report and developer scan (`addDevFolder`, `healthRows`); the recovery code, Emergency Kit, backup export, restore and automatic backups (`classifyRecoveryRefusal`); travel mode; device unlock (`deviceUnlockAction`), password change and account defaults; the agent stop, agents, activity, agent pairing and approval card; the workload list; an item's recovery codes; and the sealed and plain exports.
- The join and pairing controllers have `ready()`: whether the current step's required fields are filled.
- New `createSecretReveal` / `useSecretReveal` (a field that words its own refusals and starts masked for each new key), `createTotpReveal` / `useTotpReveal` (a code read on request and dropped after 30 seconds) and `useLatestValue`.
- `createUnlock` takes `needKey`, accepts any host's three vault calls and reads a refusal's `code`.
- `createGenerator` works without `generators`, `kept` and `copyText`, and keeps the guard's words in `errorDetail`.
- `useVaultSearch` takes another host's search and hit shape and reports `error`.
- New headless controllers with their hooks: the vault session, the guard, unlock and create, one-time codes, the generator, search, pairing, join, workload enrollment, the item form, import and the request queues. The app supplies every word and draws every screen.
- `reset` does nothing while `issue` or `pairFinish` is running, so a package or bundle is never lost. Disable Cancel meanwhile.
- A reply that arrives after a lock is dropped, and a poll that changes nothing notifies nobody.
- Tests: the save round trip through `createEngineCall`, a refused save's code, and the 30-second default clear time.

## 0.1.1

- `createSecretClipboard`: a copy still under way when `clearIfOurs` runs (a lock) no longer leaves its secret on the clipboard until the timer. `copySecret` also takes the function that reads the secret, so a lock during the read stops the copy.

## 0.1.0

- First release. Engine clients and view rules for a password vault window, with no copy, theme or components.

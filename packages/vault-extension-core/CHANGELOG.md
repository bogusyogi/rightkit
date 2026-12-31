# Changelog

## 0.5.4

- The `appLocked` view can say `deviceUnlock: false`, so the pop-up offers Touch ID or Windows Hello only when it can be used (`rightkit-vault-native-host` 0.4.1, `rightkit-vault-extension-wasm` 0.1.5).

## 0.5.3

- An offer's timer ends only its own sign-in: it no longer drops a newer one of another origin on the same tab.
- A plain update sends back the login it showed (`rightkit-vault-engine` 0.8.5).
- A user name step is judged again as it is written: a password field that has appeared or changed stops it (`binding_changed`). A password step must still be the same fields of the same form going to the same place.
- Only the value of a known return parameter is left out when an address is judged, and an address over 8192 bytes offers no user name step.
- A sign-in submitted by a script replaces an unanswered one where the person typed or pasted in that form since its last one; a browser without `userActivation` goes by recent trusted events.
- `internal` keeps the held sign-in for another try. Without offers, a `timeout` or an unreachable app drops it, so that it is not queued twice. `rightkit-vault-extension-wasm` 0.1.4.

## 0.5.2

- Where the app cannot tell which login a submitted form means, the pending offer carries `choices` (`{id, title, username, save()}`); `save()` of the offer then saves a new login. A popup that does not draw them offers a new login and changes nothing saved. Needs `rightkit-vault-engine` 0.8.4 for choices; with an older engine there are none. `rightkit-vault-extension-wasm` 0.1.3.
- An answer to a held sign-in (save, pick, dismiss, never) applies only to the one the popup drew: each has a number the popup sends back, and after another submit replaced it the answer is refused with `offer_replaced`. A message without the number is refused the same way. A submit no click or key press preceded no longer replaces an unanswered sign-in (where the browser can tell).
- "Save new" only ever creates a login. A refusal of `not_offered`, `conflict`, `offer_replaced`, `timeout` or `host_unavailable` keeps the held sign-in for another try; a lost host still drops it.

## 0.5.1

- A sign-in that asks for the user name first is filled: after the person's click, a form with one clear user name field and no shown password gets the user name alone, and the password step after it is filled as before. A field counts with `autocomplete="username"`, with `autocomplete="email"` in a form that sends to a sign-in address, or with an unmistakable name and a submit button. Search, newsletter, comment, sign-up and recovery forms are not offered, nor is a page with a password field a person could see or reach (one that is not rendered, has no size, is fully transparent, or is `aria-hidden` with `tabindex="-1"` does not count, and is never filled on this step). The password is not fetched for this step: the name comes from the host's `matches`. The page agent also reports `otherControls` and `address`; a page script built from an earlier version is offered no name step. The same origin, frame, https and form target checks apply. `rightkit-vault-extension-wasm` 0.1.2.

## 0.5.0

- `unlockInApp` asks the app to open the extension with the master password.
- **Breaking:** the extension has its own lock. It keeps the app's session in `storage.session` and tells the app once a minute that its browser still runs. The manifest needs the `storage` and `alarms` permissions. Needs `rightkit-vault-engine` 0.8.0.
- `keepUnlocked` and `setKeepUnlocked` on the pop-up's vault.

## 0.4.0

- The core's declarations (`src/pkg/core.d.ts`) are committed, so a type check compiles nothing; a build whose exports differ from them fails.
- The page's visibility is part of what the core is asked before a fill; `scripts/attack-pages.mjs` holds the test pages.
- Every rule is Rust compiled to WebAssembly (`rightkit-vault-extension-wasm`); TypeScript loads it, passes messages and draws. **Breaking:**
  - An extension's `extension_pages` CSP needs `'wasm-unsafe-eval'` in `script-src`, and `buildExtension` vendors `pkg/core.js` and `pkg/core_bg.wasm`.
  - The rule functions that answer at once need `await loadCore()` first; `startBackground`, `startPopup`, `createPopupVault`, `webCryptoSigner` and `HostClient` load it themselves.
  - The content script only reads facts and writes values: `PageRules` is `startPageAgent`, `pageNotice`, `extensionApi`; `visibleToPerson`, `submitTargetOf`, `capturedPassword` and `originOf` are the background's.
  - Removed `fillLogin`, `fillCard`, `fillAddress`, `fillCode`, `FillWire`, `databaseSignerStore` and the relayed-method lists.
- A page fill's click token names the page load: `gesture` sends `{origin, item_id, document_id, frame_id}` and `fill` adds `document_id`.
- The popup client gains `create`, `recent`, `copy` and `copyGenerated`; a copy is made and later cleared by the app.
- A held sign-in is dropped on a lockdown or a lost host and by its own timer, and a page is no longer left thinking the browser is locked.
- A fill on a page with no sign-in form and exactly one `one-time-code` field writes the current code (`fillCode`), after the app's approval.
- Added `offers` to gesture mode: submitted logins are offered to keep, as the app decides, with `never` for a site; build and policy accept one static capture script and an `_execute_action` shortcut.
- Added `createPopupVault` and the `popup:vault` message: the popup unlocks through the app, searches, shows, reveals, copies, edits and generates; the background relays each request and mints a click token before a secret one.
- **Breaking with a pairing host:** pass `signer: webCryptoSigner()` to `startBackground`. Every request but `hello` and `pair` is then signed, a password fill spends a single-use click token, and the popup has an `unpaired` view with the six digits to compare. `rightkit-vault-native-host` refuses unsigned requests.

## 0.3.2
- Add an opt-in gesture-only controller using one packaged script in the exact user-selected document, with no passive capture or tab-wide lock broadcast. Existing static consumer APIs retain their defaults.
- Gesture consumers omit alarm and badge configuration. Current lock/admission status belongs to the native-host-backed popup, not to a toolbar badge that cannot be kept current without polling. Static consumer behavior is unchanged.
- The build and shared policy now validate gesture-only manifests without a declarative content script. This is source, not published-package or browser proof.

## 0.3.1
- Fix: `codeOnly` dropped the line after a trailing empty `//` comment, so the source bans did not read it. The policy also refuses a manifest with no public key or no Firefox id.
- `extensionApi<T>()` (root and `pageRules`): Firefox's `browser` or Chromium's `chrome`. Additive. Moved from the RightPass extension. Not built.
- `requestTimeoutMs`, `pollMinutes`, `maxMatches`, `maxChoices` and `maxItemIdChars` of `startBackground` are optional and default to the new `BACKGROUND_DEFAULTS` (15000, 0.5, 50, 50, 128), moved from the RightPass extension. Not built.

## 0.3.0

- New `startPopup` with `POPUP_MESSAGES`: the popup's state, actions and refusals as data. A second click on a fill, or on a save or dismiss, is ignored while the first runs; a fill still goes out while a save waits.
- New `pageNotice` (the lock notice mount, in `page.js`) and the `PageRules` type.
- New `./build` export (Node only): `buildExtension`, `checkExtensionDist` and `extensionPolicy`, from the RightPass extension's build script and checks.
- New `startBackground` (the background controller over the browser's ports), `wire` (host requests and the three fills) and `startPageAgent` in the page module.
- A restarted worker announces its first lock state, so the toolbar and pages never keep the state of an earlier worker.
- Page message names no longer carry a product prefix.

## 0.2.0

- New `fill`: the whole fill transaction over ports the extension supplies. Lockdown, tab and place are checked again after the host answers, and the place once more after the last look at the page.
- New `host`: the native host client, and `refusal`: `Refusal` with a code.
- New `page`: the rules of a content script (submit target, visibility, what may be captured). An empty password is never captured.

## Unreleased
Tests: the frame and lockdown checks the RightPass extension app ran from its `test/` folder now run in this package, in `src/frames.test.ts` and `src/lockdown.test.ts` (`pnpm run test`). Checks that repeated existing ones here were dropped, not copied.

## 0.1.0 (unpublished)

New package. Pure rules for the RightPass browser extension (RP-C25, RP-C26, RP-C27, RP-C29, RP-C30, RP-C31, RP-C86). No runtime dependency, no `chrome.*` call, no theme, copy, layout or HTML; the app implements the browser side and renders.

Added:
- `frames`, `lockdown`, `pending`: the rules copied from the RightPass extension (`frames.ts`, `lockdown.ts`, `pending.ts`), with their security comments. Behaviour is unchanged.
- `accounts`: `chooseAccounts(username, offered)` returns every candidate in a stable order and picks one only when exactly one matches; oversized lists are refused, not truncated. `SignInFlows`: the username page then the password page, bound to tab, document and exact origin, expiring after `FLOW_TTL_MS`.
- `forms`: `classifyForm` into sign-in, sign-up, change-password, card, address or none; `isFillTarget` (hidden, disabled, zero-size, off-screen and non-finite fields are never targets); `cardRoleOf` and `addressRoleOf` (a `Map`, so prototype names never match).
- `plan`, `card`, `address`: fill plans from an explicit owner selection, bound to tab, document, frame origin and form. Refused for a submission target on another origin or not https, for mixed shadow and light fields, and for login forms (address). No submit is ever planned. The CVC is planned only when the owner selected it. Previews carry labels, never values.
- `generate`: `policyFor(field)` reads `passwordrules`, `minlength` and `maxlength` (never `pattern`) into a SitePolicy-shaped object. No random generation in this package.
- `pendingSave`: `DocumentSecretStore`, a generated or captured secret held for one document until the owner confirms; `take` hands it over once, `restore` gives it back after a failed save, expiry after `HOLD_TTL_MS`.
- `secret`: `Secret`, which prints and serializes as `[secret]`.
- `siteRules`: the per-site off switch, the owner's opt-in for localhost and private-network origins (exact origin), and a versioned related-origins table with a strict, bounded parser (`parseRelatedTable`). The shipped built-in table (`BUILTIN_RELATED_TABLE`) is empty.

Fixed in review, before any publish:
- `frames`: the ancestor chain is walked by `parentFrameId` from the target up to the top frame. A missing, substituted or cross-origin link is refused as `no_top_frame` or `cross_origin_frame`; the chain is no longer trusted as supplied.
- `plan`: `FillInput` carries the `target` that `checkFillFrame` verified. `guardForm` refuses a binding that names another tab, frame, document or origin (`binding_not_verified`).
- `card`: the combined expiry is always `MM/YY`, even for a four-digit year. The separate year field keeps the owner's value.
- `siteRules`: `.localdomain` and `.box` join the private-network suffixes (`fritz.box`). `.box` is also a public gTLD, so a public `.box` host needs an owner opt-in: a fail-closed error.
- Not changed: `forms` address detection still reads only address, street, postal and country tokens. Name, email and phone tokens are shared with sign-in, sign-up and card forms, so adding them would misclassify those forms.
Tests: `*.test.ts` beside the code, `node:test`, run by `pnpm run test`. Offline and on synthetic data; they include hostile and cross-origin frames, a detached or changed frame, a changed document, and refusals. Not built or run by the author; verification is the integration batch.

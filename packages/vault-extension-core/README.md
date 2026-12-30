# @rightkit/vault-extension-core

Rules and the headless engine of a password-vault browser extension. Every rule is Rust (`rightkit-vault-extension-wasm`) compiled to WebAssembly; the TypeScript loads it, registers listeners, reads and writes the page, and hands the app views to draw. `startBackground(api, options)` (the background controller and the native host wire) and `startPageAgent({ runtime, showBanner })` (the content script's side) drive the browser through the APIs the app passes in; the agent's messages are `PAGE_MESSAGES`. No runtime dependency. The package mounts one thing, the lock notice on a page (`pageNotice`), with the text and style the app gives. Every string the owner sees is supplied by the app. The app keeps the popup's markup, the copy, the styling and the configuration (host name, limits, badge text).

| Item | Value |
|---|---|
| Where it runs | Rules: background and popup (WebAssembly). Content script: DOM reading and writing only |
| Extension CSP | `script-src` needs `'wasm-unsafe-eval'` |
| Loading | `startBackground`, `startPopup`, `createPopupVault`, `webCryptoSigner`, `HostClient` load it; other calls need `await loadCore()` |
| Runtime dependency | None |
| Built-in related-origin table | Empty (see `siteRules`) |
| License | MIT OR Apache-2.0 |

## Entry points

Everything is exported from `@rightkit/vault-extension-core`.

| Module | What it decides |
|---|---|
| `frames` | `proposeOrigin` (https, no userinfo, no IP literal), `checkFillFrame` (top frame, or a same-origin chain to it), `frameChanged` (the check made just before a secret is written), `tabAgreesWithTop`, `proposeUpdate`, `validCaptureFields` |
| `lockdown` | The lockdown state machine: `next`, `guard` (only a fresh `open` lets an operation start), `unchanged`, `parseReply` |
| `pending` | `PendingStore`: a captured login, memory only, one origin, expiring |
| `pendingSave` | `DocumentSecretStore`: a generated or captured secret held for one document until the owner confirms (`take`), restored after a failed save (`restore`), dropped on navigation or expiry |
| `secret` | `Secret`: a value that prints and serializes as `[secret]`; `reveal()` is the only way out |
| `accounts` | `chooseAccounts(username, offered)`: every candidate in a stable order, a pick only when exactly one matches. `SignInFlows`: username page then password page, bound to tab, document and exact origin, expiring |
| `forms` | `classifyForm(fields, viewport)` into `sign-in`, `sign-up`, `change-password`, `card`, `address` or `none`; `isFillTarget` (hidden, disabled, zero-size, off-screen and non-finite fields are never targets); `cardRoleOf`, `addressRoleOf` |
| `login` | `parsePageReport` (a page's description, checked by type and size), `chooseLogin` (the sign-in or change-password form, its one password field and the user name field before it), `formOfKind` (a card or identity fill needs a form of that kind), `planOnPage` (the first form that accepts the plan, still the same place), `usernameKeyFor`, `userNameKeyOnPage` (a password in no form takes its user name from the page in document order; the report carries `documentOrder`) |
| `plan` | `checkBinding`, `guardForm`, `bindingUnchanged`: the place a plan is made for, compared member by member before use |
| `card` | `planCardFill(input, selection, labels)`: a card fill plan from the owner's selection. The CVC only when `cvcSelected` |
| `address` | `planAddressFill(input, selection, labels)`: an address and identity fill from the owner's profile. Only address tokens map to a value |
| `generate` | `policyFor(field)`: reads `passwordrules`, `minlength` and `maxlength` (never `pattern`) into a `SitePolicy` (`min_length`, `max_length`, `allowed_symbols`, `require_lower`, `require_upper`, `require_digits`, `require_symbols`) |
| `siteRules` | Per-site off switch (`disableSite`, `enableSite`), owner opt-in for localhost and private-network origins (`optInOrigin`, `withdrawOptIn`), `siteVerdict`, and the related-origins table: `parseRelatedTable` (strict, versioned, bounded), `relatedOrigins`, `BUILTIN_RELATED_TABLE` (empty) |
| `pageJudge` | `visibleToPerson`, `originOf`, `submitTargetOf`, `capturedPassword`, `judgeCapture`, `pageExpectations`: what the page's facts mean, in the background |
| `page` | `PAGE_MESSAGES`, `startPageAgent`: the content script's side (facts, writes of what was judged, submit report, lock notice), `pageNotice`: the lock notice itself as its `showBanner` (closed shadow root, the app's text and style), and the `PageRules` type of what a content script reaches. No runtime import, so it can be built into a classic script |
| `wire` | The native host's request bodies and non-secret replies |
| `background` | `startBackground(api, options)`: the host port, the lockdown state on the toolbar and pages, popup and page messages, capture and save |
| `popup` | `startPopup(api, options)`: the popup's views as data, one request per click, and `POPUP_MESSAGES` |
| `./build` | Node only: `buildExtension`, `checkExtensionDist` and `extensionPolicy` for an app's compiled extension |

## Rules that hold everywhere

- A fill plan lists field writes only. It never plans a submit.
- A plan is refused when the form's submission target is another origin or not https. An IP literal, userinfo or a malformed target is refused too.
- A plan is made only for the frame `checkFillFrame` verified: the binding must name the same tab, frame, document and origin, or the plan is refused (`binding_not_verified`). Before a write the app compares the binding again with `bindingUnchanged`; any difference means the place changed.
- Hidden, disabled, zero-size and off-screen fields are never targets. A form that mixes open-shadow-root and light-DOM fields is refused.
- Values are `Secret`s in plans. Previews carry field keys and labels only.
- A login, sign-up or change-password form never receives an address or card plan.
- The `pattern` attribute of a page is never read or run.

## Not in this package

- Random password generation. The package decides what a generated secret must satisfy (`policyFor`); the generator and its randomness belong to the vault, under its own review.
- The vault's `SitePolicy` type. The field names follow the list above; the vault owns the type and its `allowed_symbols` representation (a string of permitted symbol characters here).
- Locale-specific address formats. The package maps autocomplete tokens to profile roles and writes the values as given.

## Example

```ts
import { checkFillFrame, classifyForm, planCardFill } from "@rightkit/vault-extension-core";

// top and target come from the browser's own frame reports; the app fills the plan's steps one by one.
const frame = checkFillFrame(top, target, ancestors);
if (frame.ok) {
  const verdict = planCardFill({ binding, target: frame.target, fields, viewport }, selection, labels);
  // on ok: the app shows verdict.plan.preview, then writes each step after bindingUnchanged() holds
}
```

## Tests

`pnpm run test` builds the WebAssembly, compiles `src/*.test.ts` to `dist/test` and runs `node:test` on it; `pnpm run test:browser` loads a built extension in Chromium. Building needs the `wasm32-unknown-unknown` target and the `wasm-bindgen` CLI of the version `Cargo.lock` pins. The tests are offline and use synthetic data only. They prove refusals as well as success: hostile and cross-origin frames, a detached or changed frame, a changed document, a navigation, a submit target on another origin, a hidden or zero-size trap field, a CVC the owner did not select, and a secret that does not print.

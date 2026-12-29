# Changelog

## 0.4.0

- Share the web and session types from rightkit-remote-gateway 0.4 with its hosts.

## 0.3.0

- **Breaking:** built on `rightkit-remote-gateway` 0.3; `agent_tools::run` takes its `Settings`.

## 0.2.0

- Additive, moved from a host, not compiled: `cli::{BrowserCli, run, REQUEST_GIVE_UP, LOGIN_GIVE_UP}`, the `browser` command itself.
- Security: `browser.do` reads what has the focus before a key press and asks for a Space on anything but a text field, naming it (`focus_of`, `PageFocus`). Not compiled. (audit 022-3)
- **Breaking:** `agent_tools::run` returns `None` for a call that names no browser tool, so a host can pass it on; written, not compiled.
- `cli`: the browser command line (arguments as requests and the owner waits), from the app; written, not compiled.
- `Browser::phone_call` (a paired phone's `browser.*` requests), from the app; written, not compiled.
- **Security:** an address is checked against the approved sites by the host the browser opens. `https://evil.example\@good.example/` passed as `good.example` and opened `evil.example`. The saved-login check reads the page address the same way. Not compiled. (audit 022-1)
- **Breaking:** requires `rightkit-remote-gateway` 0.2; its `Settings` and `clean_site` are in the public API.
Written, not compiled. Needs `rightkit-remote-gateway` 0.2.0.

- `agent_tools::run`: the `browser.*` tools over this crate's browser, with the gate, the owner's approval for a press that may send, buy, publish or delete, and the refusal of sensitive input. `agent_tools::verify_fill_target`.
- `agent_tools::SessionBrowser`: this browser as the gateway's saved-login and payment fill sees it.

## 0.1.3

Additive (Prana VLT-2). Written, not compiled. Needs `rightkit-browser` 0.3.16.

- `Driver::fill_secret_bound` and `Browser::fill_secret_bound`: the typed fill bound to the page address, the form's resolved submit address and the navigation revision (`epoch`) the vault verified, through `BrowserPage::fill_secret_bound`. `fill_secret` is unchanged.
- Takeover: `Driver::takeover_begin` waits for every model-facing call in flight (`observe`, `act`, `node`, `goto`, both fills) and then refuses all new ones with `takeover_active` until `takeover_resume`; `describe_json` answers `{"takeover": true}` meanwhile, and the owner's `frame` and `input` stay open. The returned `QuiesceReport` states only what this crate can acknowledge (input fenced, model observation stopped); capture exclusion is the host's. `takeover_return_check(sites)` closes extra tabs and reports whether the page is on an approved `https` site, reading the address only. `takeover_resume` is for the host to call after the vault's full return check passed. `stop` and `start` clear the state.
- `Driver::set_strict_destinations` (default off, read at the next `start`): holds a script or worker script with a host to the approved sites, like a connection. Images, styles and fonts are unchanged.
- No default behaviour changed.

## 0.1.2

- `browser` feature: `chromiumoxide` dropped from the feature and the target table (no source used it). `rightkit-browser` 0.3.12 with `secret-fill`, so `BrowserPage::fill_secret` is available to sessions. Requirements: `rightkit-owner-approvals` 0.1.3, `rightkit-remote-gateway` 0.1.4. Not compiled.

## 0.1.1

- Ships the change below, made after 0.1.0 was published, under a new version so the repository never differs from the published 0.1.0 (#1572).
- The chat text it relays is masked by `rightkit_remote_gateway::redact` (the gateway core's redaction, unchanged) instead of `rightkit_owner_approvals::redact`, which moved. No behaviour change.

## Unreleased

- The product name comes from the app host (`rightkit_app_host::AppHost::product_name`, default `RightKit`) in the "runs <name> as root" and "<name> Settings, agentBrowser" refusals (they said "the app" / "the app's settings") and in the thread names (`<name lower case>-browser`, `<name lower case>-browser-watch`; they were `rightkit-browser...`).
- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (pulse-core browser/*).

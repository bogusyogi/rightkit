# @rightkit/media-gen-ui

Media-generation logic, hooks and data over a host-supplied engine client: job state and retry,
approvals and upload consent, model, route, price and spend rules, recipes, templates and production.
The screens, styles, wording of the panels and icons belong to the host application.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.4.0 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/media-gen-ui` | Every logic module whose exported names do not collide (generated barrel). |
| `@rightkit/media-gen-ui/<path>` | The subpaths listed in `package.json` `exports`, for modules that are not in the barrel. |

## Peer dependencies

`react`, `react-dom`

## What the host supplies

The package holds panels, not an app. The window, navigation, onboarding, settings screens, legal
documents, licence and update flows, and the browser preview are the host's (use
`@rightkit/react-shell`, `@rightkit/onboarding`, `@rightkit/settings-ui`, `@rightkit/legal-ui`,
`@rightkit/license` and `@rightkit/app-update` for them). Call these once at startup, before
rendering:

| Call | What it sets |
|---|---|
| `setMediaGenClient(client)` | The engine transport: `request(method, params)`, `approveDraft(...)`, `assetUrl(path)`, `isDesktop()`. Default: `tauriClient` (the `engine_request` and `approve_draft` Tauri commands, `convertFileSrc`). A browser preview or test harness passes its own; the package ships no mock. |
| `setHostAppName(name)` | The product name in user-facing copy (default `"App"`). |
| `setHostBrands(brands)` | The brand codes, names and descriptors for the brand pickers and gallery labels (default none). Register the same brands with the engine (`rightkit-prompt-recipes` `brands::set_brands`, `rightkit-media-gen` `gallery::set_brand_catalog`). |

Screens that link elsewhere use a `ViewId` or a settings section id (`lib/nav`).

## Engine

The logic speaks the JSON commands of `rightkit-media-gen` (`generate`, `job.*`, `media.*`,
`library.search`, `asset.*`, `spend.*`), `rightkit-prompt-recipes` with feature `commands`
(`studio.recipes.*`, `studio.catalog.*`, `studio.characters.*`, `studio.video_templates.*`),
`rightkit-media-gen-models` and `rightkit-remote-compute` (`studio.models.*`) and
`rightkit-media-pipeline` (`studio.production.*`, pipelines).

## Host contract

Hosts bundle this package with Vite (the build keeps extensionless relative imports). It ships no
stylesheet. A host renders its own screens inside `AppStateProvider` (`lib/app-state`) and the
`@rightkit/react-shell` confirm provider (`lib/confirm`).

Not in the root barrel (import them by subpath): `lib/model-management`, `lib/production-stack-builders`,
`views/rentals-logic`, `views/template-swap-logic`, `views/panels/character-lock`,
`views/panels/video-quality`.

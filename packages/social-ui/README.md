# @rightkit/social-ui

The data layer of a social media management app: types, engine protocol and mapping, hooks and the shell seam. Screens stay in each app.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.1.0 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/social-ui` | Data layer, hooks, shell seam and the app-name setters. No screens, components or mock data. |
| `@rightkit/social-ui/data`, `/data/source` | Data source selection (mock data only behind the dev/QA guard). |

## Peer dependencies

`react`

## Product name

User-facing copy reads the product name from `hostAppName()` (default `"App"`). Call
`setHostAppName("Your App")` (exported from the root and from `appName`) once at startup, before
rendering.

## Host contract

Hosts bundle this package with Vite (the build keeps extensionless relative imports and asset imports
such as `?raw`). Tailwind hosts add `node_modules/@rightkit/social-ui/dist/**/*.js` to their content globs.

## Testing

```sh
pnpm --dir packages/social-ui test
```

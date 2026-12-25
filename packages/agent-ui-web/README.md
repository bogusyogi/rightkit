# @rightkit/agent-ui-web

Rules, state and daemon connection for a browser client of a coding-agent daemon. The host draws the screens.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.2.0 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/agent-ui-web` | Every module whose exported names do not collide (generated barrel). |
| `@rightkit/agent-ui-web/appName` | `setHostAppName`, `hostAppName`. |
| `@rightkit/agent-ui-web/offlineShell.js` | Classic script for a service worker; defines `serveOfflineShell`. Serve the file and load it with `importScripts()`. |

## Peer dependencies

`react`, `react-dom`

## Product name

User-facing copy reads the product name from `hostAppName()` (default `"App"`). Call
`setHostAppName("Your App")` (exported from the root and from `appName`) once at startup, before
rendering.

## Host contract

Hosts bundle this package with Vite (the build keeps extensionless relative imports and asset imports
such as `?raw`). Tailwind hosts add `node_modules/@rightkit/agent-ui-web/dist/**/*.js` to their content globs.

## Testing

```sh
pnpm --dir packages/agent-ui-web test
```

# @rightkit/agent-ui-approvals

Headless agent approval queue, approval card model and agent settings model. The app draws the screens.

| Item | Value |
|---|---|
| Where it runs | App webview UI (React) |
| Version | 0.3.0 |
| License | MIT OR Apache-2.0 |

## Entry points

| Import | Contents |
|---|---|
| `@rightkit/agent-ui-approvals` | Every module whose exported names do not collide (generated barrel). |

## Depends on

`@tauri-apps/api`

## Peer dependencies

`@rightkit/mail-ui`, `@rightkit/platform-ui`, `@rightkit/settings-ui`, `react`

## Product name

User-facing copy reads the product name from `hostAppName()` (default `"App"`). Call
`setHostAppName("Your App")` (exported from the root and from `appName`) once at startup, before
rendering.

## Host contract

Hosts bundle this package with Vite (the build keeps extensionless relative imports). Tailwind hosts add `node_modules/@rightkit/agent-ui-approvals/dist/**/*.js` to their content globs.

## Testing

```sh
pnpm --dir packages/agent-ui-approvals test
```

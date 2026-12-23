# Changelog

## 0.1.1

- New subpaths for the Markdown parser, diff parser, input helpers, transcript window, link rule and the daemon and session contexts, so a host can render its own screens.
- Every input and icon button has an accessible name; keyboard focus is visible; motion stops under `prefers-reduced-motion`.
- `App` takes `daemonUrl` and `token` from the host. The client no longer reads `VITE_RIGHTKIT_DAEMON_*` or `window.__CR_TOKEN`.
- Daemon calls time out after 30 s (`daemonFetch`); streams are exempt.
- Sending is held while a turn is running; a stream event that fails to apply is logged by error name.
- More protocol events are typed and shown; a finished turn no longer adds a transcript line.
- New entry points: `./App`, `./appName`, `./App.css`, `./Markdown.css`.

## 0.1.0

- First release. Browser client for a coding-agent daemon: transcript, input bar, diff, model and usage panels.

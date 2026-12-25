# Changelog

## 0.2.1 (unpublished)

- Fixed, not tested: `offlineShell.js` deleted every cache of the origin but its own. It now drops only older versions of its own store (the same name, another trailing number) and reads only its own.
- A relative image or link name with ":" before its first slash (`12:30.png`) is refused; write `./12:30.png`.
- **Security:** `safeLinkHref` now owns the link policy for `@rightkit/doc-render` too: it judges an address with entities decoded, and takes the `allowTel` and `allowRelative` options. `safeImageHref` is here too, under the same rule. No new dependency. Not compiled.

## 0.2.0
- New subpath `components/transcriptRules` (`messageBody`, `approvalToolCallId`) and `diffLineMarker` in `components/diffParse`, moved from a host. Not compiled.

- `markdownParser` exports `listItems`: a list block split back into its items. Not compiled.
- New subpath `components/useComposer`: the command list, draft and images, slash command or message on submit, and a failed draft given back. The host passes `listCommands` and `runCommand`, from its daemon's generated client. Not compiled.
- After the stream asked for a resync, the events and approvals missed were skipped, and the next one could be lost too. They are now read from the daemon's log before the stream resumes. Not compiled.
- An answer could appear twice when a notice was added under it while it was being written. It now stays one row, and text before a tool call keeps its own. Not compiled.
- The answer did not appear while it was being written, and a stored event could be lost after a live one. Live events are now shown without moving the resume position. Not compiled.
- Added `useTranscriptSearch`, `matchingMessageIds`, `stepMatch`, `matchCommands`, `filesToAttachments`, `imageFilesFromClipboard`, `visibleDiffLines` and `gutterNumber`.
- Added `offlineShell.js`, a service worker script that caches the shell the host names, the static files its fallback page names, and never a daemon call.
- `send` rejects with `UnconfirmedMessageError` when the daemon refuses or does not answer. A repeat keeps its nonce unless the daemon did nothing with the message, and `lateNonce` names one the feed shows after all.
- Breaking: `components/UsagePanel` is gone; the host draws it. `contexts/usage` holds `UsageState`, `EMPTY_USAGE` and `totalTokens`.
- Breaking: removed `commandActionKind` and `CommandResult` from `components/inputBarHelpers`; use `runCommand` from `@rightkit/agent-ui-core/lib/daemon`.
- **Breaking:** the screens an app draws itself are gone, with their class, look and label props and their subpaths; the hooks, rules and types behind them stay. Lines below that announce such props no longer apply.
- `./styles.css` and the unpublished dev host are gone with the client's page.
- New subpaths for the Markdown parser, diff parser, input helpers, transcript window, link rule and the daemon and session contexts, so a host can render its own screens.
- Every input and icon button has an accessible name; keyboard focus is visible; motion stops under `prefers-reduced-motion`.
- `App` takes `daemonUrl` and `token` from the host. The client no longer reads `VITE_RIGHTKIT_DAEMON_*` or `window.__CR_TOKEN`.
- Daemon calls time out after 30 s (`daemonFetch`); streams are exempt.
- Sending is held while a turn is running; a stream event that fails to apply is logged by error name.
- More protocol events are typed and shown; a finished turn no longer adds a transcript line.
- New entry point: `./appName`.

## 0.1.0

- First release. Browser client for a coding-agent daemon: transcript, input bar, diff, model and usage panels.

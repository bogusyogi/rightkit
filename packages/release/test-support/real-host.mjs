// The one switch for tests that act on this computer and not only on their own scratch folders: the installed RustRight broker,
// launchctl, osascript, hdiutil, the installed Legion, real gate builds. Off by default: such a test is reported skipped with the
// effect it would have had. Use it as node:test's own option: `{ skip: needsRealHost("starts ...") }`, or with a platform skip:
// `{ skip: POSIX || needsRealHost("starts ...") }`. A hook or top-level statement with the effect checks `realHost` itself.
// Not shipped: lives under test-support/.
export const REAL_HOST_ENV = "RIGHTKIT_TEST_REAL_HOST";

export const realHost = process.env[REAL_HOST_ENV] === "1";

export const needsRealHost = (effect) => (realHost ? false : `${effect} (set ${REAL_HOST_ENV}=1 to run)`);

// On a Mac, a spawned doctor or build admission of a mac target asks /bin/launchctl and /usr/bin/security which signing session
// this is, and under SSH it asks the real signing agent. No variable replaces that probe in a child process. Elsewhere it never runs.
export const NEEDS_MAC_SESSION = process.platform === "darwin" && needsRealHost("probes this Mac's signing session with launchctl and the login keychain");

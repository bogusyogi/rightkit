#!/usr/bin/env node
// Retired (Adrian, 2026-12-17 and 2026-12-20): RightKit registers no agent hook; Legion owns agent enforcement. This entry stays only so a stale
// registration in an old checkout allows every command instead of failing it. `rightkit-gate install-hook` removes the registration, and the
// `rightkit-hooks-retired` app check fails while one is committed.
process.stdin.resume();
process.stdin.on("data", () => {});
process.stdin.on("end", () => process.stdout.write("{}\n"));

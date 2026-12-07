# Where this pack lives

Committed to RightKit on 7 December 2026, unchanged, at Adrian's request, so that it is tracked in a repository and not only passed around as a zip. `SHA256SUMS.txt` still verifies every file.

Two lines in it are now out of date because of this commit: `README.md` and `DECISIONS-FOR-ADRIAN.md` say the pack is not in any repository. They are left as written so the checksums hold.

It stays out of RustRight because that repository is public and its handoff forbids private history there.

It is the strip-down audit that RustRight's handoff item 3 waits for. The release agent works from this copy. Its checkpoint 0 re-checks every claim against RightKit at current head; since the pack was checked at `d2e5eae`, `snapshot-check.mjs` and `rightkit-versions.json` have changed in `packages/release`.

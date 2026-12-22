# @rightkit/waitlist-worker npm consumer (npm.@rightkit/waitlist-worker)

Packed-archive consumer for `@rightkit/waitlist-worker` 0.1.1 (the workspace version). The unit is installed only from the sealed `file:` archive; the reviewed closure pins nothing beyond the archive. Declared-only dependencies: none.

Surface (exact `exports` keys): `.`.

Scenarios (2). First: the installed manifest is the reviewed package and its export keys match; the root entry imports and exposes `createWaitlistWorker`, `isValidEmail`, `isOriginAllowed`, `hashIp`. Second: a worker over in-memory stores gives every documented answer, keeps no raw IP address, still saves a signup when the rate-limit store fails, and answers `server_error` when the signup store fails.

Required environment: `RIGHTKIT_CONSUMER_ARTIFACT`, `RIGHTKIT_CONSUMER_ARTIFACT_SHA256`, `RIGHTKIT_CONSUMER_EXPECTED_VERSION` and `RIGHTKIT_CONSUMER_RESOLUTION` (`packed` or `fetched`). `provenance.mjs` is the shared byte-identical helper that binds every installed file to the supplied archive. No network, no credentials. Output is one JSON line; `nativeHostQualified` is always false.

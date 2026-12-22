# @rightkit/vault-extension-core npm consumer (npm.@rightkit/vault-extension-core)

Packed-archive consumer for `@rightkit/vault-extension-core` 0.1.0. The unit is installed only from the sealed `file:` archive. It has no runtime dependencies and no peers, so the consumer manifest declares none.

What it proves, with made-up values: a site's password rules, with conflicting limits refused; account choice, which never picks among several; the lock state, which is unconfirmed when the host is lost or its reply disagrees with itself; the capture limits.

What it does not prove: A browser and an extension are not run. The package's own tests cover forms, frames, cards and addresses.

Required environment: `RIGHTKIT_CONSUMER_ARTIFACT`, `RIGHTKIT_CONSUMER_ARTIFACT_SHA256`, `RIGHTKIT_CONSUMER_EXPECTED_VERSION` and `RIGHTKIT_CONSUMER_RESOLUTION` (`packed` or `fetched`). The runner provides them. `provenance.mjs` is the shared byte-identical helper.

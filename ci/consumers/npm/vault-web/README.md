# @rightkit/vault-web npm consumer (npm.@rightkit/vault-web)

Packed-archive consumer for `@rightkit/vault-web` 0.1.0. The unit is installed only from the sealed `file:` archive. It has no runtime dependencies and no peers, so the consumer manifest declares none.

What it proves, with made-up values: item kinds and the format name; the key derivation limits, with a request the browser cannot pay refused; an empty ciphertext store over the memory backend.

What it does not prove: A browser, a worker, IndexedDB and the wasm core are not run. The package's own tests cover the store and the worker protocol.

Required environment: `RIGHTKIT_CONSUMER_ARTIFACT`, `RIGHTKIT_CONSUMER_ARTIFACT_SHA256`, `RIGHTKIT_CONSUMER_EXPECTED_VERSION` and `RIGHTKIT_CONSUMER_RESOLUTION` (`packed` or `fetched`). The runner provides them. `provenance.mjs` is the shared byte-identical helper.

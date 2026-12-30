# Windows PRF and largeBlob: what to capture on the Dell

The plugin does not implement either: `webauthnplugin.h` declares the decoded fields but not their bytes. Capture with a test relying party and made-up accounts only, on a throwaway build that is never packaged or shipped.

## Setup
1. In that build only, add `2: ["hmac-secret"]` (key 2, `extensions`) to `plugin::response::authenticator_info`; repeat with `["hmac-secret", "prf"]` and `["prf"]`. Note which makes Windows offer PRF at all.
2. In `plugin::win::com::run`, after `read_operation`, write `encoded_request` (hex) to a file.
3. From a test page: create with `prf: {}`, create with `prf.eval.first` = the ASCII bytes `capture-salt-one`, get with `eval.first` and `eval.second` = `capture-salt-two`, get with `evalByCredential`. The same for `largeBlob` (support, write `capture-blob`, read).

## Record for each request
- The keys of the CTAP extensions map (makeCredential key 6, getAssertion key 4) and each value's CBOR type and length.
- From `WebAuthNDecodeGetAssertionRequest`: `cbHmacSecretSaltValues` and its bytes; whether `pHmacSaltExtension` is set; `dwPinProtocol`. From the makeCredential decode: `lPrfExt`, `lHmacSecretExt`, `pHmacSecretMcExtension`, `dwLargeBlobSupport`; for assertions also `dwCredLargeBlobOperation`, `cbCredLargeBlobCompressed`.
- Whether the salt bytes are `capture-salt-one` itself or `SHA-256("WebAuthn PRF" || 0x00 || "capture-salt-one")`, or are encrypted (then which key agreement the platform expects).

## Then find out the answer shape
Return a fixed 32-byte (and 64-byte) pattern each way and see what the page receives: in the authenticator data extensions (raw or encrypted), or through `WebAuthNEncodeGetAssertionResponse` with `pHmacSecret`, and for creation `bPrfEnabled`. Record the response bytes the page accepts.

The engine wire (`plugin::engine`) carries no salts today; it changes once the above is known.

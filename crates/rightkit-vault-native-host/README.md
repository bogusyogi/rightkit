# rightkit-vault-native-host

Browser native-messaging host for the Right Suite password vault (RightPass W2-06). Staged outside the workspace; move to `crates/` when registered. Path dependencies are absolute until then.

## Protocol

Frames: 4-byte native-endian length, then UTF-8 JSON. Inbound cap 64 KiB, outbound 256 KiB. An empty, oversize or truncated frame ends the process (no resynchronising); the oversize body is never read.

Requests are `{v:1,id,method,params}`; methods: `hello`, `status`, `matches`, `fill`, `capture`. Unknown fields and methods are refused. See `src/protocol.rs` for the table.

## What it refuses

* A caller not named by the host manifests next to the executable (`com.rightpass.vault.json` `allowed_origins`, `com.rightpass.vault.firefox.json` `allowed_extensions`); wildcards or malformed ids make the manifest bad; an empty list admits nobody; ids are per browser family.
* Any page that is not the top frame (`frame_id` 0, `origin == top_origin`), or an origin the strict `WebBinding` matcher refuses (http, userinfo, IP literal, look-alike, mixed script).
* A fill by item id alone: the item must be in the engine's matches for the page AND pass the host's own `WebBinding::decide` from its saved origins. Only `password` is revealed.
* Any broker method outside `upstream::ALLOWED_METHODS`. No list, reveal-by-id, save, delete, lock or unlock is exposed.
* Echoing engine text: errors are fixed codes.

## Engine identity

The broker connection uses `Client::connect_expecting` with the engine as the sibling `rightpass-engine[.exe]`; suite overrides are ignored.

## Limits (be honest)

* The command line naming the extension is an assertion by whoever spawned the host; any same-user process can spawn it with any argv. The allowlist stops misconfiguration and other extensions, not a local attacker. The real gates are the broker's signed-caller check on the host binary and the engine's lock and approval policy.
* JS and serde strings are zeroized on a best-effort basis only (reply and request buffers are; intermediate `Value` trees are not).
* Needs the broker change in the work-order report (`rp-extension` method list, `vault.capture`).

# rightkit-vault-native-host

Browser native-messaging host for the Right Suite password vault (RightPass W2-06). Staged outside the workspace; move to `crates/` when registered. Path dependencies are absolute until then.

## Protocol

Frames: 4-byte native-endian length, then UTF-8 JSON. Inbound cap 64 KiB, outbound 256 KiB. An empty, oversize or truncated frame ends the process (no resynchronising); the oversize body is never read.

Requests are `{v:1,id,method,params}`; methods: `hello`, `status`, `matches`, `fill`, `capture`, `lockdown`. Unknown fields and methods are refused. See `src/protocol.rs` for the table.

## Lockdown (0.1.1)

`lockdown` (no params) asks the engine whether an agent session is active and returns exactly the engine's `{locked, agent_sessions, epoch}`. The host names no product: the local service, the `hello` app label and the method come from the host manifests, an optional key in either of them:

```json
"rightkit_lockdown": { "service": "<local service>", "app": "<hello label>", "method": "<method>" }
```

Each name is 1 to 64 of letters, digits, `.`, `_`, `-`; the method may not be one of the vault methods the host already calls; two manifests that both set it must agree; anything else makes the manifest bad (the host exits, like a bad allowlist). With the key absent the host cannot ask. It uses its own connection to the same sibling engine, verified the same way.

It fails closed: no key, an engine that is absent, unverified or refuses, a timeout, or an answer that is not exactly the three fields (`locked` a bool, `agent_sessions` a u32, `epoch` an integer below 2^53, `locked` equal to `agent_sessions > 0`) gives `ok` with `{locked: true, agent_sessions: 0, epoch: 0}`. Only a whole, consistent engine answer can say `locked: false`.

`fill` now sends the page origin as `url` in the `vault.reveal` call, so an engine that limits the extension's reveal to a login the page matches can check it.

## What it refuses

* A caller not named by the host manifests next to the executable (`com.rightpass.vault.json` `allowed_origins`, `com.rightpass.vault.firefox.json` `allowed_extensions`); wildcards or malformed ids make the manifest bad; an empty list admits nobody; ids are per browser family.
* Any page that is not the top frame (`frame_id` 0, `origin == top_origin`). A same-origin subframe is not served: the host is told only a frame id and two origins, so it cannot see the ancestor chain that makes such a frame safe, and the extension's claim is not a substitute, or an origin the strict `WebBinding` matcher refuses (http, userinfo, IP literal, look-alike, mixed script).
* A fill by item id alone: the item must be in the engine's matches for the page AND pass the host's own `WebBinding::decide` from its saved origins. Only `password` is revealed.
* Any broker method outside `upstream::ALLOWED_METHODS`. No list, reveal-by-id, save, delete, lock or unlock is exposed.
* Echoing engine text: errors are fixed codes.

## Engine identity

The broker connection uses `Client::connect_expecting` with the engine as the sibling `rightpass-engine[.exe]`; suite overrides are ignored.

## Limits (be honest)

* The command line naming the extension is an assertion by whoever spawned the host; any same-user process can spawn it with any argv. The allowlist stops misconfiguration and other extensions, not a local attacker. The real gates are the broker's signed-caller check on the host binary and the engine's lock and approval policy.
* JS and serde strings are zeroized on a best-effort basis only (reply and request buffers are; intermediate `Value` trees are not).
* Needs a broker that serves the `rp-extension` label: `rightkit-password-vault` 0.2.3 `BrokerConfig::extension_app` (`EXTENSION_METHODS`: `vault.status`, `vault.matches`, `vault.reveal`, `vault.capture`). The engine must limit `vault.reveal` on that label to the `password` of a login the `url` matches; 0.2.3 does.
* `lockdown` needs a service that answers it; the host manifests name which (see Lockdown).

# rightkit-vault-native-host

Browser native-messaging host for a `rightkit-password-vault` engine: one admitted extension on standard input and output, one verified engine behind it.

## Protocol

Frames: 4-byte native-endian length, then UTF-8 JSON. Inbound cap 64 KiB, outbound 256 KiB. An empty, oversize or truncated frame ends the process (no resynchronising); the oversize body is never read.

Requests are `{v:1,id,method,params}`; methods: `hello`, `status`, `matches`, `fill`, `totp`, `profiles`, `profile_fill`, `generate`, `capture`, `lockdown`. Unknown fields and methods are refused. See `src/protocol.rs` for the table.

## Lockdown (0.1.1)

`lockdown` (no params) asks the engine whether an agent session is active and returns exactly the engine's `{locked, agent_sessions, epoch}`. The local service, the `hello` app label and the method come from the host manifests, an optional key in either of them:

```json
"rightkit_lockdown": { "service": "<local service>", "app": "<hello label>", "method": "<method>" }
```

Each name is 1 to 64 of letters, digits, `.`, `_`, `-`; the method may not be one of the vault methods the host already calls; two manifests that both set it must agree; anything else makes the manifest bad (the host exits, like a bad allowlist). With the key absent the host cannot ask. It uses its own connection to the same sibling engine, verified the same way.

It fails closed: no key, an engine that is absent, unverified or refuses, a timeout, or an answer that is not exactly the three fields (`locked` a bool, `agent_sessions` a u32, `epoch` an integer below 2^53, `locked` equal to `agent_sessions > 0`) gives `ok` with `{locked: true, agent_sessions: 0, epoch: 0}`. Only a whole, consistent engine answer can say `locked: false`.

`fill` now sends the page origin as `url` in the `vault.reveal` call, so an engine that limits the extension's reveal to a login the page matches can check it.

## Registration (`register` module)

A browser finds the host through a per-user manifest it reads from its own folder. `register::install` writes one copy of the bundled manifests per browser, with only `path` replaced by the host executable (parsed and serialised with serde_json; `rightkit_lockdown` is kept). `register::uninstall` and `register::status` act only on an entry whose `name` is the host name and whose `path` is the given host path; anything else is left and reported.

* Source: a folder holding the bundled manifests `<host_name>.json` and/or `<host_name>.firefox.json` (`identity::chromium_manifest_file` / `identity::firefox_manifest_file`). Both checks (allowlist, lockdown) run before anything is written. A wildcard, a placeholder id, an empty allowlist or a bad manifest writes nothing. Neither file present is an error.
* Host: an absolute path to an existing regular file.
* Places, per user only: macOS under `Application Support` (`Google/Chrome`, `Chromium`, `BraveSoftware/Brave-Browser`, `Microsoft Edge`, `Mozilla`), Linux under `~/.config` and `~/.mozilla/native-messaging-hosts`, and on Windows a caller-given folder plus `HKCU\Software\<vendor>\NativeMessagingHosts\<name>` default values. On Windows the Firefox file is `<name>.firefox.json`.
* A browser whose profile folder is absent (macOS, Linux) is reported as `Skipped`; its profile folder is never created.
* Writes are atomic (temporary file in the same folder, then rename; mode 0644 on Unix). A target that is a symbolic link is refused.
* `Locations::current_user()` gives the real folders; tests pass temporary ones.

## Command line (`register::command_line`)

For a package or an install script with no bundled manifests. Call `run(&Registration { host_name, description, lockdown }, args)` from an executable:

```text
--host <absolute path> [--chrome-id <id>]... [--firefox-id <id>]
[--host <absolute path>] --uninstall
--host <absolute path> --status
```

`parse` and `execute` are the typed halves. Unlike `register::install`, it creates the browser folders, replaces or removes the entry of the host name whatever it pointed at, removes a family it was given no id for, and writes `<name>.json` and `<name>.firefox.json` beside the resolved host (that folder must be writable). On Unix the path may use only letters, digits and `. _ / + -`. Exit codes: 0 done, 2 refused, 1 an operation failed.

The host reads the files beside it under `<host_name>.json` and `<host_name>.firefox.json` for the `host_name` supplied by the app in `HostProfile`.

## What it refuses

* A caller not named by the host manifests next to the executable (`<host_name>.json` `allowed_origins`, `<host_name>.firefox.json` `allowed_extensions`); wildcards or malformed ids make the manifest bad; an empty list admits nobody; ids are per browser family.
* Any page that is not the top frame (`frame_id` 0, `origin == top_origin`). A same-origin subframe is not served: the host is told only a frame id and two origins, so it cannot see the ancestor chain that makes such a frame safe, and the extension's claim is not a substitute, or an origin the strict `WebBinding` matcher refuses (http, userinfo, IP literal, look-alike, mixed script).
* A fill by item id alone: the item must be in the engine's matches for the page AND pass the host's own `WebBinding::decide` from its saved origins. `fill` gives only the `password`. `totp` gives the current one-time code, never its seed, and `profile_fill` a card or an identity; both wait for the owner to approve them in the app.
* Any broker method outside `upstream::ALLOWED_METHODS`. No list, reveal-by-id, save, delete, lock or unlock is exposed.
* Echoing engine text: errors are fixed codes.

## Parent browser

After the allowlist and before the first byte of stdin, the parent process must be a browser of the family the command line
claims. Otherwise the host exits 2 with `parent_refused`.

| Platform | What the parent must be |
|---|---|
| macOS | running code signed by the browser's own identifier and team: Chrome, Brave, Edge, Arc, Vivaldi, Opera; Firefox |
| Windows | a browser image name (`chrome.exe`, `msedge.exe`, `brave.exe`, `arc.exe`, `vivaldi.exe`, `opera.exe`; `firefox.exe`) with a trusted Authenticode signature by that vendor, checked from cached data only on a handle that shares neither write nor delete, and a signed version resource whose `OriginalFilename` is that name and whose `ProductName` is that browser's. For Chromium the system `cmd.exe` in between is allowed and the process behind it is checked |
| Linux | a root-owned image at a browser's installed path (distribution packages, vendor packages, snap) |
| Other | nothing: every launch is refused |

Unsigned or self-built Chromium, Flatpak browsers, portable Linux installs, and scripts or test runners that start the host
are refused.

## Engine identity

The broker connection uses `Client::connect_expecting` with the sibling engine executable named by `HostProfile::engine_name`; suite overrides are ignored.

## Limits (be honest)

* The parent check says which program is the host's parent. It does not prove that program wrote the input, and a program running as the same user can arrange what appears as a parent, or drive or modify a real browser. So it stops programs that start the host directly; it is not a boundary against hostile code of the same user. The other gates are the broker's signed-caller check on the host binary, the engine's lock, and for a one-time code, a card or an identity the owner's approval of each one in the app. **A login's password has no such approval**: it is given to an admitted caller while the vault is unlocked and no agent is at work. While an agent is at work the engine refuses all of them.
* On Windows the signature says who published a file and the version resource it covers says which of their programs it is. The names expected of Brave, Vivaldi and Opera come from public file listings, and those of Arc are unconfirmed: a build that names itself otherwise is refused.
* JS and serde strings are zeroized on a best-effort basis only (reply and request buffers are; intermediate `Value` trees are not).
* Needs a broker that serves the app's extension label: `rightkit-password-vault` `BrokerConfig::extension_app` (`EXTENSION_METHODS`). The engine must limit `vault.reveal` on that label to the `password` of a login the `url` matches; 0.2.3 and later do.
* All app-specific names (`host_name`, `service`, `app`, `engine_name`) come from the app's `HostProfile` and registration calls; the crate embeds no product name or legacy fallback.
* `lockdown` needs a service that answers it; the host manifests name which (see Lockdown).

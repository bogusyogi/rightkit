# rightkit-chat-mailbox-worker

A mailbox for one owner's computers and cloud sessions, as a Cloudflare Worker with one Durable Object. Private
package: it is deployed to the owner's own Cloudflare account, not published.

**Use it only when there is no direct way.** The mailbox is for two parties that cannot reach each other over the
local network, over ssh or directly over the internet. These crates do not make that choice: the app does.

It takes sealed messages, keeps each until its receiver confirms that it stored it (7 days at most), and passes it on
at once when the receiver is connected. It sees ids, sizes and times. It never sees text or titles.

| Route | Purpose |
| --- | --- |
| `GET /mailbox` | The WebSocket of `rightkit_chat_mailbox::protocol` |
| `GET /ping` | A probe |
| `GET /health` | Which list admits computers: `circle`, `fixed`, `none` or `broken` |

## Who gets in

A party proves its key by signing a fresh challenge that names the mailbox's host.

- **A computer** is an active device of the owner's signed device list (`rightkit-circle-list`), not the recovery or
  sign-in entry. It signs with its roster **signing** key and its address is its **device id**: both are 32 lower-case
  hex characters, so the id is the address, unchanged. Every active device is an owner: it may sign cloud grants and
  removal lists.
- **A cloud session** presents its `rightkit-circle-key` credential, granted by a computer's key.

### The signed list

Set `CIRCLE_ROOT`, `CIRCLE_ACCOUNT`, `CIRCLE_APP` and bind the sync Worker's D1 as `CIRCLE_DB`, as for the relay
(`CIRCLE_MAX_AGE_SECONDS`, 900 unless set). A circle that is set and incomplete answers 503. The list is read again
when it is older than 20 seconds, and once a minute while anyone is connected.

A device taken off the list is as a removed key, within the same time as at the relay: its connection is closed, what
it left here is dropped (`refused`, `removed`), and so is what the sessions of its cloud grants left, which are closed
too. A message still addressed *to* it stays until it expires. A list that cannot be read, or is too old, admits
nobody and drops nothing.

Without `CIRCLE_ROOT`, the computers are the ones in `CIRCLE`, a JSON list of `{"id", "sign_key", "owner"}`, for tests
and a deployment without a list. With neither, the Worker refuses everybody.

An owner's removal list (`Removals` on the socket) adds its ids to what is removed; nothing takes one off (an id is
forgotten 90 days after the last list that named it). Removing closes the connections, drops the messages the removed
key left here (its record says `refused`, `removed`) and sends the signed lists to every computer of the circle that
is connected, and to each one when it signs in, before anything that waited for it. A session is closed when its
credential ends.

## Limits

One sender (a computer, or all the sessions of one cloud key together): 60 new messages a minute, 200 messages or 4 MiB waiting, 5000 remembered. Everybody: 32 MiB waiting,
256 connections, 32 of them signing in for at most 10 seconds, 32 KiB of text a message. At a limit the sender is told
(`too_fast` with a wait, or `full`); nothing already accepted is dropped. The settings `RATE_PER_MINUTE`,
`HELD_PER_SENDER`, `HELD_BYTES_PER_SENDER`, `RECORDS_PER_SENDER`, `HELD_BYTES` and `RETENTION_SECS` change them;
retention can only be made shorter than 7 days.

A message is taken only for a computer of the circle, or for a session that has signed in and whose credential has
not ended; any other address is refused at once (`unknown_receiver`).

A message id belongs to its sender. A repeat of the same message is answered with its state and taken once; other
content under the id is refused. After delivery only the id, the sizes and the times are kept, for 7 days.

A receiver is sent at most 1 MiB before it has confirmed some of it; the rest follows in order as it confirms.

The tables are indexed and the totals are kept by triggers, so that taking one message costs a handful of rows
however many are kept (8 rows with 5000 waiting, in the local runtime). The `METER` setting, for tests, writes that
count to a table.

## Develop

Gate compiles it for `wasm32-unknown-unknown`, packs it into `build/` with
`crates/rightkit-vault-sync-worker/scripts/package-worker.mjs` and runs the tests, which start that build in
Cloudflare's local runtime and drive it over real sockets. `pnpm fetch` once in this folder.

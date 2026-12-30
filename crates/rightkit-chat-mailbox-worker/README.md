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

## What the mailbox can and cannot do

Whoever runs or breaks into the mailbox **can** delay a message, drop it, refuse it or a sender, and see who sends to
whom, when and how much. It can replay a message for up to 14 days after it was sent, which a receiver that keeps
messages by sender and id for that long takes once.

It **cannot** read a message or forge one, move one to another sender, receiver or id, or claim that it was
delivered: a sender believes `delivered` only with the receiver's own signature over the message it sealed. None of
this has had an outside cryptographic review.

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

One sender (a computer, or all the sessions of one cloud key together): 60 new messages a minute, 200 messages or
4 MiB waiting, 5000 remembered. Everybody: 32 MiB waiting. 256 connections, of which sessions leave 64 for computers
and one cloud key holds 8; 32 may be signing in, for at most 10 seconds, and a newer one closes the oldest. 1200
frames of any kind a minute from one party. A receiver is sent 1 MiB before it answers, at most 256 KiB of it from one
sender. At a limit the sender is told (`too_fast`, or `full`); nothing already accepted is dropped. The settings
`RATE_PER_MINUTE`, `HELD_PER_SENDER`, `HELD_BYTES_PER_SENDER`, `RECORDS_PER_SENDER`, `HELD_BYTES`, `MAX_SOCKETS`,
`COMPUTER_PLACES`, `SOCKETS_PER_KEY`, `MAX_WAITING`, `WAITING_PER_ADDRESS`, `FRAMES_PER_MINUTE`, `FRAMES_PER_DAY` and
`RETENTION_SECS` change them; retention can only be made shorter than 7 days.

Of those signing in, one address (`cf-connecting-ip`) holds at most 8 places; when all are taken, the oldest of the
address holding most is closed. A signed-in party has 20000 frames a day, its sign-ins counted. Over it, a sign-in is refused with the seconds until midnight UTC; a computer with a removal list to send is let in for that alone, is sent nothing, and removal lists are never counted. A frame over either rate is answered
`too_fast` (with `retry_after_secs` for the day) and the connection is closed. Places of an IPv6 address are held by its first 64 bits. The day's count is written every 5 frames, so up to 4 can be forgotten when
the object sleeps.

A new message is taken only when its receiver can take it: its `sent_at` is not ahead of the mailbox's clock by more
than 5 minutes nor 7 days old, its delivery fits a frame with 8 KiB to spare, and a cloud credential is at most 4 KiB and
written one way. A receiver that cannot take one now answers `later`: it is kept, its room is freed, and it is offered
again after a pause that doubles up to an hour.

The mailbox makes an id for itself once and tells it in its challenge. Every message is sealed and signed for that id,
so it may be reached by any address, and what was made for another mailbox is refused as `other_mailbox`, which the
sender keeps. A mailbox deployed anew has a new id.

A message is taken only for a computer of the circle, or for a session that has signed in and whose credential has
not ended; any other address is refused at once (`unknown_receiver`).

A message id belongs to its sender. A repeat of the same message is answered with its state and taken once, however
old it is; other content under the id is refused. After a message ends only the id, the sizes and the times are kept,
for 7 days more, so a repeat is known for up to 14.

A receiver is sent at most 1 MiB before it has confirmed some of it; the rest follows in order as it confirms.

The tables are indexed and the totals are kept by triggers, so that taking one message costs a handful of rows
however many are kept (8 rows with 5000 waiting, in the local runtime). The `METER` setting, for tests, writes that
count to a table.

## Develop

Gate compiles it for `wasm32-unknown-unknown`, packs it into `build/` with
`crates/rightkit-vault-sync-worker/scripts/package-worker.mjs` and runs the tests, which start that build in
Cloudflare's local runtime and drive it over real sockets. `pnpm fetch` once in this folder.

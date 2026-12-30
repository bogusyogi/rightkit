# rightkit-chat-mailbox

Chat between computers, and cloud sessions, that have no direct way to each other. A message is sealed to the
receiver's key and signed by the sender; a mailbox (`rightkit-chat-mailbox-worker`) keeps it until the receiver
confirms that it has stored it, 7 days at most. The mailbox sees ids, sizes and times, never text.

**Use it only when there is no direct way.** The mailbox is for two parties that cannot reach each other over the
local network, over ssh or directly over the internet. These crates do not make that choice: the app does.

`protocol` is what travels and what is signed; `seal` (feature `client`) is HPKE (RFC 9180) with X-Wing,
HKDF-SHA256 and ChaCha20-Poly1305, the construction `rightkit-vault-sync` uses, with sender, receiver and message id
bound in.

| Receipt | Means |
| --- | --- |
| `held` | the mailbox keeps it; the receiver has not confirmed it |
| `delivered` | the receiver signed that it stored it, and the sender checked the signature |
| `expired` | nobody confirmed it in time, and it was dropped |
| `refused` | dropped, with why: the receiver found the signature wrong or cannot open it, or a key was removed |
| `unknown` | the mailbox does not know the id |

A sender the receiver does not know yet is never refused: the client calls `Inbox::unknown_sender`, so the app reads
its list again and gives it the new `Trust`, and the message is offered again. A message's age counts from when the
mailbox took it.

## What the mailbox can and cannot do

Whoever runs or breaks into the mailbox **can** delay a message, drop it, refuse it or a sender, and see who sends to
whom, when and how much. It can replay a message within seven days of when it was sent, which a receiver that keeps
messages by sender and id takes once.

It **cannot** read a message or forge one, move one to another sender, receiver, id or mailbox, or claim that it was
delivered: a sender believes `delivered` only with the receiver's own signature over the message it sealed. None of
this has had an outside cryptographic review.

Feature `client` also has the client: it sends, confirms after the [`Inbox`] has stored, reconnects with pauses that
grow from 1 s to 60 s and sends again what never arrived, goes through `HTTPS_PROXY` (and `NO_PROXY`), and trusts the
system's certificates (`SSL_CERT_FILE` on Linux). Plain `http` is only for an address of this computer. It needs a Tokio runtime.

```rust,ignore
let client = Client::start(Config::new("https://mailbox.example", identity, trust), inbox)?;
let envelope = client.seal(&peer, b"text")?;
let outcome = client.send(envelope); // Pending, Held, Delivered
```

## The signed device list (feature `circle`)

`circle::identity(sign_seed, enc_seed)` is this computer, from the seeds of its roster keys, and
`circle::trust(list, now_ms, removed)` is who it takes messages from and can seal to, from a
`rightkit_circle_list::Circle` the app has updated. Set `Config::account` to the owner's account id. Seal to a `Trust::computers` entry, so to the key the list holds;
a mailbox is never asked for a key. Give the client a new `Trust` with `set_trust` when the list changes, and read the
list before connecting: a message from a device the computer's list does not have yet is refused for good.

## What the app keeps over a restart

- **Unsent envelopes:** keep each sealed envelope until its outcome is final and send that same one again, because a
  newly sealed copy would arrive as a second message.
- **The removal list:** keep what `Inbox::removals` hands over and give it back in `Trust::removed`, or a removed key
  is accepted until the mailbox's lists arrive again.
- **Receipts:** keep the last outcome of each message, because the mailbox tells a sender that was away only once
  (`Inbox::receipt`); sending the same envelope again within 7 days asks for it.

A message from a cloud session carries the session's credential (`rightkit-circle-key`). The receiver checks it itself
and must treat the text as a cloud session's, never as the owner's word.

The constructions here have had no outside cryptographic review.

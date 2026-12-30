# rightkit-chat-mailbox

Chat between computers, and cloud sessions, that have no direct way to each other. A message is sealed to the
receiver's key and signed by the sender; a mailbox (`rightkit-chat-mailbox-worker`) keeps it until the receiver
confirms that it has stored it, 7 days at most. The mailbox sees ids, sizes and times, never text.

`protocol` is what travels and what is signed; `seal` (feature `client`) is HPKE (RFC 9180) with X-Wing,
HKDF-SHA256 and ChaCha20-Poly1305, the construction `rightkit-vault-sync` uses, with sender, receiver and message id
bound in.

| Receipt | Means |
| --- | --- |
| `held` | the mailbox keeps it; the receiver has not confirmed it |
| `delivered` | the receiver confirmed that it stored it |
| `expired` | nobody confirmed it in time, and it was dropped |
| `refused` | dropped, with why: the receiver found the signature wrong, does not have the sender in its circle or cannot open it, or the sender's key was removed |
| `unknown` | the mailbox does not know the id |

Feature `client` also has the client: it sends, confirms after the [`Inbox`] has stored, reconnects with pauses that
grow from 1 s to 60 s and sends again what never arrived, goes through `HTTPS_PROXY` (and `NO_PROXY`), and trusts the
system's certificates (`SSL_CERT_FILE` on Linux). It needs a Tokio runtime.

```rust,ignore
let client = Client::start(Config::new("https://mailbox.example", identity, trust), inbox)?;
let envelope = client.seal(&peer, b"text")?;
let outcome = client.send(envelope); // Pending, Held, Delivered
```

A message from a cloud session carries the session's credential (`rightkit-circle-key`). The receiver checks it itself
and must treat the text as a cloud session's, never as the owner's word.

The constructions here have had no outside cryptographic review.

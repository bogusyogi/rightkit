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
| `unknown` | the mailbox does not know the id |

A message from a cloud session carries the session's credential (`rightkit-circle-key`). The receiver checks it itself
and must treat the text as a cloud session's, never as the owner's word.

The constructions here have had no outside cryptographic review.

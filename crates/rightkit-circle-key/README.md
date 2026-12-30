# rightkit-circle-key

A key for cloud containers that allows chat between the owner's chats and nothing else.

| Document | Signed by | Says | Lasts |
| --- | --- | --- | --- |
| cloud grant | an owner device | id, scope `chat`, the cloud key | at most 90 days |
| session grant | the cloud key | id, parent, scope `chat`, the session's own keys | at most 24 hours, never past the parent |
| removal list | an owner device | a number that only goes up, and the removed ids | until a newer one |

```rust,ignore
// On the owner's computer, once: give `cloud` (two seeds) and `grant` to the cloud environment.
let cloud = Keys::generate()?;
let grant = CloudGrant::issue(&owner_device, &cloud.public().sign, new_id()?, now, ttl);
// In each container:
let session = Keys::generate()?;
let chain = Chain::issue(&cloud, &grant, session.public(), now, MAX_SESSION_SECS);
// Where the session is admitted:
let session = checker.check(&chain, now)?;
```

`Sign` is what an owner device signs with; a host that already holds `rightkit_vault_sync::DeviceKeys` wraps it in a
newtype. Feature `keys` (default) makes key pairs; without it the crate only checks, which is what a Worker needs.

## Limits

- The cloud key is a secret in the cloud environment. Whoever reads it can sign sessions until it ends or is removed,
  and each of them may only chat.
- A removal list is only as fresh as the last one that reached the checker. A host can hold back a newer one; the
  24-hour end of a session and the parent's end bound that.
- A checker that restarts must be given the list it held (`Checker::removals`), or an older one would be taken.
- Two owner devices that sign a list with the same number make a fork: the second is refused and is signed again with
  the next number.
- The constructions here have had no outside cryptographic review.

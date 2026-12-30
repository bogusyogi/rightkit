# rightkit-vault-hostile-server

Tests only; never published. A sync server that attacks the Ward vault client, and a tamperer of sealed vault files.
The client under test is the real one. Only the server, which is the adversary, is written here.

```
cargo test -p rightkit-vault-hostile-server                 # the attacks the client refuses today
cargo test -p rightkit-vault-hostile-server -- --ignored    # the attacks it does not; each fails until closed
```

An `#[ignore]` reason names the finding and the lane and step that closes it. The change that closes it removes the
attribute. What each attack is and what is not covered is in Ward, `docs/security-review/MALICIOUS-SERVER-SUITE.md`.

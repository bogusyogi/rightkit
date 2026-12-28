# right-publish

Puts RightKit's own crates on crates.io and its packages on npm, from a commit on `origin/main` that Gate has passed.

```
right-publish crates --commit SHA [--check] [--resume] rightkit-NAME...
right-publish npm --commit SHA [--check] [--tag TAG] @rightkit/NAME
```

- It packs the commit's own files. The checkout is never read, so an edit there cannot reach a customer.
- Several crates go up in the order they need each other. Every crate is checked before the first one is uploaded.
- crates.io takes about one new version a minute. The tool waits when it is told to.
- `--check` does every check and publishes nothing. `--resume` leaves crates alone that are already live, to finish a run that stopped.
- A pre-release npm package needs its own `--tag`, never `latest`.
- On the Mac the tokens come from the keychain; on Windows from the account's own `cargo login` and `npm login`. No token is printed.

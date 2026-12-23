# Changelog

## 0.1.0 (unpublished)

- New crate. `named(what)` gives a `Wait` with `poll_until` and `settle`; the `tokio` feature adds `poll_until_async` and `settle_async`.
- `Replaceable` and `Watch`: a looping worker replaced when it stops reporting progress, with a cap on workers alive; `named` is `const`. Written, not compiled.

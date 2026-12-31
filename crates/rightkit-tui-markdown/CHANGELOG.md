# Changelog

## 0.1.1

- tokio's `test-util` is a dev-dependency only. It was also in `[dependencies]`, so every crate that links this one built tokio with the paused test clock, in release too, and Gate compiled the crates above it a second time.

## 0.1.0

- First release: modules moved unchanged from `rightkit-terminal-ui` 0.3.0. Not compiled.

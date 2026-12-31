# Changelog

## 0.1.3

- `/providers` offers a row to add a provider of one's own (`NavIntent::AddProvider`).

## 0.1.2

- tokio's `test-util` is a dev-dependency only. It was also in `[dependencies]`, so every crate that links this one built tokio with the paused test clock, in release too, and Gate compiled the crates above it a second time.

## 0.1.1

- History inserted after the viewport shrank goes first into the blank rows that freed (`insert_reclaiming`), so no gap opens above it.
- The provider picker and the navigation intents the settings commands need.
- Carried from CodeRight's harness comparison.

## 0.1.0

- First release: modules moved unchanged from `rightkit-terminal-ui` 0.3.0.

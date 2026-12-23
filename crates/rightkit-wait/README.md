# rightkit-wait

Named timer waits: poll a check until a deadline, or settle for a fixed interval, on a thread or on tokio.

- `named(what)` gives a `Wait` with `poll_until` and `settle`; the `tokio` feature adds `poll_until_async` and `settle_async`.

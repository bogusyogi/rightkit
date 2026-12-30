# rightkit-send-core

The lower half of `rightkit-send`, split off so neither crate passes the source line limit: the
LocalSend wire and TLS identity (`net`, `proto`), discovery (`discovery`, Bonjour), the identity
store and hand-over (`identity_store`, `handoff`), and `hub`, a desktop surface's reader of a
sharing service in another process. Apps depend on `rightkit-send`, which re-exports all of it.

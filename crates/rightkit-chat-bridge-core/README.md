# rightkit-chat-bridge-core

The lower half of rightkit-chat-bridge: brand, envelopes, the chat store, links, receipts, the roster and native delivery into a chat. Apps depend on rightkit-chat-bridge.

The `test-support` feature is for the test builds of the crates above this one: it turns on the scratch account home and the test lanes that `cfg(test)` cannot reach across crates.

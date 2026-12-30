# rightkit-chat-bridge-adapters

The middle layer of rightkit-chat-bridge: routing and sends, the hub, the skill and hook installer, transcript reads and calls. Apps depend on rightkit-chat-bridge.

The `test-support` feature is for the test builds of the crates above this one: it turns on the scratch account home and the test lanes that `cfg(test)` cannot reach across crates.

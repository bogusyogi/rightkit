# Changelog

## Unreleased

- New package: an iroh relay for one owner's devices as a Cloudflare Worker and one Durable Object. It speaks `iroh-relay-v1` and `iroh-relay-v2` over WebSocket, so an endpoint needs only this address as its relay URL. Owner devices are set at deploy time; every other device needs a signed entry in the access list, and removing it closes its open connection.

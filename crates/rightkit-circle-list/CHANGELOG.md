# Changelog

## 0.1.0

- A removed device's endpoints are named (`Circle::removed_endpoints`) and kept, so a caller can refuse them over its own access list.
- New crate: reads the owner's signed device roster and answers whether an iroh endpoint is an active device, and until when. Feature `worker` adds the Durable Object host used by the relay and signaling Workers.
- `Circle::devices` and `host::Host::devices`: the active devices with their signing and encryption keys, for a host that
  admits by device rather than by iroh endpoint.

# rightkit-daemon-lan

The host layer of `rightkit-daemon`: the loopback HTTP host and its app client, LAN discovery, and the local host, transport, discovery record and peer checks they are built on.

**Do not depend on it directly.** Depend on `rightkit-daemon`, which re-exports everything here under its own paths and documents the behavior. Items marked hidden are the seam between the two crates.

## Features

`remote-loopback` (loopback-only HTTP host with a bearer token), `app-client` (the desktop app's side of it) and `lan-discovery` (multicast DNS announce and browse). All are off by default; the `rightkit-daemon` features of the same names turn them on.

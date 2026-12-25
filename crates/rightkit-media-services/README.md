# rightkit-media-services

The core of a service hub: a registry of embedded web services, their lifecycle with hard caps and deadline eviction, and the one owner of who may play across those services and a native player.

The application passes its registry text to `Registry::parse` (compiled into the binary, so web content or another program cannot edit it) and implements `ServiceHost` over its own surfaces. `Hub` makes every decision; time is passed in, so it has no timers of its own.

A parked service is paused, hidden and frozen (`ServiceHost::suspend`) and keeps its document; a keep-playing service left playing is not parked. With no `maxWarm` all stay, and the host, when it sees memory running short, calls `Hub::release_oldest`; a released service opens again at the place remembered. A host that cannot see memory pressure should name a cap: `"maxWarm": 3` is a sensible number. `warmSeconds` adds a time limit; without it there is none. `ServiceHost::busy` (a sign-in popup, a download) keeps a view to the last.

View labels and browser profiles belong to the view layer. `Service::profile_key` names the profile: services with the same key share sign-in.

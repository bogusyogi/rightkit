# rightkit-media-services

The core of a service hub: a registry of embedded web services, their lifecycle with hard caps and deadline eviction, and the one owner of who may play across those services and a native player.

The application passes its registry text to `Registry::parse` (compiled into the binary, so web content or another program cannot edit it) and implements `ServiceHost` over its own surfaces. `Hub` makes every decision; time is passed in, so it has no timers of its own.

A left service is paused, hidden and frozen (`ServiceHost::suspend`; keep-playing services are not frozen) and keeps its document. At most `maxWarm` are parked (default 1). `warmSeconds` adds a time limit; without it there is none. A host that sees memory running short calls `Hub::release_oldest`; a released service opens again at the place remembered.

View labels and browser profiles belong to the view layer. `Service::profile_key` names the profile: services with the same key share sign-in.

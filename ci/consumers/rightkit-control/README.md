# rightkit-control registry consumer

Standalone consumer pins the published crate exactly. It checks that a process
without a launch admission has no owner session and cannot admit a dev entry.
It removes the token-file environment variable before the check, so it never
reads or consumes a caller's token. No app, network or user data is opened.

The public product command surface is covered by the agent-tools consumer.
Private app admission is covered by the dev-entry journeys.

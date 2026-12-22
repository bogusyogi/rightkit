# rightkit-qa-host 0.1.0 registry consumer

Standalone consumer, outside the workspace, pinning `rightkit-qa-host =0.1.0` exactly. It implements `QaApp` for a made-up app in a temporary folder and starts `enter` with arguments of its own, which must return `Launch::Plain` and touch no data.

# rightkit-elevated-service

A Windows service that runs one owner-approved administrator command at a time, under the owner's elevated token, after checking a signed approval and the owner's Windows password. The app ships a binary that fills in `ServiceConfig` and calls `run` with its arguments. Other platforms get an error.

Commands: `--service`, `install --owner <SID>`, `uninstall`, `enrol`, `revoke`, `owner-enrol`, `owner-revoke`.

Every `ServiceConfig` field is required. `command_hash_tag` and `approval_tag` are part of what the client hashes and the phone signs, so they must match the client byte for byte.

`rightkit-privileged-helper` is a different contract: an in-memory broker that parks uninstall paths for a macOS helper.

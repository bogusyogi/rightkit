# rightkit-elevated-service

A Windows service that runs one owner-approved administrator command at a time, under the owner's elevated token, after checking a signed approval and the owner's Windows password. The app ships a binary that fills in `ServiceConfig` and calls `run` with its arguments. Other platforms get an error.

A command is a `.exe` that only administrators can change, with plain arguments; the program and the files it names are pinned and held open, without write or delete sharing, until the process ends. Interpreters and launchers (PowerShell, cmd, Python, Node, reg, netsh, certutil and the like) are refused, with inline text or a script file.

An argument passes only if it is one of these:

- A word of letters, digits and `- _ . +`. If a file of that name is in the working folder, it is pinned.
- A whole path to an existing file that only administrators can change, either `X:\...` or below the working folder.
- `/name`, only if only administrators can create names at the root of the drive. A default Windows drive root lets ordinary users create folders, so there `/all` and the like are refused.

Everything else is refused: folders, paths attached to a switch, network paths, paths from a drive root, bare drives, wildcards, arguments over 260 characters, environment variables, addresses, registry paths, and anything with a colon, `=`, a space or another character outside the word set. Many ordinary administrator commands are refused by this.

## Remaining risk

Checking arguments cannot close these:

- HKCU: a program reads the owner's per-user registry, which the owner's ordinary processes can write, and no argument mentions it.
- User profile: a program reads settings and plug-ins from the profile on its own, without being told to in its arguments.
- DLL search order: which libraries a program loads is decided inside the program and by Windows, not by its arguments.
- COM: a program creates components by identifier, and the registry, not the command line, says which code that is.
- Child processes: a program may start other programs that were never checked or pinned.

Commands: `--service`, `install --owner <SID>`, `uninstall`, `enrol`, `revoke`, `owner-enrol`, `owner-revoke`.

Every `ServiceConfig` field is required. `command_hash_tag` and `approval_tag` are part of what the client hashes and the phone signs, so they must match the client byte for byte.

`rightkit-privileged-helper` is a different contract: an in-memory broker that parks uninstall paths for a macOS helper.

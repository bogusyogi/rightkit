# rightkit-elevated-service

A Windows service that runs one owner-approved administrator command at a time, under the owner's elevated token, after checking a signed approval and the owner's Windows password. The app ships a binary that fills in `ServiceConfig` and calls `run` with its arguments. Other platforms get an error.

A command is a `.exe` that only administrators can change, with plain arguments; the program and the files it names are pinned and held open, without write or delete sharing, until the process ends. Interpreters and launchers (PowerShell, cmd, Python, Node, reg, netsh, certutil and the like) are refused, with inline text or a script file.

The service looks every path up as the program that asked (it impersonates the pipe client): the client opens the pipe at the impersonation level, which is the default, and a command naming a file the client itself cannot read is refused. The service then opens that same object again by its volume, checks it is the same one, and from there uses only its own path for it: in the checks, on the approval, to start the program and in the arguments. Device and `\\?\` names, a name ending in a space or a dot, and a drive letter defined with `subst` or for a share are refused.

Elevated commands are limited to the table below and to commands whose paths are all admin-only.

### The table

These exact commands pass although the argument rules further down would refuse them:

| Program in `C:\Windows\System32` | Arguments, in this order and nothing else |
| --- | --- |
| `whoami.exe` | `/all` |
| `ipconfig.exe` | `/flushdns` |
| `chkdsk.exe` | a drive letter and colon (`C:`), then `/f` |
| `net.exe` | `start` or `stop`, then a service name |

A row applies only when the resolved program is that file in System32 and the working folder is System32. Switches and verbs match in either case. A service name is 1 to 256 ASCII letters, digits and `_ - . $`, starting with a letter, digit or `_`; one that is a launcher's name is still refused. No row allows `?`, a value attached to a switch or any other `/word`. Every other check (administrator-only program, pinning, approval, password) applies as for any command. These four System32 programs run no other way: with any other arguments, none, or from another working folder they are refused.

### Everything outside the table

An argument passes only if it is one of these:

- A word of letters, digits and `- _ . +`. If a file of that name is in the working folder, it is pinned.
- A whole path to an existing file that only administrators can change, either `X:\...` or below the working folder, written with backslashes.

Everything else is refused: folders, paths attached to a switch, network paths, paths from a drive root (so every `/name` switch), paths written with `/`, bare drives, wildcards, arguments over 260 characters, environment variables, addresses, registry paths, and anything with a colon, `=`, a space or another character outside the word set. Many ordinary administrator commands are refused by this.

## Remaining risk

Checking arguments cannot close these:

- HKCU: a program reads the owner's per-user registry, which the owner's ordinary processes can write, and no argument mentions it.
- User profile: a program reads settings and plug-ins from the profile on its own, without being told to in its arguments.
- DLL search order: which libraries a program loads is decided inside the program and by Windows, not by its arguments.
- COM: a program creates components by identifier, and the registry, not the command line, says which code that is.
- Child processes: a program may start other programs that were never checked or pinned.
- Services: `net start` runs whatever that service is registered to run, and what a started service itself loads and starts is not checked or pinned.

Commands: `--service`, `install --owner <SID>`, `uninstall`, `enrol`, `revoke`, `owner-enrol`, `owner-revoke`.

Every `ServiceConfig` field is required. `command_hash_tag` and `approval_tag` are part of what the client hashes and the phone signs, so they must match the client byte for byte.

`rightkit-privileged-helper` is a different contract: an in-memory broker that parks uninstall paths for a macOS helper.

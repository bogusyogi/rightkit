# Changelog

## 0.1.1

- New, not compiled: `stop` with a `phoneId` ends that phone's running command and every process it started, and answers only when none is left; a command the phone asked for before it does not start. `still_running` says it could not be confirmed. A stopped command answers `revoked`.
- Security, not compiled: what runs is the file that was checked. After looking a path up as the program that asked, the service holds that same file, by its volume and identity, and starts it and names it to the program by its own path, never by the caller's drive letters. The working folder is held the same way. A client that connects at the identification level is told so.
- Security, not compiled: paths are looked up as the program that asked, not as SYSTEM, so a command naming a file it cannot read is refused; device and verbatim names, a name ending in a space or dot, a rooted link target and a defined drive letter are refused; keys with no owner on record are removed at install. A client that connects without allowing impersonation is refused.
- Security, not compiled: a working folder, program or file that is not on a local drive, directly or through a link, is refused before the service opens it; a phone-key file that cannot be read is no longer written over; the approval is used up only after the busy and locked-out refusals; uninstall and a change of owner remove the approval keys; `admin.log` is rotated at 4 MiB.
- A stopping service also waits up to 5 seconds for replies to be sent, reports stop progress while it waits, and starts no new command.
- **Fixed**, Windows: a program whose thread does not resume is ended and the run is refused as `spawn_failed`, instead of waiting out the time limit. Not compiled.
- **Fixed**, Windows: a program whose job cannot be ended is ended directly, so a hung program cannot hold the run lock. Not compiled.
- **Fixed**, Windows: a failed pipe connect is logged and paced, not retried at once; a connection thread that cannot start closes its pipe. Not compiled.

## 0.1.0

- First release: the Windows elevated runner service. The service name, pipe, folders, id prefixes, domain tags and wording are required `ServiceConfig` fields with no default, and a configuration that fails validation runs nothing.
- Breaking: inline interpreter text is no longer accepted (`powershell -Command`, `cmd /c`, `python -c`, `node -e`). PowerShell, cmd, Python and Node are refused like the other launchers, with `unsupported_interpreter`; a command is a pinned `.exe` with plain arguments.
- Breaking: an argument is refused unless it is proven not to be a path, or is a whole path to an administrator-only file. Folders, paths attached to switches, paths written with `/` and `/name` switches are refused. No program is exempt; reg, netsh, diskshadow, certutil, deno and bun join the refused launchers. Pinned files are held open until the process ends.
- The only exceptions are exact commands of four System32 programs run from System32: `whoami /all`, `ipconfig /flushdns`, `chkdsk X: /f`, and `net start` or `net stop` with a service name. Those four programs run no other way.
- Stopping the service ends the running command and waits for its process before the pinned files are released.

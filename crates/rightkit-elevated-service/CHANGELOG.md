# Changelog

## 0.1.1

- A stopping service also waits up to 5 seconds for replies to be sent, reports stop progress while it waits, and starts no new command.

## 0.1.0

- First release: the Windows elevated runner service. The service name, pipe, folders, id prefixes, domain tags and wording are required `ServiceConfig` fields with no default, and a configuration that fails validation runs nothing.
- Breaking: inline interpreter text is no longer accepted (`powershell -Command`, `cmd /c`, `python -c`, `node -e`). PowerShell, cmd, Python and Node are refused like the other launchers, with `unsupported_interpreter`; a command is a pinned `.exe` with plain arguments.
- Breaking: an argument is refused unless it is proven not to be a path, or is a whole path to an administrator-only file. Folders, paths attached to switches, paths written with `/` and `/name` switches are refused. No program is exempt; reg, netsh, diskshadow, certutil, deno and bun join the refused launchers. Pinned files are held open until the process ends.
- The only exceptions are exact commands of four System32 programs run from System32: `whoami /all`, `ipconfig /flushdns`, `chkdsk X: /f`, and `net start` or `net stop` with a service name. Those four programs run no other way.
- Stopping the service ends the running command and waits for its process before the pinned files are released.

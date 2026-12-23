# Changelog

## 0.1.0

- First release: the Windows elevated runner service. The service name, pipe, folders, id prefixes, domain tags and wording are required `ServiceConfig` fields with no default, and a configuration that fails validation runs nothing.
- Breaking: inline interpreter text is no longer accepted (`powershell -Command`, `cmd /c`, `python -c`, `node -e`). PowerShell, cmd, Python and Node are refused like the other launchers, with `unsupported_interpreter`; a command is a pinned `.exe` with plain arguments.
- Breaking: a path inside a plain argument is refused unless proven administrator-only, including wildcards, bare drives and paths attached to switches. A folder argument is accepted only if it holds at most 256 entries, each administrator-only; their names and identities are bound to the approval.

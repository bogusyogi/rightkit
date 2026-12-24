# rightkit-vault-cli

A library for a vault command-line program. The app's own program calls it to read
fields, run a command with secrets in its environment, inject secrets into a file, and
print shell completions.

The crate never decides whether a secret may be used. Each use is one owner request to
the engine. The owner approves it in the app window, and the crate polls the answer.

## Flow

- `envfile::parse` reads a `.env`-style profile. A value that is a secret reference
  (`<scheme>://[collection/]item/field`) becomes `Setting::Secret`. Other values are
  `Setting::Plain`. Names that change how programs load code (for example `LD_*`, `PATH`,
  `NODE_OPTIONS`) are refused whatever their value. The list cannot be complete, so use a profile only
  if you trust it as much as the command it runs.
- `template::plan` lists the distinct references in a text. `template::render` writes the
  text with each reference replaced by its value. A value is written once and never
  scanned, so a value that looks like a placeholder stays as it is.
- `owner::ask` sends one request (`read`, `run` or `inject`) to the engine. It polls every
  250 ms, sends a cancel when the caller's flag is set or the request outlives its
  `expires_in`, and returns the values in the order of the references.
- `run::run` locates the program first, then asks the owner once, naming the program and
  its arguments. The child gets the parent's environment, then the profile's entries.
  Secrets are never in argv. It stays in the
  terminal's foreground with the standard streams, so it can read the keyboard and Ctrl-C
  reaches it. The cancel flag ends the wait for the owner, not a running program.
- `inject::inject` reads a template of at most 1 MiB (`read_text`), refuses an existing output
  file before asking, connects only when the template has a reference, asks the owner once, and
  returns the filled text or writes it with `write_private`.
- `completions::completions` returns a bash, zsh, fish or PowerShell script for a
  program name and a short list of commands.
- `write_private` writes inject output. It creates the file with mode 0600 on unix. On
  Windows it sets no mode, so put output in a directory that only the owner can read.

## Engine calls

- `vault.owner.request` with `{action, refs, program, args}` returns `{request, expires_in}`. An inject also
  sends `target` (the absolute file, or null to print) and `overwrite`; a file needs `names_target: true` in the answer.
- `vault.owner.result` with `{request}` returns `pending`, `denied`, `expired`, or
  `approved` with `values` in the order of the references. Values are given once.
- `vault.owner.cancel` with `{request}` is sent on cancel or expiry. It is best effort.

## Limits

- Secret strings are held in `Zeroizing` buffers. The JSON answer is moved out of, not
  copied. The standard library's environment copy made for the child is not zeroed.
- A program is found by checking that the path is a file. The execute bit is not checked.


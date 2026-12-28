# right-linux

Packs a command-line program for Linux.

```
right-linux [--out FOLDER] installer.json PROGRAM
```

It runs on Linux, asks the program for `--version`, and makes `<name>-<version>-linux-<processor>.tar.gz` with a `.sha256` beside it. Inside
are the program, the licence, a short readme and `install.sh`, which needs nothing but a shell.

`install.sh` installs for the user, or with `--system` for everyone, and writes a list of what it installed. `--uninstall` removes exactly
that. For root it follows no folder link out of the place it installs to; a user may link folders they own. A wrong checksum stops it
before anything is written.

```json
{
  "name": "demo",
  "title": "Demo",
  "kept": "Your settings are kept.",
  "next": "demo --help",
  "docs": "https://example.com/docs",
  "completions": true,
  "license": "../LICENSE",
  "out": "../dist"
}
```

Paths start from the folder the file is in. `completions` is for a program that answers `completion bash`, `completion zsh` and
`completion fish`. Only `name` and `license` are required.

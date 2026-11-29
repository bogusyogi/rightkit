# Changelog

## 0.1.0

- **First release: the Rust rule set and its check (bogusyogi/rightkit#1847).** `rules/rust.toml` holds five rules as data: no lint waivers, no discarded errors, no crash calls in product code, no bare sleeps, no unsafe code outside declared FFI crates. Each rule carries the message it shows the agent. The set is the one Legion's engine compiles clean with (Legion `ba120090`, gate compile green on the Mac).
- **`rightkit-lint check`** finds every Cargo workspace among the repository's tracked files and checks its lint table, every member's opt-in, every `clippy.toml` clippy reads, and every tracked Rust file and manifest for waivers. `--tier release` refuses entries the app lists under `adopting`; `--tier compile` only reports them.
- **`rightkit-lint apply`** writes the missing lint entries, member opt-ins and `clippy.toml` settings. It never edits waivers.
- **`lib/waivers.mjs`** is the waiver scanner from `@rightkit/release` 0.6.91 (`lint-waivers.mjs`, rule G30), moved here unchanged so the rules and their scanner have one owner.

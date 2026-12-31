# Changelog

## 0.2.1

- A notebook is read from the file that passed the checks.
- A plugin tool is judged by what its process gets, not by what its manifest claims: one with the network or the host's environment is not read-only. A tool that declares no network has none.
- `media_fetch` and `web_extract` send every request, redirects included, through a local proxy that reaches public addresses only.

## 0.2.0

- Breaking in name only: the tool types are those of `rightkit-agent-tool-spi` 0.2.0, so this version never mixes with crates on 0.1.
- Use the parser-independent tool interface.

## 0.1.1

- The record of a session that left memory is dropped unless its handoff is still going on; background results nobody collected are dropped after a time.
- The tool catalogue of a registry is described once, on first use.
- Carried from CodeRight's harness comparison.

## 0.1.0

- First release: split out of `rightkit-agent-coding-tools`.

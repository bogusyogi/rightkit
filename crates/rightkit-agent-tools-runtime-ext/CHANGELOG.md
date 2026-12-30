# Changelog

## 0.2.0

- Breaking in name only: the tool types are those of `rightkit-agent-tool-spi` 0.2.0, so this version never mixes with crates on 0.1.
- Use the parser-independent tool interface.

## 0.1.1

- The record of a session that left memory is dropped unless its handoff is still going on; background results nobody collected are dropped after a time.
- The tool catalogue of a registry is described once, on first use.
- Carried from CodeRight's harness comparison.

## 0.1.0

- First release: split out of `rightkit-agent-coding-tools`.

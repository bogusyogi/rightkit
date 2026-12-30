# Changelog

## 0.2.0

- Breaking in name only: the tool types are those of `rightkit-agent-tool-spi` 0.2.0, so this version never mixes with crates on 0.1.
- Re-export workspace search and symbols from `rightkit-agent-tools-search`. Git operations remain here.

## 0.1.1

- New `symbol_index` and `symbol_lookup`: search by the name of a definition (`symbol`), from an index that only rules files out.
- In a git checkout a file walk requires git, so ignore files above the checkout do not count.
- Carried from CodeRight's harness comparison.

## 0.1.0

- First release: split out of `rightkit-agent-coding-tools`.

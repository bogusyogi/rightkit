# Changelog

## 0.2.1

- What is read is the file that passed the checks, or nothing: a path that came to lead somewhere else in between is refused.
- The previews of `write_file` and `multi_edit` show no file the session may not read.

## 0.2.0

- Breaking in name only: the tool types are those of `rightkit-agent-tool-spi` 0.2.0, so this version never mixes with crates on 0.1.
- Own the lifecycle tool and the test-change notes for edits, trash and deletion.

## 0.1.0

- First release: the file tools split out of `rightkit-agent-tools-fs-exec`. Output recovery and the sandboxed launch adapter are passed in as `FileToolHost`.

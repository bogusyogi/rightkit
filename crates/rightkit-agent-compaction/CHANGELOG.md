# Changelog

## 0.1.1

- A compaction keeps what the user typed word for word, the latest message always and earlier ones up to about 10,000 tokens (`typed_by_the_user`); harness notes and quoted tool output do not count as typed.
- New `message_meter`: the size of a message as JSON without building the text. The transcript uses it.
- `LINEAGE_TEXT_BYTES` bounds the text of compacted messages a session keeps in memory.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.
## 0.1.0

- First release: split out of `rightkit-agent-engine-core` 0.4.0. Not compiled.

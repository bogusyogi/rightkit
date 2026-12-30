# Changelog

## 0.2.0

- Breaking: `ReasoningStore::new` takes a name only; the store is bounded by bytes and can keep one entry per key (`one_per_key`, `recall_only`, `holds`). `RawToolCallDelta::index` is an `Option`.
- A streamed tool call that carries no number is given one (`CallSlots`).
- New `route_learning` (what a chat route turned out not to accept, learned from its own answer) and `seen_text`.
- A provider client built for an endpoint is used again instead of being built for each request.
- Carried from CodeRight's harness comparison (branch `ooga` of bogusyogi/coderight). Not compiled.

## 0.1.0

- Split out of `rightkit-llm` 0.9.2: core types and the OpenAI-compatible provider protocol.

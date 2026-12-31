# Changelog

## 0.1.1

- An idle cache request, which asks for no output, is no longer refused for its empty reply. Before this `keep_warm` could not work.

## 0.1.0

- Extracted from `rightkit-agent-server`. Provider requests, inference routing, credential broker and background completions.

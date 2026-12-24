# Changelog

## 0.1.0

- `brief.check` and `brief.run`, from CutRight, over `DeliveryHost` and `DeliveryConfig`. Written, not compiled.
- Fixed: two briefs whose ids shared their first 48 characters, or differed only in characters a file name cannot hold, rendered over each other. Such an id now ends in a hash of the whole id in render and caption file names.

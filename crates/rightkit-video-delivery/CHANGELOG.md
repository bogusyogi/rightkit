# Changelog

## 0.1.0

- `brief.check` and `brief.run`, from CutRight, over `DeliveryHost` and `DeliveryConfig`. Written, not compiled.
- Fixed: `brief.run` wrote an envelope for a brief whose `review.mode` is `manual`. It now writes the renders and manifests, then refuses with `eyes_approval_required`.
- Fixed: two briefs whose ids shared their first 48 characters, or differed only in characters a file name cannot hold, rendered over each other. Such an id now ends in a hash of the whole id in render and caption file names.

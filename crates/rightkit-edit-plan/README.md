# rightkit-edit-plan

Edit plans for projects of `rightkit-video-project`.

- `ledger`: the append-only, hash-chained decision ledger in `feedback/ledger.v1.jsonl`.
- `plan`: an edit plan validated, diffed and applied as one revision group, with one ledger receipt per op.
- `plan_intent`: the record that lets an interrupted application be finished or discarded.
- `diff`: a structural diff of two timelines.
- `cmd`: `plan.check`, `plan.apply`, `plan.history`, `plan.rollback`, and the single-revision apply over the host's edit path.

The host passes its stored schema ids, lock label and receipt reasons in a `Profile`.

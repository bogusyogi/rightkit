# rundb

What Gate and Legion share to keep a local, searchable record of their runs. The contract is in [`docs/RUNDB.md`](../docs/RUNDB.md).

- `rundb`: the event record, redaction, the journal, the reading of append-only files, and the question whether a process is gone. It imports no SQLite, so a hook can use it.
- `rundb/store`: one SQLite analytics database that can be filled again from its sources: opening, locking, snapshots, and restore after damage.
- `rundb/parity`: whether two readers of the same records agree, with the cases that every reader must pass.
- `rundb/store/storetest`: the test suite that every product runs against its own tables.

```go
s := &store.Store{Path: path, Version: 1, Schema: schema, Fill: fill}
session, report, err := s.Sync(ctx) // fills it, restores it when it is damaged
session, err := s.Read(ctx)         // for queries: writes nothing
```

A product brings its tables, its sources and its queries. It keeps no copy of anything in here.

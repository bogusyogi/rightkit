# rightkit-agent-engine-storage-workflow

Workflow persistence of `rightkit-agent-engine-storage`: the workflow journal writer, repository and
trigger writers over one borrowed SQLite connection (feature `workflow`), and the storage error type.
Apps depend on `rightkit-agent-engine-storage`, which owns the schema and migrations and re-exports
what they use.

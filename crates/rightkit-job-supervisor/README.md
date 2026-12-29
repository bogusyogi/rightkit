# rightkit-job-supervisor

The database-free half of `rightkit-job-queue`: `JobError`, the stdio/CLI dispatcher, the engine
supervisor and client, the child supervisor, the doctor probe, leases and the C ABI.

Apps depend on `rightkit-job-queue`, which re-exports all of it under its own feature names.
Depend on this crate directly only if you need no job store.

## Features

Default is empty. `protocol`, `serve`, `input-file`, `doctor`, `supervisor`, `crash`, `ffi`,
`store` (database error classification), `daemon` and `app-cli` (error conversions).

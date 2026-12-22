# rightkit-mail-engine

The engine of a desktop Gmail client, without its UI toolkit: the process that owns the encrypted
database, the `"group.method"` table it serves, the private IPC between it and the app's shell, sync,
outbox, backfill, background jobs, the agent service, the image cache, AI and translation clients,
credential slots and the Pro decision.

## Host contract

The crate names no product. The app supplies a `host::MailHostConfig`: identity, credential item
names, service names, data file names, event names, licence policy, Google client, AI prompts,
error wording and its build identity (`build_info::from_raw` over `env!` values read in the app).
Those names are an installed app's data: changing one looks like a lost mailbox, key or licence.

Every process calls `host::install` before anything else (the shell then calls
`host::install_crash_hook`). `host::host` aborts the process when none is installed.

The engine process is one line:

```rust,ignore
std::process::exit(rightkit_mail_engine::core_main(my_mail_host()));
```

It installs the host and the crash hook itself. The shell starts it with
`ipc::start(locked, limit, prepare)`: `limit` is `ipc::READY_TIMEOUT`, or `ipc::PREPARE_TIMEOUT`
with `prepare`, which only opens and upgrades the database and hosts no agent service. The shell
then takes the `engine::Engine` from `ipc::engine` and ends the engine with `ipc::shutdown`.

Window, tray, commands, the event bridge and the refusal of UI commands while outside changes are
held (`outside::held`, `outside::refuse`, `outside::log_refusal`) belong to the shell.

## Storage

The database is SQLCipher 4 on LibTomCrypt, set by this crate, through `rightkit-mail-store`.

## Environment

`RUNTIME_TIMING_FULL` and `RUNTIME_TIMING_SAMPLE` set how often operation timings are logged.

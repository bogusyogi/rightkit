# rundb: the shared run record

`rundb/` is a Go module for products that keep a record of their own runs and want to query it with SQLite. Gate's `gate-ledger` and Legion's `telemetry` command use it. It has no command, starts nothing and sends nothing.

It is not `rightkit-ledger` (money) and not `rightkit-db` (an application's own data).

## Two packages

| Package | Holds | Imports SQLite |
|---|---|---|
| `rundb` | Record, redaction, journal, cursor reader, process check | No. `go list -deps` proves it |
| `rundb/store` | Opening, lock, snapshots, restore, names of errors | Yes |
| `rundb/store/storetest` | The suite a product runs against its own tables | Yes, in tests |

A hook or a build may import `rundb`. It must never import `rundb/store`.

## Recording

`Append` adds one record with one write to an append-only file. It takes no lock, tries once and does not wait for the disk. The record stands between two line ends, so a record that was torn before it is lost alone. A record is at most 8 KiB, line ends included; a longer one is refused with `ErrTooLong`.

`NewID` gives the id of a live event or a run: 48 bits of time in milliseconds, then 80 random bits, as 32 hex digits. An index on such an id grows at its end, so a sync writes few pages however large the database is. Nothing may read the time from an id; `at` holds it. Where a short form is needed, take the end of the id: the beginning is the same for ids of one moment.

A start and its end are two records with one `run_id`. A run without an end is `interrupted` only when `StateOf` says that its process is gone. `StateOf` answers "gone" only when that is sure: with a start time that is not known, a process that has the number proves nothing. A process on another machine must not be asked for.

On Linux a process's start is counted from the boot, so `ProcessStart` also takes in the boot id: the same number and ticks after a restart are another process. A start that an older version recorded names no boot; when its ticks fit the running process, the answer is unknown.

`parent_run_id` names the run that started this one. A product that hands its work to another program passes its own run id down, and can then count the two once.

`repo` is what `RepoOf` says: the host and path of the remote `origin`, or of the only remote, without scheme, account, port and `.git`. The path is lower case for github.com, which ignores case, and unchanged elsewhere. A repository without a remote gets a random id from `NameRepo`, kept in `rightkit/repo-id` in its Git folder and shared by its worktrees; a clone gets its own. A local path, an SSH alias (a host without a dot) and a short form set with `insteadOf` in the repository's own config are not joined between machines and count as no remote. A short form set in the account's own Git settings is not seen. An older record has the absolute path of the checkout here. `RepoOf` reads files only; it starts no Git and writes nothing. When a repository is renamed or moved, its old records keep the old name; the product joins the two when it reads.

`Redact` runs before anything is stored, and before `Excerpt` cuts a text to 2,048 bytes. It is a list of patterns: a secret of an unknown shape can pass, a value after a one-letter flag such as `-p` can, and so can the second word of a Windows account name with more text after it. Excerpts stay on the machine.

## Reading files

`ReadTail` reads the whole lines after a cursor. A line without an end is left for the next read. A file that is smaller, begins otherwise, or differs in the 64 bytes before the cursor is another file: it is read from its start under the next generation. The product stores the cursor in the same transaction as the rows.

## Export

`Export` writes records into a new folder: `records.ndjson`, and then `manifest.json` with the counts, what is known to be missing, and the SHA-256 of the records. A folder without a manifest is no complete export. Absolute paths become `path-` and 16 digits of a digest, the same for the same path. The digest hides a path from a reader, not from someone who guesses it. `HidePaths` works on patterns: where the last part of a path has a space in it, what follows the space stays.

## The database

A `Store` must be one that the product can fill again from its sources, because a damaged one is replaced.

- **`Sync`** makes the tables, calls the product's `Fill`, and makes a snapshot when the last one is a day old. `Fill` runs outside any transaction and begins its own.
- **`Read`** writes nothing: it makes no file and changes none. When the database is gone or empty, or its `-wal` or `-shm` file is missing, it answers from the newest snapshot, and says so.
- **A newer version** of the tables is refused and not touched. An older one goes through the product's `Upgrade`, in one transaction; without it, it is refused.
- **Snapshots** are standalone files that passed SQLite's integrity check. Two are kept. One with a date in the future is used last and removed first.
- **A damaged database** is replaced by `Sync`: the newest good snapshot plus what the sources hold after its cursors. The damaged files are moved to a quarantine folder, whole. A database that is gone or empty while its snapshots are there is restored in the same way. A locked, full, read-only or newer database is not damage.
- **A crash during the replacement** is ended by the next `Sync`: an intent file names every file with its size and SHA-256. A file that matches neither the old one nor the new one stops everything. The `-shm` file is known by its name only: SQLite makes it again and never saves it.

Files beside `<name>.db`: `<name>.lock`, `<name>.intent.json`, `<name>.restored`, `<name>.snapshots/`, `<name>.quarantine/`.

## Do two readers agree

`rundb/parity` compares two readers of the same records, for example a product's own database and another product's store. A reader writes down what it holds as rows, one JSON object a line: every run with its two event ids, every problem of a device, every hand-over, every conflict and every line it could not read. `Compare` matches rows by their ids. Equal totals prove nothing.

`rundb/parity/cases.json` holds the journals and the rows that every reader must give, for a reader in any language. A step adds its text to a file of the journal, or takes the file's place. The origin `here` is of the device that the reader is on, `devices` names the device of others, and an origin that is not named is a device of its own. A reader in Go passes itself to `paritytest.Run`, which also reads again, reads after a crash before the commit, and reads from nothing. Free text of a failure is not in a row; the problem has its signature.

## A product's part

It brings a schema and its version, `Upgrade` once there is a second version, `Fill`, and its queries. It passes a `storetest.Subject` to `storetest.Run` in its own tests: the suite names each synthetic input, writes it for a journal, and says what the product's tables must then count. A process has one session of a database open at a time. It pins this module by commit, and prints `rundb.Version`. A change here goes into every product before any of them is released with it.

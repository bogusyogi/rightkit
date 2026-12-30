# Changelog

## 0.3.2

- Tests only: past breakages stay caught. The code is the same.

## 0.3.1

- Fix: a scan whose root cannot be shown (a folder that is gone) no longer replaces the saved scan with an empty one; it fails, and `Status::interrupted` says why (`failed: …`) until a scan that covers it finishes (Pulse #574).
- `Status::on_disk`: whether the scan shown has reached the disk (false while saving and after a failed save).

## 0.3.0

- **Breaking:** `Accounting` has a new public field, `provenance`.
- Fixed: several dead network shares held the drive list up two seconds each; they are now asked at the same time. A share that answers its name but not its size keeps its name on the next listing.
- Fixed: `duplicates::is_network_path` refused a local long path written with forward slashes (`//?/C:/...`) as a network path.
- Additive: `Accounting::provenance` (`ByteProvenance`, `ByteSource`) says where the logical, allocated and estimated-reclaim figures of a scan came from; unknown for reports saved earlier.
- Additive: the `rightkit-search-bench` program, a file-search benchmark over a seeded scratch folder with a JSON receipt.
- Additive: `storage_index::{StorageIndex::search_merged, MergedSearch}`, the live index and the saved scan in one bounded answer: a path once with the live row winning, the size and date bounds held, and `sources`, `from_live` and `cut_off` saying what answered. `search_live_first` is unchanged.
- Fixed: `Search::in_folders` ignored the extensions asked.
- Fixed: six or more dead network shares could use up every volume worker, so a local drive was listed as not responding. The new `volumes::answer_in_time_remote`, which `drive_list` uses for a share's capacity, leaves two of the workers free; `WorkersFull::running` is now the number running.
- Fixed: a worker could still be counted when its caller asked about the same mount again, which refused that second query.

## 0.2.10

- Fixed: `StorageIndex::search_live_first` returned nothing when the size asked dropped every live hit, although the saved scan held a match. It now searches the saved scan then, less the files the live index has just measured as too small, and still answers empty when there is no saved scan. Tested on Linux only.

## 0.2.9

- The number before this one is on crates.io with other code: everything since that publication is in this version.

- Fixed, not compiled: a Linux per-volume `.Trash-<uid>` counts as Trash; stopping and at once starting the image card leaves one poller.
- Additive, not compiled: `rules::INITIAL_PACK_JSON`, the initial rule pack, so a host reads it from here instead of keeping a copy.
- Additive, moved from an app, not compiled: `cleanup_runs::{cached_report, restore_fields, move_to_trash}` (the Trash move refuses off macOS and Windows), `cleanup_scan::Activity::moved` and `folder_growth::BackgroundSaves::{latest_scan, growth}`, which wait for saves under way.
- Changed before its first release, not compiled: `compress_run::compress_path` takes `enabled` first and answers `CompressPathError::Off` without it.
- `storage_search::Changed::from_value`, a raw `changed` argument. Moved from a host app. Additive. Not compiled.
- Additive, moved from an app, not compiled: `item_actions::reveal_item`.
- Additive, moved from a host, not compiled: `installer_card::{ImageChoice, InstallerCard::choices}`, the answers the card offers.
- Additive, moved from a host, not compiled: `MountedDisk` from the system monitor's `DiskStatus`.

- Additive, moved from a host, not compiled: `cleanup_runs::background_scan_and_save`, `duplicates::scan_folder_when`, `folder_growth::{history_copy, BackgroundSaves::save_history}` and `storage_index::Host::home_scanned`, which `Host::scanned` now calls for a scan of the home folder. Adds `rightkit-sys` and, on macOS, `rightkit-sysmem`.
- Additive, from a host, written, not compiled: `item_actions::{PREVIEW_REPLY_BYTES, fits_reply}`, the preview size one engine reply carries; the host words the refusal.
- Additive, moved from an app, not compiled: `cli::volumes::has_no_drive` and `scan_summary::bounded_reclaim`.
- Additive, written, not compiled: `compress_run::{compress_status, CompressStatus, ffmpeg_beside_app, FfmpegMissing, DEFAULT_QUALITY, VIDEO_LIMIT}`.
- Rule pack 2: 276 cleanup rules ported from Kudu's rule data (macOS and Windows per-user caches and logs; 92 safe, 184 review), reviewed per bogusyogi/rightkit#1530; Kudu's MIT notice ships in `NOTICE`.
- `volume_usage`: sysinfo 0.40 returns the disk list as a `Result`; an unreadable list leaves the usage unknown (it no longer fails to compile).
- Additive, moved from a host, not compiled: `cli::cleanup::{LONG_CALL_WAIT, is_long_call, supported_home, scan_report}`.
- Fixed (Windows): a drive whose Recycle Bin cannot be read (a locked one) no longer fails the undo and the history of items on another drive. Needs `rightkit-fs` 0.5.6. Written, not compiled.
- Fixed, not compiled: `cleanup_scan` apply measured an item's size after its liveness checks, so a program that started during a long measure could have its folder moved to Trash while in use. The measure now runs first, and the process list is read right before the checks that use it.
- Additive, from a host: `drive_list` and additions to `cleanup_runs`, `compress_run`, `storage_index` and `cli::volumes`. Written, not compiled.
- `cli::volumes::MountedDisk`, in no published version yet, gains `not_responding`; `cli::volumes::is_disk_image_within` is public. Written, not compiled.
- Additive, moved from a host: `installer_card::ImageCardFlow` (Windows), the card for a mounted installer image. Not compiled or run.
- Moved from a host, written, not compiled: `export`, `cli::{scan, history, browse, duplicates}`, `scan::ScanAnswer`, `scan_summary::{rank_folders, reclaim_estimate}`, `history::growth_gap`, `volumes::reclaimable_worth_showing`; `cli::CliFailure` is now `rightkit-app-cli`'s.
- Additive: `cli::requests` and `cli::storage` (bounded scan, saved-scan summary, storage, permission and compression params); written, not compiled.
- Compatible number kept on purpose: `CleanupRule` and `Finding` gain public fields. The crate makes both itself; no caller builds one as a literal.
- Additive, moved from a host: `volumes::share_of` and `volumes::capacity` on unix, which run `mount` and `df`. Not compiled.
- A duplicate scan offered a copy in the Trash as the one to keep; Trash folders are now left out, and such a copy is refused as the kept one. Not compiled.
- A duplicate extra changed or replaced while it was being compared was still moved to the Trash; it now stays. Not compiled.
- A duplicate scan of `/` read files on network drives mounted below it; those folders are now skipped. Not compiled.
- A failed copy to another drive moved the destination to the Trash, with anything others had put there; it now stays, and the message names it. Not compiled.
- A file written while its folder was copied to another drive lost the later bytes to the Trash; the original now stays and the message says where the copy is. Not compiled.
- The storage summary said it was kept up to date after a restart, a stopped scan or a lost watch; it now says so only while a watch runs. Not compiled.

Known limits:

- A `diskutil` that does not answer in time leaves a mounted disk image listed as an ordinary drive, without an eject offer. A next version reports it as kind `unknown`, and eject says it could not tell.

## 0.2.7

- Additive, moved from a host: `find_answer`, a file search answered by the engine's index. Not compiled.
- Additive, moved from a host: `scan_summary`, a saved scan and its growth cut down for a caller. Not compiled.
- New module `storage_index`, from Prana: one held storage scan (walk, publish, live re-read, save, idle unload, search) with its lock order in one struct; files, labels, settings, events and log come from the host's `Host` and `Config`. `LiveRefresh::start` takes any `FnOnce(&str)` for its failure log. Not compiled.
- New module `excluded_scan`: `ExcludingProvider`, `mark_excluded` and `scan_metadata`, taken over from the app. Written, not compiled.
- `folder_index`: `remove_row`, `nearest_indexed`, `first_below`, `same_device` and `child_differences`, from Prana. Not compiled.
- `folder_growth::BackgroundSaves`, from Prana. Not compiled.
- New module `live_refresh`, from Prana: follows a scanned folder's change reports for a host that owns the index. Adds `rightkit-file-watch` and `rightkit-wait`. Not compiled.
- `folder_index::{Row, Folder, folder_view}` and `volumes::df_figures`, from Prana. Not compiled.
- `item_actions::choose_folder`: the system folder chooser with the host's prompt, from Prana. `rightkit-child-process` is now a dependency on every platform. Not compiled.
- A scan at the default limit of 100,000 entries can be saved: the snapshot cap is 128 MiB, not 64. History reads the newest snapshots first, so a spent read budget leaves out the oldest instead of the latest, and `prune` also removes snapshots too old to fit that budget (Prana issue #291). Not compiled.
- A scan holds 16 bytes per file and per folder to recognise ones already counted, not a digest with an empty path (lean scans) or the folder's identity strings. Results are unchanged. Not compiled.
- The cleanup scan walks (size, clone-aware size, newest write) keep only the folders still to read, not every file path, so a wide tree no longer costs memory per file. Results of complete walks are unchanged; a walk stopped by its entry cap may visit a different part of the tree. Not compiled.
- Pack 3: rules for agent model caches, agent temp folders, stale `.graph` indexes and old app backups; `CleanupRule` gains `needs_newer_app`. A RustRight target whose source folder is gone is offered after the grace period, and on Windows a RustRight target can now be moved: its build state, not its age, says it is idle (Prana issue #324). Not compiled.
- `cleanup_scan::CleanupRule` and `cleanup_scan::Finding` gain `needs_admin` (additive, false when absent): a rule declares that moving its items needs administrator rights, and each finding carries it (Pulse issue #325). No rule in the bundled pack sets it. Not compiled.

- Windows scans take a plain local file's size, allocated size, times and file id from the directory record that lists it, instead of opening each file. Directories, reparse points and files whose content is not local are inspected as before, as is a volume without `FileIdExtdDirectoryInfo`. NTFS can leave the record of a hard-linked file behind a change made through another of its names, so totals are to be compared on a real volume.

## 0.2.6
- Additive, from Prana. `cli::cleanup`, the `plan`, `apply`, `restore` and `cleanup-history` commands over an app's engine (`CleanupCli`), and `cli::volumes`, the mounted-drive rows of a `volumes` command. The app passes its command name, help text, engine calls and printing. New dependency on Unix: `rightkit-child-process`.

- #1530: cleanup rules take three optional fields. `deep_recency` requires the whole item to have been quiet for `quiet_days`; `cache_reset` findings are listed and never preselected (a `safe` rule reports them as `review`); `needs_admin` findings are listed, never eligible and refused by `apply`. `CleanupRule` gains these public fields, so code that builds it literally adds them. No bundled rule uses them yet. Not compiled.

- Manifest only, no code change. The Windows `windows` 0.62.2 dependency gains `Win32_Storage_IndexServer`, `Win32_System_Search` and `Win32_System_Services`, so a host that also builds `rightkit-fsindex` on Windows (Pulse engine) and one that does not (Pulse root) resolve the same `windows` feature set and Cargo compiles that crate once (bogusyogi/orthic#36, RR-01 (b)). Not compiled.

## 0.2.5

- `scan::NameIndex::add_subtree(&mut self, sub: &NameIndex) -> bool` (additive; Pulse issue #684): adds a folder the index does not hold, from `sub`, a scan of that folder (`scan_with_names`; its row 0 is the folder, named by its full path). The folder becomes a new child of the live folder at its parent's path, its size and modified time are added to every ancestor, and its rows follow, so a name search finds what is below a folder a live refresh added without waiting for the next scan. `false`, changing nothing, when `sub` is empty, the parent is not a live folder row, or the folder is already a live row (`replace_subtree` is for that). Before, `NameIndex` could only replace the rows below a folder it held, so a host that added a folder to its sizes had to leave the name rows behind. Written, not compiled.
- `volumes::answer_in_time_for(mount, query)` (additive; Pulse issue #447): one probe per mount at a time; a mount whose last probe is still running answers `None` at once and starts no thread. `answer_in_time` is unchanged. Not compiled.

## 0.2.4

- `storage_search`: search of a saved storage scan by name, moved from Pulse's `scanner.rs` (bogusyogi/pulse#643). `Search::new` normalises a query (trimmed, lower-cased; extensions without dot or case; limit default 100, clamped 1..=1000), `Search::in_names(&scan::NameIndex)` matches over the name rows largest first with an extension, size (`min_bytes`) and modified-range (`Changed`) bound and counts matches left out for having no date, `Search::in_folders(&folder_index::Index)` does the same over the folder view when a scan kept no name rows, and `Search::fetch` is how many hits a ranked source should be asked for before the size bound. Additive; nothing existing changed.
- Additive, feature `encode` (off by default; enables an optional `rightkit-ffmpeg` 0.3.5 dependency, default features off): module `compress_run`, the native adapter `compression.rs` asks for. `compress_file(&CompressRun, resolve_ffmpeg, &CancellationToken) -> Result<Compressed, CompressRunError>` compresses one JPEG, PNG, MP4 or MOV into a separate copy in a folder beside the original (plan validated, source revalidated after the run, a copy not smaller than the original deleted, exclusive publish that replaces nothing, savings measured from the written file), `free_output_name`, and `CompressionFormat::from_path_extension`. Errors are `CompressRunError` values; the caller words them. Moved from Pulse's `engine/src/compress.rs` (bogusyogi/pulse#202, #643).

## 0.2.3

- `refresh_schedule`: when to read a changed folder of a live index again (a hold that doubles while it keeps changing) and in what order, moved from Pulse's `scanner.rs` (bogusyogi/pulse#643).

## 0.2.2

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.2.1

- `is_network_path` is public, so a caller can skip network drives before a duplicate scan (bogusyogi/pulse#331).

## 0.2.0

- Breaking for dependents: dependency requirements `rightkit-app-settings` 0.3 -> 0.4. 0.1.2 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.2.0 instead of changing 0.1.2 in place (#1572). No source change in this crate since 0.1.2.

## 0.1.2 (unpublished)

- rightkit#1499, Adrian's rule "unknown liveness is never eligible for cleanup":
  - S3: the Windows held-open probe walks every file under a folder candidate (it already did; now also bounded by time, 30 s). A hit bound, an unreadable entry or a file that cannot be proven closed makes the folder ineligible.
  - S4: a Windows age rule with no owner (temp, downloads, crash dumps, error reports) is never eligible: it is reported with "Can't tell which app owns this", never preselected, and refused at apply.
  - S9 (breaking): `apply`, `apply_with`, `apply_run` and `apply_run_with_rules` take `running: &mut RunningProvider<'_>` (`FnMut() -> Result<Vec<String>, String>`) instead of `&[String]`. It is called again for every item, right before that item is re-checked; an `Err` skips the item as unknown liveness. `running_process_list()` is the ready provider answer (`Err` on an empty list). `scan` still takes `&[String]`.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (Adrian, 2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release, moved from Pulse (`pulse-core`: scan, rules, cleanup, duplicates, folder growth, history, store, snapshot, activity, storage browser, platform identity).
- The cleanup scan's own state folder is a parameter (`cleanup_scan::set_state_app_name`) instead of a fixed product name.

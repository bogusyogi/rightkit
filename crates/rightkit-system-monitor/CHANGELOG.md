# Changelog

## 0.3.5
- New module `windows_sensors` (Windows): `Sampler` over processor times, memory, fixed and removable drives with the USB bus check, hardware adapters, the PDH GPU 3D share, the GPU temperature helper and the ACPI thermal zone, with `Machine`, `Fan`, `Temp` and `cpu_fraction`. The application supplies switches, helper process, thread prefix and log through `Host`. Moved from Pulse's `windows/src/sensors.rs`. Adds the `Win32_System_SystemInformation` feature. Not compiled.

## 0.3.4

- `snapshot::load`/`save` (drive-health history and alerts) now delegate to `rightkit-app-settings` 0.4.6 `read_rebuildable_snapshot`/`replace_rebuildable_snapshot`, so the ten-minute refresh no longer materialises and clones the whole history as a JSON value tree (a `hub-drive-health` private-memory spike). The file keeps its `{"version","data"}` bytes and the same versioning, quarantine and owner-only rules; a save writes compact JSON.

## 0.3.3

- Added `WindowsBattery` and `read_windows_battery()` (Windows): percent, charging (battery flag), minutes to empty, signed watts, temperature (kept within -20 to 100 C), health (full-charge over design capacity) and charge cycles, from `GetSystemPowerStatus` and the battery driver IOCTLs already used by `read_battery` (one 30-second device cache for both). `None` on a PC with no battery. Moved from Pulse's `windows/src/sensors.rs` (bogusyogi/pulse#643). `read_battery` is unchanged. Source only: not compiled or run here.

## 0.3.2

- Logic moved from Pulse into this crate (bogusyogi/pulse#643): see the module docs for what each new module holds.

## 0.3.1

- Replaced unpublished history preference polling with `run(wall_ms)`, reusable `pause()` & explicit `resume()` admission; retained history/cursors survive pause, in-flight publication is suppressed & terminal `stop()` stays irreversible. Host serializes transitions & joins old or pending handles before re-arming.

- Added stoppable system history with bounded visibility leases, monotonic retention & exclusive millisecond cursors.
- Release disk-list admission once per worker so an earlier completion cannot reset the next listing.
- Added `drive_health_windows` (Windows): drive health with persisted `PhysicalDriveN` identities and unelevated native fallbacks over the `drive_health` types. A mount maps to its physical drive through `IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS` (a volume on several drives, or none, is unknown and never sampled); a drive is read through smartctl `/dev/pdN`, then the NVMe SMART / Health log page and the storage reliability counters (PowerShell), then the temperature alone, and keeps its last good reading when all fail. `refresh(dir, candidates, mounts, now)` samples at the ten-minute interval and writes the history and alert files before returning alerts; `report(dir, mounts, now)` is the saved view and never runs a tool. Moved from Pulse's `engine/src/health_windows.rs`.

## 0.3.0

- Breaking for dependents: dependency requirements `rightkit-app-settings` 0.3 -> 0.4. 0.2.0 was published before these requirements were raised; a semver-breaking dependency is a breaking change, so they ship as 0.3.0 instead of changing 0.2.0 in place (#1572). No source change in this crate since 0.2.0.

## 0.2.0 (unpublished)

- rightkit#1483: sysinfo `=0.39.6` to `=0.40.0`. Decision (sysinfo 0.40 makes `System::new`, `Disks::new_with_refreshed_list_specifics` and `Networks::new_with_refreshed_list` return `Result`; `LiveReading` has no unavailable form, so a defaulted infallible constructor would publish a fake reading): constructors are fallible. BREAKING: `LiveSampler::new() -> Result<LiveSampler, SamplerError>` and the `Default` impl is removed; `process_sampler::with_processes` returns `Result<R, SamplerError>`. New public `SamplerError` (Display, Error). Readings that already carry an unavailable form degrade instead of failing: `system_status()` returns Unavailable CPU, memory and swap metrics with the reason as label; `read_network_counters()` is an unavailable observation; `procs()`, `list_disks()`, `mount_points()` and the Windows process details are empty. `live_identity` returns `None`. Callers of `LiveSampler::new` or `with_processes` must handle the `Result` and move to sysinfo 0.40.

## 0.1.1 (unpublished)

- Unit tests and debug-assertion switches removed (2026-11-03: end-to-end tests only; no debug assertions). Release behaviour unchanged.

## 0.1.0 (unreleased)

- First RightKit release: system status and process rows, monitor, processes, process inspection and sampler, GPU temperature, drive health, Windows process details.
- The state folder and the per-process GPU switch are parameters the host app passes instead of reads of its settings.

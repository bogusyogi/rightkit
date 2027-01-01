# Moving from `sysinfo` to `rightkit_sys::system`

PLAN.md S19. The module is behind the `system` feature of `rightkit-sys`. No consumer has moved yet: each move is one version raise
per crate, scheduled by the RightKit merger chat.

A caller changes the path (`sysinfo::X` to `rightkit_sys::system::X`) and drops the dependency on `sysinfo`; the method names,
argument order and meanings are the same except where the last section says otherwise.

## Items used

| sysinfo 0.40 | `rightkit_sys::system` |
|---|---|
| `System::new` | `System::new` |
| `System::refresh_processes(which, remove_dead)` | same |
| `System::refresh_processes_specifics(which, remove_dead, kind)` | same |
| `ProcessesToUpdate::{All, Some}` | same |
| `ProcessRefreshKind::{nothing, everything, with_cmd, with_exe, with_environ, with_user, with_cpu, with_memory, with_disk_usage}` | same |
| `UpdateKind::{Always, OnlyIfNotSet}` | same |
| `System::{processes, process}` | same |
| `Pid::{from_u32, as_u32}`, `get_current_pid` | `Pid::{from_u32, as_u32}`, `current_pid` |
| `Uid` (equality; `**uid` is the number on Unix) | same |
| `Process::{pid, parent, name, exe, cmd, environ, start_time, memory, cpu_usage, user_id, disk_usage}` | same |
| `Process::{kill, kill_with}`, `Signal::{Term, Kill}` | same |
| `DiskUsage::{read_bytes, written_bytes, total_read_bytes, total_written_bytes}` | same |
| `System::host_name` | same |
| `System::{refresh_cpu_usage, global_cpu_usage}`, `MINIMUM_CPU_UPDATE_INTERVAL` | same |
| `System::{refresh_memory, total_memory, used_memory, total_swap, used_swap}` | same |
| `Disks::{new_with_refreshed_list, new_with_refreshed_list_specifics, iter, iter_mut}` | same |
| `Disk::{mount_point, total_space, available_space, is_removable, refresh_specifics}` | same |
| `DiskRefreshKind::{nothing, everything}` | same |
| `Networks::{new_with_refreshed_list, values, iter}` | same |
| `NetworkData::{ip_networks, total_received, total_transmitted}`, `IpNetwork::addr` | same |
| `Error::Other` | `Error::Other` (takes a `String`) |

## Calls by consumer file

Each file changes its `use sysinfo::...` (or `sysinfo::` paths) to `rightkit_sys::system`.

| File under `crates/` | Calls to move |
|---|---|
| `rightkit-send-core/src/discovery.rs` | `Networks::new_with_refreshed_list`, `values`, `ip_networks` (twice) |
| `rightkit-remote-gateway-tools/src/procs.rs` | `System`, `ProcessRefreshKind`, `ProcessesToUpdate`, `UpdateKind`, `Pid`, `Uid`, process getters |
| `rightkit-remote-gateway-tools/src/screen.rs` | `refresh_processes_specifics(Some, everything)`, `start_time` |
| `rightkit-remote-gateway-tools/src/unlock.rs` | `refresh_processes_specifics(All, nothing)`, `parent` |
| `rightkit-remote-gateway/src/chat_term.rs` | `process(Pid::from_u32)`, `parent` |
| `rightkit-ai-accounts/src/desktop.rs` | `cmd`, `exe`, `environ`, `parent`, `name`, `start_time` |
| `rightkit-ai-accounts/src/publisher_process.rs` | `get_current_pid` to `current_pid`, `user_id`, `name`, `exe`, `pid`, `start_time` |
| `rightkit-ai-accounts/src/sync.rs` | `processes`, `exe`, `cmd`, `parent` |
| `rightkit-system-monitor/src/lib.rs` | CPU, memory, swap, `Disks`, `DiskRefreshKind`, process getters, `disk_usage`, `Error` |
| `rightkit-system-monitor/src/monitor.rs` | `Networks`, `iter`, `total_received`, `total_transmitted` |
| `rightkit-system-monitor/src/process_sampler.rs` | `ProcessRefreshKind`, `MINIMUM_CPU_UPDATE_INTERVAL`, `Error::Other` |
| `rightkit-system-monitor/src/process_inspect.rs` | `refresh_processes_specifics(Some, everything)`, `user_id`, `start_time` |
| `rightkit-app-manager/src/app_manager.rs` | `everything`, `exe` |
| `rightkit-app-manager/src/apps_windows/running.rs` | `with_exe(OnlyIfNotSet)`, `exe` |
| `rightkit-app-manager/src/process_control.rs` | `Process` getters, `user_id`, `disk_usage`, `refresh_processes` |
| `rightkit-daemon/src/engine_cli.rs` | `cmd`, `name`, `parent`, `start_time`, `kill`, `kill_with(Signal::Term)` |
| `rightkit-chat-bridge/src/chat/hub.rs` | `System::host_name` |
| `rightkit-chat-bridge-adapters/src/chat/routing.rs` | `refresh_processes(Some)`, `process` |
| `rightkit-chat-bridge-core/src/chat/identity.rs` | `host_name`, ancestry walk: `pid`, `name`, `parent`, `start_time` |
| `rightkit-chat-bridge-core/src/chat/antigravity.rs` | `with_exe(Always)`, `exe` |
| `rightkit-chat-bridge-core/src/chat/deliver_claude/sessions.rs` | `exe`, `cmd`, `environ`, `parent`, `start_time` |
| `rightkit-chat-bridge-core/src/chat/codex_hook/parking.rs` | `cmd`, `name`, `parent`, `processes` |
| `rightkit-chat-bridge-core/src/chat/codex_hook/queue.rs` | `current_pid`, `refresh_processes(Some, false)`, `start_time` |
| `rightkit-chat-bridge-core/src/chat/store/files.rs` | a kept `System`, `refresh_processes(Some, true)`, `process` |
| `rightkit-disk-cleanup/src/cleanup_scan.rs` | `refresh_processes(All)`, `name` |
| `rightkit-disk-cleanup/src/platform/unix_native.rs` | `Disks`, `mount_point` |

## Where it differs on purpose

- `kill` and `kill_with` send nothing when the pid now belongs to a process with another start time, or on Unix when the pid would
  address a process group.
- Windows: `kill` ends the process with `TerminateProcess` instead of running `taskkill.exe /F`. `Signal::Term` still answers None.
- Windows: `exe` is None where sysinfo gave an empty path, and paths longer than 260 characters are whole.
- Windows: `environ` is read by 64-bit builds only.
- `current_pid` cannot fail.
- Windows: `cpu_usage` covers the time between readings from the second one; sysinfo's second is an average since boot.
- Linux: `cpu_usage` is given from the second reading even when the first found no CPU time used; sysinfo leaves 0 there.
- `global_cpu_usage` on Windows comes from `GetSystemTimes`, not a performance counter.

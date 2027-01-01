//! `rightkit_sys::system` against sysinfo 0.40 on the same machine, read one straight after the other.

#![cfg(any(windows, target_os = "macos", target_os = "linux"))]

use rightkit_sys::system as ours;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

struct Sleeper(Child);

impl Drop for Sleeper {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn sleeper() -> Sleeper {
    let mut command = if cfg!(windows) {
        let mut c = Command::new("ping");
        c.args(["-n", "60", "127.0.0.1"]);
        c
    } else {
        let mut c = Command::new("sleep");
        c.arg("60");
        c
    };
    command.env("RK_PARITY", "a value with spaces");
    Sleeper(command.stdout(Stdio::null()).spawn().expect("sleeper"))
}

fn theirs_all() -> sysinfo::System {
    let mut system = sysinfo::System::new().expect("sysinfo");
    system.refresh_processes_specifics(
        sysinfo::ProcessesToUpdate::All,
        true,
        sysinfo::ProcessRefreshKind::everything(),
    );
    system
}

fn ours_all() -> ours::System {
    let mut system = ours::System::new().expect("system");
    system.refresh_processes_specifics(
        ours::ProcessesToUpdate::All,
        true,
        ours::ProcessRefreshKind::everything(),
    );
    system
}

/// sysinfo answers an empty path on Windows where this module answers none.
fn path(exe: Option<&Path>) -> Option<PathBuf> {
    exe.filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
}

#[test]
fn this_process_and_a_child_read_the_same() {
    let child = sleeper();
    std::thread::sleep(Duration::from_millis(500));
    let theirs = theirs_all();
    let mine = ours_all();
    let me = std::process::id();
    assert_eq!(
        ours::current_pid().unwrap().as_u32(),
        sysinfo::get_current_pid().unwrap().as_u32()
    );
    for pid in [me, child.0.id()] {
        let a = theirs
            .process(sysinfo::Pid::from_u32(pid))
            .expect("sysinfo lists it");
        let b = mine.process(ours::Pid::from_u32(pid)).expect("we list it");
        assert_eq!(b.name(), a.name(), "name of {pid}");
        assert_eq!(path(b.exe()), path(a.exe()), "exe of {pid}");
        assert_eq!(b.cmd(), a.cmd(), "cmd of {pid}");
        assert_eq!(b.start_time(), a.start_time(), "start of {pid}");
        assert_eq!(
            b.parent().map(ours::Pid::as_u32),
            a.parent().map(|p| p.as_u32()),
            "parent of {pid}"
        );
        let set = |v: &[std::ffi::OsString]| v.iter().cloned().collect::<BTreeSet<_>>();
        assert_eq!(set(b.environ()), set(a.environ()), "environ of {pid}");
        #[cfg(unix)]
        assert_eq!(
            b.user_id().map(|u| **u),
            a.user_id().map(|u| **u),
            "user of {pid}"
        );
        #[cfg(windows)]
        assert_eq!(
            b.user_id().is_some(),
            a.user_id().is_some(),
            "user of {pid}"
        );
        let (x, y) = (a.memory() as f64, b.memory() as f64);
        assert!((x - y).abs() <= x * 0.2 + 4e6, "memory of {pid}: {x} {y}");
    }
    let b = mine.process(ours::Pid::from_u32(child.0.id())).unwrap();
    assert!(
        b.environ()
            .iter()
            .any(|v| v == "RK_PARITY=a value with spaces"),
        "environment of the child was not read"
    );
}

#[test]
fn the_process_table_matches() {
    let before = ours_all();
    let theirs = theirs_all();
    let after = ours_all();
    let mut ours_by_pid = BTreeMap::new();
    for system in [&before, &after] {
        for (pid, process) in system.processes() {
            ours_by_pid.insert(pid.as_u32(), process);
        }
    }
    // Alive in both of our readings, so sysinfo had the chance to see it; and the reverse.
    let missed: Vec<u32> = before
        .processes()
        .keys()
        .filter(|p| after.process(**p).is_some())
        .map(|p| p.as_u32())
        .filter(|p| theirs.process(sysinfo::Pid::from_u32(*p)).is_none())
        .collect();
    let extra: Vec<u32> = theirs
        .processes()
        .keys()
        .map(|p| p.as_u32())
        .filter(|p| !ours_by_pid.contains_key(p))
        .collect();
    let allowed = 5 + theirs.processes().len() / 20;
    assert!(missed.len() <= allowed, "only ours: {missed:?}");
    assert!(extra.len() <= allowed, "only sysinfo's: {extra:?}");

    let mut differences = Vec::new();
    let mut compared = 0;
    for (pid, a) in theirs.processes() {
        let Some(b) = ours_by_pid.get(&pid.as_u32()) else {
            continue;
        };
        compared += 1;
        let same = b.name() == a.name()
            && b.start_time() == a.start_time()
            && b.parent().map(ours::Pid::as_u32) == a.parent().map(|p| p.as_u32())
            && path(b.exe()) == path(a.exe())
            && b.cmd() == a.cmd();
        #[cfg(unix)]
        let same = same && b.user_id().map(|u| **u) == a.user_id().map(|u| **u);
        if !same {
            differences.push(format!(
                "{pid}: sysinfo {:?} {} {:?} {:?} {:?}\n ours {:?} {} {:?} {:?} {:?}",
                a.name(),
                a.start_time(),
                a.parent(),
                a.exe(),
                a.cmd(),
                b.name(),
                b.start_time(),
                b.parent(),
                b.exe(),
                b.cmd(),
            ));
        }
    }
    assert!(compared > 5, "compared only {compared}");
    assert!(
        differences.len() <= 3,
        "{} of {compared} differ:\n{}",
        differences.len(),
        differences.join("\n")
    );
    // Which processes belong to the same owner as this one.
    let me = std::process::id();
    let my_a = theirs
        .process(sysinfo::Pid::from_u32(me))
        .unwrap()
        .user_id();
    let my_b = after.process(ours::Pid::from_u32(me)).unwrap().user_id();
    let owners: Vec<u32> = theirs
        .processes()
        .iter()
        .filter_map(|(pid, a)| {
            let b = ours_by_pid.get(&pid.as_u32())?;
            ((a.user_id() == my_a) != (b.user_id() == my_b)).then_some(pid.as_u32())
        })
        .collect();
    assert!(owners.len() <= 3, "ownership differs for {owners:?}");
}

#[test]
fn cpu_use_and_disk_counters_of_a_busy_process_match() {
    let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let busy = {
        let stop = stop.clone();
        std::thread::spawn(move || {
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                std::hint::spin_loop();
            }
        })
    };
    let pid = std::process::id();
    let (a_pid, b_pid) = (sysinfo::Pid::from_u32(pid), ours::Pid::from_u32(pid));
    let mut theirs = sysinfo::System::new().unwrap();
    let mut mine = ours::System::new().unwrap();
    let mut refresh = || {
        theirs.refresh_cpu_usage();
        mine.refresh_cpu_usage();
        theirs.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[a_pid]), true);
        mine.refresh_processes(ours::ProcessesToUpdate::Some(&[b_pid]), true);
    };
    // sysinfo on Linux gives no percentage when its first reading of a process found no CPU time at
    // all, as a test program that has only just started has. Let the busy thread use some first.
    std::thread::sleep(Duration::from_millis(500));
    refresh();
    std::thread::sleep(Duration::from_secs(2));
    refresh();
    // sysinfo on Windows fills its second reading with the average since boot; the third is the first
    // that covers only the time between two readings.
    if cfg!(windows) {
        std::thread::sleep(Duration::from_secs(2));
        refresh();
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    busy.join().unwrap();
    let a = theirs.process(a_pid).unwrap();
    let b = mine.process(b_pid).unwrap();
    assert!(b.cpu_usage() > 20.0, "busy process reads {}", b.cpu_usage());
    assert!(
        (a.cpu_usage() - b.cpu_usage()).abs() < 35.0,
        "process cpu: sysinfo {} ours {}",
        a.cpu_usage(),
        b.cpu_usage()
    );
    assert!(
        (theirs.global_cpu_usage() - mine.global_cpu_usage()).abs() < 35.0,
        "global cpu: sysinfo {} ours {}",
        theirs.global_cpu_usage(),
        mine.global_cpu_usage()
    );
    let (x, y) = (a.disk_usage(), b.disk_usage());
    let near = |x: u64, y: u64| x.abs_diff(y) <= 8 << 20;
    assert!(
        near(x.total_read_bytes, y.total_read_bytes)
            && near(x.total_written_bytes, y.total_written_bytes),
        "disk: sysinfo {x:?} ours {y:?}"
    );
}

#[test]
fn memory_and_host_name_match() {
    let mut theirs = sysinfo::System::new().unwrap();
    let mut mine = ours::System::new().unwrap();
    theirs.refresh_memory();
    mine.refresh_memory();
    assert_eq!(mine.total_memory(), theirs.total_memory());
    let near = |a: u64, b: u64| a.abs_diff(b) <= theirs.total_memory() / 10;
    assert!(
        near(mine.used_memory(), theirs.used_memory()),
        "used memory"
    );
    assert!(near(mine.total_swap(), theirs.total_swap()), "total swap");
    assert!(near(mine.used_swap(), theirs.used_swap()), "used swap");
    assert_eq!(
        ours::System::host_name().unwrap(),
        sysinfo::System::host_name().unwrap()
    );
}

#[test]
fn disks_match() {
    let theirs = sysinfo::Disks::new_with_refreshed_list().unwrap();
    let mine = ours::Disks::new_with_refreshed_list().unwrap();
    let a: BTreeMap<PathBuf, (bool, u64, u64)> = theirs
        .iter()
        .map(|d| {
            let of = (d.is_removable(), d.total_space(), d.available_space());
            (d.mount_point().to_path_buf(), of)
        })
        .collect();
    let b: BTreeMap<PathBuf, (bool, u64, u64)> = mine
        .iter()
        .map(|d| {
            let of = (d.is_removable(), d.total_space(), d.available_space());
            (d.mount_point().to_path_buf(), of)
        })
        .collect();
    assert_eq!(
        b.keys().collect::<Vec<_>>(),
        a.keys().collect::<Vec<_>>(),
        "mount points"
    );
    assert!(!b.is_empty(), "no disk listed");
    for (mount, (removable, total, free)) in &a {
        let ours = b[mount];
        assert_eq!((ours.0, ours.1), (*removable, *total), "{mount:?}");
        assert!(
            ours.2.abs_diff(*free) <= total / 100 + (64 << 20),
            "{mount:?} free"
        );
    }
    let bare =
        ours::Disks::new_with_refreshed_list_specifics(ours::DiskRefreshKind::nothing()).unwrap();
    assert!(
        bare.iter().all(|d| d.total_space() == 0),
        "asked for no sizes"
    );
}

#[test]
fn network_interfaces_addresses_and_counters_match() {
    let before = ours::Networks::new_with_refreshed_list().unwrap();
    let theirs = sysinfo::Networks::new_with_refreshed_list().unwrap();
    let after = ours::Networks::new_with_refreshed_list().unwrap();
    let a: BTreeSet<_> = theirs.keys().cloned().collect();
    let b: BTreeSet<_> = after.keys().cloned().collect();
    assert_eq!(b, a, "interface names");
    assert!(!b.is_empty(), "no interface listed");
    for (name, data) in &theirs {
        let (first, last) = (&before[name], &after[name]);
        let x: BTreeSet<_> = data
            .ip_networks()
            .iter()
            .map(|n| (n.addr, n.prefix))
            .collect();
        let y: BTreeSet<_> = last
            .ip_networks()
            .iter()
            .map(|n| (n.addr, n.prefix))
            .collect();
        assert_eq!(y, x, "addresses of {name:?}");
        let between = |low: u64, value: u64, high: u64| low <= value && value <= high;
        assert!(
            between(
                first.total_received(),
                data.total_received(),
                last.total_received()
            ),
            "received on {name:?}: {} {} {}",
            first.total_received(),
            data.total_received(),
            last.total_received()
        );
        assert!(
            between(
                first.total_transmitted(),
                data.total_transmitted(),
                last.total_transmitted()
            ),
            "transmitted on {name:?}"
        );
    }
}

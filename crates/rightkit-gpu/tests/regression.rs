//! Behavioral regression tests for `rightkit-gpu`.
//!
//! Exercises backend policy, crash sentinel refcounting, adaptive memory budget,
//! exit gate shutdown semantics, and context limit parsing without requiring a
//! live GPU driver.

#![cfg(not(target_arch = "wasm32"))]

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use rightkit_gpu::backend::{
    BackendChoice, Backends, begin_startup_marker, choose, default_compute_backends,
    default_window_backends, dx12_compiler, instance_flags, parse_backends, read_init_marker,
    resolve, set_init_marker, startup_failed, startup_succeeded, take_init_marker,
    with_init_marker, with_marker,
};
use rightkit_gpu::exit::GpuGate;
use rightkit_gpu::{
    ContextOptions, LimitsCap, MemoryBudget, footprint, initial, parse_limits_cap, pick_adapter,
    wgpu,
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(label: &str) -> Self {
        let id = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!(
            "rightkit-gpu-reg-{}-{}-{id}",
            std::process::id(),
            label
        ));
        std::fs::create_dir_all(&path).expect("create temp dir");
        Self { path }
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
    }
}

#[test]
fn backend_policy_enforces_per_os_defaults_and_wgpu_off_guard() {
    assert_eq!(parse_backends(""), None);
    assert_eq!(parse_backends("   "), None);
    assert_eq!(parse_backends("not-a-backend"), None);
    assert_eq!(parse_backends("auto"), Some(BackendChoice::Auto));
    assert_eq!(parse_backends("default"), Some(BackendChoice::Auto));
    assert_eq!(parse_backends("glow"), Some(BackendChoice::Auto));
    for off in ["off", "none", "cpu", "0", "false", "NO"] {
        assert_eq!(
            parse_backends(off),
            Some(BackendChoice::Off),
            "off spelling {off:?}"
        );
    }
    assert_eq!(
        parse_backends("DX12"),
        Some(BackendChoice::Use(Backends::DX12))
    );
    assert_eq!(
        parse_backends("vulkan,gl"),
        Some(BackendChoice::Use(Backends::VULKAN | Backends::GL))
    );

    // App variable wins over WGPU_BACKEND; WGPU_BACKEND=off is ignored (never turns GPU off).
    assert_eq!(
        choose("APP_GPU", Some("off"), Some("vulkan")),
        BackendChoice::Off
    );
    assert_eq!(choose("APP_GPU", None, Some("off")), BackendChoice::Auto);
    assert_eq!(
        choose("APP_GPU", Some("invalid"), Some("metal")),
        BackendChoice::Use(Backends::METAL)
    );
    assert_eq!(choose("APP_GPU", None, None), BackendChoice::Auto);

    // Windows defaults strictly to DX12 (never touches Vulkan by default — issue #136).
    assert_eq!(default_compute_backends("windows"), Backends::DX12);
    assert_eq!(default_window_backends("windows"), Backends::DX12);
    assert_eq!(default_compute_backends("macos"), Backends::METAL);
    assert_eq!(default_window_backends("ios"), Backends::METAL);
    assert_eq!(default_compute_backends("linux"), Backends::PRIMARY);
    assert_eq!(
        default_window_backends("linux"),
        Backends::PRIMARY | Backends::GL
    );

    // Resolve intersects compiled backends and falls back to default when uncompiled.
    assert_eq!(
        resolve(BackendChoice::Off, Backends::DX12, Backends::DX12),
        None
    );
    assert_eq!(
        resolve(BackendChoice::Auto, Backends::DX12, Backends::DX12),
        Some(Backends::DX12)
    );
    assert_eq!(
        resolve(
            BackendChoice::Use(Backends::VULKAN | Backends::GL),
            Backends::DX12,
            Backends::VULKAN | Backends::DX12
        ),
        Some(Backends::VULKAN)
    );
    assert_eq!(
        resolve(
            BackendChoice::Use(Backends::GL),
            Backends::DX12,
            Backends::DX12
        ),
        Some(Backends::DX12)
    );

    // DX12 shader compiler defaults to FXC (issue #471), including on invalid env values.
    assert!(matches!(dx12_compiler(None), wgpu::Dx12Compiler::Fxc));
    assert!(matches!(
        dx12_compiler(Some("fxc")),
        wgpu::Dx12Compiler::Fxc
    ));
    assert!(matches!(
        dx12_compiler(Some("not-a-compiler")),
        wgpu::Dx12Compiler::Fxc
    ));

    // VALIDATION_INDIRECT_CALL is stripped by default (#250) and on "0", enabled otherwise.
    let with_flag = wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL;
    assert!(
        !instance_flags(with_flag, None).contains(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL)
    );
    assert!(
        !instance_flags(with_flag, Some("0"))
            .contains(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL)
    );
    assert!(
        instance_flags(wgpu::InstanceFlags::empty(), Some("1"))
            .contains(wgpu::InstanceFlags::VALIDATION_INDIRECT_CALL)
    );
}

#[test]
fn crash_sentinel_refcounts_nested_scopes_and_survives_panic_cleanup() {
    // Sole test in the binary that touches the process-global MARKER tracker.
    struct ClearMarkerOnDrop;
    impl Drop for ClearMarkerOnDrop {
        fn drop(&mut self) {
            set_init_marker(None);
        }
    }
    let _reset = ClearMarkerOnDrop;

    let dir = TempDir::new("marker");
    let marker = dir.path.join("gpu-init.marker");

    // Without a configured path, begin_startup_marker returns false and writes nothing.
    set_init_marker(None);
    assert!(!begin_startup_marker(Backends::DX12));
    assert_eq!(read_init_marker(&marker), None);

    set_init_marker(Some(marker.clone()));

    // Normal scope creates marker while inside and removes it on exit.
    let inside = with_marker("device creation", || read_init_marker(&marker));
    assert!(
        inside
            .as_deref()
            .is_some_and(|text| text.contains("GPU device creation started"))
    );
    assert!(!marker.exists());

    // Panic inside with_init_marker still disarms and removes the marker (process survived).
    let panicked = std::panic::catch_unwind(|| {
        with_init_marker(Backends::METAL, || {
            assert!(marker.exists());
            panic!("simulated driver panic");
        });
    });
    assert!(panicked.is_err());
    assert!(!marker.exists());

    // Overlapping startup guard and driver-work scope: marker stays until BOTH leave.
    assert!(begin_startup_marker(Backends::VULKAN));
    assert!(marker.exists());
    with_marker("kernel compilation", || {
        // Finishing startup while inner scope is still active must NOT remove the marker yet.
        startup_succeeded();
        assert!(marker.exists());
    });
    assert!(!marker.exists());

    // Simulate a previous crash leaving a marker on disk: read keeps it, take removes it.
    assert!(begin_startup_marker(Backends::DX12));
    let snapshot = read_init_marker(&marker).expect("marker readable");
    assert!(snapshot.contains("startup"));
    assert!(marker.exists(), "read_init_marker must not delete the file");
    let taken = take_init_marker(&marker).expect("take_init_marker reads");
    assert_eq!(taken, snapshot);
    assert!(!marker.exists(), "take_init_marker removes the file");
    startup_failed();
}

#[test]
fn memory_budget_admits_head_unconditionally_enforces_exclusivity_and_adapts_on_oom() {
    assert_eq!(footprint(100, 50), 100 * 50 * 64);
    assert_eq!(footprint(usize::MAX, usize::MAX), u64::MAX);
    assert_eq!(initial(128 << 20), 1 << 30);
    assert_eq!(initial(2 << 30), 3 << 30);

    // 1 GiB ceiling.
    let budget = MemoryBudget::new(1 << 30);

    // First render is always admitted even when larger than the ceiling.
    let oversize = budget.admit(2 << 30, false, || true);
    assert!(oversize.is_some());
    // While oversize is running, another render cannot fit and returns None when stop() is true.
    assert!(budget.admit(1 << 20, false, || true).is_none());
    drop(oversize);

    // Two 512 MiB renders fit concurrently under a 1 GiB limit.
    let p1 = budget.admit(512 << 20, false, || true).expect("p1 fits");
    let p2 = budget.admit(512 << 20, false, || true).expect("p2 fits");
    // A third render exceeds the 1 GiB limit.
    assert!(budget.admit(1, false, || true).is_none());
    drop(p1);
    drop(p2);

    // Exclusive (`alone = true`) blocks even tiny concurrent renders.
    let solo = budget.admit(1 << 20, true, || true).expect("solo fits");
    assert!(budget.admit(1, false, || true).is_none());
    drop(solo);

    // OOM halves limit (1 GiB -> 512 MiB -> 256 MiB floor).
    budget.out_of_memory();
    let a = budget.admit(300 << 20, false, || true).expect("first fits");
    // 300 + 300 = 600 MiB > 512 MiB, so second is refused.
    assert!(budget.admit(300 << 20, false, || true).is_none());
    drop(a);

    // Repeated OOM stops at the 256 MiB floor: two 128 MiB renders still fit together.
    for _ in 0..10 {
        budget.out_of_memory();
    }
    let f1 = budget.admit(128 << 20, false, || true).expect("f1");
    let f2 = budget
        .admit(128 << 20, false, || true)
        .expect("f2 at floor");
    assert!(budget.admit(1, false, || true).is_none());
    drop(f1);
    drop(f2);

    // Succeeded grows the budget back toward the 1 GiB ceiling (1/16th per step).
    for _ in 0..16 {
        budget.succeeded();
    }
    let g1 = budget.admit(512 << 20, false, || true).expect("g1");
    let g2 = budget.admit(512 << 20, false, || true).expect("g2 regrown");
    drop(g1);
    drop(g2);
}

#[test]
fn gpu_gate_blocks_new_work_after_close_and_wakes_wait_idle_when_in_flight_finishes() {
    let gate = Arc::new(GpuGate::new());
    assert!(gate.wait_idle(Duration::ZERO));

    let w1 = gate.enter().expect("open gate admits w1");
    let w2 = gate.enter().expect("nested enter admits w2");
    assert!(!gate.wait_idle(Duration::ZERO));

    gate.close();
    assert!(gate.enter().is_none(), "closed gate must refuse new work");
    assert!(!gate.wait_idle(Duration::ZERO));

    drop(w1);
    assert!(!gate.wait_idle(Duration::ZERO));

    // Spawn a thread that drops the final Work guard while wait_idle blocks on the condvar.
    let gate_wait = Arc::clone(&gate);
    let waiter = std::thread::spawn(move || gate_wait.wait_idle(Duration::from_secs(30)));
    drop(w2);
    assert!(waiter.join().expect("waiter thread"));
    assert!(gate.wait_idle(Duration::ZERO));
}

#[test]
fn context_options_limits_cap_and_adapter_picking_match_contract() {
    let opts = ContextOptions::new(Backends::DX12, "regression-device");
    assert_eq!(opts.backends, Backends::DX12);
    assert_eq!(opts.label, "regression-device");
    assert_eq!(opts.min_storage_buffers_per_stage, 8);
    assert!(!opts.low_power);
    assert!(opts.adapter_name.is_none());
    assert!(opts.limits_cap.is_none());

    assert_eq!(parse_limits_cap(""), None);
    assert_eq!(parse_limits_cap("not-a-number"), None);

    let default_limits = wgpu::Limits::default();
    for alias in ["webgpu", "downlevel", "DEFAULT"] {
        assert_eq!(
            parse_limits_cap(alias),
            Some(LimitsCap {
                storage_binding_bytes: default_limits.max_storage_buffer_binding_size,
                buffer_bytes: default_limits.max_buffer_size,
            })
        );
    }
    assert_eq!(
        parse_limits_cap("64MiB"),
        Some(LimitsCap {
            storage_binding_bytes: 64 << 20,
            buffer_bytes: 128 << 20,
        })
    );
    assert_eq!(
        parse_limits_cap("32MB"),
        Some(LimitsCap {
            storage_binding_bytes: 32 << 20,
            buffer_bytes: 64 << 20,
        })
    );
    // Zero clamps to 1 MiB storage binding / 2 MiB buffer.
    assert_eq!(
        parse_limits_cap("0"),
        Some(LimitsCap {
            storage_binding_bytes: 1 << 20,
            buffer_bytes: 2 << 20,
        })
    );

    let names = vec![
        "Integrated GPU".to_string(),
        "Discrete GPU".to_string(),
        "Discrete GPU".to_string(),
    ];
    assert_eq!(pick_adapter(&names, "Discrete GPU"), Some(1));
    assert_eq!(pick_adapter(&names, "Missing GPU"), None);
}

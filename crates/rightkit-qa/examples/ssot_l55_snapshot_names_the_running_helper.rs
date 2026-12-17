//! L55 (27 November, run-85e08a58): a journeys snapshot refused "while configured app/helper processes run
//! (pulse.exe)" and the run was read as the gate failing. The refusal must name the offending process, and a
//! process that is not running must not stop the snapshot. Real processes, real data folder, the public API.
//!
//! Written to run on every host (`cargo test -p rightkit-qa --example ssot_l55_snapshot_names_the_running_helper`):
//! the helper is a copy of `sleep` (Unix) or `ping` (Windows) run as `rk-l55-helper`, the image name `ps` and `tasklist` report.
//!
//! An example, not a file in tests/: rightkit-qa 0.10.25 is published and its package ships tests/, so a new test
//! there would change that version's files. examples/ is not in the package's `include`, so this ships nowhere.

fn main() {}

#[cfg(test)]
mod l55 {
    use std::path::Path;
    use std::process::{Child, Command, Stdio};

    use rightkit_qa::config::SnapshotConfig;
    use rightkit_qa::snapshot::arm;

    struct Helper(Child);

    impl Drop for Helper {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// The image name the helper runs under: a copy of a stock long-running program under a name nothing else uses.
    fn image() -> &'static str {
        if cfg!(windows) {
            "rk-l55-helper.exe"
        } else {
            "rk-l55-helper"
        }
    }

    fn helper(root: &Path) -> Helper {
        let target = root.join(image());
        let (source, args): (std::path::PathBuf, Vec<&str>) = if cfg!(windows) {
            let system = std::env::var_os("SystemRoot")
                .map(std::path::PathBuf::from)
                .unwrap_or_else(|| "C:\\Windows".into());
            (
                system.join("System32").join("PING.EXE"),
                vec!["-n", "120", "127.0.0.1"],
            )
        } else {
            let found = ["/bin/sleep", "/usr/bin/sleep"]
                .iter()
                .map(std::path::PathBuf::from)
                .find(|p| p.exists());
            (found.expect("a sleep program"), vec!["120"])
        };
        std::fs::copy(&source, &target).unwrap_or_else(|e| {
            panic!("copying {} to {}: {e}", source.display(), target.display())
        });
        let child = Command::new(&target)
            .args(args)
            .stdout(Stdio::null())
            .spawn()
            .unwrap_or_else(|e| panic!("start the helper process {}: {e}", target.display()));
        Helper(child)
    }

    fn config(data: &Path, names: &[&str]) -> SnapshotConfig {
        SnapshotConfig {
            extra_paths: vec![format!("{}/", data.display())],
            process_names: names.iter().map(|n| n.to_string()).collect(),
            ..SnapshotConfig::default()
        }
    }

    #[test]
    fn l55_a_helper_that_runs_at_restore_or_arm_is_named_in_the_refusal_and_a_quiet_machine_restores(
    ) {
        let root = std::env::temp_dir().join(format!("rk-l55-{}", std::process::id()));
        let data = root.join("apps").join("pulse-data");
        let managed = root.join("managed-qa-root");
        std::fs::create_dir_all(&data).unwrap();
        std::fs::create_dir_all(&managed).unwrap();
        std::fs::write(data.join("state.json"), "{\"before\":true}\n").unwrap();
        let read = || std::fs::read_to_string(data.join("state.json")).unwrap();

        // Good control: with the named helper not running, the snapshot is taken and restores the data folder.
        let image = image();
        let armed = arm("pulse", &config(&data, &[image]), &managed).unwrap_or_else(|e| {
            panic!("a snapshot with the named helper not running was refused: {e}")
        });
        std::fs::write(data.join("state.json"), "{\"during\":true}\n").unwrap();
        armed
            .restore()
            .unwrap_or_else(|e| panic!("the restore on a quiet machine failed: {e}"));
        assert_eq!(
            read(),
            "{\"before\":true}\n",
            "the control snapshot did not restore the data folder"
        );

        // The incident: the snapshot is armed, then the helper (pulse.exe, from a tool call's plugin hook) runs during
        // the window. The restore refuses, names the process, keeps its marker, and changes nothing.
        let armed = arm("pulse", &config(&data, &[image]), &managed)
            .unwrap_or_else(|e| panic!("arming again: {e}"));
        std::fs::write(data.join("state.json"), "{\"during\":true}\n").unwrap();
        let running = helper(&root);
        let refused = match armed.restore() {
            Ok(_) => panic!("a restore went ahead while {image} was running"),
            Err(e) => e.to_string(),
        };
        assert!(
            refused.contains("snapshot refuses while configured app/helper processes run")
                && refused
                    .to_lowercase()
                    .contains(image.trim_end_matches(".exe"))
                && refused.contains("marker retained"),
            "the refusal does not name the running helper {image}: {refused}"
        );
        assert_eq!(
            read(),
            "{\"during\":true}\n",
            "a refused restore changed the data folder"
        );

        // And the same helper stops a new snapshot from being taken, by name.
        let again = match arm("pulse", &config(&data, &[image]), &managed) {
            Ok(_) => panic!("a snapshot was taken while {image} was running"),
            Err(e) => e.to_string(),
        };
        assert!(
            again.contains("is running")
                && again
                    .to_lowercase()
                    .contains(image.trim_end_matches(".exe")),
            "the arm refusal does not name {image}: {again}"
        );
        drop(running);
        let _ = std::fs::remove_dir_all(&root);
    }
}

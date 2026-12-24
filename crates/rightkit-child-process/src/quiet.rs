/// Runs `command` to its end and returns its stdout. A failed exit is an error with what it wrote
/// to stderr. There is no deadline: for a helper that waits for a person.
pub fn run_or_stderr(command: &mut std::process::Command) -> Result<Vec<u8>, String> {
    let out = command.output().map_err(|e| e.to_string())?;
    if out.status.success() {
        Ok(out.stdout)
    } else {
        Err(String::from_utf8_lossy(&out.stderr).trim().to_string())
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_failed_program_is_its_trimmed_standard_error() {
        let shell = |script: &str| {
            let mut command = std::process::Command::new("/bin/sh");
            command.args(["-c", script]);
            run_or_stderr(&mut command)
        };
        assert_eq!(shell("printf out; printf note >&2"), Ok(b"out".to_vec()));
        assert_eq!(shell("echo ' no ' >&2; exit 1"), Err("no".to_string()));
    }
}

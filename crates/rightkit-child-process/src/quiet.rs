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

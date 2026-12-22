/// Run arbitrary blocking work (filesystem, OS credential store, Windows
/// Hello, CPU-heavy parsing, repo calls that take the writer mutex) on the
/// blocking pool. A join error maps to `Err("<caller_op> join: ..")`; callers
/// whose command returns a bare value (not `Result`) handle it with a
/// documented fallback.
pub async fn run_blocking<T, F>(caller_op: &'static str, f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| format!("{caller_op} join: {e}"))
}

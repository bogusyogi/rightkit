//! A command's work on the blocking pool, with one rule for a task that did not finish.

/// Run `work` on the blocking pool and return what it answered. A task that did not finish is
/// `Err("<context>: <join error>")`.
pub async fn run<T, F>(context: &'static str, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    run_value(context, work).await?
}

/// [`run`] for work that cannot fail itself.
pub async fn run_value<T, F>(context: &'static str, work: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> T + Send + 'static,
{
    tauri::async_runtime::spawn_blocking(work)
        .await
        .map_err(|error| format!("{context}: {error}"))
}

//! Tells running language servers that a file on disk changed. The language-server crate sits
//! above the tools that write files, so it installs the hook when it first starts a server.

use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::OnceLock;

pub type DocumentHook = fn(PathBuf, PathBuf) -> Pin<Box<dyn Future<Output = ()> + Send>>;

static HOOK: OnceLock<DocumentHook> = OnceLock::new();

pub fn set_document_hook(hook: DocumentHook) {
    let _ = HOOK.set(hook);
}

pub async fn document_mutated(workspace_root: &Path, path: &Path) {
    if let Some(hook) = HOOK.get() {
        hook(workspace_root.to_path_buf(), path.to_path_buf()).await;
    }
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn without_a_server_a_change_is_a_no_op() {
        super::document_mutated(std::path::Path::new("."), std::path::Path::new("a.rs")).await;
    }
}

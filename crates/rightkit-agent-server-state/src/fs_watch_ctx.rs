//! What the filesystem watch routes hold in place of the whole daemon state.

use crate::{api::DaemonState, api_fs_watch::FsWatchManager};

#[derive(Clone)]
pub struct FsWatchCtx {
    pub fs_watch: FsWatchManager,
}

impl DaemonState {
    pub fn fs_watch_ctx(&self) -> FsWatchCtx {
        FsWatchCtx {
            fs_watch: self.fs_watch.clone(),
        }
    }
}

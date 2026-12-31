//! The read side of a session that a route handler holds in place of the whole daemon state.

pub use rightkit_agent_server_session::session_reader::SessionReader;

use crate::api::DaemonState;

impl DaemonState {
    pub fn session_reader(&self) -> SessionReader {
        SessionReader::new(
            self.sessions.clone(),
            self.storage.clone(),
            self.database_path.clone(),
        )
    }
}

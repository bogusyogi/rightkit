use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use crate::api::{DaemonState, LiveSession, SharedStorage};

#[derive(Clone)]
pub struct SessionControl(DaemonState);

impl DaemonState {
    pub fn session_control(&self) -> SessionControl {
        SessionControl(self.clone())
    }
}

impl SessionControl {
    pub fn get_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.0.get_session(id)
    }

    pub async fn resume_session(&self, id: &str) -> Option<Arc<LiveSession>> {
        self.0.resume_session(id).await
    }

    pub fn sessions(&self) -> &Mutex<HashMap<String, Arc<LiveSession>>> {
        &self.0.sessions
    }

    pub fn storage(&self) -> Option<&SharedStorage> {
        self.0.storage.as_ref()
    }
}

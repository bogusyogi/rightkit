//! What the SkillOpt routes hold in place of the whole daemon state.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use rightkit_agent_server_host::license_handle::License;

#[derive(Clone)]
pub struct SkillOptCtx {
    pub skillopt_runs: Arc<Mutex<rightkit_agent_learning::SkillOptimizationStore>>,
    pub skillopt_store_path: Option<PathBuf>,
    pub license: License,
}

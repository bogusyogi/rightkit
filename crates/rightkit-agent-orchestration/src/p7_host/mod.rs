//! Runtime host layer. Policy is declared here; every other module lives in
//! `rightkit-agent-platform-assurance` and is re-exported.

use rightkit_agent_platform_assurance::p7_host::sha256_prefixed;
pub use rightkit_agent_platform_assurance::p7_host::*;

pub mod policy;

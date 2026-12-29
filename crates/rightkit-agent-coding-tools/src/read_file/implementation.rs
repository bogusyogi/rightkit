// `read_file` — read a file from the workspace, with optional line offset/limit.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use rightkit_pdf::inspect::text::{PdfTextError, PdfTextReader};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
mod hashline;
#[allow(unused_imports)]
pub use hashline::*;
mod tool_and_rich_readers;
#[allow(unused_imports)]
pub use tool_and_rich_readers::*;
mod pdf;
#[allow(unused_imports)]
pub use pdf::*;
mod paths;
#[allow(unused_imports)]
pub use paths::*;

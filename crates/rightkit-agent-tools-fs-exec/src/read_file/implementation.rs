// `read_file` — read a file from the workspace, with optional line offset/limit.

use crate::context::ToolContext;
use crate::tool_trait::{Tool, ToolResult};
use rightkit_agent_policy::{CapabilityClass, PermissionDecision, PermissionEngine};
use rightkit_pdf::inspect::text::{PdfTextError, PdfTextReader};
use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};
mod hashline;
pub use hashline::*;
mod tool_and_rich_readers;
pub use tool_and_rich_readers::*;
mod pdf;
pub use crate::path_access::*;
pub use pdf::*;

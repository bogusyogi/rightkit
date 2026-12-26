//! `transcript.show`: one source's saved transcript, held to the source's duration.

use std::path::Path;

use serde::Deserialize;
use serde_json::{json, Value};

use crate::engine::{bad, find_source, load_transcript};
use crate::{Access, Project, ProjectError};

/// `transcript.show {source}`: `source` is a source id or a file name.
pub fn m_transcript_show(dir: &Path, params: &Value) -> Result<Value, ProjectError> {
    #[derive(Deserialize)]
    struct P {
        source: String,
    }
    let q: P =
        serde_json::from_value(params.clone()).map_err(|e| bad(format!("invalid params: {e}")))?;
    let p = Project::open(dir, Access::Read)?;
    let record = find_source(&p, &q.source)?.clone();
    let t = load_transcript(&p, record.id.as_str())?;
    Ok(json!({"transcript": t}))
}

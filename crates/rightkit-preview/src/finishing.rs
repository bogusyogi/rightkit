//! Per-source colour finishing: the chain an export applies to a source before composition.

use std::collections::BTreeMap;

use rightkit_timeline::SourceId;
use serde_json::Value;

/// One source's colour finishing for the preview: the chain the export applies to that source
/// before composition, as the engine's `colour.chain` reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceFinishing {
    /// Comma-joined ffmpeg filter chain; empty when the source decodes as is.
    pub filter: String,
    /// Identity of `filter` and of any file it reads; part of every decoded-pixel cache key.
    pub signature: String,
}

/// Colour finishing per source; an empty map previews the sources ungraded.
pub type Finishing = BTreeMap<SourceId, SourceFinishing>;

/// `colour.chain` reply -> [`Finishing`]. Every entry must carry both fields.
pub fn parse_finishing(reply: &Value) -> Result<Finishing, String> {
    let sources = reply
        .get("sources")
        .and_then(Value::as_object)
        .ok_or("colour.chain reply has no sources")?;
    let mut out = Finishing::new();
    for (id, entry) in sources {
        let id = SourceId::new(id.clone()).map_err(|e| e.to_string())?;
        let field = |key: &str| entry.get(key).and_then(Value::as_str).map(str::to_string);
        let (Some(filter), Some(signature)) = (field("filter"), field("signature")) else {
            return Err(format!(
                "colour.chain entry for {id} lacks filter or signature"
            ));
        };
        out.insert(id, SourceFinishing { filter, signature });
    }
    Ok(out)
}

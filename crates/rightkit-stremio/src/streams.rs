//! What a candidate plays, and the opaque ids candidates are listed under.

use serde_json::{json, Value};

use crate::{Candidate, Result, StremioError};

pub(crate) fn random_id() -> Result<String> {
    let bytes = rightkit_crypto::random_bytes(16)
        .map_err(|e| StremioError::new("random_unavailable", format!("OS random source: {e}")))?;
    Ok(bytes.iter().map(|b| format!("{b:02x}")).collect())
}

/// What a candidate plays: `direct` (a URL for the native player), `torrent` (for the stream server) or
/// `external` (for the browser). Unsupported candidates are refused, and so is a link whose host name does not
/// resolve to public addresses only. That is a check, not a pin: the player and the browser look the name up again.
///
/// It may wait on a name lookup: clone the candidate out of [`crate::Candidates`] rather than hold its lock here.
pub fn resolve(candidate: &Candidate) -> Result<Value> {
    if let Candidate::Direct { url, .. } | Candidate::External { url } = candidate {
        rightkit_http::urlguard::ensure_public_and_resolved(url)
            .map_err(|e| StremioError::new("stream_unsupported", e))?;
    }
    Ok(match candidate {
        Candidate::Direct { url, title } => {
            json!({ "kind": "direct", "url": url, "title": title })
        }
        Candidate::Torrent {
            info_hash,
            file_idx,
            trackers,
            title,
        } => json!({
            "kind": "torrent", "infoHash": info_hash, "fileIdx": file_idx, "trackers": trackers, "title": title,
        }),
        Candidate::External { url } => json!({ "kind": "external", "url": url }),
        Candidate::Unsupported { reason } => {
            return Err(StremioError::new("stream_unsupported", reason.clone()))
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // rk-test: pure
    #[test]
    fn candidate_ids_are_opaque() {
        let a = random_id().expect("OS random source");
        assert_eq!(a.len(), 32);
        assert_ne!(a, random_id().expect("OS random source"));
    }

    // rk-test: contract
    #[test]
    fn a_link_that_does_not_resolve_to_a_public_address_is_not_played() {
        // `.invalid` never resolves: the text passes as a public link, so only the lookup can refuse it.
        let candidate = crate::classify_stream(&json!({ "url": "https://private.invalid/a.mkv" }));
        assert!(matches!(candidate, Candidate::Direct { .. }));
        assert_eq!(
            resolve(&candidate).expect_err("unresolved").code,
            "stream_unsupported"
        );
        // A candidate the app built itself is checked too.
        let built = Candidate::External {
            url: "https://127.0.0.1/x".into(),
        };
        assert_eq!(
            resolve(&built).expect_err("private").code,
            "stream_unsupported"
        );
    }
}

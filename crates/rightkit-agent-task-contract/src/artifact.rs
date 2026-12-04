//! Artifact reference: a pointer to a kept file or result and the scope that says who may reach it.
//!
//! The reference holds no content, no path and no URL. The bytes live in the host's store; the digest
//! lets any computer check what it fetched. The scope is checked by [`ArtifactScope::permits`] on every
//! access, so an artifact is reachable from every computer that is allowed to see it and from no other.

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::principal::{IdError, PersonScope, check_id};

/// Version of the [`ArtifactRef`] record.
pub const ARTIFACT_REF_SCHEMA_VERSION: u32 = 1;
/// Version of the [`ArtifactScope`] record.
pub const ARTIFACT_SCOPE_SCHEMA_VERSION: u32 = 1;
/// Vocabulary version for [`ArtifactVisibility`].
pub const ARTIFACT_VISIBILITY_SCHEMA_VERSION: u32 = 1;

/// Who may reach an artifact, besides its owner. Kebab-case tag on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum ArtifactVisibility {
    /// The owning person only, on any of their computers.
    Person,
    /// The people of the owner's household. A household is not a superuser: this must be chosen.
    Household,
    /// The owning person and the named agents only (a specialist's own files stay with it).
    Agents { agent_ids: Vec<String> },
    /// The owning person and the one task it was made for.
    Task { task_id: String },
}

/// The scope of one artifact.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactScope {
    pub schema_version: u32,
    pub owner: PersonScope,
    pub visibility: ArtifactVisibility,
    /// A sensitive domain (health, finance) with its own key. A reader needs a selection for it, so such an
    /// artifact stays out of the general thread, the daily brief and any coding agent unless chosen.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
}

/// Who is asking to reach an artifact.
#[derive(Clone, Copy, Debug)]
pub struct ArtifactReader<'a> {
    pub person: &'a PersonScope,
    pub agent_id: Option<&'a str>,
    pub task_id: Option<&'a str>,
    /// Sensitive domains the person selected for this reader.
    pub domains: &'a [String],
}

impl ArtifactScope {
    pub fn validate(&self) -> Result<(), IdError> {
        self.owner.validate()?;
        match &self.visibility {
            ArtifactVisibility::Person | ArtifactVisibility::Household => {}
            ArtifactVisibility::Agents { agent_ids } => {
                for id in agent_ids {
                    check_id("agent_id", id)?;
                }
            }
            ArtifactVisibility::Task { task_id } => check_id("task_id", task_id)?,
        }
        if let Some(domain) = &self.domain {
            check_id("domain", domain)?;
        }
        Ok(())
    }

    /// Whether `reader` may reach the artifact. Another person never may, unless the visibility is
    /// `household` and both belong to the same household. A sensitive `domain` additionally needs the
    /// reader to have it selected.
    pub fn permits(&self, reader: &ArtifactReader<'_>) -> bool {
        if let Some(domain) = &self.domain
            && !reader.domains.iter().any(|d| d == domain)
        {
            return false;
        }
        let owner = reader.person.same_person(&self.owner);
        match &self.visibility {
            ArtifactVisibility::Person => owner,
            ArtifactVisibility::Household => owner || reader.person.same_household(&self.owner),
            ArtifactVisibility::Agents { agent_ids } => {
                owner
                    && reader
                        .agent_id
                        .is_none_or(|agent| agent_ids.iter().any(|a| a == agent))
            }
            ArtifactVisibility::Task { task_id } => {
                owner && reader.task_id.is_some_and(|task| task == task_id)
            }
        }
    }
}

/// Why an artifact reference is refused.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum ArtifactError {
    #[error("{0}")]
    Id(#[from] IdError),
    #[error("digest must be sha256: followed by 64 lowercase hex characters")]
    Digest,
}

/// A kept file or result, by reference.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ArtifactRef {
    pub schema_version: u32,
    pub artifact_id: String,
    /// Rises when the artifact is replaced; an older revision stays readable by its own reference.
    pub revision: u64,
    /// Media type (`application/pdf`).
    pub media_type: String,
    /// `sha256:<64 lowercase hex>` of the bytes.
    pub digest: String,
    pub size_bytes: u64,
    pub scope: ArtifactScope,
    /// The agent that made or received it, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<String>,
    /// The task it came from or was made for, when there is one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub task_id: Option<String>,
    pub created_at_ms: u64,
}

impl ArtifactRef {
    pub fn validate(&self) -> Result<(), ArtifactError> {
        check_id("artifact_id", &self.artifact_id)?;
        check_id("media_type", &self.media_type)?;
        self.scope.validate()?;
        let digest_ok = self.digest.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        });
        if !digest_ok {
            return Err(ArtifactError::Digest);
        }
        Ok(())
    }
}

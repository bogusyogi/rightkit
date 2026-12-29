//! Sensor identity: the key that names one analyser server, and the check tiers.

use serde::{Deserialize, Serialize};
use xxhash_rust::xxh3::xxh3_128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorLanguage {
    Rust,
    TypeScript,
    Python,
    Swift,
}

impl SensorLanguage {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Rust => "rust",
            Self::TypeScript => "typescript",
            Self::Python => "python",
            Self::Swift => "swift",
        }
    }

    pub fn from_extension(extension: &str) -> Option<Self> {
        match extension {
            "rs" => Some(Self::Rust),
            "ts" | "tsx" | "js" | "jsx" | "mjs" | "cjs" | "mts" | "cts" => Some(Self::TypeScript),
            "py" | "pyi" => Some(Self::Python),
            "swift" => Some(Self::Swift),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SensorTier {
    Syntax = 0,
    FastLocal = 1,
    LiveSemantic = 2,
    Targeted = 3,
    Full = 4,
}

impl SensorTier {
    pub fn p95_budget_ms(self) -> Option<u64> {
        match self {
            Self::Syntax => Some(100),
            Self::FastLocal => Some(300),
            Self::LiveSemantic => Some(2000),
            Self::Targeted | Self::Full => None,
        }
    }

    pub fn needs_resident(self) -> bool {
        self >= Self::LiveSemantic
    }
}

pub fn digest_parts(parts: &[&str]) -> String {
    let mut buffer = Vec::new();
    for part in parts {
        buffer.extend_from_slice(&(part.len() as u64).to_le_bytes());
        buffer.extend_from_slice(part.as_bytes());
    }
    format!("{:032x}", xxh3_128(&buffer))
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct SensorKey {
    pub repository_root: String,
    pub language: SensorLanguage,
    pub toolchain_version: String,
    pub config_hash: String,
    pub target_and_features: String,
}

impl SensorKey {
    pub fn new(
        repository_root: impl Into<String>,
        language: SensorLanguage,
        toolchain_version: impl Into<String>,
        config_hash: impl Into<String>,
        target_and_features: impl Into<String>,
    ) -> Self {
        Self {
            repository_root: repository_root.into(),
            language,
            toolchain_version: toolchain_version.into(),
            config_hash: config_hash.into(),
            target_and_features: target_and_features.into(),
        }
    }

    pub fn digest(&self) -> String {
        digest_parts(&[
            &self.repository_root,
            self.language.as_str(),
            &self.toolchain_version,
            &self.config_hash,
            &self.target_and_features,
        ])
    }
}

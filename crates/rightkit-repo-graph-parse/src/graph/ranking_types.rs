//! Ranking provider types.
//!
//! Port of `blueprint/src/providers/ranking/types.mjs`: a ranking provider either proposes
//! candidates only or re-ranks them with explainable components.

/// The role a ranking provider plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RankingType {
    CandidateProvider,
    Reranker,
}

/// Every ranking type, in declaration order.
pub const RANKING_TYPES: [RankingType; 2] = [RankingType::CandidateProvider, RankingType::Reranker];

impl RankingType {
    /// The wire name of the type.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CandidateProvider => "candidate-only",
            Self::Reranker => "explainable-components",
        }
    }

    /// The type a wire name denotes.
    pub fn from_name(name: &str) -> Option<Self> {
        RANKING_TYPES
            .into_iter()
            .find(|candidate| candidate.as_str() == name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wire_names_round_trip() {
        for ranking in RANKING_TYPES {
            assert_eq!(RankingType::from_name(ranking.as_str()), Some(ranking));
        }
        assert_eq!(RankingType::from_name("other"), None);
    }
}

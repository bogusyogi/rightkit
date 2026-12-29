//! Provider precision tiers.
//!
//! Port of `blueprint/src/graph/precision-tiers.mjs`. A precision tier is a property of a provider
//! (what class of analysis it can reach), distinct from the confidence tier of one edge: a
//! compiler-precision provider can still emit an unresolved-confidence edge. Ordered most to least
//! precise: COMPILER (a real compiler, type checker or indexer), AST (a real parser: structure is
//! exact, cross-reference resolution is still a name match) and LEXICAL (text patterns).

use super::PrecisionTier;

/// Most to least precise; index 0 is the highest tier.
pub const PRECISION_TIER_ORDER: [PrecisionTier; 3] = [
    PrecisionTier::Compiler,
    PrecisionTier::Ast,
    PrecisionTier::Lexical,
];

impl PrecisionTier {
    /// The wire name of the tier: `COMPILER`, `AST` or `LEXICAL`.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Compiler => "COMPILER",
            Self::Ast => "AST",
            Self::Lexical => "LEXICAL",
        }
    }

    /// The tier a wire name denotes.
    pub fn from_name(name: &str) -> Option<Self> {
        PRECISION_TIER_ORDER
            .into_iter()
            .find(|tier| tier.as_str() == name)
    }

    /// Position in [`PRECISION_TIER_ORDER`]; 0 is the most precise.
    pub const fn rank(self) -> usize {
        match self {
            Self::Compiler => 0,
            Self::Ast => 1,
            Self::Lexical => 2,
        }
    }

    /// What the tier can and cannot prove.
    pub const fn description(self) -> &'static str {
        match self {
            Self::Compiler => "Compiler/indexer-backed (SCIP or equivalent) symbol resolution. Reads an externally produced index; blueprint never vendors or runs an indexer itself.",
            Self::Ast => "Real-parser (tree-sitter) structural extraction. Containment/definition edges are exact; cross-reference resolution is still name-match heuristic.",
            Self::Lexical => "Regex/text-pattern extraction with no parser and no compiler. The deterministic baseline every repo gets.",
        }
    }

    /// Whether this tier is strictly more precise than `other`.
    pub const fn more_precise_than(self, other: Self) -> bool {
        self.rank() < other.rank()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_runs_from_compiler_to_lexical() {
        assert!(PrecisionTier::Compiler.more_precise_than(PrecisionTier::Ast));
        assert!(PrecisionTier::Ast.more_precise_than(PrecisionTier::Lexical));
        assert_eq!(PrecisionTier::from_name("AST"), Some(PrecisionTier::Ast));
        assert_eq!(PrecisionTier::from_name("ast"), None);
    }
}

//! D9 structural fidelity dual oracles (`canonical_ooxml_fingerprint` and `semantic_digest`).

pub mod digest;
pub mod fingerprint;

pub use digest::{
    DigestDifference, ParagraphDigest, SemanticDigest, StoryDigest, diff_semantic_digests,
    semantic_digest,
};
pub use fingerprint::{
    CanonicalTreeDiff, DEFAULT_TREE_DIFF_BUDGET, TreeDiffReach, canonical_ooxml_fingerprint,
    canonical_ooxml_hash, canonical_tree_diff,
};

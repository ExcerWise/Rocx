/// Maximum character count accepted for a single paragraph proofing pass (`128 Ki` chars).
pub const MAX_PROOF_PARAGRAPH_CHARS: usize = 128 * 1024;

/// Maximum combined byte size for a Hunspell `.aff` + `.dic` dictionary pair (`16 MiB`).
pub const MAX_DICTIONARY_BYTES: usize = 16 * 1024 * 1024;

/// Maximum number of installed Hunspell dictionary packs retained simultaneously.
pub const MAX_INSTALLED_DICTIONARIES: usize = 128;

/// Maximum number of spelling or rule suggestions retained per [`crate::ProofSpan`].
pub const MAX_SUGGESTIONS_PER_WORD: usize = 8;

/// Maximum number of [`crate::ProofSpan`] diagnostics emitted for a single paragraph.
pub const MAX_SPANS_PER_PARAGRAPH: usize = 2_000;

/// Maximum number of paragraph proofing results retained in [`crate::ProofEngine`]'s cache.
pub const MAX_PROOF_CACHE_ENTRIES: usize = 8_192;

/// Maximum byte length permitted for an outgoing LanguageTool `/v2/check` request (`32 KiB`).
pub const MAX_LT_REQUEST_BYTES: usize = 32 * 1024;

/// Maximum response body byte length accepted from a LanguageTool server (`512 KiB`).
pub const MAX_LT_RESPONSE_BYTES: usize = 512 * 1024;

/// Maximum number of LanguageTool diagnostics retained for a single paragraph.
pub const MAX_LT_MATCHES_PER_PARAGRAPH: usize = 100;

/// Maximum Unicode scalar character length of a single word eligible for Liang hyphenation.
pub const MAX_HYPHEN_WORD_CHARS: usize = 64;

/// Maximum byte size accepted for a single Liang hyphenation `.pat` / `.dic` pattern payload (`4 MiB`).
pub const MAX_HYPHEN_PATTERNS_BYTES: usize = 4 * 1024 * 1024;

/// Maximum byte size accepted for a single MyThes `.dat` thesaurus payload (`16 MiB`).
pub const MAX_THESAURUS_BYTES: usize = 16 * 1024 * 1024;

/// Maximum raw byte size accepted when importing and normalizing an upstream MyThes `.dat` payload (`48 MiB`).
pub const MAX_THESAURUS_RAW_IMPORT_BYTES: usize = 48 * 1024 * 1024;

/// Maximum number of senses permitted per headword in a MyThes `.dat` thesaurus entry.
pub const MAX_THESAURUS_SENSES: usize = 32;

/// Maximum number of synonyms (or antonyms) permitted per sense in a MyThes `.dat` thesaurus entry.
pub const MAX_THESAURUS_SYNONYMS: usize = 64;

/// Maximum byte size accepted for a single compliance rule-pack JSON payload (`512 KiB`).
pub const MAX_COMPLIANCE_PACK_BYTES: usize = 512 * 1024;

/// Maximum number of rules permitted inside a single compliance rule package.
pub const MAX_COMPLIANCE_RULES_PER_PACK: usize = 256;

/// Maximum number of installed compliance rule packages retained simultaneously.
pub const MAX_INSTALLED_COMPLIANCE_PACKS: usize = 64;

/// Maximum number of read-only IT-managed compliance rule packages retained simultaneously.
pub const MAX_MANAGED_COMPLIANCE_PACKS: usize = 64;

/// Maximum number of custom declarative zones allowed in a single compliance rule package.
pub const MAX_COMPLIANCE_ZONES_PER_PACK: usize = 32;

/// Maximum aggregate term count across `terminology` and `capitalization` entries per pack.
pub const MAX_COMPLIANCE_TERMS_PER_PACK: usize = 2_000;

/// Maximum UTF-8 byte length permitted for any compliance regex pattern.
pub const MAX_COMPLIANCE_REGEX_PATTERN_BYTES: usize = 1_024;

/// Maximum number of compiled regular expressions permitted per compliance pack.
pub const MAX_COMPLIANCE_REGEX_PER_PACK: usize = 96;

/// Maximum compiled regex NFA size limit (`RegexBuilder::size_limit`, `256 KiB`).
pub const MAX_COMPLIANCE_REGEX_COMPILE_BYTES: usize = 256 * 1024;

/// Maximum compiled regex DFA size limit (`RegexBuilder::dfa_size_limit`, `256 KiB`).
pub const MAX_COMPLIANCE_REGEX_DFA_BYTES: usize = 256 * 1024;

/// Maximum number of diagnostics emitted by a single compliance rule on one paragraph.
pub const MAX_COMPLIANCE_MATCHES_PER_RULE_PARAGRAPH: usize = 128;

/// Maximum number of `excludePatterns` entries permitted on a single compliance rule.
pub const MAX_COMPLIANCE_EXCLUDE_PATTERNS_PER_RULE: usize = 16;

/// Maximum number of paragraphs scanned during a document-level compliance audit.
pub const MAX_DOCUMENT_COMPLIANCE_PARAGRAPHS: usize = 50_000;

/// Maximum total diagnostics returned by a document-level compliance audit.
pub const MAX_DOCUMENT_COMPLIANCE_ISSUES: usize = 5_000;

/// Maximum number of session-scoped ignored compliance occurrences.
pub const MAX_IGNORED_COMPLIANCE_OCCURRENCES: usize = 4_096;

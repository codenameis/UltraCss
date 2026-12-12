use thiserror::Error;

/// Errors returned by the `ultracss` parsing and evaluation engine.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
#[non_exhaustive]
pub enum CssError {
    /// Unknown property or shorthand identifier.
    #[error("unknown CSS property: {0}")]
    UnknownProperty(String),
    /// Invalid property value for the target descriptor grammar.
    #[error("invalid CSS value for `{property}`: {value}")]
    InvalidValue {
        /// Property name.
        property: String,
        /// Rejected value text.
        value: String,
    },
    /// Malformed CSS syntax structure.
    #[error("CSS syntax error at byte {offset}: {reason}")]
    Syntax {
        /// Byte offset into input source.
        offset: usize,
        /// Reason description.
        reason: &'static str,
    },
    /// Maximum `var()` substitution depth exceeded or cycle detected.
    #[error("custom property cycle or depth overflow while resolving `{0}`")]
    VarCycle(String),
    /// Fixed-bit arena index capacity (`24-bit` or `16-bit`) exceeded.
    #[error("style arena `{arena}` exceeded capacity limit {limit}")]
    ArenaCapacityExceeded {
        /// Arena slab name.
        arena: &'static str,
        /// Inclusive maximum capacity limit.
        limit: u32,
    },
    /// Unsupported vendor-prefixed pseudo-element selector ignored non-fatally.
    #[error("unsupported vendor pseudo-element selector ignored: `{0}`")]
    UnsupportedSelector(String),
}

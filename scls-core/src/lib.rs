//! `scls-core` is an editor-agnostic completion library.
//!
//! It provides completion context, candidate types, a provider trait, a
//! provider registry, filtering and ranking helpers, cancellation, and
//! built-in providers for words, snippets, paths, unicode input and citations.
//! It does not depend on LSP types; use `scls-lsp` for the LSP adapter.

pub mod completion;
pub mod context;
pub mod matcher;
pub mod providers;
pub mod settings;
pub mod snippets;

pub use completion::{
    CompletionEngine, CompletionItem, CompletionKind, CompletionProvider, CompletionTextEdit,
    Documentation, DocumentationFormat, InsertTextFormat, ProviderGroup,
};
pub use context::{Cancellation, CompletionContext, CompletionInput, Position, Range};
pub use matcher::{
    RopeReader, ac_searcher, char_is_char_prefix, char_is_word, match_priority, matches, search,
    sort_text, starts_with_caseless,
};
pub use settings::{CompletionSettings, PartialCompletionSettings};
pub use snippets::{Snippet, UnicodeInputItem};

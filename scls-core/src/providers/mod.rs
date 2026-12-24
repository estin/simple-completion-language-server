pub mod path;
pub mod snippet;
pub mod unicode_input;
pub mod word;

#[cfg(feature = "citation")]
pub mod citation;

pub use path::PathProvider;
pub use snippet::SnippetProvider;
pub use unicode_input::UnicodeInputProvider;
pub use word::WordProvider;

#[cfg(feature = "citation")]
pub use citation::CitationProvider;

use crate::completion::CompletionEngine;
use crate::settings::CompletionSettings;
use crate::snippets::{Snippet, UnicodeInputItem};

impl CompletionEngine {
    /// Build an engine with the built-in providers registered.
    #[must_use]
    pub fn with_default_providers(
        settings: CompletionSettings,
        snippets: Vec<Snippet>,
        unicode_input: Vec<UnicodeInputItem>,
    ) -> Self {
        let mut engine = Self::new(settings);
        engine.register_provider(word::WordProvider);
        engine.register_provider(snippet::SnippetProvider::new(snippets));
        engine.register_provider(unicode_input::UnicodeInputProvider::new(unicode_input));
        engine.register_provider(path::PathProvider);
        #[cfg(feature = "citation")]
        engine.register_provider(citation::CitationProvider::new());
        engine
    }
}

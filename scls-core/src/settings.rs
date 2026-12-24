use serde::Deserialize;

/// Completion settings. Shared by every consumer of `scls-core`.
#[derive(Debug, Clone, Deserialize)]
#[allow(
    clippy::struct_excessive_bools,
    reason = "Each feature can be enabled independently"
)]
pub struct CompletionSettings {
    pub max_chars_prefix_len: usize,
    pub snippets_first: bool,
    pub snippets_inline_by_word_tail: bool,
    pub case_sensitive: bool,
    // citation
    pub citation_prefix_trigger: String,
    pub citation_bibfile_extract_regexp: String,
    pub citation_fallback_bibfile_path: Option<String>,
    // feature flags
    pub feature_words: bool,
    pub feature_snippets: bool,
    pub feature_unicode_input: bool,
    pub feature_paths: bool,
    pub feature_citations: bool,
}

/// Partial settings accepted from configuration updates.
#[derive(Debug, Clone, Default, Deserialize)]
pub struct PartialCompletionSettings {
    pub max_chars_prefix_len: Option<usize>,
    /// Legacy name for `max_chars_prefix_len`.
    pub max_path_chars: Option<usize>,
    pub snippets_first: Option<bool>,
    pub snippets_inline_by_word_tail: Option<bool>,
    pub case_sensitive: Option<bool>,
    // citation
    pub citation_prefix_trigger: Option<String>,
    pub citation_bibfile_extract_regexp: Option<String>,
    pub citation_fallback_bibfile_path: Option<String>,
    // feature flags
    pub feature_words: Option<bool>,
    pub feature_snippets: Option<bool>,
    pub feature_unicode_input: Option<bool>,
    pub feature_paths: Option<bool>,
    pub feature_citations: Option<bool>,

    #[serde(flatten)]
    pub extra: Option<serde_json::Value>,
}

impl Default for CompletionSettings {
    fn default() -> Self {
        Self {
            max_chars_prefix_len: 64,
            snippets_first: false,
            snippets_inline_by_word_tail: false,
            case_sensitive: false,
            citation_prefix_trigger: "@".to_string(),
            citation_bibfile_extract_regexp: r#"bibliography:\s*['"\[]*([~\w\./\\-]*)['"\]]*"#
                .to_string(),
            citation_fallback_bibfile_path: None,
            feature_words: false,
            feature_snippets: true,
            feature_unicode_input: false,
            feature_paths: false,
            feature_citations: false,
        }
    }
}

impl CompletionSettings {
    #[must_use]
    pub fn apply_partial_settings(&self, settings: PartialCompletionSettings) -> Self {
        Self {
            max_chars_prefix_len: settings
                .max_chars_prefix_len
                .or(settings.max_path_chars)
                .unwrap_or(self.max_chars_prefix_len),
            snippets_first: settings.snippets_first.unwrap_or(self.snippets_first),
            snippets_inline_by_word_tail: settings
                .snippets_inline_by_word_tail
                .unwrap_or(self.snippets_inline_by_word_tail),
            case_sensitive: settings.case_sensitive.unwrap_or(self.case_sensitive),
            citation_prefix_trigger: settings
                .citation_prefix_trigger
                .unwrap_or_else(|| self.citation_prefix_trigger.clone()),
            citation_bibfile_extract_regexp: settings
                .citation_bibfile_extract_regexp
                .unwrap_or_else(|| self.citation_bibfile_extract_regexp.clone()),
            citation_fallback_bibfile_path: settings
                .citation_fallback_bibfile_path
                .or_else(|| self.citation_fallback_bibfile_path.clone()),
            feature_words: settings.feature_words.unwrap_or(self.feature_words),
            feature_snippets: settings.feature_snippets.unwrap_or(self.feature_snippets),
            feature_unicode_input: settings
                .feature_unicode_input
                .unwrap_or(self.feature_unicode_input),
            feature_paths: settings.feature_paths.unwrap_or(self.feature_paths),
            feature_citations: settings.feature_citations.unwrap_or(self.feature_citations),
        }
    }
}

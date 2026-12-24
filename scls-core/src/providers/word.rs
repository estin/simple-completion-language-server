use crate::completion::{CompletionItem, CompletionKind, CompletionProvider, ProviderGroup};
use crate::context::CompletionContext;
use crate::matcher::{ac_searcher, search, sort_text};
use async_trait::async_trait;
use std::collections::HashSet;

/// Completes words found in the current document and other open documents.
pub struct WordProvider;

#[async_trait]
impl CompletionProvider for WordProvider {
    fn name(&self) -> &'static str {
        "word"
    }

    fn group(&self) -> ProviderGroup {
        ProviderGroup::Words
    }

    async fn complete(&self, context: &CompletionContext) -> anyhow::Result<Vec<CompletionItem>> {
        let settings = &context.settings;
        if !settings.feature_words {
            return Ok(Vec::new());
        }
        let prefix = context.word_prefix();
        if prefix.is_empty() {
            return Ok(Vec::new());
        }

        let ac = ac_searcher(prefix, settings.case_sensitive)?;
        let mut words = HashSet::with_capacity(100);

        search(
            prefix,
            &context.text,
            &ac,
            &mut words,
            settings.case_sensitive,
        )?;
        for text in &context.other_texts {
            context.check_cancelled()?;
            search(prefix, text, &ac, &mut words, settings.case_sensitive)?;
        }

        let range = context.replacement_range(prefix.chars().count());
        Ok(words
            .into_iter()
            .map(|word| {
                CompletionItem::new(word.clone(), CompletionKind::Text)
                    .with_sort_text(sort_text(&word, prefix))
                    .with_text_edit(range, word)
            })
            .collect())
    }
}

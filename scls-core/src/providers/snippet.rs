use crate::completion::{
    CompletionItem, CompletionKind, CompletionProvider, Documentation, ProviderGroup,
};
use crate::context::CompletionContext;
use crate::matcher::{matches, sort_text};
use crate::snippets::Snippet;
use async_trait::async_trait;

/// Completes snippets loaded from the user configuration.
pub struct SnippetProvider {
    snippets: Vec<Snippet>,
    max_prefix_len: usize,
}

impl SnippetProvider {
    #[must_use]
    pub fn new(snippets: Vec<Snippet>) -> Self {
        let max_prefix_len = snippets
            .iter()
            .map(|s| s.prefix.len())
            .max()
            .unwrap_or_default();
        Self {
            snippets,
            max_prefix_len,
        }
    }

    fn snippets_for<'a>(
        &'a self,
        context: &'a CompletionContext,
        prefix: &str,
        filter_text_prefix: Option<&str>,
    ) -> Vec<CompletionItem> {
        let mut has_preselect = false;
        let range = context.replacement_range(prefix.chars().count());
        let case_sensitive = context.settings.case_sensitive;

        self.snippets
            .iter()
            .filter(move |s| {
                let filter_by_scope = match &s.scope {
                    Some(scope) => scope.is_empty() || scope.contains(&context.language_id),
                    None => true,
                };
                filter_by_scope && matches(&s.prefix, prefix, case_sensitive)
            })
            .map(move |s| {
                let item = CompletionItem::new(s.prefix.clone(), CompletionKind::Snippet)
                    .with_sort_text(sort_text(&s.prefix, prefix))
                    .with_filter_text(format!(
                        "{}{}",
                        filter_text_prefix.unwrap_or_default(),
                        s.prefix
                    ))
                    .with_text_edit(range, s.body.clone())
                    .with_snippet_format();
                let item = if s.description.is_none() {
                    item.with_detail(s.body.clone())
                } else {
                    item
                };
                let item = match &s.description {
                    Some(description) => item.with_documentation(Documentation::markdown(format!(
                        "{description}\n```{}\n{}\n```",
                        context.language_id, s.body
                    ))),
                    None => item,
                };
                let preselect = !has_preselect && s.prefix == prefix;
                if preselect {
                    has_preselect = true;
                }
                item.with_preselect(preselect)
            })
            .collect()
    }

    fn snippets_by_word_tail(&self, context: &CompletionContext) -> Vec<CompletionItem> {
        let chars_prefix = context.chars_prefix();
        if chars_prefix.is_empty() {
            return self.snippets_for(context, chars_prefix, None);
        }

        let mut items = Vec::new();
        for index in 0..=chars_prefix.len() {
            let Some(part) = chars_prefix.get(index..) else {
                continue;
            };
            if part.is_empty() {
                break;
            }
            if part.len() > self.max_prefix_len {
                continue;
            }
            let filter_text_prefix = chars_prefix.get(..index);
            items.extend(self.snippets_for(context, part, filter_text_prefix));
        }
        items
    }
}

#[async_trait]
impl CompletionProvider for SnippetProvider {
    fn name(&self) -> &'static str {
        "snippet"
    }

    fn group(&self) -> ProviderGroup {
        ProviderGroup::Snippets
    }

    async fn complete(&self, context: &CompletionContext) -> anyhow::Result<Vec<CompletionItem>> {
        if !context.settings.feature_snippets {
            return Ok(Vec::new());
        }
        let chars_prefix = context.chars_prefix();
        context.check_cancelled()?;

        if context.settings.snippets_inline_by_word_tail {
            Ok(self.snippets_by_word_tail(context))
        } else if !chars_prefix.is_empty() {
            Ok(self.snippets_for(context, chars_prefix, None))
        } else {
            Ok(Vec::new())
        }
    }
}

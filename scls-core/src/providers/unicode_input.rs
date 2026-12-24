use crate::completion::{CompletionItem, CompletionKind, CompletionProvider, Documentation};
use crate::context::CompletionContext;
use crate::matcher::starts_with_caseless;
use crate::snippets::UnicodeInputItem;
use async_trait::async_trait;

/// Completes unicode input sequences (for example `\\alpha`).
pub struct UnicodeInputProvider {
    items: Vec<UnicodeInputItem>,
    max_prefix_len: usize,
}

impl UnicodeInputProvider {
    #[must_use]
    pub fn new(items: Vec<UnicodeInputItem>) -> Self {
        let max_prefix_len = items
            .iter()
            .map(|s| s.prefix.len())
            .max()
            .unwrap_or_default();
        Self {
            items,
            max_prefix_len,
        }
    }

    fn all(&self, context: &CompletionContext) -> Vec<CompletionItem> {
        let range = context.replacement_range(0);
        self.items
            .iter()
            .map(|s| {
                CompletionItem::new(s.body.clone(), CompletionKind::Text)
                    .with_filter_text(s.prefix.clone())
                    .with_documentation(Documentation::plain(s.prefix.clone()))
                    .with_text_edit(range, s.body.clone())
            })
            .collect()
    }
}

#[async_trait]
impl CompletionProvider for UnicodeInputProvider {
    fn name(&self) -> &'static str {
        "unicode_input"
    }

    async fn complete(&self, context: &CompletionContext) -> anyhow::Result<Vec<CompletionItem>> {
        if !context.settings.feature_unicode_input {
            return Ok(Vec::new());
        }
        let chars_prefix = context.chars_prefix();
        let word_prefix = context.word_prefix();
        context.check_cancelled()?;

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
            context.check_cancelled()?;
            let range = context.replacement_range(part.chars().count());
            for s in &self.items {
                if !starts_with_caseless(&s.prefix, part) {
                    continue;
                }
                items.push(
                    CompletionItem::new(s.body.clone(), CompletionKind::Text)
                        .with_filter_text(format!("{word_prefix}{}", s.prefix))
                        .with_documentation(Documentation::plain(s.prefix.clone()))
                        .with_text_edit(range, s.body.clone()),
                );
            }
        }

        for (index, item) in items.iter_mut().enumerate() {
            item.sort_text = Some(format!("{index:02}"));
        }

        if chars_prefix.is_empty() {
            items.extend(self.all(context));
        }
        Ok(items)
    }
}

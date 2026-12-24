use crate::context::{CompletionContext, CompletionInput, Range};
use crate::settings::{CompletionSettings, PartialCompletionSettings};
use anyhow::Result;
use async_trait::async_trait;

/// Completion candidate kind. Deliberately independent of LSP types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompletionKind {
    Text,
    Snippet,
    File,
    Folder,
    Reference,
    Keyword,
    Variable,
    Function,
    Method,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InsertTextFormat {
    PlainText,
    Snippet,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentationFormat {
    PlainText,
    Markdown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Documentation {
    pub format: DocumentationFormat,
    pub value: String,
}

impl Documentation {
    pub fn plain(value: impl Into<String>) -> Self {
        Self {
            format: DocumentationFormat::PlainText,
            value: value.into(),
        }
    }

    pub fn markdown(value: impl Into<String>) -> Self {
        Self {
            format: DocumentationFormat::Markdown,
            value: value.into(),
        }
    }
}

/// Replacement applied when the candidate is accepted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionTextEdit {
    pub range: Range,
    pub new_text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompletionItem {
    pub label: String,
    pub kind: CompletionKind,
    pub detail: Option<String>,
    pub documentation: Option<Documentation>,
    pub filter_text: Option<String>,
    pub sort_text: Option<String>,
    pub preselect: Option<bool>,
    pub insert_text_format: InsertTextFormat,
    pub text_edit: Option<CompletionTextEdit>,
}

impl CompletionItem {
    pub fn new(label: impl Into<String>, kind: CompletionKind) -> Self {
        Self {
            label: label.into(),
            kind,
            detail: None,
            documentation: None,
            filter_text: None,
            sort_text: None,
            preselect: None,
            insert_text_format: InsertTextFormat::PlainText,
            text_edit: None,
        }
    }

    #[must_use]
    pub fn with_text_edit(mut self, range: Range, new_text: impl Into<String>) -> Self {
        self.text_edit = Some(CompletionTextEdit {
            range,
            new_text: new_text.into(),
        });
        self
    }

    #[must_use]
    pub fn with_filter_text(mut self, text: impl Into<String>) -> Self {
        self.filter_text = Some(text.into());
        self
    }

    #[must_use]
    pub fn with_sort_text(mut self, text: impl Into<String>) -> Self {
        self.sort_text = Some(text.into());
        self
    }

    #[must_use]
    pub fn with_detail(mut self, text: impl Into<String>) -> Self {
        self.detail = Some(text.into());
        self
    }

    #[must_use]
    pub fn with_documentation(mut self, documentation: Documentation) -> Self {
        self.documentation = Some(documentation);
        self
    }

    #[must_use]
    pub fn with_preselect(mut self, preselect: bool) -> Self {
        self.preselect = Some(preselect);
        self
    }

    #[must_use]
    pub fn with_snippet_format(mut self) -> Self {
        self.insert_text_format = InsertTextFormat::Snippet;
        self
    }
}

/// Ordering group for providers. The engine puts snippet results before or
/// after word results according to `snippets_first`; auxiliary providers run last.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderGroup {
    Words,
    Snippets,
    Auxiliary,
}

/// A source of completion candidates.
#[async_trait]
pub trait CompletionProvider: Send + Sync {
    fn name(&self) -> &str;

    fn group(&self) -> ProviderGroup {
        ProviderGroup::Auxiliary
    }

    /// When true, this provider replaces all other providers for this context.
    fn replaces_others(&self, _context: &CompletionContext) -> bool {
        false
    }

    async fn complete(&self, context: &CompletionContext) -> Result<Vec<CompletionItem>>;
}

/// Runs providers, orders their results and honors cooperative cancellation.
pub struct CompletionEngine {
    settings: CompletionSettings,
    providers: Vec<Box<dyn CompletionProvider>>,
}

impl Default for CompletionEngine {
    fn default() -> Self {
        Self::new(CompletionSettings::default())
    }
}

impl CompletionEngine {
    #[must_use]
    pub fn new(settings: CompletionSettings) -> Self {
        Self {
            settings,
            providers: Vec::new(),
        }
    }

    #[must_use]
    pub fn settings(&self) -> &CompletionSettings {
        &self.settings
    }

    pub fn set_settings(&mut self, settings: CompletionSettings) {
        self.settings = settings;
    }

    pub fn apply_partial_settings(&mut self, settings: PartialCompletionSettings) {
        self.settings = self.settings.apply_partial_settings(settings);
    }

    pub fn register_provider<P: CompletionProvider + 'static>(&mut self, provider: P) {
        self.providers.push(Box::new(provider));
    }

    #[must_use]
    pub fn providers(&self) -> &[Box<dyn CompletionProvider>] {
        &self.providers
    }

    pub async fn complete(&self, input: CompletionInput) -> Result<Vec<CompletionItem>> {
        let context = CompletionContext::new(input, self.settings.clone())?;
        self.complete_context(&context).await
    }

    pub async fn complete_context(
        &self,
        context: &CompletionContext,
    ) -> Result<Vec<CompletionItem>> {
        context.check_cancelled()?;

        for provider in &self.providers {
            if provider.replaces_others(context) {
                context.check_cancelled()?;
                let items = provider.complete(context).await?;
                context.check_cancelled()?;
                return Ok(items);
            }
        }

        let order = if context.settings.snippets_first {
            [
                ProviderGroup::Snippets,
                ProviderGroup::Words,
                ProviderGroup::Auxiliary,
            ]
        } else {
            [
                ProviderGroup::Words,
                ProviderGroup::Snippets,
                ProviderGroup::Auxiliary,
            ]
        };

        let mut results = Vec::new();
        for group in order {
            for provider in &self.providers {
                if provider.group() != group {
                    continue;
                }
                context.check_cancelled()?;
                let items = provider.complete(context).await?;
                context.check_cancelled()?;
                results.extend(items);
            }
        }
        Ok(results)
    }
}

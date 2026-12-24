use anyhow::Context as _;
use ropey::Rope;
use scls_core::{
    Cancellation, CompletionEngine, CompletionInput, CompletionItem, CompletionKind,
    CompletionProvider, CompletionSettings, PartialCompletionSettings, Position, Snippet,
};

fn settings() -> CompletionSettings {
    CompletionSettings {
        feature_words: true,
        ..CompletionSettings::default()
    }
}

#[tokio::test]
async fn completes_words_without_lsp_types() -> anyhow::Result<()> {
    let mut engine = CompletionEngine::with_default_providers(settings(), Vec::new(), Vec::new());
    engine.apply_partial_settings(PartialCompletionSettings::default());
    let input = CompletionInput::new(Rope::from_str("hello\nhe"), 1, 2);
    let items = engine.complete(input).await?;

    assert_eq!(
        items
            .iter()
            .map(|item| item.label.as_str())
            .collect::<Vec<_>>(),
        vec!["hello"]
    );
    let edit = items[0]
        .text_edit
        .as_ref()
        .context("Expected a text edit")?;
    assert_eq!(edit.range.start, Position::new(1, 0));
    assert_eq!(edit.range.end, Position::new(1, 2));
    Ok(())
}

#[tokio::test]
async fn snippet_completion_works_standalone() -> anyhow::Result<()> {
    let snippets = vec![Snippet {
        scope: None,
        prefix: "fn".to_string(),
        body: "fn $1() {\n    $0\n}".to_string(),
        description: Some("function".to_string()),
    }];
    let engine = CompletionEngine::with_default_providers(
        CompletionSettings::default(),
        snippets,
        Vec::new(),
    );
    let input = CompletionInput::new(Rope::from_str("f"), 0, 1);
    let items = engine.complete(input).await?;

    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "fn");
    assert_eq!(items[0].kind, CompletionKind::Snippet);
    assert_eq!(items[0].preselect, Some(false));
    Ok(())
}

struct StaticProvider;

#[async_trait::async_trait]
impl CompletionProvider for StaticProvider {
    fn name(&self) -> &'static str {
        "static"
    }

    async fn complete(
        &self,
        _context: &scls_core::CompletionContext,
    ) -> anyhow::Result<Vec<CompletionItem>> {
        Ok(vec![CompletionItem::new("custom", CompletionKind::Keyword)])
    }
}

#[tokio::test]
async fn custom_provider_is_registered() -> anyhow::Result<()> {
    let mut engine = CompletionEngine::new(CompletionSettings::default());
    engine.register_provider(StaticProvider);
    let items = engine
        .complete(CompletionInput::new(Rope::from_str(""), 0, 0))
        .await?;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].label, "custom");
    Ok(())
}

#[tokio::test]
async fn cancellation_stops_completion() {
    let engine = CompletionEngine::with_default_providers(settings(), Vec::new(), Vec::new());
    let cancellation = Cancellation::new();
    cancellation.cancel();
    let input =
        CompletionInput::new(Rope::from_str("hello\nhe"), 1, 2).with_cancellation(cancellation);
    let result = engine.complete(input).await;
    assert!(result.is_err());
}

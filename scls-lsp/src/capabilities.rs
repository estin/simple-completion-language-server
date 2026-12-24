use tower_lsp_server::ls_types::{
    CompletionOptions, PositionEncodingKind, ServerCapabilities, TextDocumentSyncCapability,
    TextDocumentSyncKind,
};

const TRIGGER_CHARS: &str = r#"!#$%&'"()*+,-./:;<=>?@[\]^_`{|}~"#;

/// Capabilities advertised by the SCLS LSP server.
pub fn server_capabilities() -> ServerCapabilities {
    ServerCapabilities {
        position_encoding: Some(PositionEncodingKind::UTF32),
        text_document_sync: Some(TextDocumentSyncCapability::Kind(
            TextDocumentSyncKind::INCREMENTAL,
        )),
        completion_provider: Some(CompletionOptions {
            resolve_provider: Some(false),
            trigger_characters: Some(TRIGGER_CHARS.chars().map(String::from).collect()),
            ..CompletionOptions::default()
        }),
        ..Default::default()
    }
}

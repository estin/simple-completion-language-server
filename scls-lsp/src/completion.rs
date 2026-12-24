use scls_core::{
    CompletionItem, CompletionKind, DocumentationFormat, InsertTextFormat, Position, Range,
};
use tower_lsp_server::ls_types as lsp;

#[must_use]
pub fn to_core_position(position: lsp::Position) -> Position {
    Position {
        line: position.line,
        character: position.character,
    }
}

#[must_use]
pub fn to_lsp_position(position: Position) -> lsp::Position {
    lsp::Position {
        line: position.line,
        character: position.character,
    }
}

#[must_use]
pub fn to_lsp_range(range: Range) -> lsp::Range {
    lsp::Range {
        start: to_lsp_position(range.start),
        end: to_lsp_position(range.end),
    }
}

#[must_use]
pub fn to_lsp_kind(kind: CompletionKind) -> lsp::CompletionItemKind {
    match kind {
        CompletionKind::Text => lsp::CompletionItemKind::TEXT,
        CompletionKind::Snippet => lsp::CompletionItemKind::SNIPPET,
        CompletionKind::File => lsp::CompletionItemKind::FILE,
        CompletionKind::Folder => lsp::CompletionItemKind::FOLDER,
        CompletionKind::Reference => lsp::CompletionItemKind::REFERENCE,
        CompletionKind::Keyword => lsp::CompletionItemKind::KEYWORD,
        CompletionKind::Variable => lsp::CompletionItemKind::VARIABLE,
        CompletionKind::Function => lsp::CompletionItemKind::FUNCTION,
        CompletionKind::Method => lsp::CompletionItemKind::METHOD,
    }
}

/// Translate a core completion item into an LSP completion item.
#[must_use]
pub fn to_lsp_item(item: CompletionItem) -> lsp::CompletionItem {
    let documentation = item
        .documentation
        .map(|documentation| match documentation.format {
            DocumentationFormat::PlainText => lsp::Documentation::String(documentation.value),
            DocumentationFormat::Markdown => {
                lsp::Documentation::MarkupContent(lsp::MarkupContent {
                    kind: lsp::MarkupKind::Markdown,
                    value: documentation.value,
                })
            }
        });
    let text_edit = item.text_edit.map(|edit| {
        let range = to_lsp_range(edit.range);
        lsp::CompletionTextEdit::InsertAndReplace(lsp::InsertReplaceEdit {
            replace: range,
            insert: range,
            new_text: edit.new_text,
        })
    });
    let insert_text_format = match item.insert_text_format {
        InsertTextFormat::PlainText => lsp::InsertTextFormat::PLAIN_TEXT,
        InsertTextFormat::Snippet => lsp::InsertTextFormat::SNIPPET,
    };

    lsp::CompletionItem {
        label: item.label,
        kind: Some(to_lsp_kind(item.kind)),
        detail: item.detail,
        documentation,
        filter_text: item.filter_text,
        sort_text: item.sort_text,
        preselect: item.preselect,
        insert_text_format: Some(insert_text_format),
        text_edit,
        ..Default::default()
    }
}

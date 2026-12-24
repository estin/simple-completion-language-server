use anyhow::Context as _;
use scls_core::{RopeReader, ac_searcher, search, snippets};
use scls_lsp::server;
use std::io::Read;

use std::pin::Pin;
use std::str::FromStr;
use std::task::{Context, Poll};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};
use tokio::sync::mpsc::{self, UnboundedReceiver, UnboundedSender};
use tower_lsp_server::{jsonrpc, ls_types};

pub struct AsyncIn(UnboundedReceiver<String>);
pub struct AsyncOut(UnboundedSender<String>);

fn encode_message(content_type: Option<&str>, message: &str) -> String {
    let content_type = content_type
        .map(|ty| format!("\r\nContent-Type: {ty}"))
        .unwrap_or_default();

    format!(
        "Content-Length: {}{}\r\n\r\n{}",
        message.len(),
        content_type,
        message
    )
}

impl AsyncRead for AsyncIn {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        let rx = self.get_mut();
        match rx.0.poll_recv(cx) {
            Poll::Ready(Some(v)) => {
                tracing::debug!("read value: {:?}", v);
                buf.put_slice(v.as_bytes());
                Poll::Ready(Ok(()))
            }
            _ => Poll::Pending,
        }
    }
}

impl AsyncWrite for AsyncOut {
    fn poll_write(
        self: Pin<&mut Self>,
        _cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        let tx = self.get_mut();
        let value = std::str::from_utf8(buf).map_err(std::io::Error::other)?;
        tracing::debug!("write value: {value:?}");
        let _ = tx.0.send(value.to_owned());
        Poll::Ready(Ok(buf.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}

struct TestContext {
    pub request_tx: UnboundedSender<String>,
    pub response_rx: UnboundedReceiver<String>,
    pub _server: tokio::task::JoinHandle<()>,
    pub _client: tokio::task::JoinHandle<()>,
}

impl Default for TestContext {
    fn default() -> Self {
        TestContext::new(Vec::new(), Vec::new(), String::new())
    }
}

impl TestContext {
    pub fn new(
        snippets: Vec<snippets::Snippet>,
        unicode_input: Vec<snippets::UnicodeInputItem>,
        home_dir: String,
    ) -> Self {
        let (request_tx, rx) = mpsc::unbounded_channel::<String>();
        let (tx, mut client_response_rx) = mpsc::unbounded_channel::<String>();
        let (client_tx, response_rx) = mpsc::unbounded_channel::<String>();

        let async_in = AsyncIn(rx);
        let async_out = AsyncOut(tx);

        let server = tokio::spawn(async move {
            server::start(async_in, async_out, snippets, unicode_input, home_dir).await;
        });

        let client = tokio::spawn(async move {
            loop {
                let Some(response) = client_response_rx.recv().await else {
                    continue;
                };
                if client_tx.send(response).is_err() {
                    tracing::error!("Failed to pass client response");
                }
            }
        });

        Self {
            request_tx,
            response_rx,
            _server: server,
            _client: client,
        }
    }

    pub fn send_all(&mut self, messages: &[&str]) -> anyhow::Result<()> {
        for message in messages {
            self.send(&jsonrpc::Request::from_str(message)?)?;
        }
        Ok(())
    }

    pub fn send(&mut self, request: &jsonrpc::Request) -> anyhow::Result<()> {
        self.request_tx
            .send(encode_message(None, &serde_json::to_string(request)?))?;
        Ok(())
    }

    pub async fn recv<R: std::fmt::Debug + serde::de::DeserializeOwned>(
        &mut self,
    ) -> anyhow::Result<R> {
        // TODO split response for single messages
        loop {
            let response = self
                .response_rx
                .recv()
                .await
                .ok_or_else(|| anyhow::anyhow!("empty response"))?;
            // decode response
            let payload = response.split('\n').next_back().unwrap_or_default();

            // skip log messages
            if payload.contains("window/logMessage") {
                tracing::debug!("log: {payload}");
                continue;
            }
            let response = serde_json::from_str::<jsonrpc::Response>(payload)?;
            let (_id, result) = response.into_parts();
            return Ok(serde_json::from_value(result?)?);
        }
    }

    pub async fn request<R: std::fmt::Debug + serde::de::DeserializeOwned>(
        &mut self,
        request: &jsonrpc::Request,
    ) -> anyhow::Result<R> {
        self.send(request)?;
        self.recv().await
    }

    pub async fn initialize(&mut self) -> anyhow::Result<()> {
        let request = jsonrpc::Request::build("initialize")
            .id(1)
            .params(serde_json::json!({"capabilities":{}}))
            .finish();

        let _ = self.request::<ls_types::InitializeResult>(&request).await?;

        Ok(())
    }
}

#[test_log::test]
fn chunks_by_words() -> anyhow::Result<()> {
    let rope = ropey::Rope::from_iter((0..1000).map(|_| "word ".to_string()));

    let mut reader = RopeReader::new(&rope);

    let mut buf = vec![0; 1000 * 5];

    let mut whole_text = String::new();

    loop {
        let n = reader.read(&mut buf)?;

        if n == 0 {
            break;
        }

        let text = std::str::from_utf8(&buf[..n])?;

        whole_text.push_str(text);

        let text = text.trim();
        if text.is_empty() {
            continue;
        }

        let last_word = text.split(' ').next_back().context("Expected a word")?;

        assert_eq!(last_word, "word");
    }
    let words = whole_text.trim().split(' ');
    assert_eq!(words.clone().count(), 1000);

    Ok(())
}

#[test_log::test]
fn words_search() -> anyhow::Result<()> {
    let text = r#"Word 求 btask_timeout HANDLERS["loggers"]"#;
    let doc = ropey::Rope::from_str(text);
    let mut words = std::collections::HashSet::new();

    let prefix = "BTA";
    search(
        prefix,
        &doc,
        &ac_searcher(prefix, false)?,
        &mut words,
        false,
    )?;
    assert_eq!(
        words.iter().next().map(std::string::String::as_str),
        Some("btask_timeout")
    );

    words.clear();

    let prefix = "logge";
    search(
        prefix,
        &doc,
        &ac_searcher(prefix, false)?,
        &mut words,
        false,
    )?;
    assert_eq!(
        words.iter().next().map(std::string::String::as_str),
        Some("loggers")
    );

    Ok(())
}

#[test_log::test]
fn words_search_case_sensitive() -> anyhow::Result<()> {
    let text = "Word word";
    let doc = ropey::Rope::from_str(text);
    let mut words = std::collections::HashSet::new();

    // case-sensitive: lowercase prefix matches only lowercase word
    search("w", &doc, &ac_searcher("w", true)?, &mut words, true)?;
    assert_eq!(
        words
            .iter()
            .map(std::string::String::as_str)
            .collect::<Vec<_>>(),
        vec!["word"]
    );

    words.clear();

    // case-sensitive: uppercase prefix matches only uppercase word
    search("W", &doc, &ac_searcher("W", true)?, &mut words, true)?;
    assert_eq!(
        words
            .iter()
            .map(std::string::String::as_str)
            .collect::<Vec<_>>(),
        vec!["Word"]
    );

    words.clear();

    // case-insensitive (default): both match
    search("w", &doc, &ac_searcher("w", false)?, &mut words, false)?;
    assert_eq!(words.len(), 2);

    Ok(())
}

#[test_log::test(tokio::test)]
async fn initialize() -> anyhow::Result<()> {
    let mut context = TestContext::default();

    let request = jsonrpc::Request::build("initialize")
        .id(1)
        .params(serde_json::json!({"capabilities":{}}))
        .finish();

    let response = context
        .request::<ls_types::InitializeResult>(&request)
        .await?;

    assert!(response.capabilities.completion_provider.is_some());
    assert_eq!(
        response.capabilities.text_document_sync,
        Some(ls_types::TextDocumentSyncCapability::Kind(
            ls_types::TextDocumentSyncKind::INCREMENTAL,
        ))
    );

    Ok(())
}

#[test_log::test(tokio::test)]
async fn completion() -> anyhow::Result<()> {
    let mut context = TestContext::default();
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "feature_words": true,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"hello\nhe","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":2,"line":1},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(items.len(), 1);
    assert_eq!(
        items.into_iter().map(|i| i.label).collect::<Vec<_>>(),
        vec!["hello"]
    );

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"hello\nel","uri":"file:///tmp/main2.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":2,"line":1},"textDocument":{"uri":"file:///tmp/main2.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(items.len(), 0);

    Ok(())
}

#[test_log::test(tokio::test)]
async fn completion_case_sensitive() -> anyhow::Result<()> {
    let mut context = TestContext::default();
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "feature_words": true,
                    "case_sensitive": true,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    // "he" must not match "Hello" when case-sensitive
    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"Hello\nhe","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":2,"line":1},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(items.len(), 0);

    Ok(())
}

#[test_log::test(tokio::test)]
async fn completion_prioritizes_exact_case() -> anyhow::Result<()> {
    let mut context = TestContext::default();
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "feature_words": true,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    // both "Hello" and "hello" match "he", but "hello" is an exact-case match
    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"Hello hello\nhe","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":2,"line":1},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    let mut sorted: Vec<(String, String)> = items
        .into_iter()
        .filter_map(|i| i.sort_text.map(|s| (s, i.label)))
        .collect();
    sorted.sort();

    // exact-case match ("hello") sorts before case-insensitive-only match ("Hello")
    assert_eq!(
        sorted,
        vec![
            ("0hello".to_string(), "hello".to_string()),
            ("1Hello".to_string(), "Hello".to_string()),
        ]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
async fn completion_by_quoted_word() -> anyhow::Result<()> {
    let mut context = TestContext::default();
    context.initialize().await?;
    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "feature_words": true,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"function(\"hello\")\nhe","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":2,"line":1},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(items.len(), 1);
    assert_eq!(
        items.into_iter().map(|i| i.label).collect::<Vec<_>>(),
        vec!["hello"]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
async fn snippets() -> anyhow::Result<()> {
    let mut context = TestContext::new(
        vec![
            snippets::Snippet {
                scope: Some(vec!["python".to_string()]),
                prefix: "ma".to_string(),
                body: "def main(): pass".to_string(),
                description: None,
            },
            snippets::Snippet {
                scope: Some(vec!["c".to_string()]),
                prefix: "ma".to_string(),
                body: "malloc".to_string(),
                description: None,
            },
        ],
        Vec::new(),
        String::new(),
    );
    context.initialize().await?;
    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"ma","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":2,"line":0},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(items.len(), 1);
    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| i.text_edit.and_then(|l| match l {
                ls_types::CompletionTextEdit::InsertAndReplace(t) => Some(t.new_text),
                ls_types::CompletionTextEdit::Edit(_) => None,
            }))
            .collect::<Vec<_>>(),
        vec!["def main(): pass"]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
async fn did_change_full_document_replacement() -> anyhow::Result<()> {
    // Kakoune-lsp sends the full document text on every didChange, with no range.
    // Per the LSP spec that means the whole document is replaced, so the server
    // must update its copy instead of skipping the change.
    let mut context = TestContext::new(
        vec![snippets::Snippet {
            scope: Some(vec!["fortran".to_string()]),
            prefix: "do".to_string(),
            body: "do i = 1, n".to_string(),
            description: None,
        }],
        Vec::new(),
        String::new(),
    );
    context.initialize().await?;

    // didOpen does not contain the "do" line; didChange then replaces the whole
    // document with one that does. Without the fix, the "do" line is lost and
    // completion returns nothing.
    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"fortran","text":"program p\n  implicit none\n  integer :: i\nend program p\n","uri":"file:///tmp/main.f90","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///tmp/main.f90","version":1},"contentChanges":[{"text":"program p\n  implicit none\n  integer :: i\n  do\nend program p\n"}]}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":3,"line":3},"textDocument":{"uri":"file:///tmp/main.f90"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| i.text_edit.and_then(|l| match l {
                ls_types::CompletionTextEdit::InsertAndReplace(t) => Some(t.new_text),
                ls_types::CompletionTextEdit::Edit(_) => None,
            }))
            .collect::<Vec<_>>(),
        vec!["do i = 1, n"]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
async fn snippets_prioritize_exact_case() -> anyhow::Result<()> {
    let mut context = TestContext::new(
        vec![
            snippets::Snippet {
                scope: None,
                prefix: "TODO".to_string(),
                body: "TODO".to_string(),
                description: None,
            },
            snippets::Snippet {
                scope: None,
                prefix: "tod".to_string(),
                body: "tod".to_string(),
                description: None,
            },
        ],
        Vec::new(),
        String::new(),
    );
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "snippets_first": true,
                    "snippets_inline_by_word_tail": false,
                    "feature_snippets": true,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    // both "TODO" and "tod" match "tod", but "tod" is an exact-case match
    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"tod","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":3,"line":0},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    let mut sorted: Vec<(String, String)> = items
        .into_iter()
        .filter_map(|i| i.sort_text.map(|s| (s, i.label)))
        .collect();
    sorted.sort();

    assert_eq!(
        sorted,
        vec![
            ("0tod".to_string(), "tod".to_string()),
            ("1TODO".to_string(), "TODO".to_string()),
        ]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
async fn snippets_case_sensitive() -> anyhow::Result<()> {
    let mut context = TestContext::new(
        vec![snippets::Snippet {
            scope: None,
            prefix: "TODO".to_string(),
            body: "TODO body".to_string(),
            description: None,
        }],
        Vec::new(),
        String::new(),
    );
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "feature_snippets": true,
                    "case_sensitive": true,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    // lowercase "tod" must not match snippet "TODO" when case-sensitive
    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"tod","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":3,"line":0},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;
    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };
    assert_eq!(items.len(), 0);

    // exact-case "TODO" does match
    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"TODO","uri":"file:///tmp/main2.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":4,"line":0},"textDocument":{"uri":"file:///tmp/main2.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;
    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };
    assert_eq!(items.len(), 1);

    Ok(())
}

#[test_log::test(tokio::test)]
async fn snippets_inline_by_word_tail() -> anyhow::Result<()> {
    let mut context = TestContext::new(
        vec![snippets::Snippet {
            scope: Some(vec!["python".to_string()]),
            prefix: "sq".to_string(),
            body: "^2".to_string(),
            description: None,
        }],
        Vec::new(),
        String::new(),
    );
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "snippets_inline_by_word_tail": true,
                    "feature_snippets": true,
                    "feature_citations": false,
                    "feature_words": false,
                    "feature_unicode_input": false,
                    "feature_paths": false,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"xsq","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":3,"line":0},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(items.len(), 1);
    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| i.text_edit.and_then(|l| match l {
                ls_types::CompletionTextEdit::InsertAndReplace(t) =>
                    Some((i.filter_text.unwrap_or_default(), t.new_text)),
                ls_types::CompletionTextEdit::Edit(_) => None,
            }))
            .collect::<Vec<_>>(),
        vec![("xsq".to_string(), "^2".to_string())]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
async fn snippets_by_empty_prefix() -> anyhow::Result<()> {
    let mut context = TestContext::new(
        vec![
            snippets::Snippet {
                scope: Some(vec!["python".to_string()]),
                prefix: "ma".to_string(),
                body: "def main(): pass".to_string(),
                description: None,
            },
            snippets::Snippet {
                scope: Some(vec!["c".to_string()]),
                prefix: "ma".to_string(),
                body: "malloc".to_string(),
                description: None,
            },
        ],
        Vec::new(),
        String::new(),
    );
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "snippets_inline_by_word_tail": true,
                    "feature_snippets": true,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":0,"line":0},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(items.len(), 1);
    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| i.text_edit.and_then(|l| match l {
                ls_types::CompletionTextEdit::InsertAndReplace(t) => Some(t.new_text),
                ls_types::CompletionTextEdit::Edit(_) => None,
            }))
            .collect::<Vec<_>>(),
        vec!["def main(): pass"]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
async fn unicode_input() -> anyhow::Result<()> {
    let mut context = TestContext::new(
        Vec::new(),
        vec![
            snippets::UnicodeInputItem {
                prefix: "alpha".to_string(),
                body: "α".to_string(),
            },
            snippets::UnicodeInputItem {
                prefix: "betta".to_string(),
                body: "β".to_string(),
            },
        ],
        String::new(),
    );
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "snippets_inline_by_word_tail": false,
                    "feature_snippets": false,
                    "feature_citations": false,
                    "feature_words": false,
                    "feature_unicode_input": true,
                    "feature_paths": false,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"α+bet","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":5,"line":0},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| match i.text_edit {
                Some(ls_types::CompletionTextEdit::InsertAndReplace(te)) => Some(te.new_text),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["β"]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
#[allow(
    clippy::too_many_lines,
    reason = "Keep the full LSP exchange in one test"
)]
async fn paths() -> anyhow::Result<()> {
    std::fs::create_dir_all("/tmp/scls-test/sub-folder")?;

    let mut context = TestContext::new(Vec::new(), Vec::new(), "/tmp".to_string());
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "snippets_inline_by_word_tail": false,
                    "feature_snippets": false,
                    "feature_citations": false,
                    "feature_words": false,
                    "feature_unicode_input": false,
                    "feature_paths": true,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"/tmp/scls-test/","uri":"file:///tmp/main.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":15,"line":0},"textDocument":{"uri":"file:///tmp/main.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| match i.text_edit {
                Some(ls_types::CompletionTextEdit::InsertAndReplace(te)) => Some(te.new_text),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["/tmp/scls-test/sub-folder"]
    );

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"/tmp/scls-test/su","uri":"file:///tmp/main2.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":17,"line":0},"textDocument":{"uri":"file:///tmp/main2.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| match i.text_edit {
                Some(ls_types::CompletionTextEdit::InsertAndReplace(te)) => Some(te.new_text),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["/tmp/scls-test/sub-folder"]
    );

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"~/scls-test/su","uri":"file:///tmp/main3.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":14,"line":0},"textDocument":{"uri":"file:///tmp/main3.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| match i.text_edit {
                Some(ls_types::CompletionTextEdit::InsertAndReplace(te)) => Some(te.new_text),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["~/scls-test/sub-folder"]
    );

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"./scls-test/su","uri":"file:///tmp/main4.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":14,"line":0},"textDocument":{"uri":"file:///tmp/main4.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| match i.text_edit {
                Some(ls_types::CompletionTextEdit::InsertAndReplace(te)) => Some(te.new_text),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["./scls-test/sub-folder"]
    );

    context.send_all(&[
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"languageId":"python","text":"../scls-test/su","uri":"file:///tmp/scls-test/main5.py","version":0}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/completion","params":{"position":{"character":15,"line":0},"textDocument":{"uri":"file:///tmp/scls-test/main5.py"}},"id":3}"#
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| match i.text_edit {
                Some(ls_types::CompletionTextEdit::InsertAndReplace(te)) => Some(te.new_text),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec!["../scls-test/sub-folder"]
    );

    Ok(())
}

#[test_log::test(tokio::test)]
#[cfg(feature = "citation")]
#[allow(
    clippy::too_many_lines,
    reason = "Keep the full LSP exchange in one test"
)]
async fn citations() -> anyhow::Result<()> {
    std::fs::create_dir_all("/tmp/scls-test-citation")?;

    let doc = r#"
---
bibliography: "/tmp/scls-test-citation/test.bib" # could also be surrounded by brackets instead of quotation marks
---

# Heading
@b
"#;

    let bib = r"
@online{irfanullah_open_acces_global_south_2021,
	author = {Irfanullah, Haseeb},
	title = {{Open Access and Global South}},
	subtitle = {It is More Than a Matter of Inclusion},
	date = {2021-02-08},
	urldate = {2024-08-04},
	language = {english},
	url = {https://web.archive.org/web/20240303223926/https://scholarlykitchen.sspnet.org/2021/01/28/open-access-and-global-south-it-is-more-than-a-matter-of-inclusion/},
}

@article{brainard_pay-to-publ_model_open_acces_2024,
	author = {Brainard, Jeffrey},
	title = {{Is the pay-to-publish model for open access pricing scientists
	         out?}},
	journal = {American Association for the Advancement of Science},
	volume = {385},
	issue = {6708},
	date = {2024-08-01},
	urldate = {2024-08-04},
	doi = {10.1126/science.zp80ua9},
}

@article{brembs_replacing_academic_journals_2023,
	author = {Brembs, Björn and Huneman, Philippe and Schönbrodt, Felix and
	          Nilsonne, Gustav and Susi, Toma and Siems, Renke and Perakakis,
	          Pandelis and Trachana, Varvara and Ma, Lai and Rodriguez-Cuadrado,
	          Sara},
	title = {Replacing academic journals},
	year = {2023},
	month = may,
	doi = {10.5281/zenodo.7974116},
}
    ";

    std::fs::write("/tmp/scls-test-citation/test.bib", bib)?;

    let mut context = TestContext::default();
    context.initialize().await?;

    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "feature_citations": true,
                    "feature_words": false,
                    "feature_snippets": false,
                    "feature_unicode_input": false,
                    "feature_paths": false,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    context.send_all(&[
        &serde_json::to_string(&serde_json::json!(
            {
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "languageId": "markdown",
                        "text": doc,
                        "uri": "file:///tmp/doc.md",
                        "version":0
                    }
                }
            }
        ))?,
        &serde_json::to_string(&serde_json::json!(
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/completion",
                "params": {
                    "position": {
                        "character": 2,
                        "line": doc.lines().count() - 1
                    },
                    "textDocument": {
                        "uri": "file:///tmp/doc.md"
                    }
                }
            }
        ))?,
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    assert_eq!(items.len(), 2);

    assert_eq!(
        items
            .into_iter()
            .filter_map(|i| match i.text_edit {
                Some(ls_types::CompletionTextEdit::InsertAndReplace(te)) => Some(te.new_text),
                _ => None,
            })
            .collect::<Vec<_>>(),
        vec![
            "brainard_pay-to-publ_model_open_acces_2024",
            "brembs_replacing_academic_journals_2023"
        ]
    );
    Ok(())
}

#[test_log::test(tokio::test)]
#[cfg(feature = "citation")]
#[allow(
    clippy::too_many_lines,
    reason = "Keep the full LSP exchange in one test"
)]
async fn citations_fallback() -> anyhow::Result<()> {
    // Test that citation_fallback_bibfile_path works alongside bibliography in document
    // Completions should come from both sources
    std::fs::create_dir_all("/tmp/scls-test-citation-fallback")?;

    // Bibliography file referenced in the document
    let doc_bib = r"
@online{fa_doc_entry_1,
    author = {Doc, Author},
    title = {{Document Entry One}},
    date = {2024-01-01},
}

@article{fa_doc_entry_2,
    author = {Another, Author},
    title = {{Document Entry Two}},
    year = {2023},
}
    ";

    let doc_bib_path = "/tmp/scls-test-citation-fallback/doc.bib";
    std::fs::write(doc_bib_path, doc_bib)?;

    // Fallback bibliography file
    let fallback_bib = r"
@online{fallback_entry_1,
    author = {Fallback, Author},
    title = {{Fallback Entry One}},
    date = {2024-01-01},
}

@article{fallback_entry_2,
    author = {Another, Author},
    title = {{Fallback Entry Two}},
    year = {2023},
}
    ";

    let citation_fallback_bibfile_path = "/tmp/scls-test-citation-fallback/fallback.bib";
    std::fs::write(citation_fallback_bibfile_path, fallback_bib)?;

    let mut context = TestContext::default();
    context.initialize().await?;

    // Configure with citation_fallback_bibfile_path
    let request = jsonrpc::Request::from_str(&serde_json::to_string(&serde_json::json!(
        {
            "jsonrpc": "2.0",
            "method": "workspace/didChangeConfiguration",
            "params": {
                "settings": {
                    "feature_citations": true,
                    "feature_words": false,
                    "feature_snippets": false,
                    "feature_unicode_input": false,
                    "feature_paths": false,
                    "citation_fallback_bibfile_path": citation_fallback_bibfile_path,
                }
            }
        }
    ))?)?;
    context.send(&request)?;

    // Document WITH bibliography frontmatter AND fallback configured
    let doc = format!(
        r#"
---
bibliography: "{doc_bib_path}"
---

# Heading
@fa
"#
    );

    context.send_all(&[
        &serde_json::to_string(&serde_json::json!(
            {
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "languageId": "markdown",
                        "text": doc,
                        "uri": "file:///tmp/doc.md",
                        "version":0
                    }
                }
            }
        ))?,
        &serde_json::to_string(&serde_json::json!(
            {
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/completion",
                "params": {
                    "position": {
                        "character": 3,
                        "line": doc.lines().count() - 1
                    },
                    "textDocument": {
                        "uri": "file:///tmp/doc.md"
                    }
                }
            }
        ))?,
    ])?;

    let response = context.recv::<ls_types::CompletionResponse>().await?;

    let ls_types::CompletionResponse::Array(items) = response else {
        anyhow::bail!("completion array expected")
    };

    // Should have 4 entries: 2 from document bibliography + 2 from fallback
    assert_eq!(items.len(), 4);

    let completions: Vec<String> = items
        .into_iter()
        .filter_map(|i| match i.text_edit {
            Some(ls_types::CompletionTextEdit::InsertAndReplace(te)) => Some(te.new_text),
            _ => None,
        })
        .collect();

    // Verify all 4 entries are present (order may vary)
    assert!(completions.contains(&"fa_doc_entry_1".to_string()));
    assert!(completions.contains(&"fa_doc_entry_2".to_string()));
    assert!(completions.contains(&"fallback_entry_1".to_string()));
    assert!(completions.contains(&"fallback_entry_2".to_string()));

    Ok(())
}

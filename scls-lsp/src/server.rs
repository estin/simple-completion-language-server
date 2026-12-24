use crate::capabilities::server_capabilities;
use crate::completion::{to_core_position, to_lsp_item};
use anyhow::Result;
use ropey::Rope;
use scls_core::{
    Cancellation, CompletionEngine, CompletionInput, CompletionSettings, PartialCompletionSettings,
    Snippet, UnicodeInputItem,
};
use std::collections::HashMap;
use std::path::PathBuf;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::{mpsc, oneshot};
use tower_lsp_server::jsonrpc::Result as LspResult;
use tower_lsp_server::ls_types::{
    CompletionItem, CompletionParams, CompletionResponse, DidChangeConfigurationParams,
    DidChangeTextDocumentParams, DidOpenTextDocumentParams, DidSaveTextDocumentParams,
    InitializeParams, InitializeResult, InitializedParams, MessageType, Uri,
};
use tower_lsp_server::{Client, LanguageServer, LspService, Server};

#[derive(Debug)]
pub struct Backend {
    client: Client,
    tx: mpsc::UnboundedSender<BackendRequest>,
    _task: tokio::task::JoinHandle<()>,
}

impl Backend {
    async fn log_info(&self, message: &str) {
        tracing::info!("{message}");
        self.client.log_message(MessageType::INFO, message).await;
    }
    async fn log_err(&self, message: &str) {
        tracing::error!("{message}");
        self.client.log_message(MessageType::ERROR, message).await;
    }
    async fn send_request(&self, request: BackendRequest) -> anyhow::Result<()> {
        if self.tx.send(request).is_err() {
            self.log_err("error on send request").await;
            anyhow::bail!("Failed to send request");
        }
        Ok(())
    }
}

impl LanguageServer for Backend {
    #[allow(clippy::unused_async_trait_impl, reason = "Required by LanguageServer")]
    async fn initialize(&self, _: InitializeParams) -> LspResult<InitializeResult> {
        Ok(InitializeResult {
            capabilities: server_capabilities(),
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        self.log_info("server initialized!").await;
    }

    #[allow(clippy::unused_async_trait_impl, reason = "Required by LanguageServer")]
    async fn shutdown(&self) -> LspResult<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        let _ = self.send_request(BackendRequest::NewDoc(params)).await;
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        tracing::debug!("Did save: {params:?}");
        let _ = self.send_request(BackendRequest::SaveDoc(params)).await;
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        tracing::debug!("Did change: {params:?}");
        let _ = self.send_request(BackendRequest::ChangeDoc(params)).await;
    }

    async fn did_change_configuration(&self, params: DidChangeConfigurationParams) {
        self.log_info(&format!("Did change configuration: {params:?}"))
            .await;
        let _ = self
            .send_request(BackendRequest::ChangeConfiguration(params))
            .await;
    }

    async fn completion(&self, params: CompletionParams) -> LspResult<Option<CompletionResponse>> {
        tracing::debug!("Completion: {params:?}");
        let (tx, rx) = oneshot::channel::<anyhow::Result<BackendResponse>>();

        self.send_request(BackendRequest::CompletionRequest((tx, params)))
            .await
            .map_err(|_| tower_lsp_server::jsonrpc::Error::internal_error())?;

        let Ok(result) = rx.await else {
            self.log_err("Error on receive completion response").await;
            return Err(tower_lsp_server::jsonrpc::Error::internal_error());
        };

        match result {
            Ok(BackendResponse::CompletionResponse(r)) => Ok(Some(r)),
            Err(e) => {
                self.log_err(&format!("Completion error: {e}")).await;
                Err(tower_lsp_server::jsonrpc::Error::internal_error())
            }
        }
    }

    // mock completionItem/resolve
    #[allow(clippy::unused_async_trait_impl, reason = "Required by LanguageServer")]
    async fn completion_resolve(&self, params: CompletionItem) -> LspResult<CompletionItem> {
        Ok(params)
    }
}

#[derive(Debug)]
pub enum BackendRequest {
    NewDoc(DidOpenTextDocumentParams),
    ChangeDoc(DidChangeTextDocumentParams),
    ChangeConfiguration(DidChangeConfigurationParams),
    SaveDoc(DidSaveTextDocumentParams),
    CompletionRequest(
        (
            oneshot::Sender<anyhow::Result<BackendResponse>>,
            CompletionParams,
        ),
    ),
}

#[derive(Debug)]
pub enum BackendResponse {
    CompletionResponse(CompletionResponse),
}

pub struct Document {
    uri: Uri,
    text: Rope,
    language_id: String,
}

pub struct BackendState {
    home_dir: String,
    engine: CompletionEngine,
    docs: HashMap<Uri, Document>,
    rx: mpsc::UnboundedReceiver<BackendRequest>,
}

impl BackendState {
    #[must_use]
    pub fn new(
        home_dir: String,
        snippets: Vec<Snippet>,
        unicode_input: Vec<UnicodeInputItem>,
    ) -> (mpsc::UnboundedSender<BackendRequest>, Self) {
        let (request_tx, request_rx) = mpsc::unbounded_channel::<BackendRequest>();
        let engine = CompletionEngine::with_default_providers(
            CompletionSettings::default(),
            snippets,
            unicode_input,
        );
        (
            request_tx,
            BackendState {
                home_dir,
                engine,
                docs: HashMap::new(),
                rx: request_rx,
            },
        )
    }

    fn save_doc(&mut self, params: DidSaveTextDocumentParams) -> Result<()> {
        let Some(doc) = self.docs.get_mut(&params.text_document.uri) else {
            anyhow::bail!("Document {} not found", params.text_document.uri.as_str())
        };
        doc.text = if let Some(text) = params.text {
            Rope::from_str(&text)
        } else {
            // Sync read content from file
            let file = std::fs::File::open(
                params
                    .text_document
                    .uri
                    .to_file_path()
                    .ok_or_else(|| anyhow::anyhow!("Uri is not a file path"))?,
            )?;
            Rope::from_reader(file)?
        };
        Ok(())
    }

    fn change_doc(&mut self, params: DidChangeTextDocumentParams) -> Result<()> {
        let Some(doc) = self.docs.get_mut(&params.text_document.uri) else {
            tracing::error!("Doc {} not found", params.text_document.uri.as_str());
            return Ok(());
        };
        for change in params.content_changes {
            // No range means the whole document was sent (full sync, e.g. kak-lsp).
            let Some(range) = change.range else {
                doc.text = Rope::from_str(&change.text);
                continue;
            };
            let start_idx = doc
                .text
                .try_line_to_char(range.start.line as usize)
                .map(|idx| idx + range.start.character as usize);
            let end_idx = doc
                .text
                .try_line_to_char(range.end.line as usize)
                .map(|idx| idx + range.end.character as usize)
                .and_then(|c| {
                    if c > doc.text.len_chars() {
                        Err(ropey::Error::CharIndexOutOfBounds(c, doc.text.len_chars()))
                    } else {
                        Ok(c)
                    }
                });

            match (start_idx, end_idx) {
                (Ok(start_idx), Err(_)) => {
                    doc.text.try_remove(start_idx..)?;
                    doc.text.try_insert(start_idx, &change.text)?;
                }
                (Ok(start_idx), Ok(end_idx)) => {
                    doc.text.try_remove(start_idx..end_idx)?;
                    doc.text.try_insert(start_idx, &change.text)?;
                }
                (Err(_), _) => {
                    *doc = Document {
                        uri: doc.uri.clone(),
                        text: Rope::from(change.text),
                        language_id: doc.language_id.clone(),
                    }
                }
            }
        }
        Ok(())
    }

    fn change_configuration(&mut self, params: DidChangeConfigurationParams) -> Result<()> {
        let partial: PartialCompletionSettings = serde_json::from_value(params.settings)?;
        self.engine.apply_partial_settings(partial);
        Ok(())
    }

    async fn complete(&self, params: CompletionParams) -> Result<CompletionResponse> {
        let uri = &params.text_document_position.text_document.uri;
        let Some(doc) = self.docs.get(uri) else {
            anyhow::bail!("Document {} not found", uri.as_str());
        };

        let position = to_core_position(params.text_document_position.position);
        let other_texts = self
            .docs
            .values()
            .filter(|document| &document.uri != uri)
            .map(|document| document.text.clone())
            .collect();
        let document_path = doc.uri.to_file_path().map(std::borrow::Cow::into_owned);
        let working_dir = document_path
            .as_ref()
            .and_then(|path| path.parent().map(PathBuf::from));

        let input = CompletionInput {
            text: doc.text.clone(),
            other_texts,
            position,
            language_id: doc.language_id.clone(),
            document_path,
            working_dir,
            home_dir: Some(PathBuf::from(&self.home_dir)),
            cancellation: Cancellation::new(),
        };

        let items = self.engine.complete(input).await?;
        Ok(CompletionResponse::Array(
            items.into_iter().map(to_lsp_item).collect(),
        ))
    }

    pub async fn start(mut self) {
        loop {
            let Some(cmd) = self.rx.recv().await else {
                continue;
            };

            match cmd {
                BackendRequest::NewDoc(params) => {
                    self.docs.insert(
                        params.text_document.uri.clone(),
                        Document {
                            uri: params.text_document.uri,
                            text: Rope::from_str(&params.text_document.text),
                            language_id: params.text_document.language_id,
                        },
                    );
                }
                BackendRequest::SaveDoc(params) => {
                    if let Err(e) = self.save_doc(params) {
                        tracing::error!("Error on save doc: {e}");
                    }
                }
                BackendRequest::ChangeDoc(params) => {
                    if let Err(e) = self.change_doc(params) {
                        tracing::error!("Error on change doc: {e}");
                    }
                }
                BackendRequest::ChangeConfiguration(params) => {
                    if let Err(e) = self.change_configuration(params) {
                        tracing::error!("Error on change configuration: {e}");
                    }
                }
                BackendRequest::CompletionRequest((tx, params)) => {
                    let now = std::time::Instant::now();
                    let result = self.complete(params).await;
                    match result {
                        Ok(response) => {
                            tracing::debug!(
                                "completion request took {:.2}ms",
                                now.elapsed().as_millis()
                            );
                            if tx
                                .send(Ok(BackendResponse::CompletionResponse(response)))
                                .is_err()
                            {
                                tracing::error!("Error on send completion response");
                            }
                        }
                        Err(e) => {
                            tracing::error!("Completion error: {e}");
                            if tx.send(Err(e)).is_err() {
                                tracing::error!("Error on send completion response");
                            }
                        }
                    }
                }
            }
        }
    }
}

pub async fn start<I, O>(
    read: I,
    write: O,
    snippets: Vec<Snippet>,
    unicode_input: Vec<UnicodeInputItem>,
    home_dir: String,
) where
    I: AsyncRead + Unpin,
    O: AsyncWrite,
{
    let (tx, backend_state) = BackendState::new(home_dir, snippets, unicode_input);

    let task = tokio::spawn(backend_state.start());

    let (service, socket) = LspService::new(|client| Backend {
        client,
        tx,
        _task: task,
    });
    Server::new(read, write, socket).serve(service).await;
}

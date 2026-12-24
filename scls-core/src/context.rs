use crate::matcher::{char_is_char_prefix, char_is_word};
use crate::settings::CompletionSettings;
use anyhow::Result;
use ropey::Rope;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Line and character offset (in characters) inside a document.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Position {
    pub line: u32,
    pub character: u32,
}

impl Position {
    #[must_use]
    pub fn new(line: u32, character: u32) -> Self {
        Self { line, character }
    }
}

/// Replacement range in the same units as [`Position`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Range {
    pub start: Position,
    pub end: Position,
}

/// Minimal cooperative cancellation token.
#[derive(Debug, Clone, Default)]
pub struct Cancellation {
    cancelled: Arc<AtomicBool>,
}

impl Cancellation {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }

    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Relaxed)
    }

    pub fn check(&self) -> Result<()> {
        if self.is_cancelled() {
            anyhow::bail!("completion cancelled");
        }
        Ok(())
    }
}

/// Fast file-like completion request without settings attached.
#[derive(Debug, Clone)]
pub struct CompletionInput {
    pub text: Rope,
    pub other_texts: Vec<Rope>,
    pub position: Position,
    pub language_id: String,
    pub document_path: Option<PathBuf>,
    pub working_dir: Option<PathBuf>,
    pub home_dir: Option<PathBuf>,
    pub cancellation: Cancellation,
}

impl CompletionInput {
    #[must_use]
    pub fn new(text: Rope, line: u32, character: u32) -> Self {
        Self {
            text,
            other_texts: Vec::new(),
            position: Position::new(line, character),
            language_id: String::new(),
            document_path: None,
            working_dir: None,
            home_dir: None,
            cancellation: Cancellation::new(),
        }
    }

    #[must_use]
    pub fn with_other_texts(mut self, other_texts: Vec<Rope>) -> Self {
        self.other_texts = other_texts;
        self
    }

    #[must_use]
    pub fn with_language_id(mut self, language_id: impl Into<String>) -> Self {
        self.language_id = language_id.into();
        self
    }

    #[must_use]
    pub fn with_document_path(mut self, path: Option<PathBuf>) -> Self {
        self.document_path = path;
        self
    }

    #[must_use]
    pub fn with_working_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.working_dir = dir;
        self
    }

    #[must_use]
    pub fn with_home_dir(mut self, dir: Option<PathBuf>) -> Self {
        self.home_dir = dir;
        self
    }

    #[must_use]
    pub fn with_cancellation(mut self, cancellation: Cancellation) -> Self {
        self.cancellation = cancellation;
        self
    }
}

/// Parsed completion context shared with providers.
#[derive(Debug, Clone)]
pub struct CompletionContext {
    pub text: Rope,
    pub other_texts: Vec<Rope>,
    /// Cursor as a character offset into `text`.
    pub cursor: usize,
    pub position: Position,
    pub language_id: String,
    pub document_path: Option<PathBuf>,
    pub working_dir: Option<PathBuf>,
    pub home_dir: Option<PathBuf>,
    pub settings: CompletionSettings,
    pub cancellation: Cancellation,
    word_prefix: String,
    chars_prefix: String,
}

impl CompletionContext {
    pub fn new(input: CompletionInput, settings: CompletionSettings) -> Result<Self> {
        let cursor = input.text.try_line_to_char(input.position.line as usize)?
            + input.position.character as usize;
        let len_chars = input.text.len_chars();
        if cursor > len_chars {
            anyhow::bail!("cursor position out of bounds");
        }

        let mut iter = input
            .text
            .get_chars_at(cursor)
            .ok_or_else(|| anyhow::anyhow!("bounds error"))?;
        iter.reverse();
        let word_len = iter.take_while(|ch| char_is_word(*ch)).count();
        let word_prefix = input
            .text
            .slice(cursor.saturating_sub(word_len)..cursor)
            .to_string();

        let mut iter = input
            .text
            .get_chars_at(cursor)
            .ok_or_else(|| anyhow::anyhow!("bounds error"))?;
        iter.reverse();
        let chars_len = iter
            .enumerate()
            .take_while(|(i, ch)| *i < settings.max_chars_prefix_len && char_is_char_prefix(*ch))
            .count();
        let chars_prefix = input
            .text
            .slice(cursor.saturating_sub(chars_len)..cursor)
            .to_string();

        Ok(Self {
            text: input.text,
            other_texts: input.other_texts,
            cursor,
            position: input.position,
            language_id: input.language_id,
            document_path: input.document_path,
            working_dir: input.working_dir,
            home_dir: input.home_dir,
            settings,
            cancellation: input.cancellation,
            word_prefix,
            chars_prefix,
        })
    }

    /// Word prefix before the cursor.
    #[must_use]
    pub fn word_prefix(&self) -> &str {
        &self.word_prefix
    }

    /// Non-whitespace prefix before the cursor, capped by `max_chars_prefix_len`.
    #[must_use]
    pub fn chars_prefix(&self) -> &str {
        &self.chars_prefix
    }

    /// Range covering `prefix_chars` characters before the cursor.
    #[must_use]
    pub fn replacement_range(&self, prefix_chars: usize) -> Range {
        let start = self
            .position
            .character
            .saturating_sub(u32::try_from(prefix_chars).unwrap_or(u32::MAX));
        Range {
            start: Position {
                line: self.position.line,
                character: start,
            },
            end: self.position,
        }
    }

    #[must_use]
    pub fn document_path_str(&self) -> Option<&str> {
        self.document_path.as_deref().and_then(|p| p.to_str())
    }

    #[must_use]
    pub fn home_dir_str(&self) -> Option<&str> {
        self.home_dir.as_deref().and_then(|p| p.to_str())
    }

    pub fn check_cancelled(&self) -> Result<()> {
        self.cancellation.check()
    }
}

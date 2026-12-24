use crate::completion::{CompletionItem, CompletionKind, CompletionProvider};
use crate::context::CompletionContext;
use async_trait::async_trait;
use std::borrow::Cow;
use std::path::{Path, PathBuf};

enum PathLogic {
    Full,
    Tilde,
    RelativeCurrent,
    RelativeParent,
}

struct PathState<'a> {
    logic: PathLogic,
    home_dir: &'a str,
    current_dir: PathBuf,
    parent_dir: Option<PathBuf>,
}

impl From<&str> for PathLogic {
    fn from(s: &str) -> Self {
        if s.starts_with("~/") {
            PathLogic::Tilde
        } else if s.starts_with("./") {
            PathLogic::RelativeCurrent
        } else if s.starts_with("../") {
            PathLogic::RelativeParent
        } else {
            PathLogic::Full
        }
    }
}

impl<'a> PathState<'a> {
    fn new(s: &'a str, home_dir: &'a str, document_path: &'a str) -> Self {
        let logic = PathLogic::from(s);
        let current_dir = PathBuf::from(document_path);
        let current_dir = current_dir
            .parent()
            .map(PathBuf::from)
            .unwrap_or(current_dir);
        Self {
            home_dir,
            parent_dir: if matches!(logic, PathLogic::RelativeParent) {
                current_dir.parent().map(PathBuf::from)
            } else {
                None
            },
            logic,
            current_dir,
        }
    }

    fn expand(&'a self, s: &'a str) -> Cow<'a, str> {
        match self.logic {
            PathLogic::Full => Cow::Borrowed(s),
            PathLogic::Tilde => Cow::Owned(s.replacen('~', self.home_dir, 1)),
            PathLogic::RelativeCurrent => {
                if let Some(dir) = self.current_dir.to_str() {
                    tracing::warn!("Can't represent current_dir {:?} as str", self.current_dir);
                    Cow::Owned(s.replacen('.', dir, 1))
                } else {
                    Cow::Borrowed(s)
                }
            }
            PathLogic::RelativeParent => {
                if let Some(dir) = self.parent_dir.as_ref().and_then(|p| p.to_str()) {
                    tracing::warn!("Can't represent current_dir {:?} as str", self.current_dir);
                    Cow::Owned(s.replacen("..", dir, 1))
                } else {
                    Cow::Borrowed(s)
                }
            }
        }
    }

    fn fold(&'a self, s: &'a str) -> Cow<'a, str> {
        match self.logic {
            PathLogic::Full => Cow::Borrowed(s),
            PathLogic::Tilde => Cow::Owned(s.replacen(self.home_dir, "~", 1)),
            PathLogic::RelativeCurrent => {
                if let Some(dir) = self.current_dir.to_str() {
                    tracing::warn!("Can't represent current_dir {:?} as str", self.current_dir);
                    Cow::Owned(s.replacen(dir, ".", 1))
                } else {
                    Cow::Borrowed(s)
                }
            }
            PathLogic::RelativeParent => {
                if let Some(dir) = self.parent_dir.as_ref().and_then(|p| p.to_str()) {
                    tracing::warn!("Can't represent current_dir {:?} as str", self.current_dir);
                    Cow::Owned(s.replacen(dir, "..", 1))
                } else {
                    Cow::Borrowed(s)
                }
            }
        }
    }
}

/// Completes filesystem paths.
pub struct PathProvider;

impl PathProvider {
    fn complete_sync(context: &CompletionContext) -> Vec<CompletionItem> {
        let chars_prefix = context.chars_prefix();
        let word_prefix = context.word_prefix();

        // check is it path
        if !chars_prefix.contains(std::path::MAIN_SEPARATOR) {
            return Vec::new();
        }
        let Some(first_char) = chars_prefix.chars().next() else {
            return Vec::new();
        };
        let Some(last_char) = chars_prefix.chars().last() else {
            return Vec::new();
        };

        // sanitize surround chars
        let chars_prefix = if first_char.is_alphabetic()
            || first_char == std::path::MAIN_SEPARATOR
            || first_char == '~'
            || first_char == '.'
        {
            chars_prefix
        } else {
            &chars_prefix[1..]
        };

        let Ok(chars_prefix_len) = u32::try_from(chars_prefix.len()) else {
            return Vec::new();
        };
        let Some(document_path) = context.document_path_str() else {
            return Vec::new();
        };
        let home_dir = context.home_dir_str().unwrap_or_default();
        let path_state = PathState::new(chars_prefix, home_dir, document_path);
        let expanded = path_state.expand(chars_prefix);
        let path = Path::new(expanded.as_ref());

        // normalize filename
        let (filename, parent_dir) = if last_char == std::path::MAIN_SEPARATOR {
            (String::new(), path)
        } else {
            let Some(filename) = path.file_name().and_then(|f| f.to_str()) else {
                return Vec::new();
            };
            let Some(parent_dir) = path.parent() else {
                return Vec::new();
            };
            (filename.to_lowercase(), parent_dir)
        };

        let items = match parent_dir.read_dir() {
            Ok(items) => items,
            Err(e) => {
                tracing::warn!("On read dir {parent_dir:?}: {e}");
                return Vec::new();
            }
        };

        items
            .filter_map(std::result::Result::ok)
            .filter_map(|item| {
                let fname = item.file_name();
                let item_filename = fname.to_str()?;
                let item_filename = item_filename.to_lowercase();
                if !filename.is_empty() && !item_filename.starts_with(&filename) {
                    return None;
                }

                let path = item.path();
                let full_path = path.to_str()?;
                let full_path = path_state.fold(full_path);
                let range = context.replacement_range(chars_prefix_len as usize);
                let kind = if path.is_dir() {
                    CompletionKind::Folder
                } else {
                    CompletionKind::File
                };
                Some(
                    CompletionItem::new(full_path.to_string(), kind)
                        .with_sort_text(full_path.to_string())
                        .with_filter_text(format!("{word_prefix}{full_path}"))
                        .with_text_edit(range, full_path.to_string()),
                )
            })
            .collect()
    }
}

#[async_trait]
impl CompletionProvider for PathProvider {
    fn name(&self) -> &'static str {
        "path"
    }

    async fn complete(&self, context: &CompletionContext) -> anyhow::Result<Vec<CompletionItem>> {
        if !context.settings.feature_paths {
            return Ok(Vec::new());
        }
        context.check_cancelled()?;
        Ok(Self::complete_sync(context))
    }
}

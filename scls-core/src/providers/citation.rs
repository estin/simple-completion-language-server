use crate::completion::{
    CompletionItem, CompletionKind, CompletionProvider, Documentation, ProviderGroup,
};
use crate::context::CompletionContext;
use crate::matcher::starts_with_caseless;
use anyhow::Result;
use async_trait::async_trait;
use biblatex::Type;
use regex_cursor::{Input, RopeyCursor, engines::meta::Regex};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

/// Completes citation keys from bibliography files.
pub struct CitationProvider {
    bib_cache: Mutex<HashMap<String, (SystemTime, Arc<biblatex::Bibliography>)>>,
    regex_cache: Mutex<Option<(String, Arc<Regex>)>>,
}

impl Default for CitationProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl CitationProvider {
    #[must_use]
    pub fn new() -> Self {
        Self {
            bib_cache: Mutex::new(HashMap::new()),
            regex_cache: Mutex::new(None),
        }
    }

    fn bibliography_regex(&self, pattern: &str) -> Option<Arc<Regex>> {
        let mut cache = self.regex_cache.lock().ok()?;
        if let Some((cached_pattern, regex)) = cache.as_ref()
            && cached_pattern == pattern
        {
            return Some(Arc::clone(regex));
        }
        match Regex::new(pattern) {
            Ok(regex) => {
                let regex = Arc::new(regex);
                *cache = Some((pattern.to_string(), Arc::clone(&regex)));
                Some(regex)
            }
            Err(e) => {
                tracing::error!("Invalid citation bibliography regex: {e}");
                None
            }
        }
    }

    fn read_bib_with_cache(
        &self,
        context: &CompletionContext,
        raw_path: &str,
    ) -> Option<Arc<biblatex::Bibliography>> {
        let path = if raw_path.contains('~') {
            raw_path.replacen('~', context.home_dir_str().unwrap_or_default(), 1)
        } else {
            raw_path.to_string()
        };

        let mtime = std::fs::metadata(&path).and_then(|m| m.modified()).ok();

        if let (Some(mtime), Ok(cache)) = (mtime, self.bib_cache.lock())
            && let Some((cached_mtime, cached_bib)) = cache.get(&path)
            && mtime == *cached_mtime
        {
            return Some(Arc::clone(cached_bib));
        }

        tracing::info!("Citation try to read: {path}");
        let bib_text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) => {
                tracing::error!("Failed to read file {path}: {e}");
                return None;
            }
        };

        let bib = match biblatex::Bibliography::parse(&bib_text) {
            Ok(bib) => Arc::new(bib),
            Err(e) => {
                tracing::error!("Failed to parse bib file {path}: {e}");
                return None;
            }
        };

        if let Some(mtime) = mtime
            && let Ok(mut cache) = self.bib_cache.lock()
        {
            cache.insert(path, (mtime, Arc::clone(&bib)));
        }

        Some(bib)
    }
}

#[allow(
    clippy::too_many_lines,
    reason = "Keep citation lookup and its fallback in one place"
)]
#[async_trait]
impl CompletionProvider for CitationProvider {
    fn name(&self) -> &'static str {
        "citation"
    }

    fn group(&self) -> ProviderGroup {
        ProviderGroup::Auxiliary
    }

    fn replaces_others(&self, context: &CompletionContext) -> bool {
        context.settings.feature_citations
            && context
                .chars_prefix()
                .contains(&context.settings.citation_prefix_trigger)
    }

    async fn complete(&self, context: &CompletionContext) -> Result<Vec<CompletionItem>> {
        let settings = &context.settings;
        if !settings.feature_citations {
            return Ok(Vec::new());
        }
        let chars_prefix = context.chars_prefix();
        if !chars_prefix.contains(&settings.citation_prefix_trigger) {
            return Ok(Vec::new());
        }
        let word_prefix = context.word_prefix();
        let range = context.replacement_range(word_prefix.chars().count());

        tracing::debug!("Citation word_prefix: {word_prefix}, chars_prefix: {chars_prefix}");

        let mut items = Vec::new();
        let mut seen_keys: HashSet<String> = HashSet::new();

        let process_bib = |items: &mut Vec<CompletionItem>,
                           seen_keys: &mut HashSet<String>,
                           bib: &biblatex::Bibliography,
                           source: &str| {
            for b in bib.iter() {
                if !starts_with_caseless(&b.key, word_prefix) {
                    continue;
                }
                if !seen_keys.insert(b.key.clone()) {
                    tracing::debug!(
                        "Citation from {source}: key {} - already seen, skipping",
                        b.key,
                    );
                    continue;
                }
                tracing::debug!(
                    "Citation from {source}: prefix: {chars_prefix} key: {}",
                    b.key,
                );
                let documentation = {
                    let entry_type = b.entry_type.to_string();
                    let title = b
                        .title()
                        .ok()
                        .unwrap_or_default()
                        .iter()
                        .map(|chunk| chunk.v.get())
                        .collect::<Vec<_>>()
                        .join("");
                    let authors = b
                        .author()
                        .ok()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|person| person.to_string())
                        .collect::<Vec<_>>()
                        .join(",");

                    let date = match b.date() {
                        Ok(d) => match d {
                            biblatex::PermissiveType::Typed(date) => date.to_chunks(),
                            biblatex::PermissiveType::Chunks(v) => v,
                        }
                        .iter()
                        .map(|chunk| chunk.v.get())
                        .collect::<Vec<_>>()
                        .join(""),
                        Err(e) => {
                            tracing::error!("On parse date field on entry {b:?}: {e}");
                            String::new()
                        }
                    };

                    format!(
                        "# {title}\n*{authors}*\n\n{entry_type}{}",
                        if date.is_empty() {
                            date
                        } else {
                            format!(", {date}")
                        }
                    )
                };
                items.push(
                    CompletionItem::new(format!("@{}", b.key), CompletionKind::Reference)
                        .with_sort_text(word_prefix.to_string())
                        .with_filter_text(word_prefix.to_string())
                        .with_documentation(Documentation::markdown(documentation))
                        .with_text_edit(range, b.key.clone()),
                );
            }
        };

        // Phase 1: Search for bibliography files mentioned in the document
        if let Some(re) = self.bibliography_regex(&settings.citation_bibfile_extract_regexp)
            && let Some(slice) = context.text.get_slice(..)
        {
            let cursor = RopeyCursor::new(slice);

            for span in re
                .captures_iter(Input::new(cursor))
                .filter_map(|c| c.get_group(1))
            {
                context.check_cancelled()?;
                let Some(path) = slice.get_byte_slice(span.start..span.end) else {
                    tracing::error!("Failed to get path by span");
                    continue;
                };
                let path = path.to_string();
                if let Some(bib) = self.read_bib_with_cache(context, &path) {
                    process_bib(&mut items, &mut seen_keys, &bib, &path);
                }
            }
        }

        // Phase 2: Fallback to configured citation_fallback_bibfile_path
        if let Some(fallback_path) = &settings.citation_fallback_bibfile_path
            && let Some(bib) = self.read_bib_with_cache(context, fallback_path)
        {
            process_bib(
                &mut items,
                &mut seen_keys,
                &bib,
                "citation_fallback_bibfile_path",
            );
        }

        Ok(items)
    }
}

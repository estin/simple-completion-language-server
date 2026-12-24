use aho_corasick::AhoCorasick;
use anyhow::Result;
use ropey::Rope;
use std::collections::HashSet;
use std::io::prelude::*;

#[inline]
#[must_use]
pub fn char_is_word(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '-'
}

#[inline]
#[must_use]
pub fn char_is_char_prefix(ch: char) -> bool {
    ch != ' ' && ch != '\n' && ch != '\t'
}

#[inline]
#[must_use]
pub fn starts_with_caseless(source: &str, s: &str) -> bool {
    if s.len() > source.len() {
        return false;
    }
    let Some(part) = source.get(..s.len()) else {
        return false;
    };
    caseless::default_caseless_match_str(part, s)
}

/// Whether `candidate` matches `prefix` under the given case mode.
#[must_use]
pub fn matches(candidate: &str, prefix: &str, case_sensitive: bool) -> bool {
    if case_sensitive {
        candidate.starts_with(prefix)
    } else {
        starts_with_caseless(candidate, prefix)
    }
}

/// Match priority: 0 for exact-case matches, 1 for case-insensitive-only.
#[must_use]
pub fn match_priority(candidate: &str, prefix: &str) -> u8 {
    u8::from(!candidate.starts_with(prefix))
}

/// Sort key that puts exact-case matches before case-insensitive matches.
#[must_use]
pub fn sort_text(candidate: &str, prefix: &str) -> String {
    format!("{}{}", match_priority(candidate, prefix), candidate)
}

pub struct RopeReader<'a> {
    tail: Vec<u8>,
    chunks: ropey::iter::Chunks<'a>,
}

impl<'a> RopeReader<'a> {
    #[must_use]
    pub fn new(rope: &'a ropey::Rope) -> Self {
        RopeReader {
            tail: Vec::new(),
            chunks: rope.chunks(),
        }
    }
}

impl std::io::Read for RopeReader<'_> {
    fn read(&mut self, mut buf: &mut [u8]) -> std::io::Result<usize> {
        if let Some(chunk) = self.chunks.next() {
            let tail_len = self.tail.len();

            // write previous tail
            if tail_len > 0 {
                let tail = self.tail.drain(..);
                Write::write_all(&mut buf, tail.as_slice())?;
            }

            // find last ending word
            let data = if let Some((byte_pos, _)) = chunk
                .char_indices()
                .rev()
                .find(|(_, ch)| !char_is_word(*ch))
            {
                if byte_pos != 0 {
                    Write::write_all(&mut self.tail, &chunk.as_bytes()[byte_pos..])?;
                    &chunk[0..byte_pos]
                } else {
                    chunk
                }
            } else {
                chunk
            };
            Write::write_all(&mut buf, data.as_bytes())?;
            Ok(tail_len + data.len())
        } else {
            let tail_len = self.tail.len();

            if tail_len == 0 {
                return Ok(0);
            }

            // write previous tail
            let tail = self.tail.drain(..);
            Write::write_all(&mut buf, tail.as_slice())?;
            Ok(tail_len)
        }
    }
}

pub fn ac_searcher(prefix: &str, case_sensitive: bool) -> Result<AhoCorasick> {
    AhoCorasick::builder()
        .ascii_case_insensitive(!case_sensitive)
        .build([&prefix])
        .map_err(|e| anyhow::anyhow!("error {e}"))
}

pub fn search<S: std::hash::BuildHasher>(
    prefix: &str,
    text: &Rope,
    ac: &AhoCorasick,
    result: &mut HashSet<String, S>,
    case_sensitive: bool,
) -> Result<()> {
    let searcher = ac.try_stream_find_iter(RopeReader::new(text))?;

    for mat in searcher {
        let mat = mat?;

        let Ok(start_char_idx) = text.try_byte_to_char(mat.start()) else {
            continue;
        };
        let Ok(mat_end) = text.try_byte_to_char(mat.end()) else {
            continue;
        };

        // check is word start
        if mat.start() > 0 {
            let Ok(s) = text.try_byte_to_char(mat.start() - 1) else {
                continue;
            };
            let Some(ch) = text.get_char(s) else {
                continue;
            };
            if char_is_word(ch) {
                continue;
            }
        }

        // search word end
        let word_end = text
            .chars()
            .skip(mat_end)
            .take_while(|ch| char_is_word(*ch))
            .count();

        let Ok(word_end) = text.try_char_to_byte(mat_end + word_end) else {
            continue;
        };
        let Ok(end_char_idx) = text.try_byte_to_char(word_end) else {
            continue;
        };

        let item = text.slice(start_char_idx..end_char_idx);
        if let Some(item) = item.as_str() {
            let matched = if case_sensitive {
                item.starts_with(prefix)
            } else {
                starts_with_caseless(item, prefix)
            };
            if item != prefix && matched {
                result.insert(item.to_string());
            }
        }
    }

    Ok(())
}

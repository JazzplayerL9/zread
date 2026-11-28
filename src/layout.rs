use crate::book::{Book, ParaKind, Paragraph};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Debug, Clone)]
pub struct RenderedLine {
    pub text: String,
    pub kind: ParaKind,
    pub chapter_idx: usize,
    pub para_idx: usize,
    pub char_offset: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PageLine {
    pub text: String,
    pub kind: ParaKind,
}

#[derive(Debug, Clone)]
pub struct Page {
    pub lines: Vec<PageLine>,
    pub start_chapter: usize,
    pub start_para: usize,
    pub start_char: usize,
}

#[derive(Debug, Clone)]
pub struct PaginatedBook {
    pub pages: Vec<Page>,
    pub chapter_start_pages: Vec<usize>,
}

pub fn paginate_book(
    book: &Book,
    width: usize,
    height: usize,
    compact_paragraphs: bool,
) -> PaginatedBook {
    let wrap_width = width.max(12);
    let page_height = height.max(3);

    let mut pages = Vec::new();
    let mut chapter_start_pages = Vec::with_capacity(book.chapters.len());

    for (ch_idx, chapter) in book.chapters.iter().enumerate() {
        chapter_start_pages.push(pages.len());
        let mut ch_lines: Vec<RenderedLine> = Vec::new();
        for (p_idx, para) in chapter.paragraphs.iter().enumerate() {
            let prev_is_body = p_idx > 0
                && chapter
                    .paragraphs
                    .get(p_idx - 1)
                    .is_some_and(|p| p.kind == ParaKind::Body);
            let compact_indent = compact_paragraphs && para.kind == ParaKind::Body && prev_is_body;

            if para.kind == ParaKind::Heading
                && !ch_lines.is_empty()
                && ch_lines.last().is_some_and(|l| !l.text.is_empty())
            {
                ch_lines.push(RenderedLine {
                    text: String::new(),
                    kind: ParaKind::Body,
                    chapter_idx: ch_idx,
                    para_idx: p_idx,
                    char_offset: 0,
                });
            }

            for (wrapped, char_offset) in wrap_styled_paragraph(para, wrap_width, compact_indent) {
                ch_lines.push(RenderedLine {
                    text: wrapped,
                    kind: para.kind,
                    chapter_idx: ch_idx,
                    para_idx: p_idx,
                    char_offset,
                });
            }

            let add_blank = !compact_paragraphs || para.kind == ParaKind::Heading;
            if add_blank {
                ch_lines.push(RenderedLine {
                    text: String::new(),
                    kind: ParaKind::Body,
                    chapter_idx: ch_idx,
                    para_idx: p_idx,
                    char_offset: 0,
                });
            }
        }

        let mut idx = 0;
        while let Some(first) = ch_lines.get(idx) {
            if first.text.is_empty() {
                idx += 1;
                continue;
            }
            let end = (idx + page_height).min(ch_lines.len());
            let slice = ch_lines.get(idx..end).unwrap_or_default();
            let lines = slice
                .iter()
                .map(|l| PageLine {
                    text: l.text.clone(),
                    kind: l.kind,
                })
                .collect();
            pages.push(Page {
                lines,
                start_chapter: first.chapter_idx,
                start_para: first.para_idx,
                start_char: first.char_offset,
            });
            idx = end;
        }
    }

    if pages.is_empty() {
        pages.push(Page {
            lines: vec![PageLine {
                text: "(Empty book)".to_string(),
                kind: ParaKind::Body,
            }],
            start_chapter: 0,
            start_para: 0,
            start_char: 0,
        });
    }

    let last_page = pages.len().saturating_sub(1);
    for start_pg in &mut chapter_start_pages {
        if *start_pg > last_page {
            *start_pg = last_page;
        }
    }

    PaginatedBook {
        pages,
        chapter_start_pages,
    }
}

pub fn find_page_for_position(
    pages: &[Page],
    chapter: usize,
    para: usize,
    char_offset: usize,
) -> usize {
    if pages.is_empty() {
        return 0;
    }
    let target = (chapter, para, char_offset);
    let idx = pages.partition_point(|p| (p.start_chapter, p.start_para, p.start_char) <= target);
    idx.saturating_sub(1)
}

/// Full-paragraph search (catches multi-word queries that wrap across lines).
/// Returns `(Vec<(page_idx, snippet)>, truncated)`.
pub fn paragraph_search_matches(
    book: &Book,
    pages: &[Page],
    query: &str,
    max_matches: usize,
) -> (Vec<(usize, String)>, bool) {
    let q = query.trim().to_ascii_lowercase();
    if q.len() < 2 {
        return (Vec::new(), false);
    }
    let mut matches: Vec<(usize, String)> = Vec::new();
    let mut truncated = false;

    'outer: for (ch_idx, chapter) in book.chapters.iter().enumerate() {
        for (p_idx, para) in chapter.paragraphs.iter().enumerate() {
            let flat = para.text.replace('\n', " ");
            let lower = flat.to_ascii_lowercase();
            let mut search_from = 0usize;
            while let Some(rel_byte) = lower.get(search_from..).and_then(|s| s.find(&q)) {
                let abs_byte = search_from + rel_byte;
                let char_pos = lower
                    .get(..abs_byte)
                    .map_or(0, |prefix| prefix.chars().count());
                let page_idx = find_page_for_position(pages, ch_idx, p_idx, char_pos);
                if matches.last().is_none_or(|(pg, _)| *pg != page_idx) {
                    if matches.len() >= max_matches {
                        truncated = true;
                        break 'outer;
                    }
                    let snippet = build_snippet(&flat, char_pos, 32);
                    matches.push((page_idx, snippet));
                }
                search_from = abs_byte + q.len();
            }
        }
    }

    (matches, truncated)
}

fn build_snippet(text: &str, match_char: usize, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        return text.to_string();
    }
    let start = match_char.saturating_sub(max_chars / 3);
    let end = (start + max_chars).min(chars.len());
    let slice: String = chars.get(start..end).unwrap_or_default().iter().collect();
    let trimmed = slice.trim();
    if start > 0 {
        format!("…{trimmed}")
    } else {
        trimmed.to_string()
    }
}

fn wrap_styled_paragraph(
    para: &Paragraph,
    width: usize,
    compact_indent: bool,
) -> Vec<(String, usize)> {
    match para.kind {
        ParaKind::Verse => {
            let mut out = Vec::new();
            let mut base_offset = 0usize;
            for verse_line in para.text.split('\n') {
                let wrapped = wrap_paragraph(verse_line, width, false);
                for (line, rel_off) in wrapped {
                    out.push((line, base_offset + rel_off));
                }
                base_offset += verse_line.chars().count() + 1;
            }
            out
        }
        ParaKind::Quote => {
            let inner_w = width.saturating_sub(2).max(10);
            wrap_paragraph(&para.text, inner_w, false)
                .into_iter()
                .map(|(line, off)| (format!("  {line}"), off))
                .collect()
        }
        ParaKind::ListItem => {
            let inner_w = width.saturating_sub(2).max(10);
            wrap_paragraph(&para.text, inner_w, false)
                .into_iter()
                .enumerate()
                .map(|(i, (line, off))| {
                    let prefix = if i == 0 { "• " } else { "  " };
                    (format!("{prefix}{line}"), off)
                })
                .collect()
        }
        ParaKind::Heading => wrap_paragraph(&para.text, width, false),
        ParaKind::Body => wrap_paragraph(&para.text, width, compact_indent),
    }
}

fn wrap_paragraph(para: &str, width: usize, indent: bool) -> Vec<(String, usize)> {
    let mut lines = Vec::new();
    let mut current = String::new();
    let mut current_len = 0usize;
    let mut line_start_char = 0usize;
    let mut consumed_chars = 0usize;

    for raw_word in para.split_whitespace() {
        if current.is_empty() && lines.is_empty() && indent && width > 4 {
            current.push_str("  ");
            current_len = 2;
        }
        // Pala One-style breakable punctuation splitting (hyphens, slashes, etc.).
        let pieces = split_after_breakable(raw_word);
        for (piece_idx, word) in pieces.iter().enumerate() {
            let need_space = piece_idx == 0 && !current.is_empty() && current != "  ";
            let word_len = UnicodeWidthStr::width(*word);
            let word_chars = word.chars().count();
            let gap_chars = usize::from(piece_idx == 0 && consumed_chars > 0);
            let piece_start_char = consumed_chars + gap_chars;
            let extra = usize::from(need_space);

            if current.is_empty() {
                line_start_char = piece_start_char;
                if word_len <= width {
                    current.push_str(word);
                    current_len = word_len;
                } else {
                    push_hard_wrapped(
                        word,
                        width,
                        piece_start_char,
                        &mut lines,
                        &mut current,
                        &mut current_len,
                        &mut line_start_char,
                    );
                }
            } else if current_len + extra + word_len <= width {
                if need_space {
                    current.push(' ');
                }
                current.push_str(word);
                current_len += extra + word_len;
            } else {
                if current == "  " {
                    current.clear();
                } else {
                    lines.push((std::mem::take(&mut current), line_start_char));
                }
                current_len = 0;
                line_start_char = piece_start_char;
                if word_len <= width {
                    current.push_str(word);
                    current_len = word_len;
                } else {
                    push_hard_wrapped(
                        word,
                        width,
                        piece_start_char,
                        &mut lines,
                        &mut current,
                        &mut current_len,
                        &mut line_start_char,
                    );
                }
            }
            consumed_chars = piece_start_char + word_chars;
        }
    }

    if !current.is_empty() && current != "  " {
        lines.push((current, line_start_char));
    }
    lines
}

fn is_breakable_punct(ch: char) -> bool {
    matches!(
        ch,
        '-' | '/' | '.' | ',' | ';' | ':' | '!' | '?' | ')' | ']' | '}'
    )
}

fn split_after_breakable(word: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut start = 0;
    for (idx, ch) in word.char_indices() {
        let next = idx + ch.len_utf8();
        if is_breakable_punct(ch) && next < word.len() {
            if let Some(seg) = word.get(start..next) {
                parts.push(seg);
                start = next;
            }
        }
    }
    if let Some(rest) = word.get(start..) {
        if !rest.is_empty() {
            parts.push(rest);
        }
    }
    if parts.is_empty() {
        parts.push(word);
    }
    parts
}

fn push_hard_wrapped(
    word: &str,
    width: usize,
    word_start_char: usize,
    lines: &mut Vec<(String, usize)>,
    current: &mut String,
    current_len: &mut usize,
    line_start_char: &mut usize,
) {
    let mut chunk = String::new();
    let mut len = 0;
    let mut chunk_start = word_start_char;
    let mut offset = word_start_char;
    for ch in word.chars() {
        let cw = ch.width().unwrap_or(0);
        if len > 0 && len + cw > width {
            lines.push((std::mem::take(&mut chunk), chunk_start));
            len = 0;
            chunk_start = offset;
        }
        chunk.push(ch);
        len += cw;
        offset += 1;
        if len >= width {
            lines.push((std::mem::take(&mut chunk), chunk_start));
            len = 0;
            chunk_start = offset;
        }
    }
    if !chunk.is_empty() {
        *current = chunk;
        *current_len = len;
        *line_start_char = chunk_start;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::Chapter;
    use std::path::PathBuf;

    fn wrapped_lines(para: &str, width: usize) -> Vec<String> {
        wrap_paragraph(para, width, false)
            .into_iter()
            .map(|(line, _)| line)
            .collect()
    }

    #[test]
    fn hyphen_and_slash_wrapping_and_hard_wrap() {
        let wrapped = wrapped_lines("twenty-seven-year-old supercalifragilistic end-", 14);
        assert_eq!(
            wrapped,
            vec![
                "twenty-seven-",
                "year-old",
                "supercalifragi",
                "listic end-",
            ]
        );
        assert_eq!(
            wrapped_lines("https://cardputer.cc/docs", 16),
            vec!["https://", "cardputer.cc/", "docs"]
        );
        assert_eq!(wrapped_lines("abcd", 2), vec!["ab", "cd"]);
    }

    #[test]
    fn paginate_compact_vs_relaxed_and_position_lookup() {
        let book = Book {
            title: "T".to_string(),
            path: PathBuf::from("t.txt"),
            chapters: vec![
                Chapter {
                    title: "C1".to_string(),
                    paragraphs: vec![
                        Paragraph::body("One"),
                        Paragraph::body("Two"),
                        Paragraph::body("Three"),
                        Paragraph::body("ThreeB"),
                        Paragraph::body("ThreeC"),
                    ],
                },
                Chapter {
                    title: "C2".to_string(),
                    paragraphs: vec![Paragraph::body("Four")],
                },
            ],
        };
        let relaxed = paginate_book(&book, 20, 3, false);
        let compact = paginate_book(&book, 20, 3, true);
        assert!(compact.pages.len() < relaxed.pages.len());
        assert_eq!(compact.chapter_start_pages.len(), 2);
        assert_eq!(
            compact
                .pages
                .first()
                .and_then(|p| p.lines.get(1))
                .map(|l| l.text.as_str()),
            Some("  Two")
        );
        assert!(relaxed
            .pages
            .iter()
            .all(|p| p.lines.first().is_some_and(|l| !l.text.is_empty())));
        let c2_page = find_page_for_position(&relaxed.pages, 1, 0, 0);
        assert_eq!(relaxed.pages.get(c2_page).map(|p| p.start_chapter), Some(1));
    }

    #[test]
    fn sub_paragraph_position_lookup_resumes_exact_page() {
        let long_para = (0..40)
            .map(|i| format!("word{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        let book = Book {
            title: "Long".to_string(),
            path: PathBuf::from("long.txt"),
            chapters: vec![Chapter {
                title: "C1".to_string(),
                paragraphs: vec![Paragraph::body(long_para)],
            }],
        };
        let pag = paginate_book(&book, 20, 4, false);
        assert!(pag.pages.len() >= 4);
        for (idx, page) in pag.pages.iter().enumerate() {
            let found = find_page_for_position(
                &pag.pages,
                page.start_chapter,
                page.start_para,
                page.start_char,
            );
            assert_eq!(found, idx);
        }
    }

    #[test]
    fn verse_quote_list_and_cross_line_search() {
        let book = Book {
            title: "Poems".to_string(),
            path: PathBuf::from("poems.epub"),
            chapters: vec![Chapter {
                title: "The Raven".to_string(),
                paragraphs: vec![
                    Paragraph::new(ParaKind::Verse, "Once upon a midnight\nWhile I pondered"),
                    Paragraph::new(ParaKind::Quote, "Nevermore said the raven"),
                    Paragraph::new(ParaKind::ListItem, "First stanza"),
                ],
            }],
        };
        let pag = paginate_book(&book, 14, 10, true);
        let all: Vec<&str> = pag
            .pages
            .first()
            .map_or_default(|p| p.lines.iter().map(|l| l.text.as_str()).collect());
        assert!(all.contains(&"Once upon a"));
        assert!(all.contains(&"While I"));
        assert!(all.iter().any(|l| l.starts_with("  Nevermore")));
        assert!(all.iter().any(|l| l.starts_with("• First")));

        // Phrase wrapping across lines ("midnight While") still matches!
        let (hits, truncated) = paragraph_search_matches(&book, &pag.pages, "midnight while", 30);
        assert!(!truncated);
        assert_eq!(hits.len(), 1);
    }

    #[test]
    fn chapters_always_start_on_new_page() {
        let book = Book {
            title: "Short Chapters".to_string(),
            path: PathBuf::from("short.epub"),
            chapters: vec![
                Chapter {
                    title: "C1".to_string(),
                    paragraphs: vec![Paragraph::body("One short line.")],
                },
                Chapter {
                    title: "C2".to_string(),
                    paragraphs: vec![Paragraph::body("Second chapter starts clean.")],
                },
            ],
        };
        let pag = paginate_book(&book, 40, 12, false);
        assert_eq!(pag.pages.len(), 2);
        assert_eq!(pag.chapter_start_pages, vec![0, 1]);
        assert_eq!(pag.pages.get(1).map(|p| p.start_chapter), Some(1));
    }
}

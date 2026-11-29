use std::collections::HashMap;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use zip::ZipArchive;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ParaKind {
    #[default]
    Body,
    Heading,
    Quote,
    ListItem,
    Verse,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Paragraph {
    pub kind: ParaKind,
    pub text: String,
}

impl Paragraph {
    pub fn new(kind: ParaKind, text: impl Into<String>) -> Self {
        Self {
            kind,
            text: text.into(),
        }
    }

    pub fn body(text: impl Into<String>) -> Self {
        Self::new(ParaKind::Body, text)
    }
}

#[derive(Debug, Clone)]
pub struct Chapter {
    pub title: String,
    pub paragraphs: Vec<Paragraph>,
}

#[derive(Debug, Clone)]
pub struct Book {
    pub title: String,
    pub path: PathBuf,
    pub chapters: Vec<Chapter>,
}

impl Book {
    pub fn load(path: &Path) -> Result<Self, String> {
        let canonical = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let ext = canonical
            .extension()
            .and_then(|e| e.to_str())
            .map_or_default(str::to_ascii_lowercase);

        match ext.as_str() {
            "epub" => load_epub(&canonical),
            "md" => load_markdown(&canonical),
            _ => load_text(&canonical),
        }
    }
}

fn fallback_title(path: &Path) -> String {
    path.file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Untitled")
        .replace('_', " ")
}

fn load_text(path: &Path) -> Result<Book, String> {
    let content =
        std::fs::read_to_string(path).map_err(|e| format!("Failed to read file: {e}"))?;
    let paragraphs = split_plain_paragraphs(&content)
        .into_iter()
        .map(Paragraph::body)
        .collect();
    let title = fallback_title(path);
    Ok(Book {
        title: title.clone(),
        path: path.to_path_buf(),
        chapters: vec![Chapter { title, paragraphs }],
    })
}

fn load_markdown(path: &Path) -> Result<Book, String> {
    let content =
        std::fs::read_to_string(path).map_err(|e| format!("Failed to read file: {e}"))?;
    let mut chapters: Vec<Chapter> = Vec::new();
    let mut cur_title = fallback_title(path);
    let mut cur_paras: Vec<Paragraph> = Vec::new();
    let mut cur_buf = String::new();
    let mut cur_kind = ParaKind::Body;

    let flush = |buf: &mut String, kind: &mut ParaKind, paras: &mut Vec<Paragraph>| {
        let cleaned = normalize_line(buf);
        if !cleaned.is_empty() {
            paras.push(Paragraph::new(*kind, cleaned));
        }
        buf.clear();
        *kind = ParaKind::Body;
    };

    for raw_line in content.trim_start_matches('\u{feff}').lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            flush(&mut cur_buf, &mut cur_kind, &mut cur_paras);
            continue;
        }
        if let Some(heading) = trimmed.strip_prefix("# ") {
            flush(&mut cur_buf, &mut cur_kind, &mut cur_paras);
            if !cur_paras.is_empty() {
                chapters.push(Chapter {
                    title: cur_title.clone(),
                    paragraphs: std::mem::take(&mut cur_paras),
                });
            }
            let h = normalize_line(heading);
            if !h.is_empty() {
                cur_title.clone_from(&h);
                cur_paras.push(Paragraph::new(ParaKind::Heading, h));
            }
        } else if let Some(heading) = trimmed
            .strip_prefix("## ")
            .or_else(|| trimmed.strip_prefix("### "))
            .or_else(|| trimmed.strip_prefix("#### "))
        {
            flush(&mut cur_buf, &mut cur_kind, &mut cur_paras);
            let h = normalize_line(heading);
            if !h.is_empty() {
                cur_paras.push(Paragraph::new(ParaKind::Heading, h));
            }
        } else if let Some(quote) = trimmed.strip_prefix("> ") {
            if cur_kind != ParaKind::Quote {
                flush(&mut cur_buf, &mut cur_kind, &mut cur_paras);
                cur_kind = ParaKind::Quote;
            }
            if !cur_buf.is_empty() {
                cur_buf.push(' ');
            }
            cur_buf.push_str(quote.trim());
        } else if let Some(item) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        {
            flush(&mut cur_buf, &mut cur_kind, &mut cur_paras);
            let cleaned = normalize_line(item);
            if !cleaned.is_empty() {
                cur_paras.push(Paragraph::new(ParaKind::ListItem, cleaned));
            }
        } else {
            if cur_kind != ParaKind::Body {
                flush(&mut cur_buf, &mut cur_kind, &mut cur_paras);
            }
            if !cur_buf.is_empty() {
                cur_buf.push(' ');
            }
            cur_buf.push_str(trimmed);
        }
    }

    flush(&mut cur_buf, &mut cur_kind, &mut cur_paras);
    if !cur_paras.is_empty() || chapters.is_empty() {
        chapters.push(Chapter {
            title: cur_title,
            paragraphs: cur_paras,
        });
    }

    Ok(Book {
        title: fallback_title(path),
        path: path.to_path_buf(),
        chapters,
    })
}

fn split_plain_paragraphs(text: &str) -> Vec<String> {
    let mut paragraphs = Vec::new();
    let mut current = String::new();

    for raw_line in text.trim_start_matches('\u{feff}').lines() {
        let trimmed = raw_line.trim();
        if trimmed.is_empty() {
            if !current.is_empty() {
                let cleaned = normalize_line(&current);
                if !cleaned.is_empty() {
                    paragraphs.push(cleaned);
                }
                current.clear();
            }
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(trimmed);
        }
    }
    if !current.is_empty() {
        let cleaned = normalize_line(&current);
        if !cleaned.is_empty() {
            paragraphs.push(cleaned);
        }
    }
    paragraphs
}

#[derive(Default)]
struct TocIndex {
    /// File-level title (first TOC entry pointing at this file without a fragment or as fallback).
    file_titles: HashMap<String, String>,
    /// Fragment-level titles: `file_href -> Vec<(fragment_id, label)>`.
    file_anchors: HashMap<String, Vec<(String, String)>>,
}

impl TocIndex {
    fn insert(&mut self, href: String, fragment: Option<String>, label: String) {
        if let Some(frag) = fragment.filter(|f| !f.is_empty()) {
            let entries = self.file_anchors.entry(href.clone()).or_default();
            if !entries.iter().any(|(id, _)| id == &frag) {
                entries.push((frag, label.clone()));
            }
            self.file_titles.entry(href).or_insert(label);
        } else {
            // File-level TOC entry (no fragment) takes precedence over a fragment fallback.
            self.file_titles.insert(href, label);
        }
    }

    fn is_empty(&self) -> bool {
        self.file_titles.is_empty() && self.file_anchors.is_empty()
    }
}

fn load_epub(path: &Path) -> Result<Book, String> {
    let file = File::open(path).map_err(|e| format!("Failed to open EPUB: {e}"))?;
    let mut archive = ZipArchive::new(file).map_err(|e| format!("Invalid EPUB zip: {e}"))?;

    let container_xml = read_zip_string(&mut archive, "META-INF/container.xml")?;
    let opf_path = parse_container_opf(&container_xml)?;
    let opf_dir = opf_path
        .rsplit_once('/')
        .map_or_default(|(dir, _)| format!("{dir}/"));

    let opf_xml = preprocess_html_entities_for_xml(&read_zip_string(&mut archive, &opf_path)?);
    let opf_doc =
        roxmltree::Document::parse(&opf_xml).map_err(|e| format!("Invalid OPF XML: {e}"))?;

    let book_title = opf_doc
        .descendants()
        .find(|n| n.tag_name().name() == "title")
        .map(|n| normalize_line(&collect_inline_text(n)))
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| fallback_title(path));

    let mut manifest: HashMap<String, String> = HashMap::new();
    let mut ncx_href: Option<String> = None;
    let mut nav_href: Option<String> = None;

    for item in opf_doc
        .descendants()
        .filter(|n| n.tag_name().name() == "item")
    {
        if let (Some(id), Some(href)) = (item.attribute("id"), item.attribute("href")) {
            let full_href = resolve_rel(&opf_dir, href);
            let media_type = item.attribute("media-type").unwrap_or("");
            if media_type == "application/x-dtbncx+xml" {
                ncx_href = Some(full_href.clone());
            }
            if item
                .attribute("properties")
                .is_some_and(|p| p.split_whitespace().any(|w| w == "nav"))
            {
                nav_href = Some(full_href.clone());
            }
            let is_readable_doc = media_type.is_empty()
                || media_type.contains("html")
                || media_type == "text/plain"
                || (media_type.contains("xml") && !media_type.starts_with("image/"));
            if is_readable_doc {
                manifest.insert(id.to_string(), full_href);
            }
        }
    }

    let mut toc = TocIndex::default();
    if let Some(href) = nav_href.as_deref() {
        let dir = href.rsplit_once('/').map_or("", |(d, _)| d);
        let base = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        if let Ok(xml) = read_zip_string(&mut archive, href) {
            parse_nav_titles(&xml, &base, &mut toc);
        }
    }
    if let Some(href) = ncx_href.as_deref() {
        let dir = href.rsplit_once('/').map_or("", |(d, _)| d);
        let base = if dir.is_empty() {
            String::new()
        } else {
            format!("{dir}/")
        };
        if let Ok(xml) = read_zip_string(&mut archive, href) {
            parse_ncx_titles(&xml, &base, &mut toc);
        }
    }

    let spine_ids: Vec<String> = opf_doc
        .descendants()
        .filter(|n| n.tag_name().name() == "itemref")
        .filter_map(|n| n.attribute("idref").map(str::to_string))
        .collect();

    let mut chapters: Vec<Chapter> = Vec::new();
    for (idx, idref) in spine_ids.iter().enumerate() {
        let Some(href) = manifest.get(idref) else {
            continue;
        };
        let Ok(xhtml) = read_zip_string(&mut archive, href) else {
            continue;
        };
        let anchors = toc.file_anchors.get(href).map_or(&[][..], Vec::as_slice);
        let extracted = extract_xhtml_sections(&xhtml, anchors);
        if extracted.is_empty() {
            continue;
        }

        let multi_section = extracted.len() > 1;
        for (sec_idx, (sec_anchor_title, detected_title, paragraphs)) in
            extracted.into_iter().enumerate()
        {
            if paragraphs.is_empty() {
                continue;
            }
            let toc_title = sec_anchor_title.or_else(|| {
                if sec_idx == 0 {
                    toc.file_titles.get(href).cloned()
                } else {
                    None
                }
            });
            let starts_new_chapter = if chapters.is_empty()
                || multi_section
                || toc_title.is_some()
                || detected_title.is_some()
            {
                true
            } else if toc.is_empty() && spine_ids.len() > 30 {
                // Scanned/OCR EPUB with no TOC: split every ~25 spine pages so TOC stays navigable.
                idx % 25 == 0
            } else {
                false
            };

            if starts_new_chapter {
                let fallback_heading = paragraphs.iter().take(3).find_map(|p| {
                    let len = p.text.chars().count();
                    let alpha = p.text.chars().filter(char::is_ascii_alphabetic).count();
                    if (4..=45).contains(&len)
                        && alpha * 2 >= len
                        && !p.text.ends_with([',', ';', '.'])
                        && !p.text.contains('\n')
                    {
                        Some(p.text.clone())
                    } else {
                        None
                    }
                });
                let title = toc_title
                    .or(detected_title)
                    .or(fallback_heading)
                    .unwrap_or_else(|| format!("Part {}", chapters.len() + 1));
                chapters.push(Chapter { title, paragraphs });
            } else if let Some(cur) = chapters.last_mut() {
                merge_continuation_paragraphs(&mut cur.paragraphs, paragraphs);
            }
        }
    }

    if chapters.is_empty() {
        return Err("No readable chapters found in EPUB".to_string());
    }

    Ok(Book {
        title: book_title,
        path: path.to_path_buf(),
        chapters,
    })
}

fn merge_continuation_paragraphs(existing: &mut Vec<Paragraph>, incoming: Vec<Paragraph>) {
    let mut iter = incoming.into_iter();
    if let (Some(prev), Some(first)) = (existing.last_mut(), iter.next()) {
        if prev.kind == ParaKind::Body && first.kind == ParaKind::Body {
            let ends_sentence = prev
                .text
                .ends_with(['.', '!', '?', ':', '"', '\u{201d}', '\'', '\u{2019}', ')']);
            let starts_lower = first.text.chars().next().is_some_and(char::is_lowercase);
            let ends_word_hyphen = prev
                .text
                .strip_suffix('-')
                .and_then(|s| s.chars().last())
                .is_some_and(char::is_alphabetic);
            if ends_word_hyphen && starts_lower {
                prev.text.pop();
                prev.text.push_str(&first.text);
            } else if !ends_sentence && starts_lower {
                prev.text.push(' ');
                prev.text.push_str(&first.text);
            } else {
                existing.push(first);
            }
        } else {
            existing.push(first);
        }
    }
    existing.extend(iter);
}

fn read_zip_string(archive: &mut ZipArchive<File>, name: &str) -> Result<String, String> {
    let resolved_name = if archive.by_name(name).is_ok() {
        name.to_string()
    } else {
        let target_norm = name.trim_start_matches("./").replace('\\', "/");
        let mut found = None;
        for i in 0..archive.len() {
            if let Ok(entry) = archive.by_index(i) {
                let ename = entry.name().trim_start_matches("./").replace('\\', "/");
                if ename.eq_ignore_ascii_case(&target_norm) {
                    found = Some(entry.name().to_string());
                    break;
                }
            }
        }
        found.ok_or_else(|| format!("Missing '{name}' in EPUB"))?
    };

    let mut entry = archive
        .by_name(&resolved_name)
        .map_err(|e| format!("Missing '{name}' in EPUB: {e}"))?;
    let mut bytes = Vec::new();
    entry
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Failed reading '{name}': {e}"))?;
    let text = String::from_utf8_lossy(&bytes);
    Ok(text.trim_start_matches('\u{feff}').to_string())
}

fn parse_container_opf(xml: &str) -> Result<String, String> {
    let clean = xml.trim_start_matches('\u{feff}');
    let doc = roxmltree::Document::parse(clean).map_err(|e| format!("Invalid container.xml: {e}"))?;
    doc.descendants()
        .find(|n| n.tag_name().name() == "rootfile")
        .and_then(|n| n.attribute("full-path"))
        .map(str::to_string)
        .ok_or_else(|| "Missing rootfile full-path in container.xml".to_string())
}

fn split_href_fragment(src: &str) -> (&str, Option<String>) {
    match src.split_once('#') {
        Some((path, frag)) => (path, Some(percent_decode(frag))),
        None => (src, None),
    }
}

fn parse_ncx_titles(xml: &str, opf_dir: &str, toc: &mut TocIndex) {
    let preprocessed = preprocess_html_entities_for_xml(xml.trim_start_matches('\u{feff}'));
    let Ok(doc) = roxmltree::Document::parse(&preprocessed) else {
        return;
    };
    for nav in doc
        .descendants()
        .filter(|n| n.tag_name().name() == "navPoint")
    {
        let label = nav
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "navLabel")
            .and_then(|nl| {
                nl.descendants()
                    .find(|n| n.is_element() && n.tag_name().name() == "text")
            })
            .map_or_default(|n| normalize_line(&collect_inline_text(n)));
        let src = nav
            .children()
            .find(|n| n.is_element() && n.tag_name().name() == "content")
            .and_then(|n| n.attribute("src"))
            .unwrap_or("");
        if !label.is_empty() && !src.is_empty() {
            let (clean_src, frag) = split_href_fragment(src);
            if !clean_src.is_empty() {
                toc.insert(resolve_rel(opf_dir, clean_src), frag, label);
            }
        }
    }
}

fn resolve_rel(base_dir: &str, href: &str) -> String {
    let decoded = percent_decode(href);
    let combined = format!("{base_dir}{decoded}");
    let mut parts: Vec<&str> = Vec::new();
    for seg in combined.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            s => parts.push(s),
        }
    }
    parts.join("/")
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'%' {
            if let Some(hex_bytes) = bytes.get(i + 1..i + 3) {
                if let Ok(hex) = std::str::from_utf8(hex_bytes) {
                    if let Ok(val) = u8::from_str_radix(hex, 16) {
                        out.push(val);
                        i += 3;
                        continue;
                    }
                }
            }
        }
        out.push(b);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn parse_nav_titles(xml: &str, nav_dir: &str, toc: &mut TocIndex) {
    let preprocessed = preprocess_html_entities_for_xml(xml.trim_start_matches('\u{feff}'));
    let Ok(doc) = roxmltree::Document::parse(&preprocessed) else {
        return;
    };
    let toc_nav = doc.descendants().find(|n| {
        n.is_element()
            && n.tag_name().name().eq_ignore_ascii_case("nav")
            && n.attributes()
                .any(|a| a.name().ends_with("type") && a.value().eq_ignore_ascii_case("toc"))
    });
    let root = toc_nav.unwrap_or_else(|| doc.root());
    for a in root
        .descendants()
        .filter(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("a"))
    {
        if let Some(href) = a.attribute("href") {
            let label = normalize_line(&collect_inline_text(a));
            if !label.is_empty() {
                let (clean_src, frag) = split_href_fragment(href);
                if !clean_src.is_empty() {
                    toc.insert(resolve_rel(nav_dir, clean_src), frag, label);
                }
            }
        }
    }
}

fn is_page_artifact(s: &str) -> bool {
    let t = s.trim();
    if t.is_empty() {
        return true;
    }
    let lower = t.to_ascii_lowercase();
    if lower == "digitized by microsoft®"
        || lower == "digitized by google"
        || lower.starts_with("the text on this page is estimated to be only")
    {
        return true;
    }
    if t.len() > 18 {
        return false;
    }
    if t.chars().all(|c| c.is_ascii_digit()) {
        return true;
    }
    if let Some(rest) = lower
        .strip_prefix("page ")
        .or_else(|| lower.strip_prefix("p. "))
        .or_else(|| lower.strip_prefix("pg. "))
    {
        return rest
            .trim()
            .trim_matches(|c: char| matches!(c, '[' | ']' | '(' | ')' | '.'))
            .chars()
            .all(|c| c.is_ascii_digit() || c == 'i' || c == 'v' || c == 'x' || c == 'l');
    }
    false
}

fn is_block_tag(tag: &str) -> bool {
    matches!(
        tag,
        "h1" | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "p"
            | "li"
            | "blockquote"
            | "pre"
            | "dt"
            | "dd"
            | "figcaption"
            | "tr"
    )
}

fn is_heading_tag(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4" | "h5" | "h6")
}

fn is_chapter_heading_tag(tag: &str) -> bool {
    matches!(tag, "h1" | "h2" | "h3" | "h4")
}

fn is_container_tag(tag: &str) -> bool {
    matches!(
        tag,
        "div" | "section" | "article" | "aside" | "figure" | "header" | "footer" | "main"
    )
}

fn has_descendant_block(node: roxmltree::Node) -> bool {
    node.descendants().skip(1).any(|child| {
        child.is_element() && is_block_tag(&child.tag_name().name().to_ascii_lowercase())
    })
}

fn has_descendant_container(node: roxmltree::Node) -> bool {
    node.descendants().skip(1).any(|child| {
        child.is_element() && is_container_tag(&child.tag_name().name().to_ascii_lowercase())
    })
}

struct ExtractState<'a> {
    anchor_map: HashMap<&'a str, &'a str>,
    sections: Vec<(Option<String>, Option<String>, Vec<Paragraph>)>,
}

impl<'a> ExtractState<'a> {
    fn new(anchors: &'a [(String, String)]) -> Self {
        let mut anchor_map = HashMap::new();
        for (id, label) in anchors {
            anchor_map.entry(id.as_str()).or_insert(label.as_str());
        }
        Self {
            anchor_map,
            sections: vec![(None, None, Vec::new())],
        }
    }

    fn maybe_start_anchor(&mut self, node: roxmltree::Node) {
        if let Some(id) = node.attribute("id") {
            if let Some(&label) = self.anchor_map.get(id) {
                if let Some(last) = self.sections.last_mut() {
                    if last.2.is_empty() && last.0.is_none() {
                        last.0 = Some(label.to_string());
                        return;
                    }
                }
                self.sections
                    .push((Some(label.to_string()), None, Vec::new()));
            }
        }
    }

    fn maybe_start_descendant_anchor(&mut self, node: roxmltree::Node) {
        for desc in node.descendants().skip(1) {
            if desc.is_element() {
                if let Some(id) = desc.attribute("id") {
                    if self.anchor_map.contains_key(id) {
                        self.maybe_start_anchor(desc);
                        return;
                    }
                }
            }
        }
    }

    fn push_para(&mut self, para: Paragraph, is_chapter_heading: bool) {
        if let Some(sec) = self.sections.last_mut() {
            if is_chapter_heading && sec.1.is_none() {
                sec.1 = Some(para.text.replace('\n', " "));
            }
            sec.2.push(para);
        }
    }

    fn walk(&mut self, node: roxmltree::Node, in_quote: bool, in_list_item: bool) {
        if !node.is_element() {
            return;
        }
        if is_pagebreak_node(node) {
            return;
        }
        let tag = node.tag_name().name().to_ascii_lowercase();
        if matches!(tag.as_str(), "head" | "style" | "script" | "title" | "svg") {
            return;
        }

        self.maybe_start_anchor(node);

        let now_quote = in_quote || tag == "blockquote";
        let now_list = in_list_item || tag == "li";

        if tag == "tr" {
            if has_descendant_block(node) {
                for child in node.children() {
                    self.walk(child, now_quote, now_list);
                }
                return;
            }
            self.maybe_start_descendant_anchor(node);
            let cells: Vec<String> = node
                .children()
                .filter(|c| {
                    c.is_element()
                        && matches!(
                            c.tag_name().name().to_ascii_lowercase().as_str(),
                            "td" | "th"
                        )
                })
                .map(|c| normalize_line(&collect_inline_text(c)))
                .filter(|s| !s.is_empty())
                .collect();
            let joined = cells.join(" · ");
            if !joined.is_empty() && !is_page_artifact(&joined) {
                self.push_para(Paragraph::new(ParaKind::Body, joined), false);
            }
            return;
        }

        if is_block_tag(&tag) {
            if has_descendant_block(node) {
                for child in node.children() {
                    self.walk(child, now_quote, now_list);
                }
                return;
            }
            self.maybe_start_descendant_anchor(node);
            let raw = collect_inline_text(node);
            let normalized = normalize_block_text(&raw);
            if !normalized.is_empty() && !is_page_artifact(&normalized) {
                let kind = if is_heading_tag(&tag) || tag == "dt" {
                    ParaKind::Heading
                } else if normalized.contains('\n') {
                    ParaKind::Verse
                } else if now_list {
                    ParaKind::ListItem
                } else if now_quote || tag == "dd" || tag == "figcaption" {
                    ParaKind::Quote
                } else {
                    ParaKind::Body
                };
                self.push_para(
                    Paragraph::new(kind, normalized),
                    is_chapter_heading_tag(&tag),
                );
            }
            return;
        }

        // Handle leaf containers (div/section/article/etc. with no block or container children).
        if is_container_tag(&tag)
            && !has_descendant_block(node)
            && !has_descendant_container(node)
        {
            self.maybe_start_descendant_anchor(node);
            let raw = collect_inline_text(node);
            let normalized = normalize_block_text(&raw);
            if !normalized.is_empty() && !is_page_artifact(&normalized) {
                let kind = if normalized.contains('\n') {
                    ParaKind::Verse
                } else if now_quote {
                    ParaKind::Quote
                } else {
                    ParaKind::Body
                };
                self.push_para(Paragraph::new(kind, normalized), false);
                return;
            }
        }

        for child in node.children() {
            self.walk(child, now_quote, now_list);
        }
    }
}

/// Replace common named HTML entities (like `&nbsp;`, `&mdash;`) that standard XML parsers
/// (`roxmltree`) reject, while preserving the 5 XML built-in entities (`amp/lt/gt/quot/apos`).
fn preprocess_html_entities_for_xml(xml: &str) -> String {
    if !xml.contains('&') {
        return xml.to_string();
    }
    let mut out = String::with_capacity(xml.len());
    let mut rest = xml;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or(""));
        let after = rest.get(amp + 1..).unwrap_or("");
        if let Some(semi) = after.find(';') {
            let entity = after.get(..semi).unwrap_or("");
            if semi <= 12 && !matches!(entity, "amp" | "lt" | "gt" | "quot" | "apos") && !entity.starts_with('#') {
                if let Some(decoded) = decode_html_named_entity(entity) {
                    out.push_str(decoded);
                    rest = after.get(semi + 1..).unwrap_or("");
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_html_named_entity(entity: &str) -> Option<&'static str> {
    let s = match entity {
        "nbsp" | "ensp" | "emsp" | "thinsp" => " ",
        "mdash" => "\u{2014}",
        "ndash" => "\u{2013}",
        "hellip" => "\u{2026}",
        "lsquo" => "\u{2018}",
        "rsquo" => "\u{2019}",
        "ldquo" => "\u{201c}",
        "rdquo" => "\u{201d}",
        "laquo" => "\u{00ab}",
        "raquo" => "\u{00bb}",
        "bull" => "•",
        "middot" => "·",
        "copy" => "©",
        "reg" => "®",
        "trade" => "™",
        "sect" => "§",
        "para" => "¶",
        "deg" => "°",
        "times" => "×",
        "divide" => "÷",
        "plusmn" => "±",
        "frac12" => "½",
        "frac14" => "¼",
        "frac34" => "¾",
        "shy" => "",
        "agrave" => "à",
        "aacute" => "á",
        "acirc" => "â",
        "auml" => "ä",
        "aelig" => "æ",
        "ccedil" => "ç",
        "egrave" => "è",
        "eacute" => "é",
        "ecirc" => "ê",
        "euml" => "ë",
        "igrave" => "ì",
        "iacute" => "í",
        "icirc" => "î",
        "iuml" => "ï",
        "ntilde" => "ñ",
        "ograve" => "ò",
        "oacute" => "ó",
        "ocirc" => "ô",
        "ouml" => "ö",
        "oelig" => "œ",
        "ugrave" => "ù",
        "uacute" => "ú",
        "ucirc" => "û",
        "uuml" => "ü",
        "szlig" => "ß",
        "Agrave" => "À",
        "Aacute" => "Á",
        "Acirc" => "Â",
        "Auml" => "Ä",
        "AElig" => "Æ",
        "Ccedil" => "Ç",
        "Egrave" => "È",
        "Eacute" => "É",
        "Ecirc" => "Ê",
        "Euml" => "Ë",
        "Ouml" => "Ö",
        "Uuml" => "Ü",
        _ => return None,
    };
    Some(s)
}

fn extract_xhtml_sections(
    xhtml: &str,
    anchors: &[(String, String)],
) -> Vec<(Option<String>, Option<String>, Vec<Paragraph>)> {
    let preprocessed = preprocess_html_entities_for_xml(xhtml);
    if let Ok(doc) = roxmltree::Document::parse(&preprocessed) {
        let body = doc
            .descendants()
            .find(|n| n.is_element() && n.tag_name().name().eq_ignore_ascii_case("body"))
            .unwrap_or_else(|| doc.root());

        let mut state = ExtractState::new(anchors);
        for child in body.children() {
            state.walk(child, false, false);
        }

        let non_empty: Vec<_> = state
            .sections
            .into_iter()
            .filter(|(_, _, paras)| !paras.is_empty())
            .collect();
        if !non_empty.is_empty() {
            return non_empty;
        }
    }

    // Fallback tag-stripper for non-well-formed HTML.
    let stripped = strip_html_tags(xhtml);
    let paragraphs: Vec<Paragraph> = split_plain_paragraphs(&stripped)
        .into_iter()
        .filter(|p| !is_page_artifact(p))
        .map(Paragraph::body)
        .collect();
    if paragraphs.is_empty() {
        Vec::new()
    } else {
        vec![(None, None, paragraphs)]
    }
}

fn is_pagebreak_node(node: roxmltree::Node) -> bool {
    if !node.is_element() {
        return false;
    }
    let has_pb_class = node.attribute("class").is_some_and(|c| {
        let low = c.to_ascii_lowercase();
        low.contains("pagenum") || low.contains("pagebreak")
    });
    let has_pb_type = node
        .attributes()
        .any(|a| a.name().ends_with("type") && a.value().eq_ignore_ascii_case("pagebreak"));
    has_pb_class || has_pb_type
}

fn collect_inline_text(node: roxmltree::Node) -> String {
    let mut out = String::new();
    for child in node.descendants() {
        if child.ancestors().any(|a| {
            is_pagebreak_node(a)
                || (a.is_element()
                    && matches!(
                        a.tag_name().name().to_ascii_lowercase().as_str(),
                        "style" | "script" | "rt"
                    ))
        }) {
            continue;
        }
        if child.is_text() {
            if let Some(t) = child.text() {
                out.push_str(t);
            }
        } else if child.is_element() && child.tag_name().name().eq_ignore_ascii_case("br") {
            out.push('\n');
        }
    }
    out
}

fn normalize_block_text(s: &str) -> String {
    let lines: Vec<String> = s
        .split('\n')
        .map(normalize_line)
        .filter(|l| !l.is_empty())
        .collect();
    lines.join("\n")
}

fn normalize_line(s: &str) -> String {
    let mut normalized_punct = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\u{feff}' | '\u{00ad}' | '\u{200b}' | '\u{200c}' | '\u{200d}' => {}
            '\u{2018}' | '\u{2019}' | '\u{201a}' | '`' => normalized_punct.push('\''),
            '\u{201c}' | '\u{201d}' | '\u{201e}' | '\u{00ab}' | '\u{00bb}' | '\u{2039}'
            | '\u{203a}' => normalized_punct.push('"'),
            '\u{2013}' | '\u{2014}' | '\u{2015}' => normalized_punct.push('-'),
            '\u{2026}' => normalized_punct.push_str("..."),
            '\u{00a0}' | '\r' => normalized_punct.push(' '),
            other => normalized_punct.push(other),
        }
    }
    normalized_punct
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn strip_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    let mut skip_block = false;
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut i = 0;

    while let Some(&b) = bytes.get(i) {
        if !in_tag && b == b'<' {
            let rest = lower.get(i..).unwrap_or("");
            if rest.starts_with("<style") || rest.starts_with("<script") {
                skip_block = true;
            } else if rest.starts_with("</style") || rest.starts_with("</script") {
                skip_block = false;
            } else if rest.starts_with("<p")
                || rest.starts_with("<div")
                || rest.starts_with("<br")
                || rest.starts_with("<h")
            {
                out.push('\n');
            }
            in_tag = true;
            i += 1;
            continue;
        }
        if in_tag {
            if b == b'>' {
                in_tag = false;
            }
            i += 1;
            continue;
        }
        if !skip_block {
            if let Some(ch) = input.get(i..).and_then(|s| s.chars().next()) {
                out.push(ch);
                i += ch.len_utf8();
                continue;
            }
        }
        i += 1;
    }

    decode_entities(&out)
}

fn decode_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or(""));
        let after = rest.get(amp + 1..).unwrap_or("");
        if let Some(semi) = after.find(';') {
            let entity = after.get(..semi).unwrap_or("");
            if semi <= 12 {
                if let Some(decoded) = decode_single_entity(entity) {
                    out.push_str(&decoded);
                    rest = after.get(semi + 1..).unwrap_or("");
                    continue;
                }
            }
        }
        out.push('&');
        rest = after;
    }
    out.push_str(rest);
    out
}

fn decode_single_entity(entity: &str) -> Option<String> {
    if let Some(hex) = entity
        .strip_prefix("#x")
        .or_else(|| entity.strip_prefix("#X"))
    {
        return u32::from_str_radix(hex, 16)
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string());
    }
    if let Some(dec) = entity.strip_prefix('#') {
        return dec
            .parse::<u32>()
            .ok()
            .and_then(char::from_u32)
            .map(|c| c.to_string());
    }
    let mapped = match entity {
        "nbsp" => " ",
        "amp" => "&",
        "lt" => "<",
        "gt" => ">",
        "quot" | "ldquo" | "rdquo" => "\"",
        "apos" | "lsquo" | "rsquo" => "'",
        "mdash" | "ndash" => "-",
        "hellip" => "...",
        _ => return None,
    };
    Some(mapped.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    #[test]
    fn punctuation_and_artifact_filtering() {
        assert_eq!(
            normalize_line("\u{feff}\u{00ad}\u{200b}“Hello”―world…\u{00a0}‘test’‚„‹›"),
            "\"Hello\"-world... 'test''\"\"\""
        );
        assert!(is_page_artifact(""));
        assert!(is_page_artifact("42"));
        assert!(is_page_artifact("Page 12"));
        assert!(is_page_artifact("pg. [xiv]"));
        assert!(is_page_artifact("p. [iv]"));
        assert!(is_page_artifact("Digitized by Microsoft®"));
        assert!(!is_page_artifact("1234567890123456789")); // > 18 chars
        assert!(!is_page_artifact("This is a normal sentence."));
        assert_eq!(fallback_title(Path::new("/tmp/My_Book.txt")), "My Book");
        assert_eq!(
            split_plain_paragraphs("Line one\nline two\n\nPara two"),
            vec!["Line one line two", "Para two"]
        );
    }

    #[test]
    fn continuation_paragraph_reflow_and_hyphen_join() {
        let mut existing = vec![Paragraph::body("The quick brown fox jump-")];
        merge_continuation_paragraphs(
            &mut existing,
            vec![Paragraph::body("ed over"), Paragraph::body("Next para.")],
        );
        assert_eq!(
            existing.iter().map(|p| p.text.as_str()).collect::<Vec<_>>(),
            vec!["The quick brown fox jumped over", "Next para."]
        );

        let mut mid_sentence = vec![Paragraph::body("It was the best of")];
        merge_continuation_paragraphs(&mut mid_sentence, vec![Paragraph::body("times.")]);
        assert_eq!(
            mid_sentence.first().map(|p| p.text.as_str()),
            Some("It was the best of times.")
        );

        // Single-char '-' or spaced em-dash should not strip as hyphenated word
        let mut dash = vec![Paragraph::body("-")];
        merge_continuation_paragraphs(&mut dash, vec![Paragraph::body("next")]);
        assert_eq!(dash.first().map(|p| p.text.as_str()), Some("- next"));

        let mut emdash = vec![Paragraph::body("Wait -")];
        merge_continuation_paragraphs(&mut emdash, vec![Paragraph::body("he said.")]);
        assert_eq!(
            emdash.first().map(|p| p.text.as_str()),
            Some("Wait - he said.")
        );
    }

    #[test]
    fn nested_blockquote_list_poetry_and_fragments() {
        let xhtml = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
            <section id="s1">
                <h1>Opening</h1>
                <blockquote><p>Quoted once only.</p></blockquote>
                <ul><li><p>Item once only.</p></li></ul>
                <p>Line one<br/>Line two</p>
            </section>
            <section id="s2">
                <h2>Second Part</h2>
                <p>After fragment.</p>
            </section>
        </body></html>"#;
        let anchors = vec![
            ("s1".to_string(), "Part One".to_string()),
            ("s2".to_string(), "Part Two".to_string()),
        ];
        let sections = extract_xhtml_sections(xhtml, &anchors);
        assert_eq!(sections.len(), 2);
        let first_paras = &sections.first().map_or_default(|s| s.2.clone());
        // No duplicates for blockquote<p> or li<p>!
        assert_eq!(first_paras.len(), 4);
        assert_eq!(first_paras.first().map(|p| p.kind), Some(ParaKind::Heading));
        assert_eq!(
            first_paras.get(1),
            Some(&Paragraph::new(ParaKind::Quote, "Quoted once only."))
        );
        assert_eq!(
            first_paras.get(2),
            Some(&Paragraph::new(ParaKind::ListItem, "Item once only."))
        );
        assert_eq!(
            first_paras.get(3),
            Some(&Paragraph::new(ParaKind::Verse, "Line one\nLine two"))
        );
        assert_eq!(
            sections.get(1).and_then(|s| s.0.as_deref()),
            Some("Part Two")
        );
    }

    #[test]
    fn html_entities_tables_dl_figcaption_and_inline_anchor() {
        let xhtml = r#"<html xmlns="http://www.w3.org/1999/xhtml"><body>
            <p>Caf&eacute;&nbsp;&mdash; &ldquo;bonjour&rdquo;!</p>
            <table><tr><th>Role</th><td>Hamlet</td></tr></table>
            <dl><dt>Term</dt><dd>Meaning</dd></dl>
            <figure><figcaption>Plate I</figcaption></figure>
            <p><a id="p2"/>Second section start.</p>
        </body></html>"#;
        let anchors = vec![("p2".to_string(), "Inline Anchor".to_string())];
        let sections = extract_xhtml_sections(xhtml, &anchors);
        assert_eq!(sections.len(), 2);
        let s0 = sections.first().map_or_default(|s| s.2.clone());
        assert_eq!(
            s0.first().map(|p| p.text.as_str()),
            Some("Café - \"bonjour\"!")
        );
        assert_eq!(s0.get(1).map(|p| p.text.as_str()), Some("Role · Hamlet"));
        assert_eq!(
            s0.get(2),
            Some(&Paragraph::new(ParaKind::Heading, "Term"))
        );
        assert_eq!(
            s0.get(3),
            Some(&Paragraph::new(ParaKind::Quote, "Meaning"))
        );
        assert_eq!(
            s0.get(4),
            Some(&Paragraph::new(ParaKind::Quote, "Plate I"))
        );
        assert_eq!(
            sections.get(1).and_then(|s| s.0.as_deref()),
            Some("Inline Anchor")
        );
    }

    #[test]
    fn nav_xhtml_and_html_fallback_and_entities() {
        let nav_xml = r#"<html xmlns="http://www.w3.org/1999/xhtml" xmlns:epub="http://www.idpf.org/2007/ops"><body><nav epub:type="toc"><ol><li><a href="ch1.xhtml#p1">Part One</a></li></ol></nav></body></html>"#;
        let mut toc = TocIndex::default();
        parse_nav_titles(nav_xml, "OEBPS/", &mut toc);
        assert_eq!(
            toc.file_titles.get("OEBPS/ch1.xhtml").map(String::as_str),
            Some("Part One")
        );
        assert_eq!(
            toc.file_anchors
                .get("OEBPS/ch1.xhtml")
                .and_then(|v| v.first()),
            Some(&("p1".to_string(), "Part One".to_string()))
        );

        let html = "<p>A &#8212; &#x2014; &mdash;</p><div>B</div><br/><h1>C</h1>";
        let stripped = strip_html_tags(html);
        assert!(stripped.contains("A \u{2014} \u{2014} -"));
        assert!(stripped.contains("B\n\nC"));
    }

    #[test]
    fn markdown_chapter_splitting_and_epub_loading() {
        let md_path = std::env::temp_dir().join("zread_test_md.md");
        let _ = std::fs::write(
            &md_path,
            "# First\n\n> Quoted line.\n\n- Bullet item\n\nHello world.\n\n# Second\n\nBye world.\n",
        );
        let md_book = Book::load(&md_path);
        let _ = std::fs::remove_file(&md_path);
        assert!(md_book.is_ok());
        if let Ok(b) = md_book {
            assert_eq!(b.chapters.len(), 2);
            assert_eq!(b.chapters.first().map(|c| c.title.as_str()), Some("First"));
            assert_eq!(b.chapters.get(1).map(|c| c.title.as_str()), Some("Second"));
            assert_eq!(
                b.chapters.first().and_then(|c| c.paragraphs.get(1)).map(|p| p.kind),
                Some(ParaKind::Quote)
            );
            assert_eq!(
                b.chapters.first().and_then(|c| c.paragraphs.get(2)).map(|p| p.kind),
                Some(ParaKind::ListItem)
            );
        }

        // Build a minimal real EPUB in temp_dir and load it
        let epub_path = std::env::temp_dir().join("zread_test_real.epub");
        if let Ok(file) = File::create(&epub_path) {
            let mut z = zip::ZipWriter::new(file);
            let opts = SimpleFileOptions::default();
            let _ = z.start_file("META-INF/container.xml", opts);
            let _ = z.write_all(
                br#"<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#,
            );
            let _ = z.start_file("OEBPS/content.opf", opts);
            let _ = z.write_all(
                br#"<package xmlns="http://www.idpf.org/opf" version="2.0"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Sample</dc:title></metadata><manifest><item id="ncx" href="toc.ncx" media-type="application/x-dtbncx+xml"/><item id="c1" href="ch1.xhtml" media-type="application/xhtml+xml"/></manifest><spine toc="ncx"><itemref idref="c1"/></spine></package>"#,
            );
            let _ = z.start_file("OEBPS/toc.ncx", opts);
            let _ = z.write_all(
                br#"<ncx xmlns="http://www.daisy.org/z3986/2005/ncx/"><navMap><navPoint id="n1"><navLabel><text>Intro</text></navLabel><content src="ch1.xhtml"/></navPoint></navMap></ncx>"#,
            );
            let _ = z.start_file("OEBPS/ch1.xhtml", opts);
            let _ = z.write_all(
                br#"<html xmlns="http://www.w3.org/1999/xhtml"><body><p>Hello <span class="pagenum">99</span>EPUB.</p></body></html>"#,
            );
            let _ = z.finish();
        }
        let epub = Book::load(&epub_path);
        let _ = std::fs::remove_file(&epub_path);
        assert!(epub.is_ok());
        if let Ok(b) = epub {
            assert_eq!(b.title, "Sample");
            assert_eq!(b.chapters.first().map(|c| c.title.as_str()), Some("Intro"));
            assert_eq!(
                b.chapters
                    .first()
                    .and_then(|c| c.paragraphs.first())
                    .map(|p| p.text.as_str()),
                Some("Hello EPUB.")
            );
        }
    }

    #[test]
    fn resolve_rel_and_percent_decode() {
        assert_eq!(
            resolve_rel("OEBPS/", "../Text/ch%201.xhtml"),
            "Text/ch 1.xhtml"
        );
        assert_eq!(
            strip_html_tags("<p>Hi<style>x</style> &amp; Bye</p>").trim(),
            "Hi & Bye"
        );
    }
}

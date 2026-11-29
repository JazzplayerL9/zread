use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct CatalogBook {
    pub id: String,
    pub source: &'static str,
    pub title: String,
    pub author: String,
    pub epub_url: Option<String>,
    pub txt_url: Option<String>,
    pub ia_identifier: Option<String>,
}

#[derive(Deserialize)]
struct GutendexResponse {
    results: Vec<GutendexItem>,
}

#[derive(Deserialize)]
struct GutendexItem {
    id: u64,
    title: String,
    authors: Vec<GutendexAuthor>,
    formats: std::collections::HashMap<String, String>,
}

#[derive(Deserialize)]
struct GutendexAuthor {
    name: String,
}

#[derive(Deserialize)]
struct IaResponse {
    response: IaDocs,
}

#[derive(Deserialize)]
struct IaDocs {
    docs: Vec<IaDoc>,
}

#[derive(Deserialize)]
struct IaDoc {
    identifier: String,
    title: Option<serde_json::Value>,
    creator: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct IaFilesResponse {
    result: Vec<IaFile>,
}

#[derive(Deserialize)]
struct IaFile {
    name: String,
    private: Option<String>,
}

fn run_curl_cancellable(args: &[&str], cancel: &AtomicBool) -> Result<Vec<u8>, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".to_string());
    }
    let mut child = Command::new("curl")
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to run curl: {e}"))?;

    loop {
        if cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Cancelled".to_string());
        }
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(e) => return Err(format!("curl error: {e}")),
        }
    }

    let output = child
        .wait_with_output()
        .map_err(|e| format!("Failed reading curl output: {e}"))?;

    if !output.status.success() {
        let err = String::from_utf8_lossy(&output.stderr);
        let msg = err.trim();
        return Err(if msg.is_empty() {
            "Network request failed".to_string()
        } else {
            msg.to_string()
        });
    }

    Ok(output.stdout)
}

pub fn search_catalog(query: &str, cancel: &Arc<AtomicBool>) -> Result<Vec<CatalogBook>, String> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }

    // Query Standard Ebooks and Gutendex in parallel so a down source doesn't stall sequentially.
    let (se_res, pg_res) = std::thread::scope(|s| {
        let se_handle = s.spawn(|| search_standard_ebooks(trimmed, cancel));
        let pg_handle = s.spawn(|| search_gutendex(trimmed, cancel));
        (
            se_handle
                .join()
                .unwrap_or_else(|_| Err("SE search panicked".to_string())),
            pg_handle
                .join()
                .unwrap_or_else(|_| Err("PG search panicked".to_string())),
        )
    });

    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".to_string());
    }

    let mut combined = Vec::new();
    if let Ok(se_books) = se_res {
        combined.extend(se_books);
    }
    if let Ok(pg_books) = pg_res {
        combined.extend(pg_books);
    }
    if !combined.is_empty() {
        combined.truncate(25);
        return Ok(combined);
    }

    search_archive_org(trimmed, cancel)
}

fn search_standard_ebooks(query: &str, cancel: &AtomicBool) -> Result<Vec<CatalogBook>, String> {
    let encoded = url_encode(query);
    let url = format!("https://standardebooks.org/ebooks?query={encoded}");
    let stdout = run_curl_cancellable(
        &[
            "-fsSL",
            "--connect-timeout",
            "3",
            "--max-time",
            "7",
            "-A",
            "zread/0.3",
            &url,
        ],
        cancel,
    )?;

    let html = String::from_utf8_lossy(&stdout);
    Ok(parse_standard_ebooks_html(&html))
}

fn parse_standard_ebooks_html(html: &str) -> Vec<CatalogBook> {
    let mut books = Vec::new();
    for chunk in html.split("<li typeof=\"schema:Book\" about=\"").skip(1) {
        let Some(slug_path) = chunk.split('"').next() else {
            continue;
        };
        let Some(slug) = slug_path.strip_prefix("/ebooks/") else {
            continue;
        };
        if slug.is_empty() {
            continue;
        }
        let end_li = chunk.find("</li>").unwrap_or(chunk.len());
        let item = chunk.get(..end_li).unwrap_or(chunk);

        let mut names = extract_schema_names(item);
        if names.is_empty() {
            continue;
        }
        let title = names.remove(0);
        let author = if names.is_empty() {
            "Unknown".to_string()
        } else {
            names.join(", ")
        };
        let file_slug = slug.replace('/', "_");
        let epub_url = format!(
            "https://standardebooks.org/ebooks/{slug}/downloads/{file_slug}.epub?source=download"
        );
        books.push(CatalogBook {
            id: file_slug,
            source: "SE",
            title,
            author,
            epub_url: Some(epub_url),
            txt_url: None,
            ia_identifier: None,
        });
    }
    books
}

fn extract_schema_names(html: &str) -> Vec<String> {
    let marker = "<span property=\"schema:name\">";
    let mut names = Vec::new();
    for part in html.split(marker).skip(1) {
        if let Some((raw, _)) = part.split_once("</span>") {
            let stripped = strip_inline_tags(raw);
            let decoded = decode_basic_entities(stripped.trim());
            if !decoded.is_empty() {
                names.push(decoded);
            }
        }
    }
    names
}

fn strip_inline_tags(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut in_tag = false;
    for c in s.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn decode_basic_entities(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or(""));
        let after = rest.get(amp + 1..).unwrap_or("");
        if let Some(semi) = after.find(';') {
            let ent = after.get(..semi).unwrap_or("");
            if semi <= 12 {
                let decoded = if let Some(hex) = ent.strip_prefix("#x").or_else(|| ent.strip_prefix("#X")) {
                    u32::from_str_radix(hex, 16)
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                } else if let Some(dec) = ent.strip_prefix('#') {
                    dec.parse::<u32>()
                        .ok()
                        .and_then(char::from_u32)
                        .map(|c| c.to_string())
                } else {
                    match ent {
                        "amp" => Some("&".to_string()),
                        "lt" => Some("<".to_string()),
                        "gt" => Some(">".to_string()),
                        "quot" | "ldquo" | "rdquo" => Some("\"".to_string()),
                        "apos" | "lsquo" | "rsquo" => Some("'".to_string()),
                        "mdash" | "ndash" => Some("-".to_string()),
                        "nbsp" => Some(" ".to_string()),
                        _ => None,
                    }
                };
                if let Some(d) = decoded {
                    out.push_str(&d);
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

fn search_gutendex(query: &str, cancel: &AtomicBool) -> Result<Vec<CatalogBook>, String> {
    let encoded = url_encode(query);
    let url = format!("https://gutendex.com/books?search={encoded}");
    let stdout = run_curl_cancellable(
        &[
            "-fsSL",
            "--connect-timeout",
            "2",
            "--max-time",
            "4",
            "-A",
            "zread/0.3",
            &url,
        ],
        cancel,
    )?;

    let parsed: GutendexResponse =
        serde_json::from_slice(&stdout).map_err(|e| format!("Bad JSON: {e}"))?;

    let books = parsed
        .results
        .into_iter()
        .take(25)
        .map(|item| {
            let author = item
                .authors
                .first()
                .map_or_else(|| "Unknown".to_string(), |a| a.name.clone());
            let epub_url = item
                .formats
                .get("application/epub+zip")
                .cloned()
                .or_else(|| {
                    item.formats
                        .iter()
                        .find(|(k, _)| k.starts_with("application/epub+zip"))
                        .map(|(_, v)| v.clone())
                });
            let txt_url = item
                .formats
                .iter()
                .find(|(k, _)| k.starts_with("text/plain"))
                .map(|(_, v)| v.clone());

            CatalogBook {
                id: item.id.to_string(),
                source: "PG",
                title: item.title,
                author,
                epub_url,
                txt_url,
                ia_identifier: None,
            }
        })
        .filter(|b| b.epub_url.is_some() || b.txt_url.is_some())
        .collect();

    Ok(books)
}

fn search_archive_org(query: &str, cancel: &AtomicBool) -> Result<Vec<CatalogBook>, String> {
    let encoded = url_encode(&format!(
        "title:({query}) AND format:(EPUB) AND mediatype:(texts) AND NOT access-restricted-item:true"
    ));
    let url = format!(
        "https://archive.org/advancedsearch.php?q={encoded}&fl[]=identifier,title,creator&sort[]=downloads+desc&rows=20&output=json"
    );
    let stdout = run_curl_cancellable(
        &["-fsSL", "--connect-timeout", "3", "--max-time", "10", &url],
        cancel,
    )?;

    let parsed: IaResponse =
        serde_json::from_slice(&stdout).map_err(|e| format!("Bad JSON: {e}"))?;

    let books = parsed
        .response
        .docs
        .into_iter()
        .map(|doc| {
            let author = match doc.creator {
                Some(serde_json::Value::String(s)) => s,
                Some(serde_json::Value::Array(arr)) => arr
                    .first()
                    .and_then(|v| v.as_str())
                    .unwrap_or("Unknown")
                    .to_string(),
                _ => "Unknown".to_string(),
            };
            let title = match doc.title {
                Some(serde_json::Value::String(s)) => s,
                Some(serde_json::Value::Array(arr)) => arr
                    .first()
                    .and_then(|v| v.as_str())
                    .unwrap_or(&doc.identifier)
                    .to_string(),
                _ => doc.identifier.clone(),
            };
            CatalogBook {
                id: doc.identifier.clone(),
                source: "IA",
                title,
                author,
                epub_url: None,
                txt_url: None,
                ia_identifier: Some(doc.identifier),
            }
        })
        .collect();

    Ok(books)
}

pub fn download_book(
    book: &CatalogBook,
    library_dir: &Path,
    cancel: &Arc<AtomicBool>,
) -> Result<PathBuf, String> {
    let (url, ext) = if let Some(u) = &book.epub_url {
        (u.clone(), "epub")
    } else if let Some(u) = &book.txt_url {
        (u.clone(), "txt")
    } else if let Some(ident) = &book.ia_identifier {
        (resolve_ia_epub_url(ident, cancel)?, "epub")
    } else {
        return Err("No EPUB or TXT format available".to_string());
    };

    let _ = std::fs::create_dir_all(library_dir);
    let safe_name = sanitize_filename(&book.title);
    let dest = library_dir.join(format!("{safe_name}_{}.{ext}", sanitize_filename(&book.id)));
    let part = library_dir.join(format!(
        ".{safe_name}_{}.{ext}.part",
        sanitize_filename(&book.id)
    ));
    let part_str = part.to_string_lossy().to_string();

    let res = run_curl_cancellable(
        &[
            "-fsSL",
            "--connect-timeout",
            "5",
            "--max-time",
            "45",
            "-A",
            "zread/0.3",
            "-o",
            &part_str,
            &url,
        ],
        cancel,
    );

    if let Err(e) = res {
        let _ = std::fs::remove_file(&part);
        return Err(format!("Download failed: {e}"));
    }

    if cancel.load(Ordering::Relaxed) {
        let _ = std::fs::remove_file(&part);
        return Err("Cancelled".to_string());
    }

    if ext == "epub" && !has_zip_magic(&part) {
        let _ = std::fs::remove_file(&part);
        return Err("Download was not a valid EPUB".to_string());
    }

    std::fs::rename(&part, &dest).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        format!("Failed saving book: {e}")
    })?;

    Ok(dest)
}

fn has_zip_magic(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let mut magic = [0u8; 2];
    f.read_exact(&mut magic).is_ok() && magic == *b"PK"
}

fn resolve_ia_epub_url(identifier: &str, cancel: &AtomicBool) -> Result<String, String> {
    let meta_url = format!("https://archive.org/metadata/{identifier}/files");
    let stdout = run_curl_cancellable(
        &["-fsSL", "--connect-timeout", "3", "--max-time", "10", &meta_url],
        cancel,
    )?;

    let parsed: IaFilesResponse =
        serde_json::from_slice(&stdout).map_err(|e| format!("Bad metadata: {e}"))?;

    let epub_name = parsed
        .result
        .into_iter()
        .find(|f| {
            f.name.to_ascii_lowercase().ends_with(".epub")
                && f.private.as_deref() != Some("true")
        })
        .map(|f| f.name)
        .ok_or_else(|| "No public .epub file in item".to_string())?;

    let encoded_name = url_encode(&epub_name);
    Ok(format!(
        "https://archive.org/download/{identifier}/{encoded_name}"
    ))
}

pub fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .take(40)
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim_matches('_');
    if trimmed.is_empty() {
        "book".to_string()
    } else {
        trimmed.to_string()
    }
}

fn url_encode(s: &str) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(b as char);
            }
            b' ' => out.push_str("%20"),
            _ => {
                let _ = write!(out, "%{b:02X}");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_encoding_and_sanitize() {
        assert_eq!(url_encode("walden & pond"), "walden%20%26%20pond");
        assert_eq!(sanitize_filename("Walden: Or, Life!"), "Walden__Or__Life");
        assert_eq!(sanitize_filename("///"), "book");
    }

    #[test]
    fn parse_standard_ebooks_search_html() {
        let sample = r#"
<ol>
<li typeof="schema:Book" about="/ebooks/edgar-allan-poe/short-fiction">
  <p><a href="/ebooks/edgar-allan-poe/short-fiction" property="schema:url"><span property="schema:name">Short <i>Fiction</i> &amp; Poe&#8217;s Tales</span></a></p>
  <p class="author" typeof="schema:Person" property="schema:author" resource="/ebooks/edgar-allan-poe"><a href="https://standardebooks.org/ebooks/edgar-allan-poe" property="schema:url"><span property="schema:name">Edgar Allan Poe</span></a></p>
</li>
</ol>"#;
        let books = parse_standard_ebooks_html(sample);
        assert_eq!(books.len(), 1);
        assert_eq!(
            books.first().map(|b| (
                b.title.as_str(),
                b.author.as_str(),
                b.source,
                b.epub_url.as_deref(),
            )),
            Some((
                "Short Fiction & Poe\u{2019}s Tales",
                "Edgar Allan Poe",
                "SE",
                Some("https://standardebooks.org/ebooks/edgar-allan-poe/short-fiction/downloads/edgar-allan-poe_short-fiction.epub?source=download"),
            ))
        );
    }
}

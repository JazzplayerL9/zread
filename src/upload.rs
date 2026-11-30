use crate::config::{Config, RsvpFont};
use crate::theme::THEMES;
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

const MAX_UPLOAD_BYTES: usize = 64 * 1024 * 1024; // 64 MiB
const MAX_CONCURRENT_CONNS: usize = 8;

#[derive(Debug, Clone)]
pub enum UploadEvent {
    Uploaded(String),
    Deleted { name: String, path: PathBuf },
    ConfigUpdated(Box<Config>),
}

pub struct UploadServer {
    pub url: String,
    pub local_url: Option<String>,
    stop: Arc<AtomicBool>,
    pub events: Receiver<UploadEvent>,
    handle: Option<JoinHandle<()>>,
}

impl UploadServer {
    pub fn start(library_dir: PathBuf, config_path: PathBuf) -> Result<Self, String> {
        let _ = std::fs::create_dir_all(&library_dir);
        let listener = TcpListener::bind("0.0.0.0:8080")
            .or_else(|_| TcpListener::bind("0.0.0.0:0"))
            .map_err(|e| format!("Failed to start portal: {e}"))?;
        listener
            .set_nonblocking(true)
            .map_err(|e| format!("Socket error: {e}"))?;
        let port = listener
            .local_addr()
            .map_err(|e| format!("Addr error: {e}"))?
            .port();
        let ip = detect_lan_ip().unwrap_or_else(|| "127.0.0.1".to_string());
        let url = format!("http://{ip}:{port}");
        let local_url = detect_hostname().map(|h| format!("http://{h}.local:{port}"));

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let active = Arc::new(AtomicUsize::new(0));
        let (tx, rx) = mpsc::channel();

        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        if active.load(Ordering::Relaxed) >= MAX_CONCURRENT_CONNS {
                            drop(stream);
                            continue;
                        }
                        let dir = library_dir.clone();
                        let cfg_path = config_path.clone();
                        let tx_conn = tx.clone();
                        let active_conn = Arc::clone(&active);
                        active_conn.fetch_add(1, Ordering::Relaxed);
                        std::thread::spawn(move || {
                            let _ = stream.set_nonblocking(false);
                            let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                            let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
                            handle_connection(stream, &dir, &cfg_path, &tx_conn);
                            active_conn.fetch_sub(1, Ordering::Relaxed);
                        });
                    }
                    Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                    Err(_) => {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        });

        Ok(Self {
            url,
            local_url,
            stop,
            events: rx,
            handle: Some(handle),
        })
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for UploadServer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn detect_lan_ip() -> Option<String> {
    let sock = UdpSocket::bind("0.0.0.0:0").ok()?;
    sock.connect("1.1.1.1:80").ok()?;
    let addr = sock.local_addr().ok()?;
    Some(addr.ip().to_string())
}

fn detect_hostname() -> Option<String> {
    let raw = std::fs::read_to_string("/etc/hostname")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())?;
    let host = raw.trim().trim_end_matches(".local");
    if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
        None
    } else {
        Some(host.to_string())
    }
}

struct HttpHead {
    method: String,
    target: String,
    content_len: usize,
    expect_continue: bool,
    body_prefix: Vec<u8>,
}

fn handle_connection(
    mut stream: TcpStream,
    library_dir: &Path,
    config_path: &Path,
    tx: &Sender<UploadEvent>,
) {
    let Some(head) = read_http_head(&mut stream) else {
        return;
    };

    if head.expect_continue {
        let _ = stream.write_all(b"HTTP/1.1 100 Continue\r\n\r\n");
        let _ = stream.flush();
    }

    let (path, query) = head
        .target
        .split_once('?')
        .unwrap_or((head.target.as_str(), ""));

    match (head.method.as_str(), path) {
        ("GET", "/" | "/index.html") => {
            let html = render_portal_html(library_dir, config_path);
            send_response(
                &mut stream,
                "200 OK",
                "text/html; charset=utf-8",
                html.as_bytes(),
            );
        }
        ("GET", "/note") => {
            let Some(raw_name) = query_param(query, "file") else {
                send_response(&mut stream, "400 Bad Request", "text/plain", b"Missing file");
                return;
            };
            let Some(valid_name) = validate_existing_filename(&raw_name) else {
                send_response(&mut stream, "400 Bad Request", "text/plain", b"Invalid name");
                return;
            };
            let note_file = library_dir.join("Notes").join(&valid_name);
            match std::fs::read(&note_file) {
                Ok(bytes) => {
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/markdown; charset=utf-8\r\nContent-Disposition: attachment; filename=\"{valid_name}\"\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        bytes.len()
                    );
                    let _ = stream.write_all(header.as_bytes());
                    let _ = stream.write_all(&bytes);
                    let _ = stream.flush();
                }
                Err(_) => {
                    send_response(&mut stream, "404 Not Found", "text/plain", b"Not found");
                }
            }
        }
        ("POST", "/settings") => {
            let body = read_body_bytes(&mut stream, &head, 16_384);
            let form = String::from_utf8_lossy(&body);
            let mut cfg = Config::load_from(config_path);
            if let Some(theme) = query_param(&form, "theme") {
                if THEMES.iter().any(|t| t.name == theme) {
                    cfg.theme = theme;
                }
            }
            if let Some(m) = query_param(&form, "margin").and_then(|v| v.parse::<u16>().ok()) {
                cfg.margin = m.min(2);
            }
            if let Some(wpm) = query_param(&form, "wpm").and_then(|v| v.parse::<u16>().ok()) {
                cfg.wpm = wpm.clamp(80, 800);
            }
            if let Some(auto_s) =
                query_param(&form, "auto_turn_secs").and_then(|v| v.parse::<u16>().ok())
            {
                cfg.auto_turn_secs = auto_s.clamp(3, 120);
            }
            cfg.compact_paragraphs = query_param(&form, "compact_paragraphs").as_deref() == Some("1");
            cfg.zen_mode = query_param(&form, "zen_mode").as_deref() == Some("1");
            cfg.sort_by_recent = query_param(&form, "sort_by_recent").as_deref() == Some("1");
            cfg.hide_finished = query_param(&form, "hide_finished").as_deref() == Some("1");
            if let Some(size) = query_param(&form, "rsvp_font") {
                cfg.rsvp_font = RsvpFont::from(size);
            }
            cfg.save_to(config_path);
            let _ = tx.send(UploadEvent::ConfigUpdated(Box::new(cfg)));
            send_response(&mut stream, "200 OK", "text/plain", b"Saved");
        }
        ("POST", "/upload") => {
            if head.content_len == 0 {
                send_response(&mut stream, "400 Bad Request", "text/plain", b"Empty upload");
                return;
            }
            if head.content_len > MAX_UPLOAD_BYTES {
                send_response(
                    &mut stream,
                    "413 Payload Too Large",
                    "text/plain",
                    b"File exceeds 64 MiB limit",
                );
                return;
            }
            let Some(raw_name) = query_param(query, "file") else {
                send_response(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    b"Missing file param",
                );
                return;
            };
            let overwrite = query_param(query, "overwrite").as_deref() == Some("1");
            let Some(safe_name) = sanitize_upload_filename(&raw_name) else {
                send_response(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    b"Only .epub, .fb2, .html, .md, and .txt files are supported",
                );
                return;
            };

            if matches!(
                safe_name.as_str(),
                "Welcome.md" | "Cardputer_Zero_Field_Guide.epub"
            ) {
                send_response(
                    &mut stream,
                    "403 Forbidden",
                    "text/plain",
                    b"Built-in guide cannot be overwritten",
                );
                return;
            }

            let dest = library_dir.join(&safe_name);
            if dest.exists() && !overwrite {
                send_response(
                    &mut stream,
                    "409 Conflict",
                    "text/plain",
                    b"File already exists",
                );
                return;
            }

            let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
            let part = library_dir.join(format!(".{safe_name}.part"));
            let Ok(mut file) = std::fs::File::create(&part) else {
                send_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"Cannot create file",
                );
                return;
            };

            let mut written = head.body_prefix.len().min(head.content_len);
            if file
                .write_all(head.body_prefix.get(..written).unwrap_or_default())
                .is_err()
            {
                let _ = std::fs::remove_file(&part);
                return;
            }

            let mut buf = [0u8; 8192];
            while written < head.content_len {
                let want = (head.content_len - written).min(buf.len());
                let slice = buf.get_mut(..want).unwrap_or(&mut []);
                match stream.read(slice) {
                    Ok(0) | Err(_) => {
                        let _ = std::fs::remove_file(&part);
                        return;
                    }
                    Ok(n) => {
                        if file.write_all(slice.get(..n).unwrap_or_default()).is_err() {
                            let _ = std::fs::remove_file(&part);
                            return;
                        }
                        written += n;
                    }
                }
            }
            drop(file);

            if std::fs::rename(&part, &dest).is_err() {
                let _ = std::fs::remove_file(&part);
                send_response(
                    &mut stream,
                    "500 Internal Server Error",
                    "text/plain",
                    b"Failed saving file",
                );
                return;
            }

            let kb = (written / 1024).max(1);
            let _ = tx.send(UploadEvent::Uploaded(format!(
                "Uploaded {safe_name} ({kb} KB)"
            )));
            send_response(&mut stream, "200 OK", "text/plain", b"Uploaded");
        }
        ("POST", "/delete") => {
            let Some(raw_name) = query_param(query, "file") else {
                send_response(&mut stream, "400 Bad Request", "text/plain", b"Missing file");
                return;
            };
            let Some(valid_name) = validate_existing_filename(&raw_name) else {
                send_response(&mut stream, "400 Bad Request", "text/plain", b"Invalid name");
                return;
            };
            if matches!(
                valid_name.as_str(),
                "Welcome.md" | "Cardputer_Zero_Field_Guide.epub"
            ) {
                send_response(&mut stream, "403 Forbidden", "text/plain", b"Protected file");
                return;
            }
            let target_file = library_dir.join(&valid_name);
            let canonical =
                std::fs::canonicalize(&target_file).unwrap_or_else(|_| target_file.clone());
            match std::fs::remove_file(&target_file) {
                Ok(()) => {
                    let _ = tx.send(UploadEvent::Deleted {
                        name: valid_name,
                        path: canonical,
                    });
                    send_response(&mut stream, "200 OK", "text/plain", b"Deleted");
                }
                Err(_) => {
                    send_response(&mut stream, "404 Not Found", "text/plain", b"Not found");
                }
            }
        }
        _ => {
            send_response(&mut stream, "404 Not Found", "text/plain", b"Not found");
        }
    }
}

fn read_body_bytes(stream: &mut TcpStream, head: &HttpHead, cap: usize) -> Vec<u8> {
    let want_total = head.content_len.min(cap);
    let mut out = head
        .body_prefix
        .get(..head.body_prefix.len().min(want_total))
        .unwrap_or_default()
        .to_vec();
    let mut buf = [0u8; 1024];
    while out.len() < want_total {
        let rem = (want_total - out.len()).min(buf.len());
        match stream.read(buf.get_mut(..rem).unwrap_or(&mut [])) {
            Ok(0) | Err(_) => break,
            Ok(n) => out.extend_from_slice(buf.get(..n).unwrap_or_default()),
        }
    }
    out
}

fn read_http_head(stream: &mut TcpStream) -> Option<HttpHead> {
    let mut data = Vec::with_capacity(2048);
    let mut buf = [0u8; 1024];
    let header_end;
    loop {
        let n = stream.read(&mut buf).ok()?;
        if n == 0 {
            return None;
        }
        data.extend_from_slice(buf.get(..n)?);
        if let Some(pos) = find_header_end(&data) {
            header_end = pos;
            break;
        }
        if data.len() > 16_384 {
            return None;
        }
    }

    let head = std::str::from_utf8(data.get(..header_end)?).ok()?;
    let mut lines = head.split("\r\n");
    let req_line = lines.next()?;
    let mut parts = req_line.split_whitespace();
    let method = parts.next()?.to_string();
    let target = parts.next()?.to_string();

    let mut content_len = 0usize;
    let mut expect_continue = false;
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            } else if k.trim().eq_ignore_ascii_case("expect")
                && v.to_ascii_lowercase().contains("100-continue")
            {
                expect_continue = true;
            }
        }
    }

    let body_prefix = data.get(header_end + 4..).unwrap_or_default().to_vec();
    Some(HttpHead {
        method,
        target,
        content_len,
        expect_continue,
        body_prefix,
    })
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn send_response(stream: &mut TcpStream, status: &str, content_type: &str, body: &[u8]) {
    let header = format!(
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(header.as_bytes());
    let _ = stream.write_all(body);
    let _ = stream.flush();
}

fn query_param(query: &str, key: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == key {
                return Some(percent_decode(v));
            }
        }
    }
    None
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while let Some(&b) = bytes.get(i) {
        if b == b'+' {
            out.push(b' ');
            i += 1;
            continue;
        }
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

pub fn is_supported_book_ext(ext: &str) -> bool {
    matches!(ext, "epub" | "fb2" | "html" | "htm" | "md" | "txt")
}

pub fn validate_existing_filename(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains("..")
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return None;
    }
    let ext = Path::new(trimmed)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    if !is_supported_book_ext(&ext) {
        return None;
    }
    Some(trimmed.to_string())
}

pub fn sanitize_upload_filename(raw: &str) -> Option<String> {
    let base = validate_existing_filename(raw)?;
    let ext = Path::new(&base)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    let stem = Path::new(&base).file_stem()?.to_str()?;
    let clean_stem: String = stem
        .chars()
        .take(80)
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ' ' | '.') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = clean_stem.trim().trim_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    Some(format!("{trimmed}.{ext}"))
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn render_portal_html(library_dir: &Path, config_path: &Path) -> String {
    let mut rows = String::new();
    let mut files: Vec<(String, u64)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(library_dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                continue;
            }
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map_or_default(str::to_ascii_lowercase);
            if is_supported_book_ext(&ext) {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                    if name.starts_with('.') {
                        continue;
                    }
                    let size = entry.metadata().map_or(0, |m| m.len());
                    files.push((name.to_string(), size));
                }
            }
        }
    }
    files.sort_by_key(|a| a.0.to_lowercase());

    for (name, size) in &files {
        let kb = (size / 1024).max(1);
        let esc = html_escape(name);
        let protected = matches!(
            name.as_str(),
            "Welcome.md" | "Cardputer_Zero_Field_Guide.epub"
        );
        let btn = if protected {
            "<span class='tag'>built-in</span>".to_string()
        } else {
            format!("<button class='del' data-file=\"{esc}\" onclick=\"delFile(this.dataset.file)\">Delete</button>")
        };
        let _ = write!(
            rows,
            "<li><span>{esc} <small>({kb} KB)</small></span>{btn}</li>"
        );
    }
    if rows.is_empty() {
        rows.push_str("<li><small>No books yet.</small></li>");
    }

    let mut note_rows = String::new();
    let notes_dir = library_dir.join("Notes");
    if let Ok(entries) = std::fs::read_dir(&notes_dir) {
        let mut note_files: Vec<String> = entries
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) == Some("md") {
                    p.file_name().and_then(|n| n.to_str()).map(str::to_string)
                } else {
                    None
                }
            })
            .collect();
        note_files.sort_by_key(|a| a.to_lowercase());
        for name in note_files {
            let esc = html_escape(&name);
            let _ = write!(
                note_rows,
                "<li><span>{esc}</span><a class='dl' href=\"/note?file={esc}\">Download</a></li>"
            );
        }
    }
    if note_rows.is_empty() {
        note_rows.push_str("<li><small>No reading notes yet.</small></li>");
    }

    let cfg = Config::load_from(config_path);
    let mut theme_opts = String::new();
    for t in THEMES {
        let sel = if t.name == cfg.theme { " selected" } else { "" };
        let esc = html_escape(t.name);
        let _ = write!(theme_opts, "<option value=\"{esc}\"{sel}>{esc}</option>");
    }
    let m0 = if cfg.margin == 0 { " selected" } else { "" };
    let m1 = if cfg.margin == 1 { " selected" } else { "" };
    let m2 = if cfg.margin >= 2 { " selected" } else { "" };
    let ck_compact = if cfg.compact_paragraphs { " checked" } else { "" };
    let ck_zen = if cfg.zen_mode { " checked" } else { "" };
    let ck_recent = if cfg.sort_by_recent { " checked" } else { "" };
    let ck_hide = if cfg.hide_finished { " checked" } else { "" };
    let mut rsvp_font_opts = String::new();
    for f in RsvpFont::ALL {
        let sel = if f == cfg.rsvp_font { " selected" } else { "" };
        let _ = write!(
            rsvp_font_opts,
            "<option value=\"{}\"{sel}>{}</option>",
            f.as_str(),
            f.label()
        );
    }
    let wpm = cfg.wpm;
    let auto_s = cfg.auto_turn_secs;

    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>zread Portal</title>
<style>body{{font-family:system-ui,sans-serif;max-width:620px;margin:1.5rem auto;padding:0 1rem;background:#141210;color:#d6c7a9}}
h1,h2{{color:#ebb464;margin:.8rem 0 .4rem}}#drop{{border:2px dashed #ebb464;border-radius:10px;padding:1.4rem;text-align:center;margin:1rem 0;cursor:pointer}}
ul{{list-style:none;padding:0}}li{{display:flex;justify-content:space-between;align-items:center;padding:.45rem 0;border-bottom:1px solid #2b2622}}
button,a.dl{{background:#ebb464;color:#141210;border:0;border-radius:6px;padding:.35rem .7rem;font-weight:600;cursor:pointer;text-decoration:none;font-size:.9rem}}
button.del{{background:#4a2622;color:#f3c6c0}}#msg{{min-height:1.4rem;color:#ebb464}}
form.cfg{{display:grid;grid-template-columns:1fr 1fr;gap:.6rem;background:#1e1a17;padding:.9rem;border-radius:8px}}
label{{display:flex;flex-direction:column;font-size:.85rem;gap:.2rem}}label.chk{{flex-direction:row;align-items:center;gap:.4rem}}
input,select{{background:#141210;color:#d6c7a9;border:1px solid #3c342e;border-radius:4px;padding:.3rem}}</style></head>
<body><h1>zread Library Portal</h1><p>Upload <code>.epub</code>, <code>.fb2</code>, <code>.html</code>, <code>.md</code>, or <code>.txt</code> books.</p>
<div id="drop" onclick="document.getElementById('f').click()">Drop books here or click to choose<input id="f" type="file" multiple accept=".epub,.fb2,.html,.htm,.md,.txt" hidden></div>
<div id="msg"></div>
<h2>Books</h2><ul>{rows}</ul>
<h2>Reading Notes</h2><ul>{note_rows}</ul>
<h2>Settings</h2>
<form class="cfg" onsubmit="saveCfg(event)">
<label>Theme<select name="theme">{theme_opts}</select></label>
<label>Margins<select name="margin"><option value="0"{m0}>Narrow</option><option value="1"{m1}>Normal</option><option value="2"{m2}>Wide</option></select></label>
<label>RSVP WPM<input type="number" name="wpm" min="80" max="800" value="{wpm}"></label>
<label>RSVP Font<select name="rsvp_font">{rsvp_font_opts}</select></label>
<label>Auto-Turn (s)<input type="number" name="auto_turn_secs" min="3" max="120" value="{auto_s}"></label>
<label class="chk"><input type="checkbox" name="compact_paragraphs" value="1"{ck_compact}>Compact paragraphs</label>
<label class="chk"><input type="checkbox" name="zen_mode" value="1"{ck_zen}>Zen mode</label>
<label class="chk"><input type="checkbox" name="sort_by_recent" value="1"{ck_recent}>Sort by recent</label>
<label class="chk"><input type="checkbox" name="hide_finished" value="1"{ck_hide}>Hide finished</label>
<button type="submit" style="grid-column:span 2">Save Settings</button>
</form>
<script>
const msg=document.getElementById('msg'),inp=document.getElementById('f'),drop=document.getElementById('drop');
async function uploadFiles(list){{let ok=0,err=0;for(const file of list){{msg.textContent='Uploading '+file.name+'...';
let res=await fetch('/upload?file='+encodeURIComponent(file.name),{{method:'POST',body:file}});
if(res.status===409&&confirm(file.name+' exists. Overwrite?')){{res=await fetch('/upload?overwrite=1&file='+encodeURIComponent(file.name),{{method:'POST',body:file}});}}
if(res.ok){{ok++;msg.textContent='Uploaded '+file.name;}}else{{err++;msg.textContent='Error ('+file.name+'): '+await res.text();}}}}
if(ok>0&&err===0)location.reload();}}
async function delFile(name){{if(!confirm('Delete '+name+'?'))return;const r=await fetch('/delete?file='+encodeURIComponent(name),{{method:'POST'}});if(r.ok)location.reload();else msg.textContent=await r.text();}}
async function saveCfg(e){{e.preventDefault();const fd=new FormData(e.target);const body=new URLSearchParams(fd).toString();
const r=await fetch('/settings',{{method:'POST',body}});msg.textContent=r.ok?'Settings saved!':('Error: '+await r.text());}}
inp.onchange=()=>uploadFiles(inp.files);
drop.ondragover=e=>{{e.preventDefault();drop.style.background='#221e1a'}};
drop.ondragleave=()=>drop.style.background='';
drop.ondrop=e=>{{e.preventDefault();drop.style.background='';uploadFiles(e.dataTransfer.files)}};
</script></body></html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn upload_filename_validation_and_query_decode() {
        assert_eq!(
            sanitize_upload_filename("Poe - Raven.epub").as_deref(),
            Some("Poe - Raven.epub")
        );
        assert_eq!(
            sanitize_upload_filename("Story.fb2").as_deref(),
            Some("Story.fb2")
        );
        assert_eq!(
            sanitize_upload_filename("Essay.html").as_deref(),
            Some("Essay.html")
        );
        assert_eq!(
            validate_existing_filename("Alice's Adventures (1).epub").as_deref(),
            Some("Alice's Adventures (1).epub")
        );
        assert_eq!(sanitize_upload_filename("../evil.epub"), None);
        assert_eq!(validate_existing_filename("../evil.epub"), None);
        assert_eq!(sanitize_upload_filename(".hidden.epub"), None);
        assert_eq!(sanitize_upload_filename("script.sh"), None);
        assert_eq!(
            html_escape("O'Brien \"<x>\""),
            "O&#39;Brien &quot;&lt;x&gt;&quot;"
        );
    }

    #[test]
    fn upload_server_end_to_end_http() {
        let dir = std::env::temp_dir().join(format!("zread_upload_e2e_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::create_dir_all(dir.join("Notes"));
        let _ = std::fs::write(dir.join("Notes/Book.md"), "# Notes\n- Great line\n");
        let cfg_path = dir.join("config.json");
        Config::default().save_to(&cfg_path);

        let Ok(mut srv) = UploadServer::start(dir.clone(), cfg_path.clone()) else {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        let port = srv
            .url
            .rsplit(':')
            .next()
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(0);
        assert!(port > 0);

        let send = |req: &[u8]| -> String {
            let Ok(mut s) = TcpStream::connect(("127.0.0.1", port)) else {
                return String::new();
            };
            let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
            let _ = s.write_all(req);
            let mut resp = Vec::new();
            let _ = s.read_to_end(&mut resp);
            String::from_utf8_lossy(&resp).into_owned()
        };

        let index = send(b"GET / HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(index.starts_with("HTTP/1.1 200 OK"));
        assert!(index.contains("Book.md"));

        let note = send(b"GET /note?file=Book.md HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(note.starts_with("HTTP/1.1 200 OK"));
        assert!(note.contains("Great line"));

        let body = "theme=Amber&margin=2&wpm=300&auto_turn_secs=10&compact_paragraphs=1";
        let set_req = format!(
            "POST /settings HTTP/1.1\r\nHost: localhost\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        let set_resp = send(set_req.as_bytes());
        assert!(set_resp.starts_with("HTTP/1.1 200 OK"));
        let reloaded = Config::load_from(&cfg_path);
        assert_eq!(reloaded.theme, "Amber");
        assert_eq!(reloaded.margin, 2);
        assert_eq!(reloaded.wpm, 300);
        assert_eq!(reloaded.auto_turn_secs, 10);
        assert!(reloaded.compact_paragraphs);

        let up1 = send(
            b"POST /upload?file=Notes.fb2 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nhello",
        );
        assert!(up1.starts_with("HTTP/1.1 200 OK"));
        assert!(dir.join("Notes.fb2").exists());

        let up2 = send(
            b"POST /upload?file=Notes.fb2 HTTP/1.1\r\nHost: localhost\r\nContent-Length: 5\r\n\r\nworld",
        );
        assert!(up2.starts_with("HTTP/1.1 409 Conflict"));

        let prot = send(
            b"POST /upload?overwrite=1&file=Welcome.md HTTP/1.1\r\nHost: localhost\r\nContent-Length: 4\r\n\r\nhack",
        );
        assert!(prot.starts_with("HTTP/1.1 403 Forbidden"));

        let del = send(b"POST /delete?file=Notes.fb2 HTTP/1.1\r\nHost: localhost\r\n\r\n");
        assert!(del.starts_with("HTTP/1.1 200 OK"));
        assert!(!dir.join("Notes.fb2").exists());

        srv.stop();
        let _ = std::fs::remove_dir_all(&dir);
    }
}

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::Duration;

const MAX_UPLOAD_BYTES: usize = 64 * 1024 * 1024; // 64 MiB

pub struct UploadServer {
    pub url: String,
    stop: Arc<AtomicBool>,
    pub events: Receiver<String>,
    handle: Option<JoinHandle<()>>,
}

impl UploadServer {
    pub fn start(library_dir: PathBuf) -> Result<Self, String> {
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

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = Arc::clone(&stop);
        let (tx, rx) = mpsc::channel();

        let handle = std::thread::spawn(move || {
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let _ = stream.set_nonblocking(false);
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
                        let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
                        handle_connection(stream, &library_dir, &tx);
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

fn handle_connection(mut stream: TcpStream, library_dir: &Path, tx: &Sender<String>) {
    let Some((method, target, content_len, body_prefix)) = read_http_head(&mut stream) else {
        return;
    };

    let (path, query) = target.split_once('?').unwrap_or((&target, ""));

    match (method.as_str(), path) {
        ("GET", "/" | "/index.html") => {
            let html = render_portal_html(library_dir);
            send_response(&mut stream, "200 OK", "text/html; charset=utf-8", html.as_bytes());
        }
        ("POST", "/upload") => {
            if content_len == 0 || content_len > MAX_UPLOAD_BYTES {
                send_response(&mut stream, "413 Payload Too Large", "text/plain", b"Invalid size");
                return;
            }
            let Some(raw_name) = query_param(query, "file") else {
                send_response(&mut stream, "400 Bad Request", "text/plain", b"Missing file param");
                return;
            };
            let overwrite = query_param(query, "overwrite").as_deref() == Some("1");
            let Some(safe_name) = sanitize_upload_filename(&raw_name) else {
                send_response(
                    &mut stream,
                    "400 Bad Request",
                    "text/plain",
                    b"Only .epub, .md, and .txt files are supported",
                );
                return;
            };

            let dest = library_dir.join(&safe_name);
            if dest.exists() && !overwrite {
                send_response(&mut stream, "409 Conflict", "text/plain", b"File already exists");
                return;
            }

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

            let mut written = body_prefix.len().min(content_len);
            if file
                .write_all(body_prefix.get(..written).unwrap_or_default())
                .is_err()
            {
                let _ = std::fs::remove_file(&part);
                return;
            }

            let mut buf = [0u8; 8192];
            while written < content_len {
                let want = (content_len - written).min(buf.len());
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
            let _ = tx.send(format!("Uploaded {safe_name} ({kb} KB)"));
            send_response(&mut stream, "200 OK", "text/plain", b"Uploaded");
        }
        ("POST", "/delete") => {
            let Some(raw_name) = query_param(query, "file") else {
                send_response(&mut stream, "400 Bad Request", "text/plain", b"Missing file");
                return;
            };
            let Some(safe_name) = sanitize_upload_filename(&raw_name) else {
                send_response(&mut stream, "400 Bad Request", "text/plain", b"Invalid name");
                return;
            };
            if matches!(
                safe_name.as_str(),
                "Welcome.md" | "Cardputer_Zero_Field_Guide.epub"
            ) {
                send_response(&mut stream, "403 Forbidden", "text/plain", b"Protected file");
                return;
            }
            let target_file = library_dir.join(&safe_name);
            match std::fs::remove_file(&target_file) {
                Ok(()) => {
                    let _ = tx.send(format!("Deleted {safe_name}"));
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

fn read_http_head(stream: &mut TcpStream) -> Option<(String, String, usize, Vec<u8>)> {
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
    for line in lines {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                content_len = v.trim().parse().unwrap_or(0);
            }
        }
    }

    let body_prefix = data.get(header_end + 4..).unwrap_or_default().to_vec();
    Some((method, target, content_len, body_prefix))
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

pub fn sanitize_upload_filename(raw: &str) -> Option<String> {
    let trimmed_raw = raw.trim();
    if trimmed_raw.is_empty()
        || trimmed_raw.starts_with('.')
        || trimmed_raw.contains("..")
        || trimmed_raw.contains('/')
        || trimmed_raw.contains('\\')
    {
        return None;
    }
    let base = trimmed_raw;
    let ext = Path::new(base)
        .extension()
        .and_then(|e| e.to_str())
        .map(str::to_ascii_lowercase)?;
    if !matches!(ext.as_str(), "epub" | "md" | "txt") {
        return None;
    }
    let stem = Path::new(base).file_stem()?.to_str()?;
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
}

fn render_portal_html(library_dir: &Path) -> String {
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
            if matches!(ext.as_str(), "epub" | "md" | "txt") {
                if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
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
            format!("<button class='del' onclick=\"delFile('{esc}')\">Delete</button>")
        };
        let _ = write!(
            rows,
            "<li><span>{esc} <small>({kb} KB)</small></span>{btn}</li>"
        );
    }
    if rows.is_empty() {
        rows.push_str("<li><small>No books yet.</small></li>");
    }

    format!(
        r#"<!doctype html><html><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>zread Portal</title>
<style>body{{font-family:system-ui,sans-serif;max-width:600px;margin:2rem auto;padding:0 1rem;background:#141210;color:#d6c7a9}}
h1{{color:#ebb464;margin-bottom:.3rem}}#drop{{border:2px dashed #ebb464;border-radius:10px;padding:1.5rem;text-align:center;margin:1rem 0;cursor:pointer}}
ul{{list-style:none;padding:0}}li{{display:flex;justify-content:space-between;align-items:center;padding:.5rem 0;border-bottom:1px solid #2b2622}}
button{{background:#ebb464;color:#141210;border:0;border-radius:6px;padding:.35rem .7rem;font-weight:600;cursor:pointer}}
button.del{{background:#4a2622;color:#f3c6c0}}#msg{{min-height:1.4rem;color:#ebb464}}</style></head>
<body><h1>zread Library Portal</h1><p>Upload <code>.epub</code>, <code>.md</code>, or <code>.txt</code> straight to your Cardputer Zero.</p>
<div id="drop" onclick="document.getElementById('f').click()">Drop books here or click to choose<input id="f" type="file" multiple accept=".epub,.md,.txt" hidden></div>
<div id="msg"></div><ul>{rows}</ul>
<script>
const msg=document.getElementById('msg'),inp=document.getElementById('f'),drop=document.getElementById('drop');
async function uploadFiles(list){{for(const file of list){{msg.textContent='Uploading '+file.name+'...';
let res=await fetch('/upload?file='+encodeURIComponent(file.name),{{method:'POST',body:file}});
if(res.status===409&&confirm(file.name+' exists. Overwrite?')){{res=await fetch('/upload?overwrite=1&file='+encodeURIComponent(file.name),{{method:'POST',body:file}});}}
msg.textContent=res.ok?'Uploaded '+file.name:('Error: '+await res.text());}}location.reload();}}
async function delFile(name){{if(!confirm('Delete '+name+'?'))return;const r=await fetch('/delete?file='+encodeURIComponent(name),{{method:'POST'}});if(r.ok)location.reload();else msg.textContent=await r.text();}}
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
        assert_eq!(sanitize_upload_filename("../evil.epub"), None);
        assert_eq!(sanitize_upload_filename(".hidden.epub"), None);
        assert_eq!(sanitize_upload_filename("script.sh"), None);
        assert_eq!(
            query_param("overwrite=1&file=The%20Raven.epub", "file").as_deref(),
            Some("The Raven.epub")
        );
        assert_eq!(
            query_param("overwrite=1&file=The%20Raven.epub", "overwrite").as_deref(),
            Some("1")
        );
    }
}

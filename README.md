# zread

A lightweight, distraction-free TUI e-reader written in Rust (`ratatui` + `crossterm`) for the **M5Stack Cardputer Zero** (`aarch64` Linux, 320×170 display) and other small-screen handhelds.

## Features

* **Formats:** EPUB (EPUB 2 `toc.ncx` & EPUB 3 `nav.xhtml`), FictionBook (`.fb2`), HTML (`.html`/`.htm`), Markdown (`.md`), and plain text (`.txt`).
* **Small-Screen Ergonomics:**
  * Styled paragraphs (bold/accent headings, indented italic quotes, preserved `<br/>` verse line breaks) plus hyphen-aware wrapping and smart punctuation normalization inspired by `pala-one-rs`.
  * OCR EPUB cleanup (strips `pagenum` / `pagebreak` spans, soft hyphens, and boilerplate), EPUB TOC `#fragment` chapter splitting, and automatic sectioning for TOC-less scanned EPUBs.
  * Configurable margins (`M`), compact paragraph spacing (`P`), zen mode (`H`), and 4 low-glare color themes (`Warm Dark`, `Amber`, `Paper`, `Terminal`)—all persisted to `config.json`.
* **Cardputer Keypad First:** Diamond navigation (`f` Up, `x` Down, `z` Left/Back, `c` Right/Select), one-handed **Reader Quick Menu (`Enter`)**, plus standard arrow keys and `Space`.
* **Built-in Tools:**
  * **Table of Contents (`t`)** with page numbers, `[` / `]` chapter jumps, **Go-to Page / % (`:`)**, and **Jump-Back History (`Backspace`)**.
  * **Bookmarks (`m` toggle / `b` manage)** with exact sub-paragraph resume and `★` indicator in the top bar.
  * **Quick Notes (`N`)** appended as Markdown to `~/Books/Notes/<Book>.md`.
  * **Full-Text Search (`/`)** across full paragraphs (including phrases wrapping across lines) with diamond-key result browsing.
  * **RSVP Speed-Reading (`r`)** with pinned-column ORP focus highlighting, punctuation pauses, and adjustable WPM (`80`–`800`).
  * **Online Catalog (`g` in Library):** Parallel search and cancellable EPUB download from **Standard Ebooks** (`[SE]`) and **Project Gutenberg** (`[PG]`), with **Internet Archive** (`[IA]`) fallback.
  * **Wi-Fi Upload Portal (`u` in Library):** Built-in zero-dependency HTTP server (`http://<ip>:8080`) for drag-and-drop `.epub`/`.md`/`.txt` uploads and book management from any browser.
* **Auto-Resume & Safe Exit:** Resumes your last book and exact sub-paragraph page on launch; `z` or short-pressing `Esc` backs out of menus, while `Q`, `Ctrl-C`, or holding `Esc` for 3 seconds saves and quits.

---

## Keybindings

### Reader
| Key | Action |
| :--- | :--- |
| `c` / `x` / `Space` / `→` / `↓` | Next page |
| `z` / `f` / `←` / `↑` | Previous page |
| `Enter` / `o` | Reader Quick Menu |
| `Backspace` | Jump back (history) |
| `:` | Go to page or `%` |
| `t` | Table of Contents |
| `[` / `]` | Previous / Next chapter |
| `g` / `G` | First / Last page |
| `m` / `b` | Toggle bookmark / Manage bookmarks |
| `N` | Add quick note (`~/Books/Notes/<Book>.md`) |
| `/` | Search in book |
| `r` | Toggle RSVP speed-reading |
| `v` | Cycle color theme |
| `M` | Cycle margins (`1`, `2`, `4` chars) |
| `P` | Toggle compact paragraph spacing |
| `H` | Toggle zen mode (hide top/bottom bars) |
| `4`–`8` | Quick keys: `4` TOC, `5` Mark, `6` Search, `7` RSVP, `8` Help |
| `l` / `Esc` | Open Library |
| `?` | Scrollable command help |
| `Q` / Hold `Esc` (3s) | Save progress & quit |

### Library & Online Catalog
| Key | Action |
| :--- | :--- |
| `f` / `x` / `↑` / `↓` | Move selection |
| `c` / `Enter` / `Space` | Open / Download selected book |
| `g` | Search online catalog (`SE` / `PG`) |
| `u` | Start Wi-Fi web upload portal (`http://<ip>:8080`) |
| `s` | Toggle sort (`Recent` / `A-Z`) |
| `d` / `Backspace` | Delete book (with confirmation; built-in guides protected) |
| `R` | Refresh library |
| `v` | Cycle color theme |
| `?` | Commands help |

---

## Configuration & Data

* **Config:** `~/.config/zread/config.json` (auto-created on first run):
  ```json
  {
    "library_dir": "~/Books",
    "extra_dirs": ["~/Documents"],
    "theme": "Warm Dark",
    "margin": 1,
    "compact_paragraphs": false,
    "zen_mode": false,
    "sort_by_recent": true,
    "wpm": 260,
    "resume_last_book": true,
    "esc_quit_hold_ms": 3000
  }
  ```
* **Reading Progress & Bookmarks:** `~/.local/share/zread/state.json`
* **Quick Notes:** `~/Books/Notes/<Book>.md`

---

## Building & Deploying to Cardputer Zero

Requires Rust with the `aarch64-unknown-linux-musl` target and `rust-lld` (configured in [.cargo/config.toml](.cargo/config.toml)):

```bash
rustup target add aarch64-unknown-linux-musl
cargo build --release --target aarch64-unknown-linux-musl
```

### Deploy binary & launcher entry

1. Install the `.deb` package (`sudo apt install ./zread_0.4.0-1_arm64.deb`), or copy the static binary to `/usr/bin/zread`.
2. Install the launcher icon and `.desktop` entry:
   ```bash
   sudo install -m 644 zread_icon.png /usr/share/APPLaunch/share/images/zread.png
   sudo install -m 644 zread.desktop /usr/share/APPLaunch/applications/zread.desktop
   ```
3. Restart `APPLaunch.service` (or reboot) to pick up the new launcher icon.

---

## Development & Testing

`Cargo.toml` enforces `unsafe_code = "forbid"`, `clippy::all = "deny"`, `clippy::pedantic = "deny"`, `unwrap_used = "deny"`, `expect_used = "deny"`, `panic = "deny"`, and `indexing_slicing = "deny"`.

```bash
cargo clippy --all-targets
cargo test
cargo mutants
```

## License

MIT — see [LICENSE](LICENSE).

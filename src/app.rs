use crate::book::Book;
use crate::catalog::{download_book, search_catalog, CatalogBook};
use crate::config::Config;
use crate::layout::{
    find_page_for_position, paginate_book, paragraph_search_matches, PaginatedBook,
};
use crate::state::AppState;
use crate::theme::{theme_index_by_name, Theme, THEMES};
use crate::upload::{UploadEvent, UploadServer};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub type Anchor = (usize, usize, usize);
pub const QUICK_MENU_COUNT: usize = 13;
pub const HELP_LINE_COUNT: usize = 33;
const ESC_SHORT_TIMEOUT_MS: u64 = 500;
const TOAST_DURATION_MS: u64 = 2500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenMode {
    Library,
    Reader,
    QuickMenu,
    Toc,
    Bookmarks,
    Goto,
    Note,
    Search,
    Catalog,
    Upload,
    Help,
    Rsvp,
}

#[derive(Debug, Clone)]
pub struct LibraryEntry {
    pub name: String,
    pub ext: String,
    pub path: PathBuf,
    pub pct: Option<u8>,
    pub last_opened: u64,
    pub protected: bool,
}

pub struct App {
    pub mode: ScreenMode,
    pub should_quit: bool,
    pub persist: bool,
    pub config: Config,
    pub state: AppState,
    pub library: Vec<LibraryEntry>,
    pub lib_selected: usize,
    pub lib_confirm_delete: Option<LibraryEntry>,

    // Transient status / toast message
    pub status_msg: Option<String>,
    pub status_msg_at: Option<Instant>,

    // Active book state
    pub book: Option<Book>,
    pub paginated: Option<PaginatedBook>,
    pub current_page: usize,
    pub last_size: (u16, u16),
    pub jump_history: Vec<(usize, usize, usize)>,

    // Reader quick menu state
    pub menu_selected: usize,

    // Go-to page / percentage state
    pub goto_buf: String,

    // TOC state
    pub toc_selected: usize,

    // Help state
    pub help_scroll: usize,
    pub help_return_mode: ScreenMode,

    // Bookmarks state
    pub bm_selected: usize,

    // Quick Note state
    pub note_buf: String,

    // In-book Search state
    pub search_query: String,
    pub search_typing: bool,
    pub search_matches: Vec<(usize, String)>,
    pub search_truncated: bool,
    pub search_selected: usize,

    // Online Catalog search state (SE / PG / IA)
    pub cat_query: String,
    pub cat_typing: bool,
    pub cat_results: Vec<CatalogBook>,
    pub cat_selected: usize,
    pub cat_status: Option<String>,
    pub cat_busy: bool,
    pub cat_cancel: Option<Arc<AtomicBool>>,
    pub cat_search_rx: Option<Receiver<Result<Vec<CatalogBook>, String>>>,
    pub cat_dl_rx: Option<Receiver<Result<PathBuf, String>>>,

    // Wi-Fi Upload Portal state
    pub upload_server: Option<UploadServer>,
    pub upload_log: Vec<String>,

    // RSVP speed-reader state: (word, chapter_idx, para_idx, char_offset)
    pub rsvp_words: Vec<(String, usize, usize, usize)>,
    pub rsvp_idx: usize,
    pub rsvp_playing: bool,
    pub rsvp_last_tick: Instant,

    // ESC 3-second hold-to-quit state
    pub esc_hold_start: Option<Instant>,
    pub esc_last_seen: Option<Instant>,
}

impl App {
    pub fn new(initial_file: Option<PathBuf>) -> Self {
        let config = Config::load_or_create();
        let state = AppState::load();
        let mut app = Self::build(config, state, true);
        app.refresh_library();

        if let Some(path) = initial_file {
            app.open_book(&path);
        } else if app.config.resume_last_book {
            if let Some(last) = app.state.last_book.clone() {
                let raw_p = PathBuf::from(last);
                if raw_p.exists() {
                    let p = std::fs::canonicalize(&raw_p).unwrap_or(raw_p);
                    if let Some(pos) = app.library.iter().position(|e| e.path == p) {
                        app.lib_selected = pos;
                    }
                    app.open_book(&p);
                }
            }
        }

        app
    }

    #[cfg(test)]
    pub fn new_in_memory(config: Config, state: AppState) -> Self {
        Self::build(config, state, false)
    }

    fn build(config: Config, state: AppState, persist: bool) -> Self {
        Self {
            mode: ScreenMode::Library,
            should_quit: false,
            persist,
            config,
            state,
            library: Vec::new(),
            lib_selected: 0,
            lib_confirm_delete: None,
            status_msg: None,
            status_msg_at: None,
            book: None,
            paginated: None,
            current_page: 0,
            last_size: (0, 0),
            jump_history: Vec::new(),
            menu_selected: 0,
            goto_buf: String::new(),
            toc_selected: 0,
            help_scroll: 0,
            help_return_mode: ScreenMode::Reader,
            bm_selected: 0,
            note_buf: String::new(),
            search_query: String::new(),
            search_typing: true,
            search_matches: Vec::new(),
            search_truncated: false,
            search_selected: 0,
            cat_query: String::new(),
            cat_typing: true,
            cat_results: Vec::new(),
            cat_selected: 0,
            cat_status: None,
            cat_busy: false,
            cat_cancel: None,
            cat_search_rx: None,
            cat_dl_rx: None,
            upload_server: None,
            upload_log: Vec::new(),
            rsvp_words: Vec::new(),
            rsvp_idx: 0,
            rsvp_playing: false,
            rsvp_last_tick: Instant::now(),
            esc_hold_start: None,
            esc_last_seen: None,
        }
    }

    fn save_config(&self) {
        if self.persist {
            self.config.save();
        }
    }

    fn save_state(&self) {
        if self.persist {
            self.state.save();
        }
    }

    pub fn set_toast(&mut self, msg: impl Into<String>) {
        self.status_msg = Some(msg.into());
        self.status_msg_at = Some(Instant::now());
    }

    pub fn clear_toast(&mut self) {
        self.status_msg = None;
        self.status_msg_at = None;
    }

    pub fn active_status_msg(&self) -> Option<&str> {
        let msg = self.status_msg.as_deref()?;
        if let Some(at) = self.status_msg_at {
            if at.elapsed() > Duration::from_millis(TOAST_DURATION_MS) {
                return None;
            }
        }
        Some(msg)
    }

    pub fn theme_idx(&self) -> usize {
        theme_index_by_name(&self.config.theme)
    }

    pub fn theme(&self) -> Theme {
        THEMES
            .get(self.theme_idx() % THEMES.len())
            .or_else(|| THEMES.first())
            .copied()
            .unwrap_or(Theme {
                name: "Default",
                bg: ratatui::style::Color::Reset,
                fg: ratatui::style::Color::Reset,
                accent: ratatui::style::Color::Cyan,
                muted: ratatui::style::Color::DarkGray,
                status_bg: ratatui::style::Color::DarkGray,
                status_fg: ratatui::style::Color::White,
            })
    }

    fn cycle_theme(&mut self) {
        let next_idx = (self.theme_idx() + 1) % THEMES.len();
        if let Some(theme) = THEMES.get(next_idx) {
            self.config.theme = theme.name.to_string();
            self.save_config();
            self.set_toast(format!("Theme: {}", theme.name));
        }
    }

    pub fn esc_hold_remaining_secs(&self) -> Option<u64> {
        let start = self.esc_hold_start?;
        let hold_ms = self.config.esc_quit_hold_ms.max(500);
        let elapsed_ms = start.elapsed().as_millis() as u64;
        if elapsed_ms >= hold_ms {
            Some(0)
        } else {
            Some((hold_ms - elapsed_ms).div_ceil(1000))
        }
    }

    fn current_page_range(&self) -> Option<(Anchor, Option<Anchor>)> {
        let pag = self.paginated.as_ref()?;
        let cur = pag.pages.get(self.current_page)?;
        let start = (cur.start_chapter, cur.start_para, cur.start_char);
        let end_excl = pag
            .pages
            .get(self.current_page + 1)
            .map(|p| (p.start_chapter, p.start_para, p.start_char));
        Some((start, end_excl))
    }

    pub fn is_current_page_bookmarked(&self) -> bool {
        let (Some(book), Some((start, end_excl))) = (&self.book, self.current_page_range()) else {
            return false;
        };
        self.state.has_bookmark_in_range(&book.path, start, end_excl)
    }

    pub fn chapter_pages_remaining(&self) -> usize {
        let Some(pag) = &self.paginated else {
            return 0;
        };
        let Some(cur) = pag.pages.get(self.current_page) else {
            return 0;
        };
        let next_ch_start = pag
            .chapter_start_pages
            .get(cur.start_chapter + 1)
            .copied()
            .unwrap_or(pag.pages.len());
        next_ch_start.saturating_sub(self.current_page + 1)
    }

    pub fn refresh_library(&mut self) {
        let prev_selected_path = self
            .library
            .get(self.lib_selected)
            .map(|e| e.path.clone())
            .or_else(|| self.book.as_ref().map(|b| b.path.clone()));

        self.library.clear();
        let books_dir = self.config.resolved_library_dir();
        if self.persist && !books_dir.exists() {
            let _ = std::fs::create_dir_all(&books_dir);
            let welcome = books_dir.join("Welcome.md");
            if !welcome.exists() {
                let _ = std::fs::write(
                    &welcome,
                    "# Welcome to zread\n\n\
                    A lightweight TUI e-reader built for the Cardputer Zero.\n\n\
                    Put `.epub`, `.md`, or `.txt` files into `~/Books` (or press `u` in Library to upload over Wi-Fi).\n\n\
                    # Cardputer Controls\n\n\
                    - Keypad `c` / `x` (Right / Down) or `Space` turn pages forward.\n\
                    - Keypad `z` / `f` (Left / Up) turn pages backward.\n\
                    - Press `Enter` in a book for the Quick Menu (TOC, bookmarks, go-to %, margins, paragraphs, theme).\n\
                    - Press `?` anywhere for full controls, or hold `Esc` for 3 seconds to quit.\n",
                );
            }
        }

        for dir in self.config.resolved_scan_dirs() {
            self.scan_dir(&dir);
        }

        if self.config.sort_by_recent {
            self.library.sort_by(|a, b| {
                b.last_opened
                    .cmp(&a.last_opened)
                    .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            });
        } else {
            self.library.sort_by_key(|a| a.name.to_lowercase());
        }

        if self.library.is_empty() {
            self.lib_selected = 0;
        } else if let Some(target_path) = prev_selected_path {
            if let Some(pos) = self.library.iter().position(|e| e.path == target_path) {
                self.lib_selected = pos;
            } else if self.lib_selected >= self.library.len() {
                self.lib_selected = self.library.len() - 1;
            }
        } else if self.lib_selected >= self.library.len() {
            self.lib_selected = self.library.len() - 1;
        }
    }

    fn scan_dir(&mut self, dir: &Path) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let raw_path = entry.path();
            if raw_path.is_dir() {
                continue;
            }
            let path = std::fs::canonicalize(&raw_path).unwrap_or(raw_path);
            let file_name = path.file_name().and_then(|s| s.to_str()).unwrap_or("");
            if file_name.starts_with('.') {
                continue;
            }
            let ext = path
                .extension()
                .and_then(|e| e.to_str())
                .map_or_default(str::to_ascii_lowercase);
            if matches!(ext.as_str(), "epub" | "txt" | "md") {
                if self.library.iter().any(|e| e.path == path) {
                    continue;
                }
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Untitled")
                    .replace('_', " ");
                let key = path.to_string_lossy().to_string();
                let prog = self.state.progress.get(&key);
                let pct = prog.map(|p| p.pct);
                let last_opened = prog.map_or(0, |p| p.last_opened);
                let protected = matches!(
                    file_name,
                    "Welcome.md" | "Cardputer_Zero_Field_Guide.epub"
                );
                self.library.push(LibraryEntry {
                    name,
                    ext: ext.to_uppercase(),
                    path,
                    pct,
                    last_opened,
                    protected,
                });
            }
        }
    }

    pub fn open_book(&mut self, path: &Path) {
        match Book::load(path) {
            Ok(book) => {
                let book_path = book.path.clone();
                let key = book_path.to_string_lossy().to_string();
                let had_saved = self.state.progress.contains_key(&key);
                let saved = self.state.get_progress(&book_path);
                let (w, h) = if self.last_size == (0, 0) {
                    (40, 14)
                } else {
                    self.last_size
                };
                self.book = Some(book);
                self.jump_history.clear();
                self.repaginate(
                    w,
                    h,
                    Some((saved.chapter, saved.para, saved.char_offset)),
                );
                self.mode = ScreenMode::Reader;
                self.clear_toast();
                if self.last_size != (0, 0) && !had_saved {
                    self.save_current_progress();
                } else {
                    self.state.touch_last_opened(&book_path);
                    self.save_state();
                }
            }
            Err(e) => {
                self.set_toast(e);
            }
        }
    }

    pub fn ensure_layout(&mut self, width: u16, height: u16) {
        if (width, height) != self.last_size {
            let was_uninitialized = self.last_size == (0, 0);
            self.last_size = (width, height);
            if let Some(book) = &self.book {
                let anchor = if was_uninitialized {
                    let saved = self.state.get_progress(&book.path);
                    Some((saved.chapter, saved.para, saved.char_offset))
                } else {
                    self.current_anchor()
                };
                self.repaginate(width, height, anchor);
            }
        }
    }

    pub fn current_anchor(&self) -> Option<(usize, usize, usize)> {
        let pag = self.paginated.as_ref()?;
        let page = pag.pages.get(self.current_page)?;
        Some((page.start_chapter, page.start_para, page.start_char))
    }

    pub fn margin_chars(&self) -> u16 {
        match self.config.margin {
            0 => 1,
            1 => 2,
            _ => 4,
        }
    }

    pub fn margin_label(&self) -> &'static str {
        match self.config.margin {
            0 => "Narrow",
            1 => "Normal",
            _ => "Wide",
        }
    }

    fn repaginate(&mut self, width: u16, height: u16, anchor: Option<(usize, usize, usize)>) {
        let Some(book) = &self.book else {
            return;
        };
        let margin = self.margin_chars();
        let text_w = width.saturating_sub(margin.saturating_mul(2)) as usize;
        let chrome_rows = if self.config.zen_mode { 0 } else { 2 };
        let text_h = height.saturating_sub(chrome_rows) as usize;
        let paginated = paginate_book(book, text_w, text_h, self.config.compact_paragraphs);
        let page_idx = anchor.map_or(0, |(ch, para, char_offset)| {
            find_page_for_position(&paginated.pages, ch, para, char_offset)
        });
        self.current_page = page_idx.min(paginated.pages.len().saturating_sub(1));
        self.paginated = Some(paginated);
    }

    pub fn current_pct(&self) -> u8 {
        let total = self
            .paginated
            .as_ref()
            .map_or(1, |p| p.pages.len().max(1));
        (((self.current_page + 1) * 100) / total).min(100) as u8
    }

    pub fn save_current_progress(&mut self) {
        let pct = self.current_pct();
        if let (Some(book), Some((ch, para, char_offset))) = (&self.book, self.current_anchor()) {
            self.state
                .set_progress(&book.path, ch, para, char_offset, pct);
        }
        self.save_state();
    }

    fn jump_to_page(&mut self, target_page: usize) {
        let total = self
            .paginated
            .as_ref()
            .map_or(1, |p| p.pages.len().max(1));
        let clamped = target_page.min(total.saturating_sub(1));
        if clamped != self.current_page {
            if let Some(anchor) = self.current_anchor() {
                if self.jump_history.len() >= 32 {
                    self.jump_history.remove(0);
                }
                self.jump_history.push(anchor);
            }
            self.current_page = clamped;
        }
        self.save_current_progress();
    }

    fn jump_back(&mut self) {
        if let Some((ch, para, char_off)) = self.jump_history.pop() {
            if let Some(pag) = &self.paginated {
                self.current_page = find_page_for_position(&pag.pages, ch, para, char_off)
                    .min(pag.pages.len().saturating_sub(1));
            }
            self.save_current_progress();
            self.set_toast(format!("Back to p.{}", self.current_page + 1));
        } else {
            self.set_toast("No jump history");
        }
    }

    pub fn rsvp_current_interval(&self) -> Duration {
        let wpm = u64::from(self.config.wpm.max(60));
        let base_ms = 60_000 / wpm;
        let word = self
            .rsvp_words
            .get(self.rsvp_idx)
            .map_or("", |(w, _, _, _)| w.as_str());
        let mult_pct: u64 = if word.ends_with(['.', '!', '?'])
            || word.ends_with(".\"")
            || word.ends_with("!\"")
            || word.ends_with("?\"")
            || word.ends_with(".'")
        {
            180
        } else if word.ends_with([',', ';', ':', '-']) {
            135
        } else if word.chars().count() >= 10 {
            120
        } else {
            100
        };
        Duration::from_millis((base_ms * mult_pct) / 100)
    }

    pub fn start_upload_server(&mut self) {
        self.stop_upload_server();
        self.upload_log.clear();
        match UploadServer::start(self.config.resolved_library_dir()) {
            Ok(server) => {
                self.upload_server = Some(server);
                self.mode = ScreenMode::Upload;
                self.clear_toast();
            }
            Err(e) => {
                self.set_toast(e);
            }
        }
    }

    pub fn stop_upload_server(&mut self) {
        if let Some(mut srv) = self.upload_server.take() {
            srv.stop();
        }
    }

    fn cancel_catalog_job(&mut self) {
        if let Some(flag) = self.cat_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.cat_busy = false;
        self.cat_search_rx = None;
        self.cat_dl_rx = None;
    }

    pub fn tick(&mut self) -> bool {
        let mut redraw = false;

        if let Some(at) = self.status_msg_at {
            if at.elapsed() > Duration::from_millis(TOAST_DURATION_MS) {
                self.status_msg = None;
                self.status_msg_at = None;
                redraw = true;
            }
        }

        if let Some(last) = self.esc_last_seen {
            if last.elapsed() > Duration::from_millis(ESC_SHORT_TIMEOUT_MS) {
                self.esc_hold_start = None;
                self.esc_last_seen = None;
                self.handle_esc_short();
                redraw = true;
            }
        }

        let mut upload_events = Vec::new();
        if let Some(srv) = &self.upload_server {
            while let Ok(ev) = srv.events.try_recv() {
                upload_events.push(ev);
            }
        }
        if !upload_events.is_empty() {
            for ev in upload_events {
                let log_msg = match ev {
                    UploadEvent::Uploaded(msg) => msg,
                    UploadEvent::Deleted { name, path } => {
                        let key = path.to_string_lossy().to_string();
                        self.state.progress.remove(&key);
                        self.state.bookmarks.remove(&key);
                        if self.state.last_book.as_deref() == Some(key.as_str()) {
                            self.state.last_book = None;
                        }
                        if self.book.as_ref().is_some_and(|b| b.path == path) {
                            self.book = None;
                            self.paginated = None;
                        }
                        self.save_state();
                        format!("Deleted {name}")
                    }
                };
                if self.upload_log.len() >= 12 {
                    self.upload_log.remove(0);
                }
                self.upload_log.push(log_msg);
            }
            self.refresh_library();
            redraw = true;
        }

        if let Some(rx) = &self.cat_search_rx {
            if let Ok(res) = rx.try_recv() {
                self.cat_busy = false;
                self.cat_search_rx = None;
                self.cat_cancel = None;
                match res {
                    Ok(results) => {
                        self.cat_selected = 0;
                        self.cat_typing = results.is_empty();
                        self.cat_status = Some(if results.is_empty() {
                            "No results. Edit query & Enter".to_string()
                        } else {
                            format!("{} found · c:get /:new z:back", results.len())
                        });
                        self.cat_results = results;
                    }
                    Err(e) => {
                        self.cat_typing = true;
                        self.cat_status = Some(e);
                    }
                }
                redraw = true;
            }
        }

        if let Some(rx) = &self.cat_dl_rx {
            if let Ok(res) = rx.try_recv() {
                self.cat_busy = false;
                self.cat_dl_rx = None;
                self.cat_cancel = None;
                match res {
                    Ok(path) => {
                        self.refresh_library();
                        self.open_book(&path);
                    }
                    Err(e) => {
                        self.cat_status = Some(e);
                    }
                }
                redraw = true;
            }
        }

        if self.mode == ScreenMode::Rsvp
            && self.rsvp_playing
            && self.rsvp_last_tick.elapsed() >= self.rsvp_current_interval()
        {
            self.rsvp_last_tick = Instant::now();
            if self.rsvp_idx + 1 < self.rsvp_words.len() {
                self.rsvp_idx += 1;
            } else {
                self.rsvp_playing = false;
            }
            redraw = true;
        }

        redraw
    }

    pub fn handle_key(&mut self, key: KeyEvent) {
        if key.kind == KeyEventKind::Release {
            if key.code == KeyCode::Esc && self.esc_hold_start.is_some() {
                let hold_ms = self.config.esc_quit_hold_ms.max(500);
                let held_long_enough = self
                    .esc_hold_start
                    .is_some_and(|s| s.elapsed() >= Duration::from_millis(hold_ms));
                self.esc_hold_start = None;
                self.esc_last_seen = None;
                if !held_long_enough {
                    self.handle_esc_short();
                }
            }
            return;
        }

        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit_cleanly();
            return;
        }

        if key.code == KeyCode::Esc {
            let now = Instant::now();
            let is_repeat = self
                .esc_last_seen
                .is_some_and(|t| now.duration_since(t) <= Duration::from_millis(ESC_SHORT_TIMEOUT_MS));

            if !is_repeat || self.esc_hold_start.is_none() {
                self.esc_hold_start = Some(now);
                self.esc_last_seen = Some(now);
            } else {
                self.esc_last_seen = Some(now);
                if let Some(start) = self.esc_hold_start {
                    if start.elapsed()
                        >= Duration::from_millis(self.config.esc_quit_hold_ms.max(500))
                    {
                        self.quit_cleanly();
                    }
                }
            }
            return;
        }

        // Any other key cancels Esc hold.
        self.esc_hold_start = None;
        self.esc_last_seen = None;

        match self.mode {
            ScreenMode::Library => self.handle_library_key(key),
            ScreenMode::Reader => self.handle_reader_key(key),
            ScreenMode::QuickMenu => self.handle_quick_menu_key(key),
            ScreenMode::Toc => self.handle_toc_key(key),
            ScreenMode::Bookmarks => self.handle_bookmarks_key(key),
            ScreenMode::Goto => self.handle_goto_key(key),
            ScreenMode::Note => self.handle_note_key(key),
            ScreenMode::Search => self.handle_search_key(key),
            ScreenMode::Catalog => self.handle_catalog_key(key),
            ScreenMode::Upload => self.handle_upload_key(key),
            ScreenMode::Help => self.handle_help_key(key),
            ScreenMode::Rsvp => self.handle_rsvp_key(key),
        }
    }

    fn quit_cleanly(&mut self) {
        self.cancel_catalog_job();
        self.stop_upload_server();
        self.save_current_progress();
        self.save_config();
        self.should_quit = true;
    }

    fn handle_esc_short(&mut self) {
        match self.mode {
            ScreenMode::Library => {
                if self.lib_confirm_delete.take().is_some() {
                    return;
                }
                if self.book.is_some() {
                    self.clear_toast();
                    self.mode = ScreenMode::Reader;
                }
            }
            ScreenMode::Catalog => {
                if self.cat_busy {
                    self.cancel_catalog_job();
                    self.cat_typing = self.cat_results.is_empty();
                    self.cat_status = Some(if self.cat_typing {
                        "Cancelled. Edit query & Enter".to_string()
                    } else {
                        "Cancelled. Pick another or /:new".to_string()
                    });
                } else if !self.cat_typing {
                    self.cat_typing = true;
                    self.cat_status = Some("Type query & Enter (Esc:Library)".to_string());
                } else {
                    self.mode = ScreenMode::Library;
                }
            }
            ScreenMode::Upload => {
                self.stop_upload_server();
                self.refresh_library();
                self.mode = ScreenMode::Library;
            }
            ScreenMode::Reader => {
                self.save_current_progress();
                self.clear_toast();
                self.refresh_library();
                self.mode = ScreenMode::Library;
            }
            ScreenMode::Help => {
                self.mode = self.help_return_mode;
            }
            ScreenMode::QuickMenu
            | ScreenMode::Toc
            | ScreenMode::Bookmarks
            | ScreenMode::Goto
            | ScreenMode::Note
            | ScreenMode::Search => {
                self.mode = ScreenMode::Reader;
            }
            ScreenMode::Rsvp => {
                self.exit_rsvp();
            }
        }
    }

    fn handle_library_key(&mut self, key: KeyEvent) {
        if let Some(target) = self.lib_confirm_delete.clone() {
            match key.code {
                KeyCode::Char('y' | 'Y') | KeyCode::Enter => {
                    self.lib_confirm_delete = None;
                    self.delete_library_entry(&target);
                }
                KeyCode::Char('n' | 'N' | 'q' | 'z') | KeyCode::Left => {
                    self.lib_confirm_delete = None;
                }
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('Q') => {
                self.quit_cleanly();
            }
            KeyCode::Char('q') => {
                self.set_toast("Press Q or hold Esc (3s) to quit");
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                self.clear_toast();
                if !self.library.is_empty() {
                    self.lib_selected = (self.lib_selected + 1) % self.library.len();
                }
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                self.clear_toast();
                if !self.library.is_empty() {
                    self.lib_selected = self
                        .lib_selected
                        .checked_sub(1)
                        .unwrap_or(self.library.len() - 1);
                }
            }
            KeyCode::Char('z') | KeyCode::Left => {
                if self.book.is_some() {
                    self.clear_toast();
                    self.mode = ScreenMode::Reader;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'c' | '4') | KeyCode::Right => {
                if let Some(entry) = self.library.get(self.lib_selected).cloned() {
                    self.open_book(&entry.path);
                }
            }
            KeyCode::Char('d' | '6') | KeyCode::Backspace | KeyCode::Delete => {
                if let Some(entry) = self.library.get(self.lib_selected).cloned() {
                    if entry.protected {
                        self.set_toast("Help guide cannot be deleted");
                    } else {
                        self.lib_confirm_delete = Some(entry);
                    }
                }
            }
            KeyCode::Char('v' | '7') => {
                self.cycle_theme();
            }
            KeyCode::Char('s') => {
                self.config.sort_by_recent = !self.config.sort_by_recent;
                self.save_config();
                self.refresh_library();
                self.set_toast(if self.config.sort_by_recent {
                    "Sort: Recent"
                } else {
                    "Sort: A-Z"
                });
            }
            KeyCode::Char('u') => {
                self.start_upload_server();
            }
            KeyCode::Char('g' | '5') => {
                self.cat_query.clear();
                self.cat_typing = true;
                self.cat_results.clear();
                self.cat_selected = 0;
                self.cat_status = Some("Type query & press Enter".to_string());
                self.mode = ScreenMode::Catalog;
            }
            KeyCode::Char('R') => {
                self.refresh_library();
                self.set_toast("Library refreshed");
            }
            KeyCode::Char('?' | '8') => {
                self.help_scroll = 0;
                self.help_return_mode = ScreenMode::Library;
                self.mode = ScreenMode::Help;
            }
            _ => {}
        }
    }

    fn delete_library_entry(&mut self, entry: &LibraryEntry) {
        if entry.protected {
            return;
        }
        match std::fs::remove_file(&entry.path) {
            Ok(()) => {
                let key = entry.path.to_string_lossy().to_string();
                self.state.progress.remove(&key);
                self.state.bookmarks.remove(&key);
                if self.state.last_book.as_deref() == Some(key.as_str()) {
                    self.state.last_book = None;
                }
                if self.book.as_ref().is_some_and(|b| b.path == entry.path) {
                    self.book = None;
                    self.paginated = None;
                }
                self.save_state();
                self.refresh_library();
                self.set_toast(format!("Deleted '{}'", entry.name));
            }
            Err(e) => {
                self.set_toast(format!("Delete failed: {e}"));
            }
        }
    }

    fn handle_reader_key(&mut self, key: KeyEvent) {
        let total_pages = self.paginated.as_ref().map_or(1, |p| p.pages.len());

        match key.code {
            KeyCode::Char('Q') => {
                self.quit_cleanly();
            }
            KeyCode::Char('q') => {
                self.set_toast("Press Q or hold Esc (3s) to quit");
            }
            KeyCode::Char('l') => {
                self.save_current_progress();
                self.clear_toast();
                self.refresh_library();
                self.mode = ScreenMode::Library;
            }
            KeyCode::Enter | KeyCode::Char('o') => {
                self.menu_selected = 0;
                self.mode = ScreenMode::QuickMenu;
            }
            // Down / Right -> Forward
            KeyCode::Char(' ' | 'x' | 'c' | 'j' | 'n')
            | KeyCode::Down
            | KeyCode::Right
            | KeyCode::PageDown => {
                self.clear_toast();
                if self.current_page + 1 < total_pages {
                    self.current_page += 1;
                    self.state.pages_read = self.state.pages_read.saturating_add(1);
                    self.save_current_progress();
                }
            }
            // Up / Left -> Backward
            KeyCode::Char('f' | 'z' | 'k' | 'p')
            | KeyCode::Up
            | KeyCode::Left
            | KeyCode::PageUp => {
                self.clear_toast();
                if self.current_page > 0 {
                    self.current_page -= 1;
                    self.save_current_progress();
                }
            }
            KeyCode::Backspace => {
                self.jump_back();
            }
            KeyCode::Char(']') => {
                self.jump_chapter(1);
            }
            KeyCode::Char('[') => {
                self.jump_chapter(-1);
            }
            KeyCode::Char('g') | KeyCode::Home => {
                self.jump_to_page(0);
            }
            KeyCode::Char('G') | KeyCode::End => {
                self.jump_to_page(total_pages.saturating_sub(1));
            }
            KeyCode::Char(':') => {
                self.goto_buf.clear();
                self.mode = ScreenMode::Goto;
            }
            KeyCode::Char('v') => {
                self.cycle_theme();
            }
            KeyCode::Char('M') => {
                self.toggle_margins();
            }
            KeyCode::Char('P') => {
                self.toggle_compact_paragraphs();
            }
            KeyCode::Char('H') => {
                self.toggle_zen_mode();
            }
            KeyCode::Char('t' | '4') => {
                if let Some((ch, _, _)) = self.current_anchor() {
                    self.toc_selected = ch;
                }
                self.mode = ScreenMode::Toc;
            }
            KeyCode::Char('m' | '5') => {
                self.toggle_current_bookmark();
            }
            KeyCode::Char('N') => {
                self.note_buf.clear();
                self.mode = ScreenMode::Note;
            }
            KeyCode::Char('b') => {
                self.bm_selected = 0;
                self.mode = ScreenMode::Bookmarks;
            }
            KeyCode::Char('/' | '6') => {
                self.search_query.clear();
                self.search_typing = true;
                self.search_matches.clear();
                self.search_truncated = false;
                self.search_selected = 0;
                self.mode = ScreenMode::Search;
            }
            KeyCode::Char('?' | '8') => {
                self.help_scroll = 0;
                self.help_return_mode = ScreenMode::Reader;
                self.mode = ScreenMode::Help;
            }
            KeyCode::Char('r' | '7') => {
                self.enter_rsvp();
            }
            _ => {}
        }
    }

    fn toggle_margins(&mut self) {
        self.config.margin = (self.config.margin + 1) % 3;
        self.save_config();
        let anchor = self.current_anchor();
        self.repaginate(self.last_size.0, self.last_size.1, anchor);
        self.save_current_progress();
        self.set_toast(format!("Margins: {}", self.margin_label()));
    }

    fn toggle_compact_paragraphs(&mut self) {
        self.config.compact_paragraphs = !self.config.compact_paragraphs;
        self.save_config();
        let anchor = self.current_anchor();
        self.repaginate(self.last_size.0, self.last_size.1, anchor);
        self.save_current_progress();
        self.set_toast(if self.config.compact_paragraphs {
            "Paragraphs: Compact"
        } else {
            "Paragraphs: Relaxed"
        });
    }

    fn toggle_zen_mode(&mut self) {
        self.config.zen_mode = !self.config.zen_mode;
        self.save_config();
        let anchor = self.current_anchor();
        self.repaginate(self.last_size.0, self.last_size.1, anchor);
        self.save_current_progress();
        self.set_toast(if self.config.zen_mode {
            "Zen Mode: On"
        } else {
            "Zen Mode: Off"
        });
    }

    fn handle_quick_menu_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('z' | 'q' | 'o') | KeyCode::Left => {
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                self.menu_selected = (self.menu_selected + 1) % QUICK_MENU_COUNT;
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                self.menu_selected = self
                    .menu_selected
                    .checked_sub(1)
                    .unwrap_or(QUICK_MENU_COUNT - 1);
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'c') | KeyCode::Right => {
                match self.menu_selected {
                    0 => {
                        if let Some((ch, _, _)) = self.current_anchor() {
                            self.toc_selected = ch;
                        }
                        self.mode = ScreenMode::Toc;
                    }
                    1 => {
                        self.toggle_current_bookmark();
                        self.mode = ScreenMode::Reader;
                    }
                    2 => {
                        self.bm_selected = 0;
                        self.mode = ScreenMode::Bookmarks;
                    }
                    3 => {
                        self.goto_buf.clear();
                        self.mode = ScreenMode::Goto;
                    }
                    4 => {
                        self.search_query.clear();
                        self.search_typing = true;
                        self.search_matches.clear();
                        self.search_truncated = false;
                        self.search_selected = 0;
                        self.mode = ScreenMode::Search;
                    }
                    5 => {
                        self.note_buf.clear();
                        self.mode = ScreenMode::Note;
                    }
                    6 => {
                        self.enter_rsvp();
                    }
                    7 => self.toggle_margins(),
                    8 => self.toggle_compact_paragraphs(),
                    9 => self.toggle_zen_mode(),
                    10 => self.cycle_theme(),
                    11 => {
                        self.save_current_progress();
                        self.clear_toast();
                        self.refresh_library();
                        self.mode = ScreenMode::Library;
                    }
                    12 => self.quit_cleanly(),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn handle_goto_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
            self.goto_buf.clear();
            return;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        match key.code {
            KeyCode::Char('q' | 'z') | KeyCode::Left => {
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Enter => {
                self.apply_goto();
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Backspace => {
                self.goto_buf.pop();
            }
            KeyCode::Char(c) if (c.is_ascii_digit() || c == '%') && self.goto_buf.len() < 6 => {
                self.goto_buf.push(c);
            }
            _ => {}
        }
    }

    fn apply_goto(&mut self) {
        let total = self.paginated.as_ref().map_or(1, |p| p.pages.len().max(1));
        let raw = self.goto_buf.trim();
        if raw.is_empty() {
            return;
        }
        let target = if let Some(pct_str) = raw.strip_suffix('%') {
            if let Ok(pct) = pct_str.parse::<usize>() {
                let clamped_pct = pct.min(100);
                (clamped_pct * total.saturating_sub(1)) / 100
            } else {
                return;
            }
        } else if let Ok(pg) = raw.parse::<usize>() {
            pg.saturating_sub(1).min(total.saturating_sub(1))
        } else {
            return;
        };
        self.jump_to_page(target);
        self.set_toast(format!("Jumped to p.{}", self.current_page + 1));
    }

    fn jump_chapter(&mut self, delta: isize) {
        let Some(pag) = &self.paginated else {
            return;
        };
        let cur_ch = pag
            .pages
            .get(self.current_page)
            .map_or(0, |p| p.start_chapter);
        let target = (cur_ch as isize + delta)
            .clamp(0, pag.chapter_start_pages.len().saturating_sub(1) as isize)
            as usize;
        if let Some(&page) = pag.chapter_start_pages.get(target) {
            self.jump_to_page(page);
        }
    }

    fn toggle_current_bookmark(&mut self) {
        let (Some(book), Some(pag), Some((start, end_excl))) =
            (&self.book, &self.paginated, self.current_page_range())
        else {
            return;
        };
        let ch = start.0;
        let snippet = pag
            .pages
            .get(self.current_page)
            .and_then(|p| p.lines.iter().find(|l| !l.text.trim().is_empty()))
            .map_or_else(
                || format!("Ch {}", ch + 1),
                |l| l.text.trim().chars().take(26).collect::<String>(),
            );
        let label = format!("Ch {} · {}", ch + 1, snippet);
        let added = self
            .state
            .toggle_bookmark_in_range(&book.path, start, end_excl, label);
        self.save_state();
        self.set_toast(if added {
            "Bookmarked!"
        } else {
            "Bookmark removed"
        });
    }

    fn handle_bookmarks_key(&mut self, key: KeyEvent) {
        let count = self
            .book
            .as_ref()
            .map_or(0, |b| self.state.get_bookmarks(&b.path).len());

        match key.code {
            KeyCode::Char('b' | 'q' | 'z') | KeyCode::Left => {
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                if count > 0 {
                    self.bm_selected = (self.bm_selected + 1) % count;
                }
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                if count > 0 {
                    self.bm_selected = self.bm_selected.checked_sub(1).unwrap_or(count - 1);
                }
            }
            KeyCode::Char('m') => {
                self.toggle_current_bookmark();
                if let Some(book) = &self.book {
                    let new_count = self.state.get_bookmarks(&book.path).len();
                    if new_count == 0 {
                        self.bm_selected = 0;
                    } else if self.bm_selected >= new_count {
                        self.bm_selected = new_count - 1;
                    }
                }
            }
            KeyCode::Char('d') | KeyCode::Backspace | KeyCode::Delete => {
                if let Some(book) = &self.book {
                    self.state.remove_bookmark(&book.path, self.bm_selected);
                    self.save_state();
                    let new_count = self.state.get_bookmarks(&book.path).len();
                    if new_count == 0 {
                        self.bm_selected = 0;
                    } else if self.bm_selected >= new_count {
                        self.bm_selected = new_count - 1;
                    }
                }
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'c') | KeyCode::Right => {
                let target = if let (Some(book), Some(pag)) = (&self.book, &self.paginated) {
                    self.state
                        .get_bookmarks(&book.path)
                        .get(self.bm_selected)
                        .map(|bm| {
                            find_page_for_position(
                                &pag.pages,
                                bm.chapter,
                                bm.para,
                                bm.char_offset,
                            )
                        })
                } else {
                    None
                };
                if let Some(pg) = target {
                    self.jump_to_page(pg);
                }
                self.mode = ScreenMode::Reader;
            }
            _ => {}
        }
    }

    fn handle_catalog_key(&mut self, key: KeyEvent) {
        if self.cat_busy {
            return;
        }
        if self.cat_typing {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
                self.cat_query.clear();
                return;
            }
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                return;
            }
            match key.code {
                KeyCode::Enter => {
                    let query = self.cat_query.clone();
                    if query.trim().is_empty() {
                        return;
                    }
                    self.cat_busy = true;
                    self.cat_typing = false;
                    self.cat_results.clear();
                    self.cat_status = Some("Searching SE/PG (Esc to cancel)...".to_string());
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.cat_cancel = Some(Arc::clone(&cancel));
                    let (tx, rx) = mpsc::channel();
                    self.cat_search_rx = Some(rx);
                    std::thread::spawn(move || {
                        let _ = tx.send(search_catalog(&query, &cancel));
                    });
                }
                KeyCode::Backspace => {
                    self.cat_query.pop();
                }
                KeyCode::Char(c) => {
                    self.cat_query.push(c);
                }
                _ => {}
            }
            return;
        }

        match key.code {
            KeyCode::Char('/') => {
                self.cat_typing = true;
                self.cat_status = Some("Type query & press Enter".to_string());
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                if !self.cat_results.is_empty() {
                    self.cat_selected = (self.cat_selected + 1) % self.cat_results.len();
                }
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                if !self.cat_results.is_empty() {
                    self.cat_selected = self
                        .cat_selected
                        .checked_sub(1)
                        .unwrap_or(self.cat_results.len() - 1);
                }
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'c') | KeyCode::Right => {
                if let Some(book) = self.cat_results.get(self.cat_selected).cloned() {
                    let lib_dir = self.config.resolved_library_dir();
                    self.cat_busy = true;
                    self.cat_status = Some("Downloading EPUB (Esc:cancel)...".to_string());
                    let cancel = Arc::new(AtomicBool::new(false));
                    self.cat_cancel = Some(Arc::clone(&cancel));
                    let (tx, rx) = mpsc::channel();
                    self.cat_dl_rx = Some(rx);
                    std::thread::spawn(move || {
                        let _ = tx.send(download_book(&book, &lib_dir, &cancel));
                    });
                }
            }
            KeyCode::Char('q' | 'z') | KeyCode::Left => {
                self.mode = ScreenMode::Library;
            }
            _ => {}
        }
    }

    fn handle_upload_key(&mut self, key: KeyEvent) {
        if matches!(
            key.code,
            KeyCode::Char('q' | 'z' | 'u') | KeyCode::Left | KeyCode::Enter
        ) {
            self.stop_upload_server();
            self.refresh_library();
            self.mode = ScreenMode::Library;
        }
    }

    fn handle_note_key(&mut self, key: KeyEvent) {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
            self.note_buf.clear();
            return;
        }
        if key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return;
        }
        match key.code {
            KeyCode::Enter => {
                self.save_current_note();
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Backspace => {
                self.note_buf.pop();
            }
            KeyCode::Char(c) => {
                self.note_buf.push(c);
            }
            _ => {}
        }
    }

    fn save_current_note(&mut self) {
        use std::io::Write;
        let text = self.note_buf.trim();
        if text.is_empty() {
            return;
        }
        let Some(book) = &self.book else {
            return;
        };
        if !self.persist {
            self.set_toast("Saved note!");
            return;
        }
        let notes_dir = self.config.resolved_library_dir().join("Notes");
        let _ = std::fs::create_dir_all(&notes_dir);
        let safe_stem = book
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Book");
        let note_path = notes_dir.join(format!("{safe_stem}.md"));
        let (ch, _, _) = self.current_anchor().unwrap_or((0, 0, 0));
        let pct = self.current_pct();

        let needs_header = !note_path.exists();
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&note_path)
        {
            if needs_header {
                let _ = writeln!(file, "# Notes: {}\n", book.title);
            }
            let _ = writeln!(file, "- **Ch {} ({pct}%):** {text}", ch + 1);
            self.set_toast("Saved note!");
        }
    }

    fn handle_toc_key(&mut self, key: KeyEvent) {
        let ch_count = self.book.as_ref().map_or(0, |b| b.chapters.len());
        match key.code {
            KeyCode::Char('t' | 'q' | 'z') | KeyCode::Left => {
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                if ch_count > 0 {
                    self.toc_selected = (self.toc_selected + 1) % ch_count;
                }
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                if ch_count > 0 {
                    self.toc_selected = self.toc_selected.checked_sub(1).unwrap_or(ch_count - 1);
                }
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'c') | KeyCode::Right => {
                let target = self
                    .paginated
                    .as_ref()
                    .and_then(|p| p.chapter_start_pages.get(self.toc_selected))
                    .copied();
                if let Some(page) = target {
                    self.jump_to_page(page);
                }
                self.mode = ScreenMode::Reader;
            }
            _ => {}
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) {
        if self.search_typing {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
                self.search_query.clear();
                self.run_search();
                return;
            }
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
            {
                return;
            }
            match key.code {
                KeyCode::Enter => {
                    if self.search_matches.len() == 1 {
                        if let Some(&(page, _)) = self.search_matches.first() {
                            self.jump_to_page(page);
                            self.mode = ScreenMode::Reader;
                        }
                    } else if !self.search_matches.is_empty() {
                        self.search_typing = false;
                    } else {
                        self.run_search();
                    }
                }
                KeyCode::Down => {
                    if !self.search_matches.is_empty() {
                        self.search_selected =
                            (self.search_selected + 1) % self.search_matches.len();
                    }
                }
                KeyCode::Up => {
                    if !self.search_matches.is_empty() {
                        self.search_selected = self
                            .search_selected
                            .checked_sub(1)
                            .unwrap_or(self.search_matches.len() - 1);
                    }
                }
                KeyCode::Backspace => {
                    self.search_query.pop();
                    self.run_search();
                }
                KeyCode::Char(c) => {
                    self.search_query.push(c);
                    self.run_search();
                }
                _ => {}
            }
            return;
        }

        // Browse search results with diamond keys (f/x/c/z) or arrows!
        match key.code {
            KeyCode::Char('/') => {
                self.search_typing = true;
            }
            KeyCode::Char('z' | 'q') | KeyCode::Left => {
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                if !self.search_matches.is_empty() {
                    self.search_selected = (self.search_selected + 1) % self.search_matches.len();
                }
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                if !self.search_matches.is_empty() {
                    self.search_selected = self
                        .search_selected
                        .checked_sub(1)
                        .unwrap_or(self.search_matches.len() - 1);
                }
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'c') | KeyCode::Right => {
                if let Some(&(page, _)) = self.search_matches.get(self.search_selected) {
                    self.jump_to_page(page);
                    self.mode = ScreenMode::Reader;
                }
            }
            _ => {}
        }
    }

    fn run_search(&mut self) {
        self.search_selected = 0;
        let (Some(book), Some(pag)) = (&self.book, &self.paginated) else {
            self.search_matches.clear();
            self.search_truncated = false;
            return;
        };
        let (matches, truncated) = paragraph_search_matches(book, &pag.pages, &self.search_query, 50);
        self.search_matches = matches;
        self.search_truncated = truncated;
    }

    fn handle_help_key(&mut self, key: KeyEvent) {
        let max_scroll = HELP_LINE_COUNT.saturating_sub(1);
        match key.code {
            KeyCode::Char('?' | 'q' | ' ' | 'z') | KeyCode::Left => {
                self.mode = self.help_return_mode;
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                self.help_scroll = self.help_scroll.saturating_add(1).min(max_scroll);
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                self.help_scroll = self.help_scroll.saturating_sub(1);
            }
            _ => {}
        }
    }

    fn enter_rsvp(&mut self) {
        let Some(book) = &self.book else {
            return;
        };
        let (start_ch, start_para, start_char) = self.current_anchor().unwrap_or((0, 0, 0));
        self.rsvp_words.clear();
        let mut start_word_idx = 0usize;
        let mut found_start = false;

        for (ch_idx, chapter) in book.chapters.iter().enumerate() {
            for (p_idx, para) in chapter.paragraphs.iter().enumerate() {
                let mut offset = 0usize;
                for word in para.text.split_whitespace() {
                    if !found_start
                        && (ch_idx, p_idx, offset) >= (start_ch, start_para, start_char)
                    {
                        start_word_idx = self.rsvp_words.len();
                        found_start = true;
                    }
                    self.rsvp_words
                        .push((word.to_string(), ch_idx, p_idx, offset));
                    offset += word.chars().count() + 1;
                }
            }
        }

        if self.rsvp_words.is_empty() {
            return;
        }
        self.rsvp_idx = if found_start {
            start_word_idx.min(self.rsvp_words.len() - 1)
        } else {
            self.rsvp_words.len() - 1
        };
        self.rsvp_playing = true;
        self.rsvp_last_tick = Instant::now();
        self.mode = ScreenMode::Rsvp;
    }

    fn exit_rsvp(&mut self) {
        self.rsvp_playing = false;
        let target = if let (Some(&(_, ch, para, char_off)), Some(pag)) =
            (self.rsvp_words.get(self.rsvp_idx), &self.paginated)
        {
            Some(find_page_for_position(&pag.pages, ch, para, char_off))
        } else {
            None
        };
        if let Some(pg) = target {
            self.jump_to_page(pg);
        }
        self.save_config();
        self.mode = ScreenMode::Reader;
    }

    fn handle_rsvp_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('r' | 'q') => self.exit_rsvp(),
            KeyCode::Char(' ') => {
                self.rsvp_playing = !self.rsvp_playing;
                self.rsvp_last_tick = Instant::now();
            }
            KeyCode::Char('+' | '=' | 'f') | KeyCode::Up => {
                self.config.wpm = (self.config.wpm + 20).min(800);
                self.save_config();
            }
            KeyCode::Char('-' | 'x') | KeyCode::Down => {
                self.config.wpm = self.config.wpm.saturating_sub(20).max(80);
                self.save_config();
            }
            KeyCode::Left | KeyCode::Char('z' | 'b') => {
                self.rsvp_idx = self.rsvp_idx.saturating_sub(10);
            }
            KeyCode::Right | KeyCode::Char('c' | 'n') => {
                self.rsvp_idx =
                    (self.rsvp_idx + 10).min(self.rsvp_words.len().saturating_sub(1));
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{Book, Chapter, Paragraph};

    fn test_app_with_book() -> App {
        let mut app = App::new_in_memory(Config::default(), AppState::default());
        let book = Book {
            title: "Test Book".to_string(),
            path: PathBuf::from("/tmp/zread_test_book.epub"),
            chapters: vec![
                Chapter {
                    title: "Chapter One".to_string(),
                    paragraphs: (0..20)
                        .map(|i| {
                            Paragraph::body(format!(
                                "Paragraph {i} with enough words to wrap across lines."
                            ))
                        })
                        .collect(),
                },
                Chapter {
                    title: "Chapter Two".to_string(),
                    paragraphs: vec![Paragraph::body("Second chapter text.")],
                },
            ],
        };
        app.book = Some(book);
        app.last_size = (40, 12);
        app.repaginate(40, 12, None);
        app.mode = ScreenMode::Reader;
        app
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn release_esc(code: KeyCode) -> KeyEvent {
        KeyEvent {
            code,
            modifiers: KeyModifiers::NONE,
            kind: KeyEventKind::Release,
            state: crossterm::event::KeyEventState::NONE,
        }
    }

    #[test]
    fn keypad_navigation_and_overlays() {
        let mut app = test_app_with_book();
        assert_eq!(app.current_page, 0);

        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.current_page, 1);
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(app.current_page, 2);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.current_page, 1);
        app.handle_key(key(KeyCode::Char('f')));
        assert_eq!(app.current_page, 0);

        app.handle_key(key(KeyCode::Char('t')));
        assert_eq!(app.mode, ScreenMode::Toc);
        app.handle_key(key(KeyCode::Esc));
        app.handle_key(release_esc(KeyCode::Esc));
        assert_eq!(app.mode, ScreenMode::Reader);

        app.handle_key(key(KeyCode::Char('l')));
        assert_eq!(app.mode, ScreenMode::Library);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.mode, ScreenMode::Reader);
    }

    #[test]
    fn bookmarks_toggle_and_delete() {
        let mut app = test_app_with_book();
        app.handle_key(key(KeyCode::Char('c')));
        app.handle_key(key(KeyCode::Char('m')));
        assert!(app.is_current_page_bookmarked());
        assert_eq!(app.active_status_msg(), Some("Bookmarked!"));

        // Toggle off with second 'm'
        app.handle_key(key(KeyCode::Char('m')));
        assert!(!app.is_current_page_bookmarked());
        assert_eq!(app.active_status_msg(), Some("Bookmark removed"));

        // Re-add and delete from Bookmarks modal
        app.handle_key(key(KeyCode::Char('m')));
        app.handle_key(key(KeyCode::Char('b')));
        assert_eq!(app.mode, ScreenMode::Bookmarks);
        app.handle_key(key(KeyCode::Char('d')));
        assert_eq!(
            app.book
                .as_ref()
                .map_or(1, |b| app.state.get_bookmarks(&b.path).len()),
            0
        );
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.mode, ScreenMode::Reader);
    }

    #[test]
    fn esc_hold_and_capital_q_guard() {
        let mut app = test_app_with_book();
        // Lowercase 'q' should warn rather than accidentally quitting
        app.handle_key(key(KeyCode::Char('q')));
        assert!(!app.should_quit);
        assert!(app.active_status_msg().is_some());

        app.handle_key(key(KeyCode::Esc));
        assert!(!app.should_quit);
        app.esc_hold_start = Instant::now().checked_sub(Duration::from_millis(3100));
        app.esc_last_seen = Some(Instant::now());
        app.handle_key(key(KeyCode::Esc));
        assert!(app.should_quit);
    }

    #[test]
    fn delete_confirmation_and_protected_guard() {
        let mut app = App::new_in_memory(Config::default(), AppState::default());
        app.mode = ScreenMode::Library;
        app.library = vec![
            LibraryEntry {
                name: "Welcome".to_string(),
                ext: "MD".to_string(),
                path: PathBuf::from("/tmp/zread_nonexistent_welcome.md"),
                pct: None,
                last_opened: 0,
                protected: true,
            },
            LibraryEntry {
                name: "Removable".to_string(),
                ext: "EPUB".to_string(),
                path: PathBuf::from("/tmp/zread_nonexistent_book.epub"),
                pct: Some(25),
                last_opened: 100,
                protected: false,
            },
        ];
        app.lib_selected = 0;
        app.handle_key(key(KeyCode::Char('d')));
        assert!(app.lib_confirm_delete.is_none());

        app.lib_selected = 1;
        app.handle_key(key(KeyCode::Char('d')));
        assert!(app.lib_confirm_delete.is_some());

        app.handle_key(key(KeyCode::Char('n')));
        assert!(app.lib_confirm_delete.is_none());
    }

    #[test]
    fn quick_menu_goto_jump_history_search_and_rsvp() {
        let mut app = test_app_with_book();

        // Enter opens Quick Menu, z closes
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.mode, ScreenMode::QuickMenu);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.mode, ScreenMode::Reader);

        // Go-to percentage & Backspace jump-back history
        app.handle_key(key(KeyCode::Char(':')));
        assert_eq!(app.mode, ScreenMode::Goto);
        for c in "50%".chars() {
            app.handle_key(key(KeyCode::Char(c)));
        }
        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.mode, ScreenMode::Reader);
        assert!(app.current_page > 0);
        app.handle_key(key(KeyCode::Backspace));
        assert_eq!(app.current_page, 0);

        // Search in book with diamond browse mode
        app.handle_key(key(KeyCode::Char('/')));
        assert_eq!(app.mode, ScreenMode::Search);
        for ch in "Paragraph".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert!(app.search_matches.len() > 1);
        app.handle_key(key(KeyCode::Enter)); // switch to browse mode
        assert!(!app.search_typing);
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(app.search_selected, 1);
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.mode, ScreenMode::Reader);

        // RSVP mode updates config.wpm directly
        app.handle_key(key(KeyCode::Char('r')));
        assert_eq!(app.mode, ScreenMode::Rsvp);
        let orig_wpm = app.config.wpm;
        app.handle_key(key(KeyCode::Char('f')));
        assert_eq!(app.config.wpm, orig_wpm + 20);
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(app.config.wpm, orig_wpm);
        app.handle_key(key(KeyCode::Char('r')));
        assert_eq!(app.mode, ScreenMode::Reader);

        // Margins, compact paragraphs, zen mode, and Help from Library
        let old_margin = app.config.margin;
        app.handle_key(key(KeyCode::Char('M')));
        assert_ne!(app.config.margin, old_margin);
        let old_compact = app.config.compact_paragraphs;
        app.handle_key(key(KeyCode::Char('P')));
        assert_ne!(app.config.compact_paragraphs, old_compact);
        let old_zen = app.config.zen_mode;
        app.handle_key(key(KeyCode::Char('H')));
        assert_ne!(app.config.zen_mode, old_zen);

        app.handle_key(key(KeyCode::Char('?')));
        assert_eq!(app.mode, ScreenMode::Help);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.mode, ScreenMode::Reader);
    }

    #[test]
    fn quick_note_input_and_cancel() {
        let mut app = test_app_with_book();
        app.handle_key(key(KeyCode::Char('N')));
        assert_eq!(app.mode, ScreenMode::Note);
        for ch in "Good quote".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(app.note_buf, "Good quote");
        app.handle_key(key(KeyCode::Backspace));
        assert_eq!(app.note_buf, "Good quot");
        app.handle_key(key(KeyCode::Esc));
        app.handle_key(release_esc(KeyCode::Esc));
        assert_eq!(app.mode, ScreenMode::Reader);
    }

    #[test]
    fn ensure_layout_preserves_saved_sub_paragraph_position() {
        let mut app = App::new_in_memory(Config::default(), AppState::default());
        let long_para = (0..120)
            .map(|i| format!("token{i:02}"))
            .collect::<Vec<_>>()
            .join(" ");
        let book = Book {
            title: "Resume Test".to_string(),
            path: PathBuf::from("/tmp/zread_resume_test.epub"),
            chapters: vec![Chapter {
                title: "C1".to_string(),
                paragraphs: vec![Paragraph::body(long_para)],
            }],
        };
        app.book = Some(book);
        app.repaginate(40, 10, None);
        app.current_page = 3;
        let expected_anchor = app.current_anchor().unwrap_or((0, 0, 0));
        assert!(expected_anchor.2 > 0);
        let book_path = app
            .book
            .as_ref()
            .map_or_default(|b| b.path.clone());
        app.state.set_progress(
            &book_path,
            expected_anchor.0,
            expected_anchor.1,
            expected_anchor.2,
            30,
        );

        app.last_size = (0, 0);
        app.repaginate(40, 14, Some(expected_anchor));
        app.ensure_layout(40, 10);
        assert_eq!(app.current_page, 3);
        assert_eq!(app.current_anchor(), Some(expected_anchor));
    }
}

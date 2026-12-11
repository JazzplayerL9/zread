use crate::bigfont;
use crate::book::{peek_book_metadata, Book};
use crate::catalog::{download_book, search_catalog, CatalogBook};
use crate::config::Config;
use crate::dict::{lookup_word, DictEntry};
use crate::layout::{
    extract_page_words, find_page_for_position, paginate_book, paragraph_search_matches,
    PaginatedBook,
};
use crate::qr::QrCode;
use crate::state::{AppState, BookMeta};
use crate::theme::{theme_index_by_name, Theme, THEMES};
use crate::upload::{is_supported_book_ext, UploadEvent, UploadServer};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant, UNIX_EPOCH};

pub type Anchor = (usize, usize, usize);
pub const QUICK_MENU_COUNT: usize = 18;
pub const HELP_LINE_COUNT: usize = 40;
const ESC_SHORT_TIMEOUT_MS: u64 = 500;
const TOAST_DURATION_MS: u64 = 2500;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenMode {
    Library,
    Reader,
    QuickMenu,
    Toc,
    Bookmarks,
    Footnotes,
    Goto,
    Note,
    NotesView,
    Dict,
    Stats,
    Search,
    Catalog,
    Upload,
    Help,
    Rsvp,
}

#[derive(Debug, Clone)]
pub struct LibraryEntry {
    pub name: String,
    pub author: String,
    pub ext: String,
    pub path: PathBuf,
    pub is_dir: bool,
    pub is_parent: bool,
    pub pct: Option<u8>,
    pub finished: bool,
    pub last_opened: u64,
    pub protected: bool,
}

pub struct App {
    pub mode: ScreenMode,
    pub should_quit: bool,
    pub persist: bool,
    pub config: Config,
    pub state: AppState,

    // Library state
    pub library: Vec<LibraryEntry>,
    pub lib_subdir: Option<PathBuf>,
    pub lib_filter: String,
    pub lib_filtering: bool,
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
    pub jump_history: Vec<Anchor>,
    pub reading_last_tick: Instant,

    // Hands-free Auto-Page-Turn state
    pub auto_turn_active: bool,
    pub auto_turn_paused: bool,
    pub auto_turn_last: Instant,

    // Reader quick menu state
    pub menu_selected: usize,

    // Go-to page / percentage state
    pub goto_buf: String,

    // TOC state
    pub toc_selected: usize,

    // Help & Stats return state
    pub help_scroll: usize,
    pub help_return_mode: ScreenMode,
    pub stats_return_mode: ScreenMode,

    // Bookmarks state
    pub bm_selected: usize,

    // Footnotes popup state
    pub fn_scroll: usize,

    // Quick Note & Notes Viewer state
    pub note_buf: String,
    pub notes_lines: Vec<String>,
    pub notes_selected: usize,

    // Dictionary lookup state
    pub dict_words: Vec<String>,
    pub dict_selected: usize,
    pub dict_query: String,
    pub dict_typing: bool,
    pub dict_busy: bool,
    pub dict_result: Option<Result<DictEntry, String>>,
    pub dict_cancel: Option<Arc<AtomicBool>>,
    pub dict_rx: Option<Receiver<Result<DictEntry, String>>>,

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
    pub upload_qr: Option<QrCode>,
    pub upload_show_qr: bool,
    pub upload_log: Vec<String>,

    // RSVP speed-reader state: (word, chapter_idx, para_idx, char_offset)
    pub rsvp_words: Vec<(String, usize, usize, usize)>,
    pub rsvp_idx: usize,
    pub rsvp_playing: bool,
    pub rsvp_last_tick: Instant,
    pub rsvp_ramp_step: u8,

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
        } else if app.config.resume_last_book
            && let Some(last) = app.state.last_book.clone() {
                let raw_p = PathBuf::from(last);
                if raw_p.exists() {
                    let p = std::fs::canonicalize(&raw_p).unwrap_or(raw_p);
                    if let Some(pos) = app.library.iter().position(|e| e.path == p) {
                        app.lib_selected = pos;
                    }
                    app.open_book(&p);
                }
            }

        app
    }

    #[cfg(test)]
    pub fn new_in_memory(config: Config, state: AppState) -> Self {
        Self::build(config, state, false)
    }

    fn build(config: Config, state: AppState, persist: bool) -> Self {
        let now = Instant::now();
        Self {
            mode: ScreenMode::Library,
            should_quit: false,
            persist,
            config,
            state,
            library: Vec::new(),
            lib_subdir: None,
            lib_filter: String::new(),
            lib_filtering: false,
            lib_selected: 0,
            lib_confirm_delete: None,
            status_msg: None,
            status_msg_at: None,
            book: None,
            paginated: None,
            current_page: 0,
            last_size: (0, 0),
            jump_history: Vec::new(),
            reading_last_tick: now,
            auto_turn_active: false,
            auto_turn_paused: false,
            auto_turn_last: now,
            menu_selected: 0,
            goto_buf: String::new(),
            toc_selected: 0,
            help_scroll: 0,
            help_return_mode: ScreenMode::Reader,
            stats_return_mode: ScreenMode::Reader,
            bm_selected: 0,
            fn_scroll: 0,
            note_buf: String::new(),
            notes_lines: Vec::new(),
            notes_selected: 0,
            dict_words: Vec::new(),
            dict_selected: 0,
            dict_query: String::new(),
            dict_typing: false,
            dict_busy: false,
            dict_result: None,
            dict_cancel: None,
            dict_rx: None,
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
            upload_qr: None,
            upload_show_qr: true,
            upload_log: Vec::new(),
            rsvp_words: Vec::new(),
            rsvp_idx: 0,
            rsvp_playing: false,
            rsvp_last_tick: now,
            rsvp_ramp_step: 0,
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
        if let Some(at) = self.status_msg_at
            && at.elapsed() > Duration::from_millis(TOAST_DURATION_MS) {
                return None;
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

    pub fn current_page_footnotes(&self) -> Vec<(String, String)> {
        let (Some(book), Some(pag)) = (&self.book, &self.paginated) else {
            return Vec::new();
        };
        let Some(page) = pag.pages.get(self.current_page) else {
            return Vec::new();
        };
        page.footnotes
            .iter()
            .filter_map(|id| book.footnotes.get(id).map(|txt| (id.clone(), txt.clone())))
            .collect()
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

    pub fn chapter_minutes_left(&self) -> usize {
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
        let words: usize = pag
            .pages
            .get(self.current_page..next_ch_start)
            .unwrap_or_default()
            .iter()
            .map(|p| p.word_count)
            .sum();
        if words == 0 {
            0
        } else {
            words.div_ceil(usize::from(self.config.wpm.max(60)))
        }
    }

    pub fn book_minutes_left(&self) -> usize {
        let Some(pag) = &self.paginated else {
            return 0;
        };
        let words: usize = pag
            .pages
            .get(self.current_page..)
            .unwrap_or_default()
            .iter()
            .map(|p| p.word_count)
            .sum();
        if words == 0 {
            0
        } else {
            words.div_ceil(usize::from(self.config.wpm.max(60)))
        }
    }

    pub fn auto_turn_remaining_secs(&self) -> u64 {
        let total = u64::from(self.config.auto_turn_secs.max(3));
        let elapsed = self.auto_turn_last.elapsed().as_secs();
        total.saturating_sub(elapsed)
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
                    Put `.epub`, `.fb2`, `.html`, `.md`, or `.txt` files into `~/Books` (or press `u` in Library for the Wi-Fi portal with QR code).\n\n\
                    # Cardputer Controls\n\n\
                    - Keypad `c` / `x` (Right / Down) or `Space` turn pages forward.\n\
                    - Keypad `z` / `f` (Left / Up) turn pages backward.\n\
                    - Press `Enter` in a book for the **Reader Quick Menu** (TOC, bookmarks, footnotes, dictionary, auto-turn, notes, stats, settings).\n\
                    - Press `?` anywhere for full controls, or hold `Esc` for 3 seconds to quit.\n",
                );
            }
        }

        let mut meta_dirty = false;
        if let Some(subdir) = self.lib_subdir.clone() {
            self.library.push(LibraryEntry {
                name: "..".to_string(),
                author: "Parent folder".to_string(),
                ext: "DIR".to_string(),
                path: subdir
                    .parent()
                    .map_or_else(|| books_dir.clone(), Path::to_path_buf),
                is_dir: true,
                is_parent: true,
                pct: None,
                finished: false,
                last_opened: u64::MAX,
                protected: true,
            });
            self.scan_dir(&subdir, true, &mut meta_dirty);
        } else {
            let primary = self.config.resolved_library_dir();
            for dir in self.config.resolved_scan_dirs() {
                let include_subdirs = dir == primary;
                self.scan_dir(&dir, include_subdirs, &mut meta_dirty);
            }
        }

        if meta_dirty {
            self.save_state();
        }

        let filter = self.lib_filter.trim().to_ascii_lowercase();
        if !filter.is_empty() {
            self.library.retain(|e| {
                e.is_parent
                    || e.name.to_ascii_lowercase().contains(&filter)
                    || e.author.to_ascii_lowercase().contains(&filter)
            });
        }

        if self.config.hide_finished {
            self.library.retain(|e| e.is_dir || !e.finished);
        }

        let sort_recent = self.config.sort_by_recent;
        self.library.sort_by(|a, b| {
            b.is_parent
                .cmp(&a.is_parent)
                .then_with(|| b.is_dir.cmp(&a.is_dir))
                .then_with(|| {
                    if sort_recent {
                        b.last_opened.cmp(&a.last_opened)
                    } else {
                        std::cmp::Ordering::Equal
                    }
                })
                .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        });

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

    fn scan_dir(&mut self, dir: &Path, include_subdirs: bool, meta_dirty: &mut bool) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let raw_path = entry.path();
            let file_name = raw_path
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_string();
            if file_name.starts_with('.') {
                continue;
            }
            if raw_path.is_dir() {
                if include_subdirs && file_name != "Notes" {
                    let path = std::fs::canonicalize(&raw_path).unwrap_or(raw_path);
                    if !self.library.iter().any(|e| e.path == path) {
                        self.library.push(LibraryEntry {
                            name: file_name.replace('_', " "),
                            author: "Folder".to_string(),
                            ext: "DIR".to_string(),
                            path,
                            is_dir: true,
                            is_parent: false,
                            pct: None,
                            finished: false,
                            last_opened: 0,
                            protected: true,
                        });
                    }
                }
                continue;
            }
            let ext = raw_path
                .extension()
                .and_then(|e| e.to_str())
                .map_or_default(str::to_ascii_lowercase);
            if !is_supported_book_ext(&ext) {
                continue;
            }
            let path = std::fs::canonicalize(&raw_path).unwrap_or(raw_path);
            if self.library.iter().any(|e| e.path == path) {
                continue;
            }
            let key = path.to_string_lossy().to_string();
            let mtime = entry
                .metadata()
                .ok()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs());

            let (name, author) = if let Some(cached) = self.state.metadata.get(&key) {
                if cached.mtime == mtime && !cached.title.is_empty() {
                    (cached.title.clone(), cached.author.clone())
                } else {
                    let (t, a) = peek_book_metadata(&path);
                    self.state.metadata.insert(
                        key.clone(),
                        BookMeta {
                            title: t.clone(),
                            author: a.clone(),
                            mtime,
                        },
                    );
                    *meta_dirty = true;
                    (t, a)
                }
            } else {
                let (t, a) = peek_book_metadata(&path);
                self.state.metadata.insert(
                    key.clone(),
                    BookMeta {
                        title: t.clone(),
                        author: a.clone(),
                        mtime,
                    },
                );
                *meta_dirty = true;
                (t, a)
            };

            let prog = self.state.progress.get(&key);
            let pct = prog.map(|p| p.pct);
            let last_opened = prog.map_or(0, |p| p.last_opened);
            let finished = self.state.is_finished(&path);
            let protected = matches!(
                file_name.as_str(),
                "Welcome.md" | "Cardputer_Zero_Field_Guide.epub"
            );
            self.library.push(LibraryEntry {
                name,
                author,
                ext: ext.to_uppercase(),
                path,
                is_dir: false,
                is_parent: false,
                pct,
                finished,
                last_opened,
                protected,
            });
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
                self.auto_turn_active = false;
                self.auto_turn_paused = false;
                self.reading_last_tick = Instant::now();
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

    pub fn current_anchor(&self) -> Option<Anchor> {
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

    fn repaginate(&mut self, width: u16, height: u16, anchor: Option<Anchor>) {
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
        let cur = self.rsvp_words.get(self.rsvp_idx);
        let next = self.rsvp_words.get(self.rsvp_idx + 1);
        let word = cur.map_or("", |(w, _, _, _)| w.as_str());
        let core_len = word.chars().filter(|c| c.is_alphanumeric()).count();

        let mut word_pct: u64 = match core_len {
            0..=2 => 85,
            3 => 92,
            4..=6 => 100,
            7..=9 => 112,
            10..=12 => 125,
            _ => 140,
        };
        if word.chars().any(|c| c.is_ascii_digit()) {
            word_pct += 15;
        }

        let (is_chapter_end, is_para_end, is_split_continuation) = match (cur, next) {
            (Some(c), Some(n)) => (
                c.1 != n.1,
                c.1 == n.1 && c.2 != n.2,
                c.1 == n.1 && c.2 == n.2 && c.3 == n.3,
            ),
            _ => (false, false, false),
        };

        if is_chapter_end {
            word_pct = word_pct.max(280);
        } else if is_para_end {
            word_pct = word_pct.max(220);
        } else if rsvp_ends_sentence(word) {
            word_pct = word_pct.max(185);
        } else if rsvp_ends_clause(word, is_split_continuation) {
            word_pct = word_pct.max(135);
        } else if is_split_continuation {
            word_pct = word_pct.max(115);
        }

        let ramp_pct: u64 = match self.rsvp_ramp_step {
            0 => 170,
            1 => 135,
            2 => 112,
            _ => 100,
        };
        let total_pct = (word_pct * ramp_pct / 100).min(320);
        Duration::from_millis((base_ms * total_pct) / 100)
    }

    pub fn rsvp_poll_timeout(&self) -> Duration {
        self.rsvp_current_interval()
            .saturating_sub(self.rsvp_last_tick.elapsed())
            .min(Duration::from_millis(16))
    }

    pub fn start_upload_server(&mut self) {
        self.stop_upload_server();
        self.upload_log.clear();
        self.upload_qr = None;
        match UploadServer::start(self.config.resolved_library_dir(), Config::config_path()) {
            Ok(server) => {
                self.upload_qr = QrCode::encode(&server.url);
                self.upload_show_qr = self.upload_qr.is_some();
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

    fn cancel_dict_job(&mut self) {
        if let Some(flag) = self.dict_cancel.take() {
            flag.store(true, Ordering::Relaxed);
        }
        self.dict_busy = false;
        self.dict_rx = None;
    }

    fn start_dict_lookup(&mut self, word: String) {
        self.cancel_dict_job();
        if word.trim().is_empty() {
            return;
        }
        self.dict_busy = true;
        self.dict_result = None;
        let cancel = Arc::new(AtomicBool::new(false));
        self.dict_cancel = Some(Arc::clone(&cancel));
        let (tx, rx) = mpsc::channel();
        self.dict_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(lookup_word(&word, &cancel));
        });
    }

    fn note_file_path(&self) -> Option<PathBuf> {
        let book = self.book.as_ref()?;
        let safe_stem = book
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Book");
        Some(
            self.config
                .resolved_library_dir()
                .join("Notes")
                .join(format!("{safe_stem}.md")),
        )
    }

    fn open_notes_viewer(&mut self) {
        self.notes_lines.clear();
        self.notes_selected = 0;
        if let Some(path) = self.note_file_path()
            && let Ok(raw) = std::fs::read_to_string(&path) {
                for line in raw.lines() {
                    let trimmed = line.trim();
                    if let Some(item) = trimmed.strip_prefix("- ") {
                        self.notes_lines.push(item.to_string());
                    }
                }
            }
        self.mode = ScreenMode::NotesView;
    }

    fn delete_selected_note_line(&mut self) {
        if self.notes_selected >= self.notes_lines.len() {
            return;
        }
        self.notes_lines.remove(self.notes_selected);
        if !self.notes_lines.is_empty() && self.notes_selected >= self.notes_lines.len() {
            self.notes_selected = self.notes_lines.len() - 1;
        } else if self.notes_lines.is_empty() {
            self.notes_selected = 0;
        }
        if !self.persist {
            return;
        }
        if let (Some(book), Some(path)) = (&self.book, self.note_file_path()) {
            let mut content = format!("# Notes: {}\n\n", book.title);
            for line in &self.notes_lines {
                content.push_str("- ");
                content.push_str(line);
                content.push('\n');
            }
            let _ = std::fs::write(&path, content);
        }
    }

    fn open_dictionary(&mut self) {
        self.cancel_dict_job();
        self.dict_words = self
            .paginated
            .as_ref()
            .and_then(|p| p.pages.get(self.current_page))
            .map_or_default(extract_page_words);
        self.dict_selected = 0;
        self.dict_query.clear();
        self.dict_typing = self.dict_words.is_empty();
        self.dict_result = None;
        self.mode = ScreenMode::Dict;
    }

    fn open_footnotes(&mut self) {
        let fns = self.current_page_footnotes();
        if fns.is_empty() {
            self.set_toast("No footnotes on this page");
            return;
        }
        self.fn_scroll = 0;
        self.mode = ScreenMode::Footnotes;
    }

    fn toggle_auto_turn(&mut self) {
        self.auto_turn_active = !self.auto_turn_active;
        self.auto_turn_paused = false;
        self.auto_turn_last = Instant::now();
        self.set_toast(if self.auto_turn_active {
            format!("Auto-turn ON ({}s)", self.config.auto_turn_secs)
        } else {
            "Auto-turn OFF".to_string()
        });
    }

    pub fn tick(&mut self) -> bool {
        let mut redraw = false;

        // Track reading time in 15-second increments while actively reading.
        if matches!(self.mode, ScreenMode::Reader | ScreenMode::Rsvp) {
            let elapsed = self.reading_last_tick.elapsed().as_secs();
            if elapsed >= 15 {
                let capped = elapsed.min(60);
                self.state.stats.record_activity(0, capped);
                self.save_state();
                self.reading_last_tick = Instant::now();
            }
        } else {
            self.reading_last_tick = Instant::now();
        }

        // Hands-free Auto-Page-Turn
        if self.mode == ScreenMode::Reader && self.auto_turn_active && !self.auto_turn_paused {
            let interval = Duration::from_secs(u64::from(self.config.auto_turn_secs.max(3)));
            if self.auto_turn_last.elapsed() >= interval {
                self.auto_turn_last = Instant::now();
                let total_pages = self.paginated.as_ref().map_or(1, |p| p.pages.len());
                if self.current_page + 1 < total_pages {
                    self.current_page += 1;
                    self.state.pages_read = self.state.pages_read.saturating_add(1);
                    self.state.stats.record_activity(1, 0);
                    self.save_current_progress();
                } else {
                    self.auto_turn_active = false;
                    self.set_toast("Reached end of book");
                }
                redraw = true;
            } else if self.auto_turn_last.elapsed().subsec_millis() < 150 {
                redraw = true;
            }
        }

        if let Some(at) = self.status_msg_at
            && at.elapsed() > Duration::from_millis(TOAST_DURATION_MS) {
                self.status_msg = None;
                self.status_msg_at = None;
                redraw = true;
            }

        if let Some(last) = self.esc_last_seen
            && last.elapsed() > Duration::from_millis(ESC_SHORT_TIMEOUT_MS) {
                self.esc_hold_start = None;
                self.esc_last_seen = None;
                self.handle_esc_short();
                redraw = true;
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
                        self.state.metadata.remove(&key);
                        self.state.finished.remove(&key);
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
                    UploadEvent::ConfigUpdated(cfg) => {
                        self.config = *cfg;
                        if self.book.is_some() && self.last_size != (0, 0) {
                            let anchor = self.current_anchor();
                            self.repaginate(self.last_size.0, self.last_size.1, anchor);
                        }
                        "Settings updated from browser".to_string()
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

        if let Some(rx) = &self.dict_rx
            && let Ok(res) = rx.try_recv() {
                self.dict_busy = false;
                self.dict_rx = None;
                self.dict_cancel = None;
                self.dict_result = Some(res);
                redraw = true;
            }

        if let Some(rx) = &self.cat_search_rx
            && let Ok(res) = rx.try_recv() {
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

        if let Some(rx) = &self.cat_dl_rx
            && let Ok(res) = rx.try_recv() {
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

        if self.mode == ScreenMode::Rsvp && self.rsvp_playing {
            let interval = self.rsvp_current_interval();
            if self.rsvp_last_tick.elapsed() >= interval {
                let now = Instant::now();
                let next = self.rsvp_last_tick.checked_add(interval).unwrap_or(now);
                self.rsvp_last_tick = if now.saturating_duration_since(next) >= interval {
                    now
                } else {
                    next
                };
                if self.rsvp_idx + 1 < self.rsvp_words.len() {
                    self.rsvp_idx += 1;
                    self.rsvp_ramp_step = self.rsvp_ramp_step.saturating_add(1).min(3);
                } else {
                    self.rsvp_playing = false;
                }
                redraw = true;
            }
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
                if let Some(start) = self.esc_hold_start
                    && start.elapsed()
                        >= Duration::from_millis(self.config.esc_quit_hold_ms.max(500))
                    {
                        self.quit_cleanly();
                    }
            }
            return;
        }

        self.esc_hold_start = None;
        self.esc_last_seen = None;

        match self.mode {
            ScreenMode::Library => self.handle_library_key(key),
            ScreenMode::Reader => self.handle_reader_key(key),
            ScreenMode::QuickMenu => self.handle_quick_menu_key(key),
            ScreenMode::Toc => self.handle_toc_key(key),
            ScreenMode::Bookmarks => self.handle_bookmarks_key(key),
            ScreenMode::Footnotes => self.handle_footnotes_key(key),
            ScreenMode::Goto => self.handle_goto_key(key),
            ScreenMode::Note => self.handle_note_key(key),
            ScreenMode::NotesView => self.handle_notes_view_key(key),
            ScreenMode::Dict => self.handle_dict_key(key),
            ScreenMode::Stats => self.handle_stats_key(key),
            ScreenMode::Search => self.handle_search_key(key),
            ScreenMode::Catalog => self.handle_catalog_key(key),
            ScreenMode::Upload => self.handle_upload_key(key),
            ScreenMode::Help => self.handle_help_key(key),
            ScreenMode::Rsvp => self.handle_rsvp_key(key),
        }
    }

    fn quit_cleanly(&mut self) {
        self.cancel_catalog_job();
        self.cancel_dict_job();
        self.stop_upload_server();
        self.save_current_progress();
        self.save_config();
        self.should_quit = true;
    }

    fn handle_esc_short(&mut self) {
        match self.mode {
            ScreenMode::Library => {
                if self.lib_filtering {
                    self.lib_filtering = false;
                    self.lib_filter.clear();
                    self.refresh_library();
                    return;
                }
                if !self.lib_filter.is_empty() {
                    self.lib_filter.clear();
                    self.refresh_library();
                    return;
                }
                if self.lib_confirm_delete.take().is_some() {
                    return;
                }
                if self.lib_subdir.is_some() {
                    self.leave_subdir();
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
            ScreenMode::Dict => {
                if self.dict_busy {
                    self.cancel_dict_job();
                } else if self.dict_result.is_some() {
                    self.dict_result = None;
                } else if self.dict_typing && !self.dict_words.is_empty() {
                    self.dict_typing = false;
                } else {
                    self.mode = ScreenMode::Reader;
                }
            }
            ScreenMode::Upload => {
                self.stop_upload_server();
                self.refresh_library();
                self.mode = ScreenMode::Library;
            }
            ScreenMode::Reader => {
                self.auto_turn_active = false;
                self.save_current_progress();
                self.clear_toast();
                self.refresh_library();
                self.mode = ScreenMode::Library;
            }
            ScreenMode::Help => {
                self.mode = self.help_return_mode;
            }
            ScreenMode::Stats => {
                self.mode = self.stats_return_mode;
            }
            ScreenMode::QuickMenu
            | ScreenMode::Toc
            | ScreenMode::Bookmarks
            | ScreenMode::Footnotes
            | ScreenMode::Goto
            | ScreenMode::Note
            | ScreenMode::NotesView
            | ScreenMode::Search => {
                self.mode = ScreenMode::Reader;
            }
            ScreenMode::Rsvp => {
                self.exit_rsvp();
            }
        }
    }

    fn leave_subdir(&mut self) {
        let root = std::fs::canonicalize(self.config.resolved_library_dir())
            .unwrap_or_else(|_| self.config.resolved_library_dir());
        if let Some(cur) = &self.lib_subdir {
            let parent = cur.parent().map(Path::to_path_buf);
            if parent.as_deref() == Some(root.as_path()) || parent.is_none() {
                self.lib_subdir = None;
            } else {
                self.lib_subdir = parent;
            }
        }
        self.lib_selected = 0;
        self.refresh_library();
    }

    fn handle_library_key(&mut self, key: KeyEvent) {
        if self.lib_filtering {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
                self.lib_filter.clear();
                self.refresh_library();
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
                    self.lib_filtering = false;
                }
                KeyCode::Backspace => {
                    self.lib_filter.pop();
                    self.refresh_library();
                }
                KeyCode::Char(c) => {
                    self.lib_filter.push(c);
                    self.refresh_library();
                }
                _ => {}
            }
            return;
        }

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
            KeyCode::Char('/') => {
                self.lib_filtering = true;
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
                if self.lib_subdir.is_some() {
                    self.leave_subdir();
                } else if !self.lib_filter.is_empty() {
                    self.lib_filter.clear();
                    self.refresh_library();
                } else if self.book.is_some() {
                    self.clear_toast();
                    self.mode = ScreenMode::Reader;
                }
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'c' | '4') | KeyCode::Right => {
                if let Some(entry) = self.library.get(self.lib_selected).cloned() {
                    if entry.is_parent {
                        self.leave_subdir();
                    } else if entry.is_dir {
                        self.lib_subdir = Some(entry.path);
                        self.lib_selected = 0;
                        self.refresh_library();
                    } else {
                        self.open_book(&entry.path);
                    }
                }
            }
            KeyCode::Char('F') => {
                if let Some(entry) = self.library.get(self.lib_selected).cloned()
                    && !entry.is_dir {
                        let done = self.state.toggle_finished(&entry.path);
                        self.save_state();
                        self.refresh_library();
                        self.set_toast(if done {
                            "Marked finished"
                        } else {
                            "Marked unread"
                        });
                    }
            }
            KeyCode::Char('h') => {
                self.config.hide_finished = !self.config.hide_finished;
                self.save_config();
                self.refresh_library();
                self.set_toast(if self.config.hide_finished {
                    "Hiding finished books"
                } else {
                    "Showing all books"
                });
            }
            KeyCode::Char('i') => {
                self.stats_return_mode = ScreenMode::Library;
                self.mode = ScreenMode::Stats;
            }
            KeyCode::Char('d' | '6') | KeyCode::Backspace | KeyCode::Delete => {
                if let Some(entry) = self.library.get(self.lib_selected).cloned() {
                    if entry.is_dir {
                        self.set_toast("Cannot delete folder here");
                    } else if entry.protected {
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
        if entry.protected || entry.is_dir {
            return;
        }
        match std::fs::remove_file(&entry.path) {
            Ok(()) => {
                let key = entry.path.to_string_lossy().to_string();
                self.state.progress.remove(&key);
                self.state.bookmarks.remove(&key);
                self.state.metadata.remove(&key);
                self.state.finished.remove(&key);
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

        if self.auto_turn_active {
            match key.code {
                KeyCode::Char(' ') => {
                    self.auto_turn_paused = !self.auto_turn_paused;
                    self.auto_turn_last = Instant::now();
                    self.set_toast(if self.auto_turn_paused {
                        "Auto-turn paused"
                    } else {
                        "Auto-turn resumed"
                    });
                    return;
                }
                KeyCode::Char('+' | '=') => {
                    self.config.auto_turn_secs =
                        self.config.auto_turn_secs.saturating_add(2).min(120);
                    self.save_config();
                    self.set_toast(format!("Auto-turn: {}s", self.config.auto_turn_secs));
                    return;
                }
                KeyCode::Char('-') => {
                    self.config.auto_turn_secs =
                        self.config.auto_turn_secs.saturating_sub(2).max(3);
                    self.save_config();
                    self.set_toast(format!("Auto-turn: {}s", self.config.auto_turn_secs));
                    return;
                }
                _ => {}
            }
        }

        match key.code {
            KeyCode::Char('Q') => {
                self.quit_cleanly();
            }
            KeyCode::Char('q') => {
                self.set_toast("Press Q or hold Esc (3s) to quit");
            }
            KeyCode::Char('l') => {
                self.auto_turn_active = false;
                self.save_current_progress();
                self.clear_toast();
                self.refresh_library();
                self.mode = ScreenMode::Library;
            }
            KeyCode::Enter | KeyCode::Char('o') => {
                self.menu_selected = 0;
                self.mode = ScreenMode::QuickMenu;
            }
            KeyCode::Char('A') => {
                self.toggle_auto_turn();
            }
            KeyCode::Char('F') => {
                self.open_footnotes();
            }
            KeyCode::Char('D') => {
                self.open_dictionary();
            }
            KeyCode::Char('i') => {
                self.stats_return_mode = ScreenMode::Reader;
                self.mode = ScreenMode::Stats;
            }
            KeyCode::Char(' ' | 'x' | 'c' | 'j' | 'n')
            | KeyCode::Down
            | KeyCode::Right
            | KeyCode::PageDown => {
                self.clear_toast();
                self.auto_turn_last = Instant::now();
                if self.current_page + 1 < total_pages {
                    self.current_page += 1;
                    self.state.pages_read = self.state.pages_read.saturating_add(1);
                    self.state.stats.record_activity(1, 0);
                    self.save_current_progress();
                }
            }
            KeyCode::Char('f' | 'z' | 'k' | 'p')
            | KeyCode::Up
            | KeyCode::Left
            | KeyCode::PageUp => {
                self.clear_toast();
                self.auto_turn_last = Instant::now();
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
                        self.open_footnotes();
                    }
                    4 => {
                        self.goto_buf.clear();
                        self.mode = ScreenMode::Goto;
                    }
                    5 => {
                        self.search_query.clear();
                        self.search_typing = true;
                        self.search_matches.clear();
                        self.search_truncated = false;
                        self.search_selected = 0;
                        self.mode = ScreenMode::Search;
                    }
                    6 => {
                        self.open_dictionary();
                    }
                    7 => {
                        self.note_buf.clear();
                        self.mode = ScreenMode::Note;
                    }
                    8 => {
                        self.open_notes_viewer();
                    }
                    9 => {
                        self.enter_rsvp();
                    }
                    10 => {
                        self.toggle_auto_turn();
                    }
                    11 => {
                        self.stats_return_mode = ScreenMode::Reader;
                        self.mode = ScreenMode::Stats;
                    }
                    12 => self.toggle_margins(),
                    13 => self.toggle_compact_paragraphs(),
                    14 => self.toggle_zen_mode(),
                    15 => self.cycle_theme(),
                    16 => {
                        self.auto_turn_active = false;
                        self.save_current_progress();
                        self.clear_toast();
                        self.refresh_library();
                        self.mode = ScreenMode::Library;
                    }
                    17 => self.quit_cleanly(),
                    _ => {}
                }
            }
            _ => {}
        }
    }

    fn handle_footnotes_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('F' | 'q' | 'z' | ' ') | KeyCode::Left => {
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                self.fn_scroll = self.fn_scroll.saturating_add(1);
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                self.fn_scroll = self.fn_scroll.saturating_sub(1);
            }
            _ => {}
        }
    }

    fn handle_notes_view_key(&mut self, key: KeyEvent) {
        let count = self.notes_lines.len();
        match key.code {
            KeyCode::Char('q' | 'z') | KeyCode::Left => {
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Char('n' | 'N') => {
                self.note_buf.clear();
                self.mode = ScreenMode::Note;
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                if count > 0 {
                    self.notes_selected = (self.notes_selected + 1) % count;
                }
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                if count > 0 {
                    self.notes_selected =
                        self.notes_selected.checked_sub(1).unwrap_or(count - 1);
                }
            }
            KeyCode::Char('d') | KeyCode::Backspace | KeyCode::Delete => {
                self.delete_selected_note_line();
            }
            _ => {}
        }
    }

    fn handle_dict_key(&mut self, key: KeyEvent) {
        if self.dict_busy {
            return;
        }
        if self.dict_result.is_some() {
            if matches!(
                key.code,
                KeyCode::Char('z' | 'q' | ' ') | KeyCode::Left | KeyCode::Enter
            ) {
                self.dict_result = None;
            }
            return;
        }
        if self.dict_typing {
            if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('u') {
                self.dict_query.clear();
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
                    let q = self.dict_query.clone();
                    if !q.trim().is_empty() {
                        self.start_dict_lookup(q);
                    }
                }
                KeyCode::Backspace => {
                    self.dict_query.pop();
                }
                KeyCode::Char(c)
                    if (c.is_alphabetic() || c == '-' || c == '\'') && self.dict_query.len() < 32 =>
                {
                    self.dict_query.push(c);
                }
                _ => {}
            }
            return;
        }

        let count = self.dict_words.len();
        match key.code {
            KeyCode::Char('z' | 'q' | 'D') | KeyCode::Left => {
                self.mode = ScreenMode::Reader;
            }
            KeyCode::Char('/') => {
                self.dict_query.clear();
                self.dict_typing = true;
            }
            KeyCode::Char('x' | 'j') | KeyCode::Down => {
                if count > 0 {
                    self.dict_selected = (self.dict_selected + 1) % count;
                }
            }
            KeyCode::Char('f' | 'k') | KeyCode::Up => {
                if count > 0 {
                    self.dict_selected = self.dict_selected.checked_sub(1).unwrap_or(count - 1);
                }
            }
            KeyCode::Enter | KeyCode::Char(' ' | 'c') | KeyCode::Right => {
                if let Some(word) = self.dict_words.get(self.dict_selected).cloned() {
                    self.start_dict_lookup(word);
                }
            }
            _ => {}
        }
    }

    fn handle_stats_key(&mut self, key: KeyEvent) {
        if matches!(
            key.code,
            KeyCode::Char('i' | 'q' | 'z' | ' ') | KeyCode::Left | KeyCode::Enter
        ) {
            self.mode = self.stats_return_mode;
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
        match key.code {
            KeyCode::Char(' ' | 'v') => {
                if let Some(qr) = &self.upload_qr {
                    let min_rows = qr.size.div_ceil(2);
                    if usize::from(self.last_size.1) >= min_rows {
                        self.upload_show_qr = !self.upload_show_qr;
                    }
                }
            }
            KeyCode::Char('q' | 'z' | 'u') | KeyCode::Left | KeyCode::Enter => {
                self.stop_upload_server();
                self.refresh_library();
                self.mode = ScreenMode::Library;
            }
            _ => {}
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
        let Some(note_path) = self.note_file_path() else {
            return;
        };
        if let Some(parent) = note_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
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
        let anchor = self.current_anchor().unwrap_or((0, 0, 0));
        if !self.build_rsvp_words(anchor) {
            return;
        }
        self.rsvp_playing = true;
        self.rsvp_ramp_step = 0;
        self.rsvp_last_tick = Instant::now();
        self.mode = ScreenMode::Rsvp;
    }

    /// Cycle the RSVP font size, re-splitting words for the new size without losing place.
    fn cycle_rsvp_font(&mut self) {
        self.config.rsvp_font = self.config.rsvp_font.next();
        self.save_config();
        if let Some(&(_, ch, para, off)) = self.rsvp_words.get(self.rsvp_idx) {
            self.build_rsvp_words((ch, para, off));
        }
        self.rsvp_last_tick = Instant::now();
        self.set_toast(format!("RSVP font: {}", self.config.rsvp_font.label()));
    }

    /// Rebuild `rsvp_words` for the current book and font, and point `rsvp_idx` at the
    /// first word at or after `anchor` (chapter, paragraph, char offset). Returns false if
    /// there are no words.
    fn build_rsvp_words(&mut self, anchor: (usize, usize, usize)) -> bool {
        let Some(book) = &self.book else {
            return false;
        };
        let (start_ch, start_para, start_char) = anchor;
        self.rsvp_words.clear();
        let mut start_word_idx = 0usize;
        let mut found_start = false;
        // Words too wide for the big font are split; sub-pixel columns are 2 per terminal
        // column. Normal-size text never needs splitting.
        let (cols, rows) = self.last_size;
        let font = if cols == 0 {
            None
        } else {
            bigfont::for_size(self.config.rsvp_font, rows)
        };
        let big_width = usize::from(cols) * 2;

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
                    let clean: String =
                        word.chars().filter(|&c| !bigfont::is_invisible(c)).collect();
                    if let Some(font) = font.filter(|_| !clean.is_empty()) {
                        for chunk in font.split_to_fit(clean, big_width) {
                            self.rsvp_words.push((chunk, ch_idx, p_idx, offset));
                        }
                    } else if !clean.is_empty() {
                        self.rsvp_words.push((clean, ch_idx, p_idx, offset));
                    }
                    offset += word.chars().count() + 1;
                }
            }
        }

        if self.rsvp_words.is_empty() {
            return false;
        }
        self.rsvp_idx = if found_start {
            start_word_idx.min(self.rsvp_words.len() - 1)
        } else {
            self.rsvp_words.len() - 1
        };
        true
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

    fn rsvp_is_sentence_start(&self, idx: usize) -> bool {
        if idx == 0 {
            return true;
        }
        let Some(prev) = self.rsvp_words.get(idx - 1) else {
            return true;
        };
        let Some(cur) = self.rsvp_words.get(idx) else {
            return false;
        };
        prev.1 != cur.1 || prev.2 != cur.2 || rsvp_ends_sentence(&prev.0)
    }

    fn rsvp_rewind_sentence(&mut self) {
        if self.rsvp_idx == 0 {
            return;
        }
        let search_floor = self.rsvp_idx.saturating_sub(40);
        let cur_start = (search_floor..=self.rsvp_idx)
            .rev()
            .find(|&i| self.rsvp_is_sentence_start(i));
        let target = match cur_start {
            Some(start) if start < self.rsvp_idx.saturating_sub(2) => start,
            Some(start) if start > 0 => {
                let prev_floor = start.saturating_sub(41);
                (prev_floor..start)
                    .rev()
                    .find(|&i| self.rsvp_is_sentence_start(i))
                    .unwrap_or_else(|| start.saturating_sub(15))
            }
            Some(start) => start,
            None => self.rsvp_idx.saturating_sub(15),
        };
        self.rsvp_idx = target;
        self.rsvp_ramp_step = 0;
        self.rsvp_last_tick = Instant::now();
    }

    fn rsvp_next_sentence(&mut self) {
        let last = self.rsvp_words.len().saturating_sub(1);
        if self.rsvp_idx >= last {
            return;
        }
        let search_end = last.min(self.rsvp_idx + 40);
        let target = ((self.rsvp_idx + 1)..=search_end)
            .find(|&i| self.rsvp_is_sentence_start(i))
            .unwrap_or_else(|| (self.rsvp_idx + 15).min(last));
        self.rsvp_idx = target;
        self.rsvp_ramp_step = 0;
        self.rsvp_last_tick = Instant::now();
    }

    fn rsvp_paragraph_start(&self, idx: usize) -> usize {
        let Some(&(_, ch, para, _)) = self.rsvp_words.get(idx) else {
            return idx;
        };
        let mut start = idx;
        while let Some(prev_idx) = start.checked_sub(1)
            && let Some(&(_, pch, ppara, _)) = self.rsvp_words.get(prev_idx)
            && pch == ch
            && ppara == para
        {
            start = prev_idx;
        }
        start
    }

    fn rsvp_prev_paragraph(&mut self) {
        let cur_start = self.rsvp_paragraph_start(self.rsvp_idx);
        self.rsvp_idx = if self.rsvp_idx > cur_start {
            cur_start
        } else if let Some(prev_end) = cur_start.checked_sub(1) {
            self.rsvp_paragraph_start(prev_end)
        } else {
            0
        };
        self.rsvp_ramp_step = 0;
        self.rsvp_last_tick = Instant::now();
    }

    fn rsvp_next_paragraph(&mut self) {
        let Some(&(_, ch, para, _)) = self.rsvp_words.get(self.rsvp_idx) else {
            return;
        };
        if let Some(next_idx) = ((self.rsvp_idx + 1)..self.rsvp_words.len()).find(|&i| {
            self.rsvp_words
                .get(i)
                .is_some_and(|&(_, nch, npara, _)| nch != ch || npara != para)
        }) {
            self.rsvp_idx = next_idx;
            self.rsvp_ramp_step = 0;
            self.rsvp_last_tick = Instant::now();
        }
    }

    fn handle_rsvp_key(&mut self, key: KeyEvent) {
        match key.code {
            KeyCode::Char('r' | 'q') => self.exit_rsvp(),
            KeyCode::Char('s') => self.cycle_rsvp_font(),
            KeyCode::Char(' ') => {
                self.rsvp_playing = !self.rsvp_playing;
                if self.rsvp_playing {
                    self.rsvp_ramp_step = 0;
                    self.rsvp_last_tick = Instant::now();
                }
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
                if self.rsvp_playing {
                    self.rsvp_rewind_sentence();
                } else {
                    self.rsvp_idx = self.rsvp_idx.saturating_sub(1);
                }
            }
            KeyCode::Right | KeyCode::Char('c' | 'n') => {
                if self.rsvp_playing {
                    self.rsvp_next_sentence();
                } else {
                    self.rsvp_idx =
                        (self.rsvp_idx + 1).min(self.rsvp_words.len().saturating_sub(1));
                }
            }
            KeyCode::Char('[') => self.rsvp_prev_paragraph(),
            KeyCode::Char(']') => self.rsvp_next_paragraph(),
            _ => {}
        }
    }
}

fn trim_rsvp_closing_punct(word: &str) -> &str {
    word.trim_end_matches(['"', '\'', '\u{201D}', '\u{2019}', '\u{00BB}', ')', ']', '}', '*', '_'])
}

pub(crate) fn rsvp_ends_sentence(word: &str) -> bool {
    let trimmed = trim_rsvp_closing_punct(word);
    if trimmed.ends_with(['!', '?', '\u{2026}']) {
        return true;
    }
    let Some(stem) = trimmed.strip_suffix('.') else {
        return false;
    };
    let clean = stem.trim_start_matches(['"', '\'', '\u{201C}', '\u{2018}', '(', '[']);
    !matches!(
        clean.to_ascii_lowercase().as_str(),
        "mr" | "mrs" | "ms" | "dr" | "st" | "prof"
    )
}

fn rsvp_ends_clause(word: &str, is_split_continuation: bool) -> bool {
    let trimmed = trim_rsvp_closing_punct(word);
    trimmed.ends_with([',', ';', ':', '\u{2014}', '\u{2013}'])
        || (!is_split_continuation && trimmed.ends_with('-'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::book::{Book, Chapter, ParaKind, Paragraph, SpanStyle, StyledSpan};
    use std::collections::HashMap;

    fn test_app_with_book() -> App {
        let mut app = App::new_in_memory(Config::default(), AppState::default());
        let mut footnotes = HashMap::new();
        footnotes.insert("fn1".to_string(), "Footnote detail for testing.".to_string());
        let mut paras: Vec<Paragraph> = (0..20)
            .map(|i| {
                Paragraph::body(format!(
                    "Paragraph {i} with enough words to wrap across lines."
                ))
            })
            .collect();
        if let Some(first) = paras.first_mut() {
            first.footnotes = vec!["fn1".to_string()];
            first.spans = vec![StyledSpan {
                text: first.text.clone(),
                style: SpanStyle::Normal,
            }];
        }
        let book = Book {
            title: "Test Book".to_string(),
            author: "Test Author".to_string(),
            path: PathBuf::from("/tmp/zread_test_book.epub"),
            chapters: vec![
                Chapter {
                    title: "Chapter One".to_string(),
                    paragraphs: paras,
                },
                Chapter {
                    title: "Chapter Two".to_string(),
                    paragraphs: vec![Paragraph::new(ParaKind::Body, "Second chapter text.")],
                },
            ],
            footnotes,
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

        // Footnotes popup on page 0
        app.handle_key(key(KeyCode::Char('F')));
        assert_eq!(app.mode, ScreenMode::Footnotes);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.mode, ScreenMode::Reader);

        // Dictionary modal extracts page words
        app.handle_key(key(KeyCode::Char('D')));
        assert_eq!(app.mode, ScreenMode::Dict);
        assert_ne!(app.dict_words.len(), 0);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.mode, ScreenMode::Reader);

        // Stats screen
        app.handle_key(key(KeyCode::Char('i')));
        assert_eq!(app.mode, ScreenMode::Stats);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.mode, ScreenMode::Reader);

        // Auto-turn toggle & speed adjust
        app.handle_key(key(KeyCode::Char('A')));
        assert!(app.auto_turn_active);
        let old_s = app.config.auto_turn_secs;
        app.handle_key(key(KeyCode::Char('+')));
        assert_eq!(app.config.auto_turn_secs, old_s + 2);
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(app.auto_turn_paused);
        app.handle_key(key(KeyCode::Char('A')));
        assert!(!app.auto_turn_active);
    }

    #[test]
    fn bookmarks_toggle_and_delete() {
        let mut app = test_app_with_book();
        app.handle_key(key(KeyCode::Char('c')));
        app.handle_key(key(KeyCode::Char('m')));
        assert!(app.is_current_page_bookmarked());
        assert_eq!(app.active_status_msg(), Some("Bookmarked!"));

        app.handle_key(key(KeyCode::Char('m')));
        assert!(!app.is_current_page_bookmarked());
        assert_eq!(app.active_status_msg(), Some("Bookmark removed"));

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
                author: String::new(),
                ext: "MD".to_string(),
                path: PathBuf::from("/tmp/zread_nonexistent_welcome.md"),
                is_dir: false,
                is_parent: false,
                pct: None,
                finished: false,
                last_opened: 0,
                protected: true,
            },
            LibraryEntry {
                name: "Removable".to_string(),
                author: "Auth".to_string(),
                ext: "EPUB".to_string(),
                path: PathBuf::from("/tmp/zread_nonexistent_book.epub"),
                is_dir: false,
                is_parent: false,
                pct: Some(25),
                finished: false,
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

        app.handle_key(key(KeyCode::Enter));
        assert_eq!(app.mode, ScreenMode::QuickMenu);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.mode, ScreenMode::Reader);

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

        app.handle_key(key(KeyCode::Char('/')));
        assert_eq!(app.mode, ScreenMode::Search);
        for ch in "Paragraph".chars() {
            app.handle_key(key(KeyCode::Char(ch)));
        }
        assert!(app.search_matches.len() > 1);
        app.handle_key(key(KeyCode::Enter));
        assert!(!app.search_typing);
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(app.search_selected, 1);
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.mode, ScreenMode::Reader);

        app.handle_key(key(KeyCode::Char('r')));
        assert_eq!(app.mode, ScreenMode::Rsvp);
        let orig_wpm = app.config.wpm;
        app.handle_key(key(KeyCode::Char('f')));
        assert_eq!(app.config.wpm, orig_wpm + 20);
        app.handle_key(key(KeyCode::Char('x')));
        assert_eq!(app.config.wpm, orig_wpm);
        app.handle_key(key(KeyCode::Char('r')));
        assert_eq!(app.mode, ScreenMode::Reader);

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
            author: String::new(),
            path: PathBuf::from("/tmp/zread_resume_test.epub"),
            chapters: vec![Chapter {
                title: "C1".to_string(),
                paragraphs: vec![Paragraph::body(long_para)],
            }],
            footnotes: HashMap::new(),
        };
        app.book = Some(book);
        app.repaginate(40, 10, None);
        app.current_page = 3;
        let expected_anchor = app.current_anchor().unwrap_or((0, 0, 0));
        assert!(expected_anchor.2 > 0);
        let book_path = app.book.as_ref().map_or_default(|b| b.path.clone());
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

    #[test]
    fn rsvp_pacing_punctuation_paragraphs_chapters_and_ramp() {
        let mut app = App::new_in_memory(Config::default(), AppState::default());
        app.config.wpm = 300; // base_ms = 200ms
        app.rsvp_ramp_step = 3; // steady state
        app.rsvp_words = vec![
            ("word".to_string(), 0, 0, 0),            // 4 chars plain -> 200ms
            ("\u{201C}Nevermore.\u{201D}".to_string(), 0, 0, 5), // curly quote sentence -> >= 370ms
            ("Mr.".to_string(), 0, 0, 17),            // abbrev -> NOT sentence end -> 170ms (2 alphanumeric chars)
            ("dash\u{2014}".to_string(), 0, 0, 21),   // em-dash clause -> 270ms
            ("paraend".to_string(), 0, 0, 27),        // next is para 1 -> 440ms
            ("1984".to_string(), 0, 1, 0),            // numeric + next is ch 1 -> chapter end >= 560ms
            ("fin".to_string(), 1, 0, 0),             // last word (3 chars) -> 184ms
        ];

        app.rsvp_idx = 0;
        assert_eq!(app.rsvp_current_interval(), Duration::from_millis(200));

        app.rsvp_idx = 1;
        assert!(app.rsvp_current_interval() >= Duration::from_millis(370));

        app.rsvp_idx = 2;
        assert!(!rsvp_ends_sentence("Mr."));
        assert_eq!(app.rsvp_current_interval(), Duration::from_millis(170));

        app.rsvp_idx = 3;
        assert_eq!(app.rsvp_current_interval(), Duration::from_millis(270));

        app.rsvp_idx = 4;
        assert_eq!(app.rsvp_current_interval(), Duration::from_millis(440));

        app.rsvp_idx = 5;
        assert_eq!(app.rsvp_current_interval(), Duration::from_millis(560));

        // Warm-up ramp slows the first 3 steps and reaches steady state at step 3
        app.rsvp_idx = 0;
        app.rsvp_ramp_step = 0;
        let step0 = app.rsvp_current_interval();
        app.rsvp_ramp_step = 1;
        let step1 = app.rsvp_current_interval();
        app.rsvp_ramp_step = 2;
        let step2 = app.rsvp_current_interval();
        app.rsvp_ramp_step = 3;
        let step3 = app.rsvp_current_interval();
        assert!(step0 > step1 && step1 > step2 && step2 > step3);
    }

    #[test]
    fn rsvp_navigation_sentence_paragraph_and_paused_step() {
        let mut app = App::new_in_memory(Config::default(), AppState::default());
        app.mode = ScreenMode::Rsvp;
        app.rsvp_playing = true;
        app.rsvp_words = vec![
            ("One".to_string(), 0, 0, 0),
            ("two".to_string(), 0, 0, 4),
            ("three".to_string(), 0, 0, 8),
            ("end.".to_string(), 0, 0, 14),
            ("Second".to_string(), 0, 0, 19),
            ("sentence".to_string(), 0, 0, 26),
            ("goes".to_string(), 0, 0, 35),
            ("here.".to_string(), 0, 0, 40),
            ("Next".to_string(), 0, 1, 0),
            ("para.".to_string(), 0, 1, 5),
        ];

        // Mid-second sentence -> rewind goes to start of second sentence (idx 4)
        app.rsvp_idx = 7;
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.rsvp_idx, 4);

        // Pressing z again near start rewinds to first sentence (idx 0)
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.rsvp_idx, 0);

        // Next sentence advances to idx 4, then idx 8
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.rsvp_idx, 4);
        app.handle_key(key(KeyCode::Char(']')));
        assert_eq!(app.rsvp_idx, 8);
        app.handle_key(key(KeyCode::Char('[')));
        assert_eq!(app.rsvp_idx, 0);

        // Paused stepping moves 1 word at a time
        app.handle_key(key(KeyCode::Char(' ')));
        assert!(!app.rsvp_playing);
        app.handle_key(key(KeyCode::Char('c')));
        assert_eq!(app.rsvp_idx, 1);
        app.handle_key(key(KeyCode::Char('z')));
        assert_eq!(app.rsvp_idx, 0);
    }
}

use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BookProgress {
    pub chapter: usize,
    pub para: usize,
    #[serde(default)]
    pub char_offset: usize,
    #[serde(default)]
    pub pct: u8,
    #[serde(default)]
    pub last_opened: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Bookmark {
    pub chapter: usize,
    pub para: usize,
    #[serde(default)]
    pub char_offset: usize,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BookMeta {
    pub title: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub mtime: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ReadingStats {
    #[serde(default)]
    pub total_reading_secs: u64,
    #[serde(default)]
    pub today_day: u64,
    #[serde(default)]
    pub today_pages: u64,
    #[serde(default)]
    pub today_secs: u64,
    #[serde(default)]
    pub streak_days: u32,
    #[serde(default)]
    pub last_read_day: u64,
}

impl ReadingStats {
    pub fn record_activity(&mut self, pages_delta: u64, secs_delta: u64) {
        let day = unix_now() / 86_400;
        if self.today_day != day {
            self.today_day = day;
            self.today_pages = 0;
            self.today_secs = 0;
        }
        if pages_delta > 0 || secs_delta > 0 {
            if self.last_read_day == 0 {
                self.streak_days = 1;
            } else if day == self.last_read_day + 1 {
                self.streak_days = self.streak_days.saturating_add(1);
            } else if day > self.last_read_day + 1 {
                self.streak_days = 1;
            }
            self.last_read_day = day;
        }
        self.today_pages = self.today_pages.saturating_add(pages_delta);
        self.today_secs = self.today_secs.saturating_add(secs_delta);
        self.total_reading_secs = self.total_reading_secs.saturating_add(secs_delta);
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AppState {
    #[serde(default)]
    pub pages_read: u64,
    pub last_book: Option<String>,
    #[serde(default)]
    pub progress: HashMap<String, BookProgress>,
    #[serde(default)]
    pub bookmarks: HashMap<String, Vec<Bookmark>>,
    #[serde(default)]
    pub metadata: HashMap<String, BookMeta>,
    #[serde(default)]
    pub finished: HashSet<String>,
    #[serde(default)]
    pub stats: ReadingStats,
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

impl AppState {
    pub fn state_path() -> PathBuf {
        let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
        home.join(".local/share/zread/state.json")
    }

    pub fn load() -> Self {
        Self::load_from(&Self::state_path())
    }

    pub fn load_from(path: &Path) -> Self {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        self.save_to(&Self::state_path());
    }

    pub fn save_to(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn get_progress(&self, book_path: &Path) -> BookProgress {
        let key = book_path.to_string_lossy().to_string();
        self.progress.get(&key).cloned().unwrap_or_default()
    }

    pub fn set_progress(
        &mut self,
        book_path: &Path,
        chapter: usize,
        para: usize,
        char_offset: usize,
        pct: u8,
    ) {
        let key = book_path.to_string_lossy().to_string();
        self.last_book = Some(key.clone());
        let clamped_pct = pct.min(100);
        if clamped_pct == 100 {
            self.finished.insert(key.clone());
        }
        self.progress.insert(
            key,
            BookProgress {
                chapter,
                para,
                char_offset,
                pct: clamped_pct,
                last_opened: unix_now(),
            },
        );
    }

    pub fn touch_last_opened(&mut self, book_path: &Path) {
        let key = book_path.to_string_lossy().to_string();
        self.last_book = Some(key.clone());
        let entry = self.progress.entry(key).or_default();
        entry.last_opened = unix_now();
    }

    pub fn is_finished(&self, book_path: &Path) -> bool {
        let key = book_path.to_string_lossy().to_string();
        self.finished.contains(&key)
    }

    pub fn toggle_finished(&mut self, book_path: &Path) -> bool {
        let key = book_path.to_string_lossy().to_string();
        if self.finished.contains(&key) {
            self.finished.remove(&key);
            false
        } else {
            self.finished.insert(key);
            true
        }
    }

    pub fn get_bookmarks(&self, book_path: &Path) -> &[Bookmark] {
        let key = book_path.to_string_lossy().to_string();
        self.bookmarks.get(&key).map_or(&[], Vec::as_slice)
    }

    pub fn has_bookmark_in_range(
        &self,
        book_path: &Path,
        start: (usize, usize, usize),
        end_exclusive: Option<(usize, usize, usize)>,
    ) -> bool {
        self.get_bookmarks(book_path).iter().any(|b| {
            let pos = (b.chapter, b.para, b.char_offset);
            pos >= start && end_exclusive.is_none_or(|end| pos < end)
        })
    }

    pub fn toggle_bookmark_in_range(
        &mut self,
        book_path: &Path,
        start: (usize, usize, usize),
        end_exclusive: Option<(usize, usize, usize)>,
        label: String,
    ) -> bool {
        let key = book_path.to_string_lossy().to_string();
        let list = self.bookmarks.entry(key).or_default();
        if let Some(pos) = list.iter().position(|b| {
            let bp = (b.chapter, b.para, b.char_offset);
            bp >= start && end_exclusive.is_none_or(|end| bp < end)
        }) {
            list.remove(pos);
            false
        } else {
            list.push(Bookmark {
                chapter: start.0,
                para: start.1,
                char_offset: start.2,
                label,
            });
            true
        }
    }

    pub fn remove_bookmark(&mut self, book_path: &Path, idx: usize) {
        let key = book_path.to_string_lossy().to_string();
        if let Some(list) = self.bookmarks.get_mut(&key) {
            if idx < list.len() {
                list.remove(idx);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_stats_finished_and_bookmark_toggle() {
        let mut state = AppState::default();
        let path = PathBuf::from("/tmp/sample.epub");
        state.set_progress(&path, 2, 7, 42, 65);
        let prog = state.get_progress(&path);
        assert_eq!(
            (prog.chapter, prog.para, prog.char_offset, prog.pct),
            (2, 7, 42, 65)
        );
        assert!(prog.last_opened > 0);
        assert!(!state.is_finished(&path));
        assert!(state.toggle_finished(&path));
        assert!(state.is_finished(&path));
        assert!(!state.toggle_finished(&path));

        state.stats.record_activity(3, 120);
        assert_eq!(state.stats.today_pages, 3);
        assert_eq!(state.stats.total_reading_secs, 120);
        assert_eq!(state.stats.streak_days, 1);

        let legacy: BookProgress =
            serde_json::from_str(r#"{"chapter":1,"para":5}"#).unwrap_or_default();
        assert_eq!(
            (legacy.chapter, legacy.para, legacy.char_offset, legacy.pct),
            (1, 5, 0, 0)
        );

        assert!(state.toggle_bookmark_in_range(
            &path,
            (1, 3, 20),
            Some((1, 3, 60)),
            "Ch 2".to_string()
        ));
        assert!(state.has_bookmark_in_range(&path, (1, 3, 15), Some((1, 3, 50))));
        assert!(!state.toggle_bookmark_in_range(
            &path,
            (1, 3, 15),
            Some((1, 3, 50)),
            "Dup".to_string()
        ));
        assert!(!state.has_bookmark_in_range(&path, (1, 3, 15), Some((1, 3, 50))));

        assert!(state.toggle_bookmark_in_range(
            &path,
            (1, 3, 0),
            Some((1, 3, 40)),
            "Start".to_string()
        ));
        assert!(state.toggle_bookmark_in_range(
            &path,
            (1, 3, 50),
            Some((1, 3, 90)),
            "Mid".to_string()
        ));
        assert_eq!(state.get_bookmarks(&path).len(), 2);

        state.remove_bookmark(&path, 2);
        assert_eq!(state.get_bookmarks(&path).len(), 2);
        state.remove_bookmark(&path, 1);
        state.remove_bookmark(&path, 0);
        assert!(state.get_bookmarks(&path).is_empty());
        assert!(AppState::state_path().ends_with("zread/state.json"));
    }
}

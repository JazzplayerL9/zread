use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub library_dir: String,
    pub extra_dirs: Vec<String>,
    pub theme: String,
    pub margin: u16,
    pub compact_paragraphs: bool,
    pub zen_mode: bool,
    pub sort_by_recent: bool,
    pub hide_finished: bool,
    pub auto_turn_secs: u16,
    pub wpm: u16,
    pub rsvp_font: RsvpFont,
    pub resume_last_book: bool,
    pub esc_quit_hold_ms: u64,
}

/// RSVP word size. Stored in the config as `"small"`, `"medium"` or `"large"`; unknown
/// values fall back to the default instead of invalidating the whole config file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(from = "String", into = "String")]
pub enum RsvpFont {
    Small,
    #[default]
    Medium,
    Large,
}

impl RsvpFont {
    pub const ALL: [RsvpFont; 3] = [RsvpFont::Small, RsvpFont::Medium, RsvpFont::Large];

    pub fn as_str(self) -> &'static str {
        match self {
            RsvpFont::Small => "small",
            RsvpFont::Medium => "medium",
            RsvpFont::Large => "large",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            RsvpFont::Small => "Small",
            RsvpFont::Medium => "Medium",
            RsvpFont::Large => "Large",
        }
    }

    /// Next size in the Small → Medium → Large → Small cycle.
    pub fn next(self) -> Self {
        match self {
            RsvpFont::Small => RsvpFont::Medium,
            RsvpFont::Medium => RsvpFont::Large,
            RsvpFont::Large => RsvpFont::Small,
        }
    }
}

impl From<String> for RsvpFont {
    fn from(s: String) -> Self {
        RsvpFont::ALL
            .into_iter()
            .find(|f| s.eq_ignore_ascii_case(f.as_str()))
            .unwrap_or_default()
    }
}

impl From<RsvpFont> for String {
    fn from(f: RsvpFont) -> Self {
        f.as_str().to_string()
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            library_dir: "~/Books".to_string(),
            extra_dirs: vec!["~/Documents".to_string()],
            theme: "Warm Dark".to_string(),
            margin: 1,
            compact_paragraphs: false,
            zen_mode: false,
            sort_by_recent: true,
            hide_finished: false,
            auto_turn_secs: 15,
            wpm: 260,
            rsvp_font: RsvpFont::default(),
            resume_last_book: true,
            esc_quit_hold_ms: 3000,
        }
    }
}

impl Config {
    pub fn config_path() -> PathBuf {
        let home = home_dir();
        home.join(".config/zread/config.json")
    }

    pub fn load_or_create() -> Self {
        let path = Self::config_path();
        Self::load_from(&path)
    }

    pub fn load_from(path: &Path) -> Self {
        if let Ok(raw) = std::fs::read_to_string(path) {
            if let Ok(cfg) = serde_json::from_str::<Config>(&raw) {
                return cfg;
            }
        }
        let cfg = Config::default();
        cfg.save_to(path);
        cfg
    }

    pub fn save(&self) {
        self.save_to(&Self::config_path());
    }

    pub fn save_to(&self, path: &Path) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }

    pub fn resolved_library_dir(&self) -> PathBuf {
        expand_tilde(&self.library_dir)
    }

    pub fn resolved_scan_dirs(&self) -> Vec<PathBuf> {
        let mut dirs = vec![self.resolved_library_dir()];
        for d in &self.extra_dirs {
            let p = expand_tilde(d);
            if !dirs.contains(&p) {
                dirs.push(p);
            }
        }
        dirs
    }
}

pub fn home_dir() -> PathBuf {
    std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from)
}

pub fn expand_tilde(raw: &str) -> PathBuf {
    if raw == "~" {
        return home_dir();
    }
    if let Some(rest) = raw.strip_prefix("~/") {
        return home_dir().join(rest);
    }
    PathBuf::from(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tilde_expansion_and_scan_dirs() {
        let cfg = Config::default();
        let dirs = cfg.resolved_scan_dirs();
        assert_eq!(dirs.len(), 2);
        assert_eq!(cfg.resolved_library_dir(), home_dir().join("Books"));
        assert!(Config::config_path().ends_with("zread/config.json"));
        assert!(expand_tilde("~/Books").ends_with("Books"));
        assert_eq!(expand_tilde("~"), home_dir());
        assert_eq!(expand_tilde("/tmp/books"), PathBuf::from("/tmp/books"));
    }

    #[test]
    fn config_save_and_load_roundtrip() {
        let path = std::env::temp_dir().join(format!(
            "zread_config_test_{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let cfg = Config {
            margin: 2,
            compact_paragraphs: true,
            zen_mode: true,
            sort_by_recent: false,
            hide_finished: true,
            auto_turn_secs: 20,
            theme: "Amber".to_string(),
            wpm: 320,
            ..Config::default()
        };
        cfg.save_to(&path);
        let loaded = Config::load_from(&path);
        assert_eq!(loaded.margin, 2);
        assert!(loaded.compact_paragraphs);
        assert!(loaded.zen_mode);
        assert!(!loaded.sort_by_recent);
        assert!(loaded.hide_finished);
        assert_eq!(loaded.auto_turn_secs, 20);
        assert_eq!(loaded.theme, "Amber");
        assert_eq!(loaded.wpm, 320);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rsvp_font_round_trips_and_tolerates_bad_values() {
        assert_eq!(Config::default().rsvp_font, RsvpFont::Medium);
        for f in RsvpFont::ALL {
            let json = serde_json::to_string(&f).unwrap_or_default();
            assert_eq!(json, format!("\"{}\"", f.as_str()));
            assert_eq!(serde_json::from_str::<RsvpFont>(&json).ok(), Some(f));
            assert_eq!(f.next().next().next(), f);
        }
        let cfg: Option<Config> =
            serde_json::from_str(r#"{"wpm": 300, "rsvp_font": "huge", "rsvp_big_font": true}"#).ok();
        assert_eq!(cfg.as_ref().map(|c| (c.wpm, c.rsvp_font)), Some((300, RsvpFont::Medium)));
        let cfg: Option<Config> = serde_json::from_str(r#"{"rsvp_font": "LARGE"}"#).ok();
        assert_eq!(cfg.map(|c| c.rsvp_font), Some(RsvpFont::Large));
    }
}

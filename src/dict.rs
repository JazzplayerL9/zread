use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

#[derive(Debug, Clone)]
pub struct DictEntry {
    pub word: String,
    pub phonetic: String,
    pub definitions: Vec<String>,
    pub source: &'static str,
}

#[derive(Deserialize)]
struct ApiEntry {
    word: Option<String>,
    phonetic: Option<String>,
    #[serde(default)]
    meanings: Vec<ApiMeaning>,
}

#[derive(Deserialize)]
struct ApiMeaning {
    #[serde(rename = "partOfSpeech")]
    part_of_speech: Option<String>,
    #[serde(default)]
    definitions: Vec<ApiDef>,
}

#[derive(Deserialize)]
struct ApiDef {
    definition: String,
}

pub fn local_dict_path() -> PathBuf {
    let home = std::env::var_os("HOME").map_or_else(|| PathBuf::from("."), PathBuf::from);
    home.join(".local/share/zread/dict.tsv")
}

/// Looks up `word` in the optional offline TSV (`word\tdefinition`) first,
/// then falls back to `api.dictionaryapi.dev` via cancellable `curl`.
pub fn lookup_word(word: &str, cancel: &AtomicBool) -> Result<DictEntry, String> {
    let clean: String = word
        .trim()
        .trim_matches(|c: char| !c.is_alphabetic())
        .to_lowercase();
    if clean.is_empty() {
        return Err("Empty word".to_string());
    }

    if let Some(entry) = lookup_local_tsv(&local_dict_path(), &clean) {
        return Ok(entry);
    }

    lookup_online(&clean, cancel)
}

pub fn lookup_local_tsv(path: &Path, clean_word: &str) -> Option<DictEntry> {
    let raw = std::fs::read_to_string(path).ok()?;
    let mut defs = Vec::new();
    for line in raw.lines() {
        if let Some((w, def)) = line.split_once('\t') {
            if w.trim().eq_ignore_ascii_case(clean_word) {
                let d = def.trim();
                if !d.is_empty() {
                    defs.push(d.to_string());
                }
            }
        }
    }
    if defs.is_empty() {
        None
    } else {
        Some(DictEntry {
            word: clean_word.to_string(),
            phonetic: String::new(),
            definitions: defs,
            source: "Offline",
        })
    }
}

fn lookup_online(word: &str, cancel: &AtomicBool) -> Result<DictEntry, String> {
    if cancel.load(Ordering::Relaxed) {
        return Err("Cancelled".to_string());
    }
    let encoded: String = word
        .bytes()
        .filter(|b| b.is_ascii_alphabetic() || *b == b'-' || *b == b'\'')
        .map(|b| b as char)
        .collect();
    if encoded.is_empty() {
        return Err("Word contains no ASCII letters".to_string());
    }
    let url = format!("https://api.dictionaryapi.dev/api/v2/entries/en/{encoded}");
    let mut child = Command::new("curl")
        .args([
            "-fsSL",
            "--connect-timeout",
            "3",
            "--max-time",
            "6",
            "-A",
            "zread/0.4",
            &url,
        ])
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
        .map_err(|e| format!("Failed reading output: {e}"))?;
    if !output.status.success() {
        return Err(format!("No definition found for '{word}'"));
    }

    parse_api_response(&output.stdout, word)
}

fn parse_api_response(json_bytes: &[u8], fallback_word: &str) -> Result<DictEntry, String> {
    let entries: Vec<ApiEntry> =
        serde_json::from_slice(json_bytes).map_err(|_| format!("No definition for '{fallback_word}'"))?;
    let Some(first) = entries.first() else {
        return Err(format!("No definition for '{fallback_word}'"));
    };
    let mut defs = Vec::new();
    for m in &first.meanings {
        let pos = m.part_of_speech.as_deref().unwrap_or("");
        for d in m.definitions.iter().take(2) {
            if pos.is_empty() {
                defs.push(d.definition.clone());
            } else {
                defs.push(format!("({pos}) {}", d.definition));
            }
            if defs.len() >= 6 {
                break;
            }
        }
        if defs.len() >= 6 {
            break;
        }
    }
    if defs.is_empty() {
        return Err(format!("No definition for '{fallback_word}'"));
    }
    Ok(DictEntry {
        word: first
            .word
            .clone()
            .unwrap_or_else(|| fallback_word.to_string()),
        phonetic: first.phonetic.clone().unwrap_or_default(),
        definitions: defs,
        source: "Online",
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_tsv_and_api_json_parsing() {
        let tsv = std::env::temp_dir().join(format!("zread_dict_{}.tsv", std::process::id()));
        let _ = std::fs::write(&tsv, "raven\tA large black bird.\nnevermore\tNever again.\n");
        let hit = lookup_local_tsv(&tsv, "RAVEN");
        let _ = std::fs::remove_file(&tsv);
        assert_eq!(
            hit.as_ref().and_then(|e| e.definitions.first()).map(String::as_str),
            Some("A large black bird.")
        );

        let sample = r#"[{"word":"quoth","phonetic":"/kwoʊθ/","meanings":[{"partOfSpeech":"verb","definitions":[{"definition":"Said (archaic)."}]}]}]"#.as_bytes();
        let parsed = parse_api_response(sample, "quoth");
        assert!(parsed.is_ok());
        if let Ok(entry) = parsed {
            assert_eq!(entry.word, "quoth");
            assert_eq!(entry.phonetic, "/kwoʊθ/");
            assert_eq!(
                entry.definitions.first().map(String::as_str),
                Some("(verb) Said (archaic).")
            );
        }
    }
}

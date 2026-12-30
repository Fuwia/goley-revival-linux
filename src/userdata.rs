use crate::prefix::{atomic_write_file, revival_game_dir};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub const PROTECTED_FILES: &[&str] = &["Data/Option.ini", "Data/FavoriteInfo.ini"];

pub fn userdata_dir() -> PathBuf {
    crate::config::AppConfig::data_dir().join("userdata")
}

fn pristine_cache_path(storage_dir: &Path) -> PathBuf {
    storage_dir.join("pristine_hashes.json")
}

pub fn save_pristine_cache(pristine: &HashMap<String, String>) {
    save_pristine_cache_to(&userdata_dir(), pristine);
}

pub(crate) fn save_pristine_cache_to(storage_dir: &Path, pristine: &HashMap<String, String>) {
    if pristine.is_empty() {
        return;
    }
    if let Ok(json) = serde_json::to_vec_pretty(pristine) {
        let _ = atomic_write_file(&pristine_cache_path(storage_dir), &json);
    }
}

pub fn load_pristine_cache() -> HashMap<String, String> {
    load_pristine_cache_from(&userdata_dir())
}

pub(crate) fn load_pristine_cache_from(storage_dir: &Path) -> HashMap<String, String> {
    let Ok(raw) = fs::read_to_string(pristine_cache_path(storage_dir)) else {
        return HashMap::new();
    };
    serde_json::from_str(&raw).unwrap_or_default()
}

/// Resolve a relative path case-insensitively under `root` (matching Windows/Wine semantics).
pub fn find_case_insensitive_file(root: &Path, rel: &str) -> Option<PathBuf> {
    let norm = rel.replace('\\', "/");
    let exact = root.join(&norm);
    if exact.is_file() {
        return Some(exact);
    }

    let mut cur = root.to_path_buf();
    let segments: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    for (idx, seg) in segments.iter().enumerate() {
        let direct = cur.join(seg);
        let is_last = idx + 1 == segments.len();
        if (is_last && direct.is_file()) || (!is_last && direct.is_dir()) {
            cur = direct;
            continue;
        }
        let entries = fs::read_dir(&cur).ok()?;
        let mut found = None;
        for entry in entries.flatten() {
            let fname = entry.file_name();
            if let Some(name_str) = fname.to_str() {
                if name_str.eq_ignore_ascii_case(seg) {
                    let p = entry.path();
                    if (is_last && p.is_file()) || (!is_last && p.is_dir()) {
                        found = Some(p);
                        break;
                    }
                }
            }
        }
        cur = found?;
    }

    cur.is_file().then_some(cur)
}

/// Resolve the parent directory for `rel` reusing any existing case-variant directory
/// (e.g. `data/` if it exists without `Data/`), and list all case-matching files in that directory.
fn resolve_dir_and_variants(root: &Path, rel: &str) -> (PathBuf, String, Vec<PathBuf>) {
    let norm = rel.replace('\\', "/");
    let segments: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    let Some((file_name, dir_segs)) = segments.split_last() else {
        return (root.to_path_buf(), String::new(), Vec::new());
    };

    let mut cur = root.to_path_buf();
    for seg in dir_segs {
        let direct = cur.join(seg);
        if direct.is_dir() {
            cur = direct;
            continue;
        }
        let mut matched_dir = None;
        if let Ok(entries) = fs::read_dir(&cur) {
            for entry in entries.flatten() {
                if let Some(name_str) = entry.file_name().to_str() {
                    if name_str.eq_ignore_ascii_case(seg) && entry.path().is_dir() {
                        matched_dir = Some(entry.path());
                        break;
                    }
                }
            }
        }
        cur = matched_dir.unwrap_or(direct);
    }

    let mut variants = Vec::new();
    if let Ok(entries) = fs::read_dir(&cur) {
        for entry in entries.flatten() {
            if let Some(name_str) = entry.file_name().to_str() {
                if name_str.eq_ignore_ascii_case(file_name) && entry.path().is_file() {
                    variants.push(entry.path());
                }
            }
        }
    }
    // Sort newest first so if both Option.ini and option.ini exist, we inspect the latest write first.
    variants.sort_by(|a, b| {
        let ma = fs::metadata(a)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mb = fs::metadata(b)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        mb.cmp(&ma)
    });

    (cur, (*file_name).to_string(), variants)
}

pub fn capture(prefix: &Path, pristine: &HashMap<String, String>) -> Vec<String> {
    capture_user_modified(&revival_game_dir(prefix), &userdata_dir(), pristine)
}

pub fn capture_user_modified(
    game_dir: &Path,
    storage_dir: &Path,
    pristine: &HashMap<String, String>,
) -> Vec<String> {
    let mut messages = Vec::new();
    if pristine.is_empty() {
        return messages;
    }

    for rel in PROTECTED_FILES {
        let pristine_sha = pristine
            .get(*rel)
            .or_else(|| pristine.get(&rel.replace('/', "\\")));
        let Some(pristine_sha) = pristine_sha else {
            continue;
        };

        let (_parent_dir, _fname, variants) = resolve_dir_and_variants(game_dir, rel);
        let mut chosen_bytes: Option<Vec<u8>> = None;
        for candidate in variants {
            let Ok(bytes) = fs::read(&candidate) else {
                continue;
            };
            let file_sha = hex::encode(Sha256::digest(&bytes));
            if !file_sha.eq_ignore_ascii_case(pristine_sha) {
                chosen_bytes = Some(bytes);
                break;
            }
        }

        let Some(src_bytes) = chosen_bytes else {
            continue;
        };

        let dst = storage_dir.join(rel);
        if dst.is_file() {
            if let Ok(dst_bytes) = fs::read(&dst) {
                if src_bytes == dst_bytes {
                    continue;
                }
            }
        }

        match atomic_write_file(&dst, &src_bytes) {
            Ok(()) => messages.push(format!("[goley-revival-linux] Oyun ayarları saklandı: {}", rel)),
            Err(e) => messages.push(format!("[goley-revival-linux] Oyun ayarları saklanamadı ({}): {}", rel, e)),
        }
    }
    messages
}

pub fn restore(prefix: &Path) -> Vec<String> {
    restore_from(&userdata_dir(), &revival_game_dir(prefix))
}

pub(crate) fn restore_from(storage_dir: &Path, game_dir: &Path) -> Vec<String> {
    let mut messages = Vec::new();
    for rel in PROTECTED_FILES {
        let src = storage_dir.join(rel);
        if !src.is_file() {
            continue;
        }
        let Ok(src_bytes) = fs::read(&src) else {
            continue;
        };

        let (parent_dir, canonical_name, variants) = resolve_dir_and_variants(game_dir, rel);
        let dst = parent_dir.join(&canonical_name);

        // Remove any case-colliding duplicate files (e.g. Data/option.ini next to Data/Option.ini)
        // so Wine always reads the single restored canonical file.
        for variant in &variants {
            if variant != &dst {
                let _ = fs::remove_file(variant);
            }
        }

        if dst.is_file() {
            if let Ok(dst_bytes) = fs::read(&dst) {
                if src_bytes == dst_bytes {
                    continue;
                }
            }
        }
        match atomic_write_file(&dst, &src_bytes) {
            Ok(()) => messages.push(format!("[goley-revival-linux] Oyun ayarları geri yüklendi: {}", rel)),
            Err(e) => messages.push(format!("[goley-revival-linux] Oyun ayarları geri yüklenemedi ({}): {}", rel, e)),
        }
    }
    messages
}

#[cfg(test)]
#[path = "userdata_tests.rs"]
mod tests;

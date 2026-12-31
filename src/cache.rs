use crate::model::LocalFavorite;
use crate::paths;
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;
use std::time::UNIX_EPOCH;

const XOR: u8 = 0xa3;

#[derive(Debug, Clone)]
pub struct CacheEntry {
    pub format: String,
    pub bitrate: u64,
    pub file: String,
    pub uc_path: String,
    pub size: u64,
    pub complete: Option<bool>,
    pub created_at_ms: u128,
}

#[derive(Debug, Clone, Default)]
pub struct CacheList {
    pub map: HashMap<String, CacheEntry>,
    pub file_count: usize,
    pub unique_count: usize,
}

fn read_head(path: &Path, n: usize) -> std::io::Result<Vec<u8>> {
    let mut file = File::open(path)?;
    let mut raw = vec![0u8; n];
    let mut total = 0;
    while total < n {
        let got = file.read(&mut raw[total..])?;
        if got == 0 {
            break;
        }
        total += got;
    }
    raw.truncate(total);
    for byte in &mut raw {
        *byte ^= XOR;
    }
    Ok(raw)
}

pub fn detect_cache_format(full_path: &Path) -> String {
    match read_head(full_path, 16) {
        Ok(dec) if dec.len() >= 8 => {
            if &dec[..3] == b"ID3" {
                "mp3".to_string()
            } else if &dec[4..8] == b"ftyp" {
                "m4a".to_string()
            } else if &dec[..4] == b"fLaC" {
                "flac".to_string()
            } else if &dec[..4] == b"RIFF" {
                "wav".to_string()
            } else {
                "unknown".to_string()
            }
        }
        _ => "unknown".to_string(),
    }
}

fn u32_be(data: &[u8], offset: usize) -> u32 {
    u32::from_be_bytes([
        data[offset],
        data[offset + 1],
        data[offset + 2],
        data[offset + 3],
    ])
}

/// Mirrors the mp4 box scan from the Node implementation. Cache files are
/// XOR-obfuscated; this looks for complete `moov` + `mdat` boxes.
pub fn mp4_looks_complete(full_path: &Path, file_size: u64) -> Option<bool> {
    let mut file = File::open(full_path).ok()?;
    let mut offset: u64 = 0;
    let mut saw_moov = false;
    let mut saw_mdat = false;

    for _ in 0..1000 {
        if offset == file_size {
            return Some(saw_moov && saw_mdat);
        }
        if offset.saturating_add(8) > file_size {
            return Some(false);
        }
        file.seek(SeekFrom::Start(offset)).ok()?;
        let mut raw = [0u8; 16];
        let n = file.read(&mut raw).ok()?;
        if n < 8 {
            return Some(false);
        }
        for byte in &mut raw[..n] {
            *byte ^= XOR;
        }
        let kind = String::from_utf8_lossy(&raw[4..8]).to_string();
        let mut box_size = u32_be(&raw, 0) as u64;
        let mut header_size: u64 = 8;
        if box_size == 1 {
            if n < 16 {
                return Some(false);
            }
            box_size = ((u32_be(&raw, 8) as u64) << 32) | u32_be(&raw, 12) as u64;
            header_size = 16;
        } else if box_size == 0 {
            box_size = file_size - offset;
        }
        if box_size < header_size || offset.saturating_add(box_size) > file_size {
            return Some(false);
        }
        if kind == "moov" {
            saw_moov = true;
        }
        if kind == "mdat" {
            saw_mdat = true;
        }
        offset += box_size;
    }
    Some(false)
}

fn parse_uc_name(name: &str) -> Option<(String, u64)> {
    if name.len() < 4 || !name[name.len() - 3..].eq_ignore_ascii_case(".uc") {
        return None;
    }
    let stem = &name[..name.len() - 3];
    let mut parts = stem.split('-');
    let id = parts.next()?;
    let bitrate = parts.next()?;
    let hash = parts.next()?;
    if parts.next().is_some() {
        return None;
    }
    if id.is_empty() || !id.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if bitrate.is_empty() || !bitrate.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if hash.is_empty() || !hash.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    Some((id.to_string(), bitrate.parse().unwrap_or(0)))
}

fn complete_rank(value: Option<bool>) -> u8 {
    match value {
        Some(true) => 2,
        None => 1,
        Some(false) => 0,
    }
}

pub fn list_cache() -> CacheList {
    let dir = paths::cache_dir();
    let mut list = CacheList::default();
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(_) => return list,
    };

    for entry in entries.flatten() {
        let file_name = entry.file_name();
        let Some(file_name) = file_name.to_str().map(|s| s.to_string()) else {
            continue;
        };
        if !file_name.to_ascii_lowercase().ends_with(".uc") {
            continue;
        }
        list.file_count += 1;

        let Some((id, bitrate)) = parse_uc_name(&file_name) else {
            continue;
        };
        let full_path = entry.path();
        let meta = match fs::metadata(&full_path) {
            Ok(meta) => meta,
            Err(_) => continue,
        };
        let size = meta.len();
        let created_at_ms = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map(|duration| duration.as_millis())
            .unwrap_or(0);
        let format = detect_cache_format(&full_path);

        let idx_path = full_path.with_extension("idx");
        let mut complete: Option<bool> = None;
        if idx_path.exists() {
            match fs::read_to_string(&idx_path)
                .ok()
                .and_then(|text| serde_json::from_str::<Value>(&text).ok())
            {
                Some(value) => {
                    if let Some(index_size) = value.get("size").and_then(Value::as_u64) {
                        complete = Some(index_size == size);
                    }
                }
                None => complete = None,
            }
        }
        if complete.is_none() && format == "m4a" {
            complete = mp4_looks_complete(&full_path, size);
        }

        let item = CacheEntry {
            format,
            bitrate,
            file: file_name,
            uc_path: full_path.to_string_lossy().to_string(),
            size,
            complete,
            created_at_ms,
        };

        match list.map.get(&id) {
            None => {
                list.map.insert(id, item);
            }
            Some(existing) => {
                let new_rank = complete_rank(item.complete);
                let old_rank = complete_rank(existing.complete);
                if new_rank > old_rank || (new_rank == old_rank && item.size > existing.size) {
                    list.map.insert(id, item);
                }
            }
        }
    }
    list.unique_count = list.map.len();
    list
}

pub fn read_local_favorite(favorite_id: &str) -> LocalFavorite {
    let path = paths::netease_library();
    if !path.exists() {
        return LocalFavorite {
            ids: Vec::new(),
            error: Some("未找到本地 webdb.dat".to_string()),
        };
    }

    let result = (|| -> Result<Vec<String>, String> {
        let db = Connection::open_with_flags(
            &path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .map_err(|err| err.to_string())?;
        let mut statement = db
            .prepare("SELECT jsonStr FROM playlistTrackIds WHERE id = ?")
            .map_err(|err| err.to_string())?;
        let mut rows = statement
            .query([favorite_id])
            .map_err(|err| err.to_string())?;
        let Some(row) = rows.next().map_err(|err| err.to_string())? else {
            return Err("本地库中没有该歌单记录".to_string());
        };
        let json_text: String = row.get(0).map_err(|err| err.to_string())?;
        let value: Value = serde_json::from_str(&json_text).map_err(|err| err.to_string())?;
        let mut seen = HashSet::new();
        let mut ids = Vec::new();
        if let Some(items) = value.get("trackIds").and_then(Value::as_array) {
            for item in items {
                let id = item.get("id").and_then(value_to_string);
                if let Some(id) = id {
                    if seen.insert(id.clone()) {
                        ids.push(id);
                    }
                }
            }
        }
        Ok(ids)
    })();

    match result {
        Ok(ids) => LocalFavorite { ids, error: None },
        Err(error) => LocalFavorite {
            ids: Vec::new(),
            error: Some(error),
        },
    }
}

fn value_to_string(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

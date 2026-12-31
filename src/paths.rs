use std::env;
use std::path::{Path, PathBuf};

pub const APP_NAME: &str = "NeteaseGtaSelfRadio";
pub const APP_DISPLAY_NAME: &str = "网易云 GTA 自电台";
pub const APP_EXE_NAME: &str = "NeteaseGtaSelfRadio.exe";
pub const LEGACY_APP_NAME: &str = "NeteaseSelfRadio";

pub fn local_app_data() -> PathBuf {
    dirs::data_local_dir()
        .or_else(dirs::home_dir)
        .unwrap_or_else(|| PathBuf::from(r"C:\Users\Default\AppData\Local"))
}

fn netease_cloud_music() -> PathBuf {
    local_app_data().join("Netease").join("CloudMusic")
}

pub fn netease_library() -> PathBuf {
    netease_cloud_music().join("Library").join("webdb.dat")
}

pub fn cache_dir() -> PathBuf {
    netease_cloud_music().join("Cache").join("Cache")
}

pub fn client_dir() -> PathBuf {
    netease_cloud_music().join("webapp91x64")
}

pub fn client_prefs() -> PathBuf {
    client_dir().join("LocalPrefs.json")
}

pub fn client_cookie_db() -> PathBuf {
    client_dir().join("Cookies")
}

/// GTA V (legacy) and GTA V Enhanced use the same layout with different
/// Rockstar Games subfolder names. Keep both versions working.
pub fn gta_user_music_dirs() -> Vec<PathBuf> {
    let Some(documents) = dirs::document_dir() else {
        return Vec::new();
    };
    let rockstar = documents.join("Rockstar Games");
    ["GTA V", "GTAV Enhanced"]
        .iter()
        .map(|name| rockstar.join(name).join("User Music"))
        .filter(|path| {
            path.exists()
                || path
                    .parent()
                    .map(|parent| parent.exists())
                    .unwrap_or(false)
        })
        .collect()
}

/// Application data directory. `dirs` resolves the standard local app-data
/// location; the environment override is only for the development tests.
pub fn data_dir() -> PathBuf {
    if let Some(value) = env::var_os("NETEASE_SELFRADIO_DATA") {
        return PathBuf::from(value);
    }
    let data = local_app_data().join(APP_NAME).join("data");
    migrate_legacy_data(&data);
    data
}

fn migrate_legacy_data(new_data: &Path) {
    if new_data.join("session.json").exists() {
        return;
    }
    let old_data = local_app_data().join(LEGACY_APP_NAME).join("data");
    if !old_data.join("session.json").exists() {
        return;
    }
    if let Err(err) = std::fs::create_dir_all(new_data) {
        eprintln!("[app] 创建新数据目录失败: {err}");
        return;
    }
    let mut migrated = false;
    if let Ok(entries) = std::fs::read_dir(&old_data) {
        for entry in entries.flatten() {
            let source = entry.path();
            if !source.is_file() {
                continue;
            }
            let target = new_data.join(entry.file_name());
            if target.exists() {
                continue;
            }
            if let Err(err) = std::fs::copy(&source, &target) {
                eprintln!("[app] 迁移数据文件失败 {}: {err}", source.display());
            } else {
                migrated = true;
            }
        }
    }
    if migrated {
        eprintln!("[app] 已从旧数据目录迁移登录数据: {}", old_data.display());
    }
}

pub fn session_file(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("session.json")
}

pub fn station_file(data_dir: &std::path::Path) -> PathBuf {
    data_dir.join("station.json")
}

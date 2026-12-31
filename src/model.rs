use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::Arc;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct User {
    pub user_id: String,
    #[serde(default)]
    pub nickname: String,
    #[serde(default)]
    pub avatar_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SavedSession {
    /// ncm-api-rs accepts the cookie jar as a single request header.
    #[serde(default)]
    pub cookie: String,
    /// Backwards-compatible form used by the previous Node/Python tool.
    #[serde(default)]
    pub cookies: Vec<(String, String)>,
    pub user: User,
    #[serde(rename = "savedAt")]
    pub saved_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FavoriteInfo {
    pub id: String,
    pub name: String,
    pub track_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackCache {
    pub format: String,
    pub bitrate: u64,
    pub complete: Option<bool>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Track {
    pub id: String,
    pub order: u32,
    pub name: String,
    pub artists: String,
    pub album: String,
    pub duration: u64,
    pub online: String,
    pub online_size: u64,
    pub online_br: u64,
    pub online_format: String,
    pub online_level: String,
    pub in_local: Option<bool>,
    pub cached: bool,
    pub cache: Option<TrackCache>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub api_count: usize,
    pub local_count: Option<usize>,
    pub only_api_count: Option<usize>,
    pub only_local_count: Option<usize>,
    pub cached_count: usize,
    pub complete_count: usize,
    pub missing_count: usize,
    pub online_count: usize,
    pub high_quality_online_count: usize,
    pub standard_only_count: usize,
    pub trial_count: usize,
    pub unavailable_count: usize,
    pub online_unknown_count: usize,
    pub incomplete_count: usize,
    pub unverified_count: usize,
    pub cache_file_count: usize,
    pub cache_unique_count: usize,
    pub cache_extra_count: usize,
    pub format_counts: HashMap<String, usize>,
    pub local_available: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Diffs {
    pub only_api_ids: Vec<String>,
    pub only_local_ids: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct MediaLayout {
    /// Bytes exposed at the start of the virtual file instead of the original prefix.
    pub prefix: Vec<u8>,
    /// Offset in the original media where the remainder starts.
    pub source_start: u64,
    /// Size of the original media.
    pub original_size: u64,
    /// Size visible to Windows/GTA.
    pub virtual_size: u64,
}

#[derive(Debug, Clone)]
pub struct StationFile {
    pub id: String,
    pub order: u32,
    pub title: String,
    pub artists: String,
    pub album: String,
    pub file: String,
    /// "cache" or "online"
    pub source: String,
    pub uc_path: Option<String>,
    pub size: u64,
    pub format: String,
    pub bitrate: u64,
    pub br: u64,
    pub level: String,
    pub media: Option<Arc<MediaLayout>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MissingTrack {
    pub id: String,
    pub title: String,
    pub artists: String,
    pub reason: String,
    pub online: String,
}

#[derive(Debug, Clone)]
pub struct LocalFavorite {
    pub ids: Vec<String>,
    pub error: Option<String>,
}

impl LocalFavorite {
    pub fn count(&self) -> usize {
        self.ids.len()
    }
}

#[derive(Debug, Clone)]
pub struct Dataset {
    pub favorite: FavoriteInfo,
    pub tracks: Vec<Track>,
    pub diffs: Diffs,
    pub local_available: bool,
    pub local_error: Option<String>,
    pub warnings: Vec<String>,
    pub stats: Stats,
    pub loaded_at: String,
    pub station: Vec<StationFile>,
    pub missing: Vec<MissingTrack>,
}

impl Dataset {
    pub fn state_payload(&self, user: &User) -> StatePayload {
        StatePayload {
            logged_in: true,
            user: user.clone(),
            favorite: self.favorite.clone(),
            stats: self.stats.clone(),
            tracks: self.tracks.clone(),
            diffs: self.diffs.clone(),
            local_available: self.local_available,
            local_error: self.local_error.clone(),
            warnings: self.warnings.clone(),
            loaded_at: self.loaded_at.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatePayload {
    pub logged_in: bool,
    pub user: User,
    pub favorite: FavoriteInfo,
    pub stats: Stats,
    pub tracks: Vec<Track>,
    pub diffs: Diffs,
    pub local_available: bool,
    pub local_error: Option<String>,
    pub warnings: Vec<String>,
    pub loaded_at: String,
}

#[derive(Debug, Clone)]
pub struct OnlineDetail {
    pub size: u64,
    pub br: u64,
    pub encode_type: String,
    pub level: String,
    pub trial: bool,
    pub url: String,
}

#[derive(Debug, Clone)]
pub struct OnlineAvailability {
    pub status: HashMap<String, String>,
    pub details: HashMap<String, OnlineDetail>,
    pub warnings: Vec<String>,
}

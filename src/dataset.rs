use crate::auth::{query_refs, value_i64, value_string, value_u64};
use crate::cache::{list_cache, read_local_favorite, CacheEntry};
use crate::metadata;
use crate::model::{
    Dataset, Diffs, FavoriteInfo, MissingTrack, OnlineAvailability, OnlineDetail, StationFile,
    Stats, Track, TrackCache,
};
use anyhow::{anyhow, Result};
use chrono::{SecondsFormat, Utc};
use ncm_api_rs::ApiClient;
use reqwest::header::{RANGE, REFERER, USER_AGENT};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinSet;

const CDN_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) NeteaseMusicDesktop/2.3.17.1034";

fn song_info(song: Option<&Value>, id: &str) -> (String, String, String, u64) {
    let Some(song) = song else {
        return (format!("未知歌曲 ({id})"), String::new(), String::new(), 0);
    };
    let name = song
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let artists = song
        .get("artists")
        .or_else(|| song.get("ar"))
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|artist| artist.get("name").and_then(Value::as_str))
                .filter(|name| !name.is_empty())
                .collect::<Vec<_>>()
                .join(" / ")
        })
        .unwrap_or_default();
    let album = song
        .get("album")
        .or_else(|| song.get("al"))
        .and_then(|album| album.get("name"))
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    let duration = song
        .get("duration")
        .or_else(|| song.get("dt"))
        .map(value_u64)
        .unwrap_or(0);
    let name = if name.is_empty() {
        format!("未知歌曲 ({id})")
    } else {
        name
    };
    (name, artists, album, duration)
}

fn sanitize_filename_part(value: &str) -> String {
    let mut cleaned = String::with_capacity(value.len());
    for character in value.chars() {
        let invalid = matches!(character, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*')
            || character.is_control();
        cleaned.push(if invalid { ' ' } else { character });
    }
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    let cleaned = cleaned
        .trim_end_matches(|character| character == '.' || character == ' ')
        .trim()
        .to_string();
    if cleaned.is_empty() {
        "Unknown".to_string()
    } else {
        cleaned
    }
}

fn station_file_name(
    order: u32,
    artists: &str,
    title: &str,
    id: &str,
    format: &str,
    used_names: &mut HashSet<String>,
) -> String {
    let base = if artists.is_empty() {
        sanitize_filename_part(title)
    } else {
        format!(
            "{} - {}",
            sanitize_filename_part(artists),
            sanitize_filename_part(title)
        )
    };
    let base = if base.chars().count() > 150 {
        base.chars().take(150).collect::<String>().trim().to_string()
    } else {
        base
    };
    let extension = if format == "mp3" { "mp3" } else { "m4a" };
    let prefix = format!("{order:03}");
    let mut file_name = format!("{prefix} - {base}.{extension}");
    if used_names.contains(&file_name.to_lowercase()) {
        file_name = format!("{prefix} - {base} ({id}).{extension}");
    }
    used_names.insert(file_name.to_lowercase());
    file_name
}

fn build_station(
    tracks: &[Track],
    cache: &HashMap<String, CacheEntry>,
    online_id3_totals: &HashMap<String, u64>,
) -> (Vec<StationFile>, Vec<MissingTrack>) {
    let mut station = Vec::new();
    let mut missing = Vec::new();
    let mut used_names: HashSet<String> = HashSet::new();
    for track in tracks {
        let cache_entry = cache.get(&track.id);
        let cache_playable = cache_entry
            .map(|entry| {
                entry.complete == Some(true) && (entry.format == "m4a" || entry.format == "mp3")
            })
            .unwrap_or(false);
        if cache_playable {
            let entry = cache_entry.unwrap();
            let file = station_file_name(
                track.order,
                &track.artists,
                &track.name,
                &track.id,
                &entry.format,
                &mut used_names,
            );
            let mut station_file = StationFile {
                id: track.id.clone(),
                order: track.order,
                title: track.name.clone(),
                artists: track.artists.clone(),
                album: track.album.clone(),
                file,
                source: "cache".to_string(),
                uc_path: Some(entry.uc_path.clone()),
                size: entry.size,
                format: entry.format.clone(),
                bitrate: entry.bitrate,
                br: 0,
                level: String::new(),
                media: None,
            };
            let layout = if entry.format == "m4a" {
                metadata::tag_m4a(
                    Path::new(&entry.uc_path),
                    &track.name,
                    &track.artists,
                    &track.album,
                )
            } else if entry.format == "mp3" {
                metadata::read_cached_id3_total(Path::new(&entry.uc_path))
                    .or(Some(0))
                    .and_then(|tag_total| {
                        metadata::tag_mp3(
                            &track.name,
                            &track.artists,
                            &track.album,
                            entry.size,
                            tag_total,
                        )
                    })
            } else {
                None
            };
            if let Some(layout) = layout {
                station_file.size = layout.virtual_size;
                station_file.media = Some(Arc::new(layout));
            }
            station.push(station_file);
            continue;
        }

        let online_format = if track.online_format.is_empty() {
            "mp3".to_string()
        } else {
            track.online_format.clone()
        };
        let online_playable = (track.online == "online" || track.online == "standard")
            && track.online_size > 0
            && (online_format == "mp3" || online_format == "m4a");
        if online_playable {
            let file = station_file_name(
                track.order,
                &track.artists,
                &track.name,
                &track.id,
                &online_format,
                &mut used_names,
            );
            let mut station_file = StationFile {
                id: track.id.clone(),
                order: track.order,
                title: track.name.clone(),
                artists: track.artists.clone(),
                album: track.album.clone(),
                file,
                source: "online".to_string(),
                uc_path: None,
                size: track.online_size,
                format: online_format.clone(),
                bitrate: track.online_br,
                br: track.online_br,
                level: track.online_level.clone(),
                media: None,
            };
            if online_format == "mp3" {
                if let Some(tag_total) = online_id3_totals.get(&track.id).copied() {
                    if let Some(layout) = metadata::tag_mp3(
                        &track.name,
                        &track.artists,
                        &track.album,
                        track.online_size,
                        tag_total,
                    ) {
                        station_file.size = layout.virtual_size;
                        station_file.media = Some(Arc::new(layout));
                    }
                }
            }
            station.push(station_file);
            continue;
        }

        let reason = if track.online == "unavailable" {
            "online_unavailable"
        } else if track.online == "trial" {
            "online_trial_only"
        } else if track.online == "unknown" {
            "online_unknown"
        } else if track.online == "online" || track.online == "standard" {
            "online_unsupported_format"
        } else if let Some(entry) = cache_entry {
            if entry.complete == Some(false) {
                "incomplete"
            } else if entry.complete.is_none() {
                "unverified"
            } else {
                "unsupported_format"
            }
        } else {
            "not_cached"
        };
        missing.push(MissingTrack {
            id: track.id.clone(),
            title: track.name.clone(),
            artists: track.artists.clone(),
            reason: reason.to_string(),
            online: track.online.clone(),
        });
    }
    (station, missing)
}

async fn fetch_song_details(
    client: &ApiClient,
    ids: &[String],
) -> Result<(HashMap<String, Value>, Vec<String>)> {
    let mut songs = HashMap::new();
    let mut warnings = Vec::new();
    for (batch_index, batch) in ids.chunks(50).enumerate() {
        let joined = batch.join(",");
        let result = client
            .song_detail(&query_refs(&[("ids", joined.as_str())]))
            .await;
        match result {
            Ok(response) => {
                if response.status != 200 || value_i64(&response.body["code"]) != 200 {
                    warnings.push(format!(
                        "歌曲详情批次 {} 返回 code={}",
                        batch_index + 1,
                        response.body.get("code").cloned().unwrap_or(Value::Null)
                    ));
                    continue;
                }
                if let Some(items) = response.body.get("songs").and_then(Value::as_array) {
                    for song in items {
                        if let Some(id) = song.get("id") {
                            songs.insert(value_string(id), song.clone());
                        }
                    }
                }
            }
            Err(err) => warnings.push(format!(
                "歌曲详情批次 {} 失败: {err}",
                batch_index + 1
            )),
        }
    }
    Ok((songs, warnings))
}

async fn fetch_url_batch(
    client: &ApiClient,
    ids: &[String],
    br: &str,
) -> (HashMap<String, Option<Value>>, HashSet<String>, Vec<String>) {
    let mut items: HashMap<String, Option<Value>> = HashMap::new();
    let mut failed: HashSet<String> = HashSet::new();
    let mut warnings = Vec::new();
    for batch in ids.chunks(50) {
        let joined = batch.join(",");
        let result = client
            .song_url(&query_refs(&[("id", joined.as_str()), ("br", br)]))
            .await;
        match result {
            Ok(response) => {
                if response.status != 200 || value_i64(&response.body["code"]) != 200 {
                    warnings.push(format!(
                        "在线取流检查(br={br})失败: {}",
                        response
                            .body
                            .get("code")
                            .cloned()
                            .unwrap_or(Value::Null)
                    ));
                    for id in batch {
                        failed.insert(id.clone());
                    }
                    continue;
                }
                let data = response
                    .body
                    .get("data")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                let by_id: HashMap<String, Value> = data
                    .into_iter()
                    .filter_map(|item| {
                        item.get("id")
                            .map(|id| (value_string(id), item.clone()))
                    })
                    .collect();
                for id in batch {
                    items.insert(id.clone(), by_id.get(id).cloned());
                }
            }
            Err(err) => {
                warnings.push(format!("在线取流检查(br={br})失败: {err}"));
                for id in batch {
                    failed.insert(id.clone());
                }
            }
        }
    }
    (items, failed, warnings)
}

fn accept_online(
    id: &str,
    item: &Value,
    level: &str,
    status: &mut HashMap<String, String>,
    details: &mut HashMap<String, OnlineDetail>,
) {
    let trial = item
        .get("freeTrialInfo")
        .map(|value| !value.is_null())
        .unwrap_or(false);
    let kind = if trial {
        "trial"
    } else if level == "exhigh" {
        "online"
    } else {
        "standard"
    };
    status.insert(id.to_string(), kind.to_string());
    let size = value_u64(item.get("size").unwrap_or(&Value::Null));
    let br = value_u64(item.get("br").unwrap_or(&Value::Null));
    let format = item
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or("mp3")
        .to_string();
    let url = item
        .get("url")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string();
    details.insert(
        id.to_string(),
        OnlineDetail {
            size,
            br,
            encode_type: format,
            level: level.to_string(),
            trial,
            url,
        },
    );
}

async fn fetch_id3_total(cdn: &reqwest::Client, url: &str) -> Option<u64> {
    let response = cdn
        .get(url)
        .header(USER_AGENT, CDN_UA)
        .header(REFERER, "https://music.163.com/")
        .header(RANGE, "bytes=0-9")
        .timeout(Duration::from_secs(8))
        .send()
        .await
        .ok()?;
    let status = response.status().as_u16();
    if status != 200 && status != 206 {
        return None;
    }
    if status == 200 && response.content_length().unwrap_or(0) > 64 {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    if bytes.len() < 10 {
        return None;
    }
    metadata::id3_total_from_header(&bytes[..10])
}

async fn fetch_online_id3_totals(
    cdn: &reqwest::Client,
    details: &HashMap<String, OnlineDetail>,
) -> HashMap<String, u64> {
    let entries: Vec<(String, String)> = details
        .iter()
        .filter(|(_, detail)| !detail.url.is_empty())
        .map(|(id, detail)| (id.clone(), detail.url.clone()))
        .collect();
    let mut totals = HashMap::new();
    for chunk in entries.chunks(16) {
        let mut set: JoinSet<Option<(String, u64)>> = JoinSet::new();
        for (id, url) in chunk {
            let cdn = cdn.clone();
            let id = id.clone();
            let url = url.clone();
            set.spawn(async move {
                fetch_id3_total(&cdn, &url)
                    .await
                    .map(|total| (id, total))
            });
        }
        while let Some(result) = set.join_next().await {
            if let Ok(Some((id, total))) = result {
                totals.insert(id, total);
            }
        }
    }
    totals
}

async fn check_online_availability(
    client: &ApiClient,
    ids: &[String],
) -> OnlineAvailability {
    let mut status: HashMap<String, String> = HashMap::new();
    let mut details: HashMap<String, OnlineDetail> = HashMap::new();
    let mut warnings = Vec::new();

    let (high_items, high_failed, mut high_warnings) =
        fetch_url_batch(client, ids, "320000").await;
    warnings.append(&mut high_warnings);

    let mut need_standard = Vec::new();
    for id in ids {
        if high_failed.contains(id) {
            status.insert(id.clone(), "unknown".to_string());
            continue;
        }
        let Some(item) = high_items.get(id) else {
            need_standard.push(id.clone());
            continue;
        };
        let item = match item {
            Some(item) => item,
            None => {
                need_standard.push(id.clone());
                continue;
            }
        };
        let url = item
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("");
        let code_ok = item
            .get("code")
            .map(|value| value_i64(value) == 200)
            .unwrap_or(true);
        if url.is_empty() || !code_ok {
            need_standard.push(id.clone());
            continue;
        }
        accept_online(id, item, "exhigh", &mut status, &mut details);
    }

    if !need_standard.is_empty() {
        let (standard_items, standard_failed, mut standard_warnings) =
            fetch_url_batch(client, &need_standard, "128000").await;
        warnings.append(&mut standard_warnings);
        for id in &need_standard {
            if standard_failed.contains(id) {
                status.insert(id.clone(), "unknown".to_string());
                continue;
            }
            let Some(item) = standard_items.get(id) else {
                status.insert(id.clone(), "unavailable".to_string());
                continue;
            };
            let item = match item {
                Some(item) => item,
                None => {
                    status.insert(id.clone(), "unavailable".to_string());
                    continue;
                }
            };
            let url = item
                .get("url")
                .and_then(Value::as_str)
                .unwrap_or("");
            let code_ok = item
                .get("code")
                .map(|value| value_i64(value) == 200)
                .unwrap_or(true);
            if url.is_empty() || !code_ok {
                status.insert(id.clone(), "unavailable".to_string());
                continue;
            }
            accept_online(id, item, "standard", &mut status, &mut details);
        }
    }

    for id in ids {
        status
            .entry(id.clone())
            .or_insert_with(|| "unknown".to_string());
    }

    OnlineAvailability {
        status,
        details,
        warnings,
    }
}

pub async fn fetch_favorite_dataset(
    client: &ApiClient,
    cdn: &reqwest::Client,
    user_id: &str,
) -> Result<Dataset> {
    let playlists = client
        .user_playlist(&query_refs(&[
            ("uid", user_id),
            ("limit", "1000"),
            ("offset", "0"),
        ]))
        .await
        .map_err(|err| anyhow!("读取歌单失败: {err}"))?;
    if playlists.status != 200 || value_i64(&playlists.body["code"]) != 200 {
        return Err(anyhow!(
            "读取歌单失败: {}",
            playlists
                .body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
        ));
    }
    let playlist_values = playlists
        .body
        .get("playlist")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let is_favorite = |item: &Value| value_i64(item.get("specialType").unwrap_or(&Value::Null)) == 5;
    let creator_is_user = |item: &Value| {
        item.get("creator")
            .and_then(|creator| creator.get("userId"))
            .map(value_string)
            .as_deref()
            == Some(user_id)
    };
    let favorite = playlist_values
        .iter()
        .find(|item| is_favorite(item) && creator_is_user(item))
        .or_else(|| playlist_values.iter().find(|item| is_favorite(item)))
        .or_else(|| {
            playlist_values.iter().find(|item| {
                item.get("name")
                    .and_then(Value::as_str)
                    .map(|name| name.contains("喜欢的音乐") || name.contains("我喜欢的音乐"))
                    .unwrap_or(false)
            })
        })
        .cloned()
        .ok_or_else(|| anyhow!("没有在账号歌单中找到“我喜欢的音乐”"))?;
    let favorite_id = favorite
        .get("id")
        .map(value_string)
        .ok_or_else(|| anyhow!("喜欢的歌单没有 id"))?;
    let favorite_name = favorite
        .get("name")
        .and_then(Value::as_str)
        .unwrap_or("我喜欢的音乐")
        .to_string();

    let detail = client
        .playlist_detail(&query_refs(&[("id", favorite_id.as_str())]))
        .await
        .map_err(|err| anyhow!("读取精确歌单失败: {err}"))?;
    if detail.status != 200 || value_i64(&detail.body["code"]) != 200 {
        return Err(anyhow!(
            "读取精确歌单失败: {}",
            detail
                .body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
        ));
    }
    let playlist = detail
        .body
        .get("playlist")
        .ok_or_else(|| anyhow!("读取精确歌单失败: 没有 playlist"))?;
    let track_ids: Vec<String> = playlist
        .get("trackIds")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.get("id"))
                .map(value_string)
                .collect()
        })
        .unwrap_or_default();
    if track_ids.is_empty() {
        return Err(anyhow!("歌单没有曲目"));
    }

    let (songs, mut warnings) = fetch_song_details(client, &track_ids).await?;
    let availability = check_online_availability(client, &track_ids).await;
    warnings.extend(availability.warnings.iter().cloned());
    let cache_list = list_cache();
    let local = read_local_favorite(&favorite_id);
    let local_available = local.error.is_none();
    let local_set: HashSet<String> = local.ids.iter().cloned().collect();
    let api_set: HashSet<String> = track_ids.iter().cloned().collect();

    let tracks: Vec<Track> = track_ids
        .iter()
        .enumerate()
        .map(|(index, id)| {
            let (name, artists, album, duration) = song_info(songs.get(id), id);
            let cache_entry = cache_list.map.get(id);
            let online_detail = availability.details.get(id);
            Track {
                id: id.clone(),
                order: (index + 1) as u32,
                name,
                artists,
                album,
                duration,
                online: availability
                    .status
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| "unknown".to_string()),
                online_size: online_detail.map(|detail| detail.size).unwrap_or(0),
                online_br: online_detail.map(|detail| detail.br).unwrap_or(0),
                online_format: online_detail
                    .map(|detail| detail.encode_type.clone())
                    .unwrap_or_default(),
                online_level: online_detail
                    .map(|detail| detail.level.clone())
                    .unwrap_or_default(),
                in_local: if local_available {
                    Some(local_set.contains(id))
                } else {
                    None
                },
                cached: cache_entry.is_some(),
                cache: cache_entry.map(|entry| TrackCache {
                    format: entry.format.clone(),
                    bitrate: entry.bitrate,
                    complete: entry.complete,
                }),
            }
        })
        .collect();

    let cached_tracks: Vec<&Track> = tracks.iter().filter(|track| track.cached).collect();
    let cached_count = cached_tracks.len();
    let complete_count = cached_tracks
        .iter()
        .filter(|track| {
            track
                .cache
                .as_ref()
                .map(|cache| cache.complete == Some(true))
                .unwrap_or(false)
        })
        .count();
    let incomplete_count = cached_tracks
        .iter()
        .filter(|track| {
            track
                .cache
                .as_ref()
                .map(|cache| cache.complete == Some(false))
                .unwrap_or(false)
        })
        .count();
    let unverified_count = cached_tracks
        .iter()
        .filter(|track| {
            track
                .cache
                .as_ref()
                .map(|cache| cache.complete.is_none())
                .unwrap_or(false)
        })
        .count();
    let online_count = tracks
        .iter()
        .filter(|track| track.online == "online" || track.online == "standard")
        .count();
    let high_quality_online_count = tracks
        .iter()
        .filter(|track| track.online == "online")
        .count();
    let standard_only_count = tracks
        .iter()
        .filter(|track| track.online == "standard")
        .count();
    let trial_count = tracks
        .iter()
        .filter(|track| track.online == "trial")
        .count();
    let unavailable_count = tracks
        .iter()
        .filter(|track| track.online == "unavailable")
        .count();
    let online_unknown_count = tracks
        .iter()
        .filter(|track| track.online == "unknown")
        .count();
    let only_api_ids: Vec<String> = if local_available {
        track_ids
            .iter()
            .filter(|id| !local_set.contains(*id))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let only_local_ids: Vec<String> = if local_available {
        local
            .ids
            .iter()
            .filter(|id| !api_set.contains(*id))
            .cloned()
            .collect()
    } else {
        Vec::new()
    };
    let mut format_counts: HashMap<String, usize> = HashMap::new();
    for track in &cached_tracks {
        let format = track
            .cache
            .as_ref()
            .map(|cache| cache.format.clone())
            .unwrap_or_else(|| "unknown".to_string());
        *format_counts.entry(format).or_insert(0) += 1;
    }
    let cache_extra_count = cache_list
        .map
        .keys()
        .filter(|id| !api_set.contains(*id))
        .count();
    let favorite_info = FavoriteInfo {
        id: favorite_id.clone(),
        name: favorite_name,
        track_count: tracks.len(),
    };
    let stats = Stats {
        api_count: tracks.len(),
        local_count: if local_available { Some(local.count()) } else { None },
        only_api_count: if local_available {
            Some(only_api_ids.len())
        } else {
            None
        },
        only_local_count: if local_available {
            Some(only_local_ids.len())
        } else {
            None
        },
        cached_count,
        complete_count,
        missing_count: tracks.len() - cached_count,
        online_count,
        high_quality_online_count,
        standard_only_count,
        trial_count,
        unavailable_count,
        online_unknown_count,
        incomplete_count,
        unverified_count,
        cache_file_count: cache_list.file_count,
        cache_unique_count: cache_list.unique_count,
        cache_extra_count,
        format_counts,
        local_available,
    };
    let online_id3_totals = fetch_online_id3_totals(cdn, &availability.details).await;
    let (station, missing) = build_station(&tracks, &cache_list.map, &online_id3_totals);
    let loaded_at = Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true);
    Ok(Dataset {
        favorite: favorite_info,
        tracks,
        diffs: Diffs {
            only_api_ids,
            only_local_ids,
        },
        local_available,
        local_error: local.error.clone(),
        warnings,
        stats,
        loaded_at,
        station,
        missing,
    })
}

use crate::model::User;
use crate::paths;
use aes_gcm::aead::{Aead, KeyInit};
use aes_gcm::{Aes256Gcm, Nonce};
use anyhow::{anyhow, bail, Context, Result};
use base64::Engine;
use ncm_api_rs::{ApiClient, Query};
use rusqlite::{Connection, OpenFlags};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};

/// Build an ncm-api-rs query from string pairs.
pub fn query(pairs: &[(&str, String)]) -> Query {
    let mut query = Query::new();
    for (key, value) in pairs {
        query = query.param(key, value);
    }
    query
}

pub fn query_refs(pairs: &[(&str, &str)]) -> Query {
    let owned: Vec<(&str, String)> = pairs
        .iter()
        .map(|(key, value)| (*key, (*value).to_string()))
        .collect();
    query(&owned)
}

pub fn client_for(cookie: &str) -> ApiClient {
    ApiClient::new(if cookie.trim().is_empty() {
        None
    } else {
        Some(cookie.to_string())
    })
}

pub fn value_i64(value: &Value) -> i64 {
    value
        .as_i64()
        .or_else(|| value.as_u64().map(|number| number as i64))
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .or_else(|| value.as_f64().map(|number| number as i64))
        .unwrap_or(0)
}

pub fn value_u64(value: &Value) -> u64 {
    value
        .as_u64()
        .or_else(|| value.as_i64().map(|number| number.max(0) as u64))
        .or_else(|| value.as_str().and_then(|text| text.parse().ok()))
        .or_else(|| value.as_f64().map(|number| number.max(0.0) as u64))
        .unwrap_or(0)
}

pub fn value_string(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Number(number) => number.to_string(),
        Value::Bool(flag) => flag.to_string(),
        _ => String::new(),
    }
}

pub fn profile_to_user(profile: &Value) -> Option<User> {
    let user_id = profile.get("userId")?;
    Some(User {
        user_id: value_string(user_id),
        nickname: profile
            .get("nickname")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        avatar_url: profile
            .get("avatarUrl")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
    })
}

pub fn parse_cookie_header(header: &str) -> BTreeMap<String, String> {
    let mut cookies = BTreeMap::new();
    for item in header.split(';') {
        let Some((name, value)) = item.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        cookies.insert(name.to_string(), value.trim().to_string());
    }
    cookies
}

pub fn serialize_cookie_header(cookies: &BTreeMap<String, String>) -> String {
    cookies
        .iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ")
}

/// Merge the Set-Cookie headers returned by ncm-api-rs into an existing
/// cookie header. ncm-api-rs returns full Set-Cookie lines (with Domain
/// stripped), so only the first name=value pair is relevant.
pub fn merge_cookie_header(header: &str, set_cookies: &[String]) -> String {
    let mut cookies = parse_cookie_header(header);
    for raw in set_cookies {
        let lower = raw.to_ascii_lowercase();
        let first = raw.split(';').next().unwrap_or("");
        let Some((name, value)) = first.split_once('=') else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() {
            continue;
        }
        if lower.contains("max-age=0") {
            cookies.remove(name);
        } else {
            cookies.insert(name.to_string(), value.trim().to_string());
        }
    }
    serialize_cookie_header(&cookies)
}

fn unwrap_client_key() -> Result<Vec<u8>> {
    let prefs_path = paths::client_prefs();
    if !prefs_path.exists() {
        bail!("未找到电脑端网易云客户端的登录数据，请先打开网易云客户端并确认已登录");
    }
    let text = std::fs::read_to_string(&prefs_path).context("读取客户端 LocalPrefs.json 失败")?;
    let prefs: Value = serde_json::from_str(&text).context("解析客户端 LocalPrefs.json 失败")?;
    let encoded = prefs
        .get("os_crypt")
        .and_then(|value| value.get("encrypted_key"))
        .and_then(Value::as_str)
        .ok_or_else(|| anyhow!("网易云客户端中没有 os_crypt.encrypted_key"))?;
    let wrapped = base64::engine::general_purpose::STANDARD
        .decode(encoded)
        .context("解码 os_crypt.encrypted_key 失败")?;
    if wrapped.len() < 5 || &wrapped[..5] != b"DPAPI" {
        bail!("网易云客户端的加密密钥格式不是预期的 DPAPI 格式");
    }
    let key = dpapi_unprotect(&wrapped[5..])?;
    if key.len() != 32 {
        bail!("DPAPI 返回了异常长度的密钥 ({})", key.len());
    }
    Ok(key)
}

#[cfg(windows)]
fn dpapi_unprotect(blob: &[u8]) -> Result<Vec<u8>> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{CryptUnprotectData, CRYPT_INTEGER_BLOB};

    let mut input = CRYPT_INTEGER_BLOB {
        cbData: blob.len() as u32,
        pbData: blob.as_ptr() as *mut u8,
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    let ok = unsafe {
        CryptUnprotectData(
            &mut input,
            std::ptr::null_mut(),
            std::ptr::null(),
            std::ptr::null_mut(),
            std::ptr::null(),
            0,
            &mut output,
        )
    };
    if ok == 0 {
        bail!("DPAPI 解密失败");
    }
    let result = unsafe {
        std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
    };
    unsafe {
        LocalFree(output.pbData as _);
    }
    Ok(result)
}

#[cfg(not(windows))]
fn dpapi_unprotect(_blob: &[u8]) -> Result<Vec<u8>> {
    bail!("DPAPI only available on Windows")
}

fn decrypt_client_cookie(encrypted: &[u8], host: &str, key: &[u8]) -> Option<String> {
    if encrypted.len() < 31 {
        return None;
    }
    let prefix = &encrypted[..3];
    if prefix != b"v10" && prefix != b"v11" {
        return None;
    }
    let nonce = &encrypted[3..15];
    let ciphertext = &encrypted[15..encrypted.len() - 16];
    let tag = &encrypted[encrypted.len() - 16..];
    let cipher = Aes256Gcm::new_from_slice(key).ok()?;
    let mut payload = Vec::with_capacity(ciphertext.len() + tag.len());
    payload.extend_from_slice(ciphertext);
    payload.extend_from_slice(tag);
    let mut plain = cipher.decrypt(Nonce::from_slice(nonce), payload.as_ref()).ok()?;

    let host_hash = Sha256::digest(host.as_bytes());
    if plain.len() >= 32 && plain[..32] == host_hash[..] {
        plain = plain[32..].to_vec();
    }
    String::from_utf8(plain).ok()
}

pub fn read_client_cookie_header() -> Result<String> {
    let prefs = paths::client_prefs();
    let cookie_db = paths::client_cookie_db();
    if !prefs.exists() || !cookie_db.exists() {
        bail!("未找到电脑端网易云客户端的登录数据，请先打开网易云客户端并确认已登录");
    }
    let key = unwrap_client_key()?;
    let connection = Connection::open_with_flags(
        &cookie_db,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .context("读取电脑端网易云 cookie 失败")?;
    let mut statement = connection
        .prepare(
            "SELECT host_key, name, path, value, encrypted_value FROM cookies \
             WHERE host_key IN ('.music.163.com', 'music.163.com', '.163.com') AND path = '/' \
             ORDER BY host_key, name",
        )
        .context("查询电脑端网易云 cookie 失败")?;
    let rows = statement
        .query_map([], |row| {
            let host: String = row.get(0)?;
            let name: String = row.get(1)?;
            let value: Option<String> = row.get(3)?;
            let encrypted: Vec<u8> = row.get(4)?;
            Ok((host, name, value, encrypted))
        })
        .context("读取电脑端网易云 cookie 失败")?;

    let mut cookies = HashMap::new();
    for row in rows {
        let (host, name, value, encrypted) = row?;
        let mut plain = value.unwrap_or_default();
        if plain.is_empty() {
            plain = decrypt_client_cookie(&encrypted, &host, &key).unwrap_or_default();
        }
        if !plain.is_empty() {
            cookies.insert(name, plain);
        }
    }
    if !cookies.contains_key("MUSIC_U") {
        bail!("电脑端网易云 cookie 中没有 MUSIC_U，请确认客户端已登录");
    }
    let header = cookies
        .into_iter()
        .map(|(name, value)| format!("{name}={value}"))
        .collect::<Vec<_>>()
        .join("; ");
    Ok(header)
}

use crate::auth::{
    client_for, merge_cookie_header, profile_to_user, query_refs, read_client_cookie_header,
    value_i64,
};
use crate::dataset::fetch_favorite_dataset;
use crate::model::{Dataset, SavedSession, StatePayload, User};
use crate::paths;
use anyhow::{anyhow, bail, Context, Result};
use chrono::{SecondsFormat, Utc};
use ncm_api_rs::{ApiClient, Query};
use reqwest::header::{RANGE, REFERER, USER_AGENT};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::Mutex as AsyncMutex;

const CDN_UA: &str = "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) NeteaseMusicDesktop/2.3.17.1034";

#[derive(Debug, Clone)]
struct CachedUrl {
    url: String,
    br: String,
    expires_at: Instant,
}

pub struct AppState {
    client: Mutex<ApiClient>,
    cookie: Mutex<String>,
    session: Mutex<Option<User>>,
    dataset: RwLock<Option<Arc<Dataset>>>,
    load_lock: AsyncMutex<()>,
    online_urls: Mutex<HashMap<String, CachedUrl>>,
    data_dir: PathBuf,
    runtime: Handle,
    cdn: reqwest::Client,
}

impl AppState {
    pub fn new(data_dir: PathBuf, runtime: Handle) -> Result<Self> {
        std::fs::create_dir_all(&data_dir).context("创建数据目录失败")?;
        let (cookie, user) = load_saved_session(&data_dir);
        let client = client_for(&cookie);
        let cdn = reqwest::Client::builder()
            .timeout(Duration::from_secs(45))
            .build()
            .context("创建 CDN HTTP 客户端失败")?;
        Ok(Self {
            client: Mutex::new(client),
            cookie: Mutex::new(cookie),
            session: Mutex::new(user),
            dataset: RwLock::new(None),
            load_lock: AsyncMutex::new(()),
            online_urls: Mutex::new(HashMap::new()),
            data_dir,
            runtime,
            cdn,
        })
    }

    pub fn client(&self) -> ApiClient {
        self.client
            .lock()
            .map(|client| client.clone())
            .unwrap_or_else(|_| client_for(""))
    }

    fn cookie_string(&self) -> String {
        self.cookie
            .lock()
            .map(|cookie| cookie.clone())
            .unwrap_or_default()
    }

    fn apply_cookie(&self, cookie: &str) {
        if let Ok(mut client) = self.client.lock() {
            client.set_cookie(cookie.to_string());
        }
        if let Ok(mut current) = self.cookie.lock() {
            *current = cookie.to_string();
        }
        if let Ok(mut cache) = self.online_urls.lock() {
            cache.clear();
        }
    }

    pub fn has_session(&self) -> bool {
        let has_user = self
            .session
            .lock()
            .map(|session| session.is_some())
            .unwrap_or(false);
        has_user && !self.cookie_string().is_empty()
    }

    pub fn current_user(&self) -> Option<User> {
        self.session
            .lock()
            .ok()
            .and_then(|session| session.clone())
    }

    pub fn dataset_snapshot(&self) -> Option<Arc<Dataset>> {
        self.dataset
            .read()
            .ok()
            .and_then(|dataset| dataset.clone())
    }

    fn persist_session(&self) -> Result<()> {
        let Some(user) = self.current_user() else {
            return Ok(());
        };
        std::fs::create_dir_all(&self.data_dir)?;
        let saved = SavedSession {
            cookie: self.cookie_string(),
            cookies: Vec::new(),
            user,
            saved_at: Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
        };
        std::fs::write(
            paths::session_file(&self.data_dir),
            serde_json::to_string_pretty(&saved)?,
        )?;
        Ok(())
    }

    fn clear_session(&self) {
        self.apply_cookie("");
        if let Ok(mut session) = self.session.lock() {
            *session = None;
        }
        if let Ok(mut dataset) = self.dataset.write() {
            *dataset = None;
        }
        if let Ok(mut cache) = self.online_urls.lock() {
            cache.clear();
        }
        let session_file = paths::session_file(&self.data_dir);
        if session_file.exists() {
            let _ = std::fs::remove_file(session_file);
        }
        let station_file = paths::station_file(&self.data_dir);
        if station_file.exists() {
            let _ = std::fs::remove_file(station_file);
        }
    }

    async fn validate_account(&self) -> Result<Option<User>> {
        let client = self.client();
        let response = client
            .login_status(&Query::new())
            .await
            .context("读取网易云账号信息失败")?;
        if response.status != 200 || value_i64(&response.body["code"]) != 200 {
            return Ok(None);
        }
        let Some(profile) = response.body.get("profile") else {
            return Ok(None);
        };
        if profile.is_null() {
            return Ok(None);
        }
        Ok(profile_to_user(profile))
    }

    pub async fn get_state(&self) -> Result<Value> {
        if !self.has_session() {
            return Ok(json!({"loggedIn": false}));
        }
        let Some(user) = self.validate_account().await? else {
            self.clear_session();
            return Ok(json!({"loggedIn": false}));
        };
        if let Ok(mut session) = self.session.lock() {
            *session = Some(user.clone());
        }
        let _ = self.persist_session();
        self.ensure_dataset().await?;
        let dataset = self
            .dataset_snapshot()
            .ok_or_else(|| anyhow!("歌单尚未加载"))?;
        let payload = dataset.state_payload(&user);
        Ok(serde_json::to_value(payload)?)
    }

    async fn ensure_dataset(&self) -> Result<Arc<Dataset>> {
        if let Some(dataset) = self.dataset_snapshot() {
            return Ok(dataset);
        }
        self.load_dataset(false).await
    }

    async fn load_dataset(&self, force: bool) -> Result<Arc<Dataset>> {
        if !force {
            if let Some(dataset) = self.dataset_snapshot() {
                return Ok(dataset);
            }
        }
        let _guard = self.load_lock.lock().await;
        if !force {
            if let Some(dataset) = self.dataset_snapshot() {
                return Ok(dataset);
            }
        }
        let user = self
            .current_user()
            .ok_or_else(|| anyhow!("未登录"))?;
        let client = self.client();
        let dataset = fetch_favorite_dataset(&client, &self.cdn, &user.user_id).await?;
        self.write_station_file(&dataset);
        let dataset = Arc::new(dataset);
        if let Ok(mut slot) = self.dataset.write() {
            *slot = Some(dataset.clone());
        }
        Ok(dataset)
    }

    fn write_station_file(&self, dataset: &Dataset) {
        let station: Vec<Value> = dataset
            .station
            .iter()
            .map(|entry| {
                let mut object = serde_json::Map::new();
                object.insert("id".to_string(), json!(&entry.id));
                object.insert("order".to_string(), json!(entry.order));
                object.insert("title".to_string(), json!(&entry.title));
                object.insert("artists".to_string(), json!(&entry.artists));
                object.insert("file".to_string(), json!(&entry.file));
                object.insert("source".to_string(), json!(&entry.source));
                if let Some(uc_path) = &entry.uc_path {
                    object.insert("ucPath".to_string(), json!(uc_path));
                }
                object.insert("size".to_string(), json!(entry.size));
                object.insert("format".to_string(), json!(&entry.format));
                object.insert("bitrate".to_string(), json!(entry.bitrate));
                object.insert("br".to_string(), json!(entry.br));
                object.insert("level".to_string(), json!(&entry.level));
                Value::Object(object)
            })
            .collect();
        let manifest = json!({
            "version": 2,
            "source": "ncm-api-rs",
            "generatedAt": Utc::now().to_rfc3339_opts(SecondsFormat::Millis, true),
            "favorite": {
                "id": &dataset.favorite.id,
                "name": &dataset.favorite.name,
                "apiCount": dataset.favorite.track_count,
            },
            "station": station,
            "missing": &dataset.missing,
        });
        if let Ok(text) = serde_json::to_string_pretty(&manifest) {
            if let Err(err) = std::fs::write(paths::station_file(&self.data_dir), text) {
                eprintln!("[station] could not write station.json: {err}");
            }
        }
    }

    pub async fn refresh(&self) -> Result<Value> {
        if !self.has_session() {
            bail!("未登录");
        }
        let Some(user) = self.validate_account().await? else {
            self.clear_session();
            bail!("登录已失效");
        };
        if let Ok(mut session) = self.session.lock() {
            *session = Some(user.clone());
        }
        let _ = self.persist_session();
        if let Ok(mut dataset) = self.dataset.write() {
            *dataset = None;
        }
        if let Ok(mut cache) = self.online_urls.lock() {
            cache.clear();
        }
        let dataset = self.load_dataset(true).await?;
        let payload: StatePayload = dataset.state_payload(&user);
        Ok(serde_json::to_value(payload)?)
    }

    pub async fn login_from_client(&self) -> Result<User> {
        let cookie = tokio::task::spawn_blocking(read_client_cookie_header)
            .await
            .map_err(|err| anyhow!("读取客户端登录态任务失败: {err}"))??;
        let trial = client_for(&cookie);
        let response = trial
            .login_status(&Query::new())
            .await
            .context("验证电脑端网易云登录态失败")?;
        let profile = response
            .body
            .get("profile")
            .filter(|profile| !profile.is_null())
            .ok_or_else(|| anyhow!("电脑端网易云的登录态已失效，请打开电脑端客户端重新登录后再试"))?;
        let user = profile_to_user(profile)
            .ok_or_else(|| anyhow!("电脑端网易云的登录态已失效，请打开电脑端客户端重新登录后再试"))?;
        self.apply_cookie(&cookie);
        if let Ok(mut session) = self.session.lock() {
            *session = Some(user.clone());
        }
        if let Ok(mut dataset) = self.dataset.write() {
            *dataset = None;
        }
        self.persist_session()?;
        Ok(user)
    }

    pub async fn start_qr(&self) -> Result<Value> {
        let client = self.client();
        let response = client
            .login_qr_key(&Query::new())
            .await
            .context("生成登录二维码失败")?;
        let unikey = response
            .body
            .get("unikey")
            .and_then(Value::as_str)
            .or_else(|| {
                response
                    .body
                    .get("data")
                    .and_then(|data| data.get("unikey"))
                    .and_then(Value::as_str)
            })
            .unwrap_or("")
            .to_string();
        if unikey.is_empty() {
            bail!(
                "{}",
                response
                    .body
                    .get("message")
                    .and_then(Value::as_str)
                    .unwrap_or("网易云没有返回二维码 key")
            );
        }
        let merged = merge_cookie_header(&self.cookie_string(), &response.cookie);
        self.apply_cookie(&merged);
        let url = format!("https://music.163.com/login?codekey={unikey}");
        Ok(json!({"key": unikey, "url": url}))
    }

    pub async fn check_qr(&self, key: &str) -> Result<Value> {
        let client = self.client();
        let response = client
            .login_qr_check(&Query::new().param("key", key))
            .await
            .context("检查扫码状态失败")?;
        let merged = merge_cookie_header(&self.cookie_string(), &response.cookie);
        self.apply_cookie(&merged);
        let code = value_i64(&response.body["code"]);
        if code == 803 {
            let Some(user) = self.validate_account().await? else {
                bail!("扫码成功但无法读取账号信息，请刷新二维码重试");
            };
            if let Ok(mut session) = self.session.lock() {
                *session = Some(user.clone());
            }
            if let Ok(mut dataset) = self.dataset.write() {
                *dataset = None;
            }
            self.persist_session()?;
            return Ok(json!({
                "code": 803,
                "message": response.body.get("message").and_then(Value::as_str).unwrap_or("授权登录成功"),
                "loggedIn": true,
                "user": user,
            }));
        }
        Ok(json!({
            "code": code,
            "message": response.body.get("message").and_then(Value::as_str).unwrap_or(""),
            "loggedIn": false,
        }))
    }

    pub fn logout(&self) {
        self.clear_session();
    }

    async fn resolve_online_url(&self, id: &str, br: &str) -> Result<String> {
        if let Ok(cache) = self.online_urls.lock() {
            if let Some(entry) = cache.get(id) {
                if entry.br == br && entry.expires_at > Instant::now() + Duration::from_secs(60) {
                    return Ok(entry.url.clone());
                }
            }
        }
        let client = self.client();
        let response = client
            .song_url(&query_refs(&[("id", id), ("br", br)]))
            .await
            .context("获取在线播放地址失败")?;
        if response.status != 200 || value_i64(&response.body["code"]) != 200 {
            bail!("获取在线播放地址失败: code={}", response.body.get("code").cloned().unwrap_or(Value::Null));
        }
        let url = response
            .body
            .get("data")
            .and_then(Value::as_array)
            .and_then(|items| items.first())
            .and_then(|item| item.get("url"))
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if url.is_empty() {
            bail!("网易云没有返回播放地址");
        }
        if let Ok(mut cache) = self.online_urls.lock() {
            cache.insert(
                id.to_string(),
                CachedUrl {
                    url: url.clone(),
                    br: br.to_string(),
                    expires_at: Instant::now() + Duration::from_secs(600),
                },
            );
        }
        Ok(url)
    }

    fn drop_online_url(&self, id: &str) {
        if let Ok(mut cache) = self.online_urls.lock() {
            cache.remove(id);
        }
    }

    async fn fetch_online_range(
        &self,
        id: &str,
        br: &str,
        start: u64,
        end: u64,
    ) -> Result<Vec<u8>> {
        for attempt in 0..2 {
            let url = self.resolve_online_url(id, br).await?;
            let response = self
                .cdn
                .get(&url)
                .header(USER_AGENT, CDN_UA)
                .header(REFERER, "https://music.163.com/")
                .header(RANGE, format!("bytes={start}-{end}"))
                .send()
                .await;
            let response = match response {
                Ok(response) => response,
                Err(err) => {
                    self.drop_online_url(id);
                    if attempt == 1 {
                        return Err(anyhow!("读取在线音频失败: {err}"));
                    }
                    continue;
                }
            };
            let status = response.status().as_u16();
            if status != 200 && status != 206 {
                self.drop_online_url(id);
                if attempt == 1 {
                    bail!("音频 CDN HTTP {status}");
                }
                continue;
            }
            let bytes = response.bytes().await.context("读取在线音频字节失败")?;
            if status == 200 {
                let begin = start as usize;
                let end = (end as usize + 1).min(bytes.len());
                if begin >= bytes.len() {
                    return Ok(Vec::new());
                }
                return Ok(bytes[begin..end].to_vec());
            }
            return Ok(bytes.to_vec());
        }
        bail!("无法读取在线歌曲音频")
    }

    pub fn read_online_sync(
        &self,
        id: &str,
        br: &str,
        start: u64,
        length: u64,
    ) -> Result<Vec<u8>> {
        if length == 0 {
            return Ok(Vec::new());
        }
        let end = start
            .checked_add(length)
            .and_then(|value| value.checked_sub(1))
            .ok_or_else(|| anyhow!("无效的读取范围"))?;
        self.runtime
            .block_on(self.fetch_online_range(id, br, start, end))
    }
}

fn load_saved_session(data_dir: &std::path::Path) -> (String, Option<User>) {
    let path = paths::session_file(data_dir);
    if !path.exists() {
        return (String::new(), None);
    }
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(_) => return (String::new(), None),
    };
    let saved: SavedSession = match serde_json::from_str(&text) {
        Ok(saved) => saved,
        Err(_) => return (String::new(), None),
    };
    let mut cookie = saved.cookie;
    if cookie.is_empty() && !saved.cookies.is_empty() {
        cookie = saved
            .cookies
            .into_iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect::<Vec<_>>()
            .join("; ");
    }
    (cookie, Some(saved.user))
}

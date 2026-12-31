use crate::app::AppState;
use crate::install;
use crate::model::{StatePayload, Track, User};
use anyhow::{anyhow, Result};
use qrcode::types::Color as QrColor;
use qrcode::{EcLevel, QrCode};
use serde_json::Value;
use std::ffi::c_void;
use std::path::Path;
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::runtime::Handle;
use windows_sys::Win32::Foundation::{HWND, HINSTANCE, LPARAM, LRESULT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{
    CreateDIBSection, CreateFontW, DeleteObject, GetDC, GetStockObject, GetSysColorBrush, ReleaseDC,
    SetBkMode, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS,
    COLOR_BTNFACE, DEFAULT_CHARSET, DEFAULT_GUI_FONT, DEFAULT_PITCH, DIB_RGB_COLORS, FF_DONTCARE,
    HBITMAP, HBRUSH, HDC, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS, TRANSPARENT, UpdateWindow,
};
use windows_sys::Win32::System::SystemServices::{
    SS_BITMAP, SS_CENTER, SS_CENTERIMAGE, SS_LEFT,
};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{
    InitCommonControlsEx, ICC_LISTVIEW_CLASSES, INITCOMMONCONTROLSEX, LVCF_SUBITEM, LVCF_TEXT,
    LVCF_WIDTH, LVCOLUMNW, LVIF_TEXT, LVITEMW, LVM_DELETEALLITEMS, LVM_INSERTCOLUMNW,
    LVM_INSERTITEMW, LVM_SETEXTENDEDLISTVIEWSTYLE, LVM_SETITEMTEXTW, LVS_EX_FULLROWSELECT,
    LVS_EX_GRIDLINES, LVS_REPORT, LVS_SHOWSELALWAYS, LVS_SINGLESEL,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::EnableWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetMessageW,
    GetWindowLongPtrW, IDI_APPLICATION, IDYES, IsWindow, LoadCursorW, LoadIconW, MB_ICONINFORMATION,
    MB_ICONQUESTION, MB_OK, MB_YESNO, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassExW,
    SendMessageW, SetForegroundWindow, SetTimer, SetWindowLongPtrW, SetWindowTextW, ShowWindow,
    TranslateMessage, BN_CLICKED, BS_PUSHBUTTON, CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, IDC_ARROW,
    IMAGE_BITMAP, MSG, STM_SETIMAGE, SW_HIDE, SW_SHOW, WM_CLOSE, WM_COMMAND, WM_CTLCOLORSTATIC,
    WM_DESTROY, WM_SETFONT, WM_TIMER, WNDCLASSEXW, WS_BORDER, WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN,
    WS_EX_CLIENTEDGE, WS_MINIMIZEBOX, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

const WINDOW_CLASS: &str = "NeteaseGtaSelfRadioNative";
const SETTINGS_CLASS: &str = "NeteaseGtaSelfRadioSettings";
const WINDOW_TITLE: &str = crate::paths::APP_DISPLAY_NAME;
const WINDOW_WIDTH: i32 = 1000;
const WINDOW_HEIGHT: i32 = 740;
const TIMER_ID: usize = 1;

const ID_CLIENT_LOGIN: u16 = 102;
const ID_REFRESH: u16 = 103;
const ID_LOGOUT: u16 = 104;
const ID_OPEN_MUSIC: u16 = 105;
const ID_INSTALL_STARTUP: u16 = 106;
const ID_REMOVE_STARTUP: u16 = 107;
const ID_INSTALL_WINFSP: u16 = 108;
const ID_EXIT: u16 = 109;
const ID_SETTINGS: u16 = 110;
const ID_CLOSE_SETTINGS: u16 = 111;
const ID_CLEANUP: u16 = 112;
const ID_UNINSTALL_WINFSP: u16 = 113;

const ID_STATUS: u16 = 201;
const ID_STATS: u16 = 202;
const ID_QR_IMAGE: u16 = 203;
const ID_QR_STATUS: u16 = 204;
const ID_MESSAGE: u16 = 205;
const ID_TRACKS: u16 = 206;
const ID_QR_PLACEHOLDER: u16 = 207;

struct UiData {
    user: Option<User>,
    payload: Option<StatePayload>,
    message: String,
    qr_url: Option<String>,
    qr_message: String,
}

struct UiShared {
    revision: AtomicU64,
    generation: AtomicU64,
    winfsp_installing: AtomicBool,
    model: Mutex<UiData>,
}

impl UiShared {
    fn new() -> Self {
        Self {
            revision: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            winfsp_installing: AtomicBool::new(false),
            model: Mutex::new(UiData {
                user: None,
                payload: None,
                message: "正在读取账号状态…".to_string(),
                qr_url: None,
                qr_message: "正在生成二维码…".to_string(),
            }),
        }
    }

    fn bump(&self) {
        self.revision.fetch_add(1, Ordering::SeqCst);
    }

    fn set_message(&self, message: impl Into<String>) {
        if let Ok(mut data) = self.model.lock() {
            data.message = message.into();
        }
        self.bump();
    }

    fn set_qr(&self, url: Option<String>, message: impl Into<String>) {
        if let Ok(mut data) = self.model.lock() {
            data.qr_url = url;
            data.qr_message = message.into();
        }
        self.bump();
    }

    fn clear_login(&self) {
        if let Ok(mut data) = self.model.lock() {
            data.user = None;
            data.payload = None;
            data.qr_url = None;
            data.qr_message = "正在生成二维码…".to_string();
        }
        self.bump();
    }

    fn apply_state_value(&self, value: Value) {
        let logged = value
            .get("loggedIn")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if !logged {
            if let Ok(mut data) = self.model.lock() {
                data.user = None;
                data.payload = None;
                data.message = "未登录".to_string();
                data.qr_url = None;
                data.qr_message = "正在生成二维码…".to_string();
            }
            self.bump();
            return;
        }
        let payload: StatePayload = match serde_json::from_value(value) {
            Ok(payload) => payload,
            Err(err) => {
                if let Ok(mut data) = self.model.lock() {
                    data.message = format!("歌单数据解析失败: {err}");
                }
                self.bump();
                return;
            }
        };
        let user = payload.user.clone();
        if let Ok(mut data) = self.model.lock() {
            data.user = Some(user);
            data.payload = Some(payload);
            data.message = "歌单加载完成".to_string();
            data.qr_url = None;
            data.qr_message = "已登录".to_string();
        }
        self.bump();
    }
}

struct UiContext {
    hwnd: HWND,
    state: Arc<AppState>,
    runtime: Handle,
    shared: Arc<UiShared>,
    mount: String,
    status: HWND,
    stats: HWND,
    message: HWND,
    qr_image: HWND,
    qr_placeholder: HWND,
    qr_status: HWND,
    tracks: HWND,
    client_button: HWND,
    refresh_button: HWND,
    logout_button: HWND,
    settings_window: HWND,
    settings_winfsp_status: HWND,
    settings_install_button: HWND,
    settings_uninstall_button: HWND,
    settings_message: HWND,
    revision: u64,
    user: Option<User>,
    payload: Option<StatePayload>,
    message_text: String,
    qr_url: Option<String>,
    qr_message: String,
    last_status: String,
    last_stats: String,
    last_message: String,
    last_qr_status: String,
    last_qr_url: Option<String>,
    last_qr_placeholder: String,
    qr_image_visible: Option<bool>,
    last_logged: Option<bool>,
    last_settings_winfsp_label: String,
    last_settings_winfsp_enabled: Option<bool>,
    last_settings_uninstall_enabled: Option<bool>,
    last_settings_status: String,
    last_settings_message: String,
    qr_bitmap: HBITMAP,
}

unsafe fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain(std::iter::once(0)).collect()
}

unsafe fn set_text(hwnd: HWND, text: &str) {
    let text = wide(text);
    SetWindowTextW(hwnd, text.as_ptr());
}

unsafe fn get_context(hwnd: HWND) -> Option<&'static mut UiContext> {
    let pointer = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut UiContext;
    if pointer.is_null() {
        None
    } else {
        Some(&mut *pointer)
    }
}

fn cache_text(track: &Track) -> String {
    if !track.cached {
        return "未缓存".to_string();
    }
    let Some(cache) = track.cache.as_ref() else {
        return "缓存未校验".to_string();
    };
    let format = if cache.format.is_empty() {
        "缓存".to_string()
    } else {
        cache.format.to_uppercase()
    };
    match cache.complete {
        Some(false) => "缓存不完整".to_string(),
        None => format!("{format} · 未校验"),
        Some(true) => {
            if cache.bitrate > 0 {
                format!("{format} · {}k", cache.bitrate)
            } else {
                format
            }
        }
    }
}

fn online_text(track: &Track) -> String {
    match track.online.as_str() {
        "online" => "可取流 · 320k".to_string(),
        "standard" => "可取流 · 128k".to_string(),
        "trial" => "仅试听".to_string(),
        "unavailable" => "不可用".to_string(),
        _ => "未检测".to_string(),
    }
}

fn source_text(track: &Track) -> String {
    if track.cache.as_ref().map(|cache| cache.complete == Some(true)).unwrap_or(false)
        && (track
            .cache
            .as_ref()
            .map(|cache| cache.format == "m4a" || cache.format == "mp3")
            .unwrap_or(false))
    {
        return "本地缓存".to_string();
    }
    if (track.online == "online" || track.online == "standard")
        && track.online_size > 0
        && (track.online_format == "m4a" || track.online_format == "mp3")
    {
        return "在线取流".to_string();
    }
    if track.online == "trial" {
        return "仅试听".to_string();
    }
    "不可用".to_string()
}

fn open_gta_music(shared: &UiShared) {
    let dirs: Vec<_> = crate::paths::gta_user_music_dirs()
        .into_iter()
        .filter(|path| path.exists())
        .collect();
    if dirs.is_empty() {
        shared.set_message("未找到 GTA V / GTA V Enhanced 的 User Music 目录");
        return;
    }
    let count = dirs.len();
    let mut opened = 0;
    for path in dirs {
        match Command::new("explorer").arg(&path).spawn() {
            Ok(_) => opened += 1,
            Err(err) => eprintln!(
                "[shortcut] could not open GTA User Music directory {}: {err}",
                path.display()
            ),
        }
    }
    if opened == 0 {
        shared.set_message("打开 GTA 音乐目录失败");
    } else if count > 1 {
        shared.set_message("已打开 GTA V 和 GTA V Enhanced 音乐目录");
    } else {
        shared.set_message("已打开 GTA 音乐目录");
    }
}

fn spawn_state_load(
    app: Arc<AppState>,
    shared: Arc<UiShared>,
    runner: Handle,
    generation: u64,
    message: &'static str,
) {
    shared.set_message(message);
    runner.clone().spawn(async move {
        match app.get_state().await {
            Ok(value) => {
                if shared.generation.load(Ordering::SeqCst) == generation {
                    shared.apply_state_value(value);
                    let logged_in = shared
                        .model
                        .lock()
                        .map(|data| data.user.is_some())
                        .unwrap_or(true);
                    if !logged_in && shared.generation.load(Ordering::SeqCst) == generation {
                        start_qr_login(app.clone(), shared.clone(), runner.clone());
                    }
                }
            }
            Err(err) => {
                if shared.generation.load(Ordering::SeqCst) == generation {
                    shared.set_message(format!("读取账号状态失败: {err:#}"));
                    start_qr_login(app.clone(), shared.clone(), runner.clone());
                }
            }
        }
    });
}

fn spawn_client_login(app: Arc<AppState>, shared: Arc<UiShared>, runner: Handle, generation: u64) {
    shared.set_message("正在读取本机网易云客户端登录态…");
    runner.clone().spawn(async move {
        match app.login_from_client().await {
            Ok(_) => {
                if shared.generation.load(Ordering::SeqCst) != generation {
                    return;
                }
                match app.get_state().await {
                    Ok(value) => {
                        if shared.generation.load(Ordering::SeqCst) == generation {
                            shared.apply_state_value(value);
                        }
                    }
                    Err(err) => {
                        if shared.generation.load(Ordering::SeqCst) == generation {
                            shared.set_message(format!("登录后读取歌单失败: {err:#}"));
                        }
                    }
                }
            }
            Err(err) => {
                if shared.generation.load(Ordering::SeqCst) == generation {
                    shared.set_message(format!("本机客户端登录失败: {err:#}"));
                    start_qr_login(app.clone(), shared.clone(), runner.clone());
                }
            }
        }
    });
}

fn spawn_refresh(app: Arc<AppState>, shared: Arc<UiShared>, runner: Handle, generation: u64) {
    shared.set_message("正在刷新歌单…");
    runner.clone().spawn(async move {
        let result = if app.has_session() {
            app.refresh().await
        } else {
            app.get_state().await
        };
        match result {
            Ok(value) => {
                if shared.generation.load(Ordering::SeqCst) == generation {
                    shared.apply_state_value(value);
                }
            }
            Err(err) => {
                if shared.generation.load(Ordering::SeqCst) == generation {
                    shared.set_message(format!("刷新失败: {err:#}"));
                }
            }
        }
    });
}

fn start_qr_login(app: Arc<AppState>, shared: Arc<UiShared>, runner: Handle) {
    let generation = shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
    spawn_qr_login(app, shared, runner, generation);
}

fn schedule_qr_retry(
    app: Arc<AppState>,
    shared: Arc<UiShared>,
    runner: Handle,
    generation: u64,
    qr_message: &'static str,
    message: String,
    delay: Duration,
) {
    if shared.generation.load(Ordering::SeqCst) != generation {
        return;
    }
    shared.set_qr(None, qr_message);
    shared.set_message(message);
    runner.clone().spawn(async move {
        tokio::time::sleep(delay).await;
        if shared.generation.load(Ordering::SeqCst) == generation {
            spawn_qr_login(app, shared, runner, generation);
        }
    });
}

fn spawn_qr_login(app: Arc<AppState>, shared: Arc<UiShared>, runner: Handle, generation: u64) {
    shared.set_message("正在生成登录二维码…");
    shared.set_qr(None, "正在生成二维码…");
    runner.clone().spawn(async move {
        let start = match app.start_qr().await {
            Ok(value) => value,
            Err(err) => {
                if shared.generation.load(Ordering::SeqCst) == generation {
                    schedule_qr_retry(
                        app.clone(),
                        shared.clone(),
                        runner.clone(),
                        generation,
                        "正在生成二维码…",
                        format!("生成二维码失败，正在重试: {err:#}"),
                        Duration::from_secs(3),
                    );
                }
                return;
            }
        };
        let key = start
            .get("key")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        let url = start
            .get("url")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string();
        if key.is_empty() || url.is_empty() {
            if shared.generation.load(Ordering::SeqCst) == generation {
                schedule_qr_retry(
                    app.clone(),
                    shared.clone(),
                    runner.clone(),
                    generation,
                    "正在生成二维码…",
                    "二维码生成失败，正在重试: 接口未返回 key".to_string(),
                    Duration::from_secs(3),
                );
            }
            return;
        }
        if shared.generation.load(Ordering::SeqCst) != generation {
            return;
        }
        shared.set_qr(Some(url), "请用网易云音乐 App 扫码登录");
        shared.set_message("请用网易云音乐 App 扫描左侧二维码");
        loop {
            if shared.generation.load(Ordering::SeqCst) != generation {
                break;
            }
            tokio::time::sleep(Duration::from_millis(1400)).await;
            if shared.generation.load(Ordering::SeqCst) != generation {
                break;
            }
            let response = match app.check_qr(&key).await {
                Ok(value) => value,
                Err(err) => {
                    if shared.generation.load(Ordering::SeqCst) == generation {
                        schedule_qr_retry(
                            app.clone(),
                            shared.clone(),
                            runner.clone(),
                            generation,
                            "正在生成二维码…",
                            format!("二维码检查失败，正在重试: {err:#}"),
                            Duration::from_secs(2),
                        );
                    }
                    break;
                }
            };
            let code = response.get("code").and_then(Value::as_i64).unwrap_or(0);
            let message = response
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            match code {
                801 => {
                    let text = if message.is_empty() {
                        "等待手机扫码".to_string()
                    } else {
                        message
                    };
                    shared.set_qr(shared_url(&shared), text);
                }
                802 => {
                    let text = if message.is_empty() {
                        "手机已扫码，请在手机上确认".to_string()
                    } else {
                        message
                    };
                    shared.set_qr(shared_url(&shared), text);
                }
                800 => {
                    schedule_qr_retry(
                        app.clone(),
                        shared.clone(),
                        runner.clone(),
                        generation,
                        "正在刷新二维码…",
                        "二维码已过期，正在刷新…".to_string(),
                        Duration::from_secs(1),
                    );
                    break;
                }
                803 => {
                    if shared.generation.load(Ordering::SeqCst) == generation {
                        shared.set_qr(None, "登录成功");
                        shared.set_message("登录成功，正在加载歌单…");
                        match app.get_state().await {
                            Ok(value) => {
                                if shared.generation.load(Ordering::SeqCst) == generation {
                                    shared.apply_state_value(value);
                                }
                            }
                            Err(err) => {
                                if shared.generation.load(Ordering::SeqCst) == generation {
                                    shared.set_message(format!("登录成功但读取歌单失败: {err:#}"));
                                }
                            }
                        }
                    }
                    break;
                }
                _ => {
                    let text = if message.is_empty() {
                        format!("二维码状态异常（code={code}），正在重试…")
                    } else {
                        format!("{message}（code={code}），正在重试…")
                    };
                    schedule_qr_retry(
                        app.clone(),
                        shared.clone(),
                        runner.clone(),
                        generation,
                        "正在生成二维码…",
                        text,
                        Duration::from_secs(3),
                    );
                    break;
                }
            }
        }
    });
}

fn shared_url(shared: &UiShared) -> Option<String> {
    shared
        .model
        .lock()
        .ok()
        .and_then(|data| data.qr_url.clone())
}

fn spawn_maintenance(shared: Arc<UiShared>, action: &'static str, success: &'static str) {
    std::thread::spawn(move || {
        let args = vec![action.to_string()];
        match install::handle_maintenance(&args) {
            Ok(_) => shared.set_message(success),
            Err(err) => shared.set_message(format!("操作失败: {err:#}")),
        }
    });
}

fn spawn_winfsp_install(app: Arc<AppState>, shared: Arc<UiShared>, mount: String) {
    if shared.winfsp_installing.swap(true, Ordering::SeqCst) {
        return;
    }
    shared.set_message("正在安装 WinFsp…");
    std::thread::spawn(move || {
        let result = install::ensure_winfsp();
        match result {
            Ok(()) => {
                if !Path::new(&mount).exists() {
                    match crate::fuse_fs::spawn(app, mount.clone()) {
                        Ok(()) => {
                            shared.set_message("WinFsp 已安装");
                        }
                        Err(err) => {
                            shared.set_message(format!("WinFsp 已安装，但启动挂载失败: {err:#}"));
                        }
                    }
                } else {
                    shared.set_message("WinFsp 已安装");
                }
            }
            Err(err) => {
                shared.set_message(format!("WinFsp 安装失败: {err:#}"));
            }
        }
        shared.winfsp_installing.store(false, Ordering::SeqCst);
        shared.bump();
    });
}

unsafe fn update_ui(context: &mut UiContext) -> Result<()> {
    let revision = context.shared.revision.load(Ordering::SeqCst);
    if revision != context.revision {
        context.revision = revision;
        let (user, payload, message, qr_url, qr_message) = {
            let data = context
                .shared
                .model
                .lock()
                .map_err(|_| anyhow!("界面状态锁失败"))?;
            (
                data.user.clone(),
                data.payload.clone(),
                data.message.clone(),
                data.qr_url.clone(),
                data.qr_message.clone(),
            )
        };
        context.user = user;
        context.payload = payload;
        context.message_text = message;
        context.qr_url = qr_url;
        context.qr_message = qr_message;
        populate_tracks(context.tracks, context.payload.as_ref());
    }

    let mounted = Path::new(&context.mount).exists();
    let logged_in = context.user.is_some();
    let winfsp_installed = crate::fuse_fs::winfsp_dll_path().is_some();
    let winfsp_installing = context.shared.winfsp_installing.load(Ordering::SeqCst);
    let winfsp_text = if winfsp_installed {
        "已安装"
    } else if winfsp_installing {
        "安装中…"
    } else {
        "未安装"
    };
    let station_count = context
        .state
        .dataset_snapshot()
        .map(|dataset| dataset.station.len())
        .unwrap_or(0);

    let top = if let Some(user) = &context.user {
        format!(
            "已登录：{}（{}） · WinFsp {} · {} {}",
            if user.nickname.is_empty() {
                "网易云用户"
            } else {
                user.nickname.as_str()
            },
            user.user_id,
            winfsp_text,
            context.mount,
            if mounted { "已挂载" } else { "未挂载" }
        )
    } else {
        format!(
            "未登录 · WinFsp {} · {} {}",
            winfsp_text,
            context.mount,
            if mounted { "已挂载" } else { "未挂载" }
        )
    };
    if top != context.last_status {
        set_text(context.status, &top);
        context.last_status = top;
    }

    let stats = if let Some(payload) = &context.payload {
        let stats = &payload.stats;
        format!(
            "红心歌单：{}（{} 首）\r\n缓存：完整 {} · 部分 {} · 未缓存 {}\r\n在线：可取流 {} · 不可用 {}\r\n虚拟盘：{} {} · 已生成 {} 首",
            payload.favorite.name,
            payload.favorite.track_count,
            stats.complete_count,
            stats.incomplete_count,
            stats.missing_count,
            stats.online_count,
            stats.unavailable_count,
            context.mount,
            if mounted { "已挂载" } else { "未挂载" },
            station_count
        )
    } else if logged_in {
        "正在加载歌单…".to_string()
    } else {
        "登录后显示歌单缓存与在线状态".to_string()
    };
    if stats != context.last_stats {
        set_text(context.stats, &stats);
        context.last_stats = stats;
    }

    let message = context.message_text.clone();
    if message != context.last_message {
        set_text(context.message, &message);
        context.last_message = message;
    }

    let qr_status = context.qr_message.clone();
    if qr_status != context.last_qr_status {
        set_text(context.qr_status, &qr_status);
        context.last_qr_status = qr_status;
    }

    if context.qr_url != context.last_qr_url {
        if let Some(url) = &context.qr_url {
            if let Some(bitmap) = create_qr_bitmap(context.hwnd, url, 230) {
                let old = context.qr_bitmap;
                SendMessageW(
                    context.qr_image,
                    STM_SETIMAGE,
                    IMAGE_BITMAP as WPARAM,
                    bitmap as LPARAM,
                );
                context.qr_bitmap = bitmap;
                if !old.is_null() {
                    DeleteObject(old as HGDIOBJ);
                }
            }
        } else {
            let old = context.qr_bitmap;
            SendMessageW(
                context.qr_image,
                STM_SETIMAGE,
                IMAGE_BITMAP as WPARAM,
                0 as LPARAM,
            );
            context.qr_bitmap = std::ptr::null_mut();
            if !old.is_null() {
                DeleteObject(old as HGDIOBJ);
            }
        }
        context.last_qr_url = context.qr_url.clone();
    }
    let show_qr = context.qr_url.is_some();
    if context.qr_image_visible != Some(show_qr) {
        let image_state = if show_qr { SW_SHOW } else { SW_HIDE };
        let placeholder_state = if show_qr { SW_HIDE } else { SW_SHOW };
        let status_state = if show_qr { SW_SHOW } else { SW_HIDE };
        ShowWindow(context.qr_image, image_state);
        ShowWindow(context.qr_placeholder, placeholder_state);
        ShowWindow(context.qr_status, status_state);
        context.qr_image_visible = Some(show_qr);
    }
    if !show_qr {
        let placeholder = if logged_in {
            "已登录".to_string()
        } else if context.qr_message.starts_with("正在登录") {
            "正在登录…".to_string()
        } else if context.qr_message.contains("刷新") {
            "正在刷新二维码…".to_string()
        } else {
            "正在生成二维码…".to_string()
        };
        if placeholder != context.last_qr_placeholder {
            set_text(context.qr_placeholder, &placeholder);
            context.last_qr_placeholder = placeholder;
        }
    }

    if context.last_logged != Some(logged_in) {
        EnableWindow(context.client_button, if logged_in { 0 } else { 1 });
        EnableWindow(context.refresh_button, if logged_in { 1 } else { 0 });
        EnableWindow(context.logout_button, if logged_in { 1 } else { 0 });
        context.last_logged = Some(logged_in);
    }
    update_settings_ui(context);
    Ok(())
}

unsafe fn populate_tracks(list: HWND, payload: Option<&StatePayload>) {
    SendMessageW(list, LVM_DELETEALLITEMS, 0, 0);
    let Some(payload) = payload else {
        return;
    };
    for (index, track) in payload.tracks.iter().enumerate() {
        let cells = [
            track.order.to_string(),
            track.name.clone(),
            track.artists.clone(),
            cache_text(track),
            online_text(track),
            source_text(track),
        ];
        let wide_cells: Vec<Vec<u16>> = cells.iter().map(|cell| wide(cell)).collect();
        let mut item = LVITEMW::default();
        item.mask = LVIF_TEXT;
        item.iItem = index as i32;
        item.iSubItem = 0;
        item.pszText = wide_cells[0].as_ptr() as *mut u16;
        SendMessageW(
            list,
            LVM_INSERTITEMW,
            0,
            &item as *const LVITEMW as LPARAM,
        );
        for column in 1..wide_cells.len() {
            item.iItem = index as i32;
            item.iSubItem = column as i32;
            item.pszText = wide_cells[column].as_ptr() as *mut u16;
            SendMessageW(
                list,
                LVM_SETITEMTEXTW,
                index as WPARAM,
                &item as *const LVITEMW as LPARAM,
            );
        }
    }
}

unsafe fn create_qr_bitmap(hwnd: HWND, url: &str, size: i32) -> Option<HBITMAP> {
    let code = QrCode::with_error_correction_level(url.as_bytes(), EcLevel::M).ok()?;
    let modules = code.width();
    let colors = code.to_colors();
    let quiet = 4usize;
    let total = modules + quiet * 2;
    let size_usize = usize::try_from(size).ok()?;
    let scale = (size_usize / total).max(1);
    let offset = (size_usize.saturating_sub(total * scale)) / 2;
    let mut info = BITMAPINFO::default();
    info.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: size,
        biHeight: -size,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB,
        ..Default::default()
    };
    let hdc = GetDC(hwnd);
    if hdc.is_null() {
        return None;
    }
    let mut bits: *mut c_void = std::ptr::null_mut();
    let bitmap = CreateDIBSection(
        hdc,
        &info,
        DIB_RGB_COLORS,
        &mut bits,
        std::ptr::null_mut(),
        0,
    );
    ReleaseDC(hwnd, hdc);
    if bitmap.is_null() || bits.is_null() {
        return None;
    }
    let pixels = std::slice::from_raw_parts_mut(bits as *mut u32, (size_usize * size_usize) as usize);
    pixels.fill(0xFFFF_FFFF);
    for y in 0..modules {
        for x in 0..modules {
            if !matches!(colors[y * modules + x], QrColor::Dark) {
                continue;
            }
            let px = offset + (x + quiet) * scale;
            let py = offset + (y + quiet) * scale;
            for yy in py..(py + scale).min(size_usize) {
                for xx in px..(px + scale).min(size_usize) {
                    pixels[yy * size_usize + xx] = 0xFF00_0000;
                }
            }
        }
    }
    Some(bitmap)
}

unsafe fn add_column(list: HWND, index: usize, title: &str, width: i32) {
    let title = wide(title);
    let mut column = LVCOLUMNW::default();
    column.mask = LVCF_TEXT | LVCF_WIDTH | LVCF_SUBITEM;
    column.cx = width;
    column.pszText = title.as_ptr() as *mut u16;
    column.iSubItem = index as i32;
    SendMessageW(
        list,
        LVM_INSERTCOLUMNW,
        index as WPARAM,
        &column as *const LVCOLUMNW as LPARAM,
    );
}

unsafe fn create_control(
    parent: HWND,
    class: &str,
    text: &str,
    style: u32,
    ex_style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    id: u16,
) -> Result<HWND> {
    let class = wide(class);
    let text = wide(text);
    let instance = GetModuleHandleW(std::ptr::null()) as HINSTANCE;
    let hwnd = CreateWindowExW(
        ex_style,
        class.as_ptr(),
        text.as_ptr(),
        style,
        x,
        y,
        width,
        height,
        parent,
        id as usize as _,
        instance,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        return Err(anyhow!("创建控件失败: {class:?}"));
    }
    Ok(hwnd)
}

unsafe fn make_font(height: i32) -> HFONT {
    let face = wide("Microsoft YaHei UI");
    let font = CreateFontW(
        -height,
        0,
        0,
        0,
        400,
        0,
        0,
        0,
        DEFAULT_CHARSET as u32,
        OUT_DEFAULT_PRECIS as u32,
        CLIP_DEFAULT_PRECIS as u32,
        CLEARTYPE_QUALITY as u32,
        (DEFAULT_PITCH | FF_DONTCARE) as u32,
        face.as_ptr(),
    );
    if font.is_null() {
        GetStockObject(DEFAULT_GUI_FONT) as HFONT
    } else {
        font
    }
}

unsafe fn set_default_font(controls: &[HWND], font: HFONT) {
    for control in controls {
        SendMessageW(*control, WM_SETFONT, font as WPARAM, 1);
    }
}

unsafe fn create_controls(hwnd: HWND) -> Result<Vec<HWND>> {
    let mut controls = Vec::new();
    let buttons = [
        (ID_CLIENT_LOGIN, "客户端登录", 10, 160),
        (ID_REFRESH, "刷新歌单", 210, 160),
        (ID_LOGOUT, "退出登录", 410, 160),
        (ID_SETTINGS, "设置", 610, 160),
        (ID_EXIT, "退出程序", 810, 160),
    ];
    for (id, text, x, width) in buttons {
        let button = create_control(
            hwnd,
            "BUTTON",
            text,
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            0,
            x,
            40,
            width,
            30,
            id,
        )?;
        controls.push(button);
    }

    let status = create_control(
        hwnd,
        "STATIC",
        "正在读取账号状态…",
        WS_CHILD | WS_VISIBLE | SS_LEFT,
        0,
        10,
        10,
        970,
        24,
        ID_STATUS,
    )?;
    let qr_image = create_control(
        hwnd,
        "STATIC",
        "",
        WS_CHILD | WS_BORDER | SS_BITMAP as u32 | SS_CENTERIMAGE as u32,
        0,
        10,
        80,
        230,
        230,
        ID_QR_IMAGE,
    )?;
    let qr_placeholder = create_control(
        hwnd,
        "STATIC",
        "正在生成二维码…",
        WS_CHILD | WS_VISIBLE | SS_CENTER as u32 | SS_CENTERIMAGE as u32,
        0,
        10,
        80,
        230,
        230,
        ID_QR_PLACEHOLDER,
    )?;
    let qr_status = create_control(
        hwnd,
        "STATIC",
        "正在生成二维码…",
        WS_CHILD | WS_VISIBLE | SS_LEFT,
        0,
        10,
        318,
        230,
        50,
        ID_QR_STATUS,
    )?;
    let stats = create_control(
        hwnd,
        "STATIC",
        "登录后显示歌单缓存与在线状态",
        WS_CHILD | WS_VISIBLE | SS_LEFT,
        0,
        250,
        80,
        735,
        90,
        ID_STATS,
    )?;
    let message = create_control(
        hwnd,
        "STATIC",
        "准备就绪",
        WS_CHILD | WS_VISIBLE | SS_LEFT,
        0,
        250,
        178,
        735,
        75,
        ID_MESSAGE,
    )?;

    InitCommonControlsEx(&INITCOMMONCONTROLSEX {
        dwSize: std::mem::size_of::<INITCOMMONCONTROLSEX>() as u32,
        dwICC: ICC_LISTVIEW_CLASSES,
    });
    let tracks = create_control(
        hwnd,
        "SysListView32",
        "",
        WS_CHILD | WS_VISIBLE | WS_BORDER | WS_VSCROLL | LVS_REPORT | LVS_SINGLESEL | LVS_SHOWSELALWAYS,
        WS_EX_CLIENTEDGE,
        10,
        375,
        970,
        315,
        ID_TRACKS,
    )?;
    SendMessageW(
        tracks,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        (LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES) as WPARAM,
        (LVS_EX_FULLROWSELECT | LVS_EX_GRIDLINES) as LPARAM,
    );
    add_column(tracks, 0, "#", 45);
    add_column(tracks, 1, "歌曲", 270);
    add_column(tracks, 2, "歌手", 170);
    add_column(tracks, 3, "缓存", 110);
    add_column(tracks, 4, "在线", 120);
    add_column(tracks, 5, "GTA 实际来源", 130);

    controls.push(status);
    controls.push(qr_image);
    controls.push(qr_placeholder);
    controls.push(qr_status);
    controls.push(stats);
    controls.push(message);
    controls.push(tracks);
    Ok(controls)
}

unsafe fn update_settings_ui(context: &mut UiContext) {
    if context.settings_window.is_null() || IsWindow(context.settings_window) == 0 {
        if !context.settings_window.is_null() {
            context.settings_window = std::ptr::null_mut();
            context.settings_winfsp_status = std::ptr::null_mut();
            context.settings_install_button = std::ptr::null_mut();
            context.settings_uninstall_button = std::ptr::null_mut();
            context.settings_message = std::ptr::null_mut();
        }
        return;
    }
    let installed = crate::fuse_fs::winfsp_dll_path().is_some();
    let installing = context.shared.winfsp_installing.load(Ordering::SeqCst);
    let mounted = Path::new(&context.mount).exists();
    let mount_text = if mounted { "已挂载" } else { "未挂载" };
    let status = if installing {
        "WinFsp：安装中…".to_string()
    } else if installed {
        format!("WinFsp：已安装 · 虚拟盘 {} {}", context.mount, mount_text)
    } else {
        format!("WinFsp：未安装 · 虚拟盘 {} {}", context.mount, mount_text)
    };
    if status != context.last_settings_status {
        set_text(context.settings_winfsp_status, &status);
        context.last_settings_status = status;
    }
    let label = if installing {
        "正在安装 WinFsp…"
    } else {
        "安装 WinFsp"
    };
    if label != context.last_settings_winfsp_label {
        set_text(context.settings_install_button, label);
        context.last_settings_winfsp_label = label.to_string();
    }
    let enabled = !installing;
    if context.last_settings_winfsp_enabled != Some(enabled) {
        EnableWindow(context.settings_install_button, if enabled { 1 } else { 0 });
        context.last_settings_winfsp_enabled = Some(enabled);
    }
    let uninstall_enabled = installed && !installing;
    if context.last_settings_uninstall_enabled != Some(uninstall_enabled) {
        EnableWindow(
            context.settings_uninstall_button,
            if uninstall_enabled { 1 } else { 0 },
        );
        context.last_settings_uninstall_enabled = Some(uninstall_enabled);
    }
    if context.message_text != context.last_settings_message {
        set_text(context.settings_message, &context.message_text);
        context.last_settings_message = context.message_text.clone();
    }
}

unsafe fn open_settings(context: &mut UiContext) -> Result<()> {
    if !context.settings_window.is_null() && IsWindow(context.settings_window) != 0 {
        ShowWindow(context.settings_window, SW_SHOW);
        SetForegroundWindow(context.settings_window);
        return Ok(());
    }
    create_settings_window(context as *mut UiContext, context.hwnd)
}

unsafe fn create_settings_window(context_ptr: *mut UiContext, owner: HWND) -> Result<()> {
    let instance = GetModuleHandleW(std::ptr::null()) as HINSTANCE;
    let class_name = wide(SETTINGS_CLASS);
    let title = wide("设置");
    let hwnd = CreateWindowExW(
        0,
        class_name.as_ptr(),
        title.as_ptr(),
        WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
        360,
        200,
        500,
        360,
        owner,
        std::ptr::null_mut(),
        instance,
        std::ptr::null(),
    );
    if hwnd.is_null() {
        return Err(anyhow!("创建设置窗口失败"));
    }

    let mut controls = Vec::new();
    let title_label = create_control(
        hwnd,
        "STATIC",
        "设置",
        WS_CHILD | WS_VISIBLE | SS_LEFT,
        0,
        16,
        12,
        450,
        28,
        0,
    )?;
    controls.push(title_label);
    let winfsp_status = create_control(
        hwnd,
        "STATIC",
        "WinFsp：检测中…",
        WS_CHILD | WS_VISIBLE | SS_LEFT,
        0,
        16,
        48,
        450,
        24,
        0,
    )?;
    controls.push(winfsp_status);
    let install_button = create_control(
        hwnd,
        "BUTTON",
        "安装 WinFsp",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        16,
        80,
        220,
        30,
        ID_INSTALL_WINFSP,
    )?;
    controls.push(install_button);
    let uninstall_button = create_control(
        hwnd,
        "BUTTON",
        "卸载 WinFsp",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        248,
        80,
        220,
        30,
        ID_UNINSTALL_WINFSP,
    )?;
    controls.push(uninstall_button);
    let open_music = create_control(
        hwnd,
        "BUTTON",
        "打开 GTA 音乐目录",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        16,
        164,
        220,
        30,
        ID_OPEN_MUSIC,
    )?;
    controls.push(open_music);
    let install_startup = create_control(
        hwnd,
        "BUTTON",
        "安装开机自启",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        16,
        122,
        220,
        30,
        ID_INSTALL_STARTUP,
    )?;
    controls.push(install_startup);
    let remove_startup = create_control(
        hwnd,
        "BUTTON",
        "移除开机自启",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        248,
        122,
        220,
        30,
        ID_REMOVE_STARTUP,
    )?;
    controls.push(remove_startup);
    let cleanup = create_control(
        hwnd,
        "BUTTON",
        "清理快捷方式",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        248,
        164,
        220,
        30,
        ID_CLEANUP,
    )?;
    controls.push(cleanup);
    let settings_message = create_control(
        hwnd,
        "STATIC",
        "设置修改后立即生效。",
        WS_CHILD | WS_VISIBLE | SS_LEFT,
        0,
        16,
        206,
        452,
        45,
        0,
    )?;
    controls.push(settings_message);
    let close_button = create_control(
        hwnd,
        "BUTTON",
        "关闭",
        WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
        0,
        378,
        278,
        90,
        30,
        ID_CLOSE_SETTINGS,
    )?;
    controls.push(close_button);

    let font = make_font(15);
    set_default_font(&controls, font);
    let title_font = make_font(21);
    SendMessageW(title_label, WM_SETFONT, title_font as WPARAM, 1);

    SetWindowLongPtrW(hwnd, GWLP_USERDATA, context_ptr as isize);
    let context = &mut *context_ptr;
    context.settings_window = hwnd;
    context.settings_winfsp_status = winfsp_status;
    context.settings_install_button = install_button;
    context.settings_uninstall_button = uninstall_button;
    context.settings_message = settings_message;
    context.last_settings_message = context.message_text.clone();
    ShowWindow(hwnd, SW_SHOW);
    SetForegroundWindow(hwnd);
    Ok(())
}

unsafe fn settings_command(context: &mut UiContext, id: u16) {
    match id {
        ID_INSTALL_WINFSP => {
            if context.shared.winfsp_installing.load(Ordering::SeqCst) {
                return;
            }
            let installed = crate::fuse_fs::winfsp_dll_path().is_some();
            if installed {
                let text = wide(
                    "WinFsp 已安装，当前无需重复安装。\r\n\r\n如需重新安装，请先在 Windows 设置中卸载 WinFsp，再点击此按钮。",
                );
                let caption = wide("安装 WinFsp");
                MessageBoxW(
                    context.settings_window,
                    text.as_ptr(),
                    caption.as_ptr(),
                    MB_OK | MB_ICONINFORMATION,
                );
                return;
            }
            spawn_winfsp_install(
                context.state.clone(),
                context.shared.clone(),
                context.mount.clone(),
            );
        }
        ID_UNINSTALL_WINFSP => {
            if context.shared.winfsp_installing.load(Ordering::SeqCst)
                || crate::fuse_fs::winfsp_dll_path().is_none()
            {
                return;
            }
            let text = wide(
                "卸载 WinFsp 会关闭本程序并卸载 N:。卸载启动后程序将退出，完成后请重新打开本程序。\r\n\r\n继续？",
            );
            let caption = wide("卸载 WinFsp");
            let result = MessageBoxW(
                context.settings_window,
                text.as_ptr(),
                caption.as_ptr(),
                MB_YESNO | MB_ICONQUESTION,
            );
            if result != IDYES {
                return;
            }
            let shared = context.shared.clone();
            let main = context.hwnd as isize;
            shared.set_message("正在启动 WinFsp 卸载程序…");
            std::thread::spawn(move || match install::start_winfsp_uninstall() {
                Ok(()) => {
                    shared.set_message("正在卸载 WinFsp，程序即将关闭…");
                    unsafe {
                        PostMessageW(main as HWND, WM_CLOSE, 0, 0);
                    }
                }
                Err(err) => shared.set_message(format!("WinFsp 卸载失败: {err:#}")),
            });
        }
        ID_OPEN_MUSIC => open_gta_music(&context.shared),
        ID_INSTALL_STARTUP => {
            spawn_maintenance(context.shared.clone(), "--install-startup", "已安装开机自启");
        }
        ID_REMOVE_STARTUP => {
            spawn_maintenance(context.shared.clone(), "--remove-startup", "已移除开机自启");
        }
        ID_CLEANUP => {
            let text = wide(
                "将移除开机自启和 GTA User Music 快捷方式；不会删除登录数据、exe 或 WinFsp。\r\n\r\n继续？",
            );
            let caption = wide("清理快捷方式");
            let result = MessageBoxW(
                context.settings_window,
                text.as_ptr(),
                caption.as_ptr(),
                MB_YESNO | MB_ICONQUESTION,
            );
            if result == IDYES {
                spawn_maintenance(context.shared.clone(), "--uninstall", "已清理快捷方式");
            }
        }
        ID_CLOSE_SETTINGS => {
            DestroyWindow(context.settings_window);
        }
        _ => {}
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND => {
            let id = (wparam & 0xffff) as u16;
            let code = ((wparam >> 16) & 0xffff) as u32;
            if code == BN_CLICKED || code == 0 {
                if let Some(context) = get_context(hwnd) {
                    settings_command(context, id);
                }
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            SetBkMode(wparam as HDC, TRANSPARENT as i32);
            GetSysColorBrush(COLOR_BTNFACE) as LRESULT
        }
        WM_CLOSE => {
            DestroyWindow(hwnd);
            0
        }
        WM_DESTROY => {
            if let Some(context) = get_context(hwnd) {
                if context.settings_window == hwnd {
                    context.settings_window = std::ptr::null_mut();
                    context.settings_winfsp_status = std::ptr::null_mut();
                    context.settings_install_button = std::ptr::null_mut();
                    context.settings_uninstall_button = std::ptr::null_mut();
                    context.settings_message = std::ptr::null_mut();
                    context.last_settings_status.clear();
                    context.last_settings_winfsp_label.clear();
                    context.last_settings_winfsp_enabled = None;
                    context.last_settings_uninstall_enabled = None;
                    context.last_settings_message.clear();
                    if IsWindow(context.hwnd) != 0 {
                        SetForegroundWindow(context.hwnd);
                    }
                }
            }
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

unsafe fn handle_command(context: &mut UiContext, id: u16) {
    match id {
        ID_CLIENT_LOGIN => {
            if context.user.is_some() {
                return;
            }
            let generation = context.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
            context.shared.set_qr(None, "正在登录…");
            let app = context.state.clone();
            let shared = context.shared.clone();
            let runner = context.runtime.clone();
            spawn_client_login(app, shared, runner, generation);
        }
        ID_REFRESH => {
            if context.user.is_none() {
                return;
            }
            let generation = context.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
            let app = context.state.clone();
            let shared = context.shared.clone();
            let runner = context.runtime.clone();
            spawn_refresh(app, shared, runner, generation);
        }
        ID_LOGOUT => {
            let generation = context.shared.generation.fetch_add(1, Ordering::SeqCst) + 1;
            context.state.logout();
            context.shared.clear_login();
            context.shared.set_message("已退出登录");
            spawn_qr_login(
                context.state.clone(),
                context.shared.clone(),
                context.runtime.clone(),
                generation,
            );
        }
        ID_SETTINGS => {
            let _ = open_settings(context);
        }
        ID_EXIT => {
            DestroyWindow(context.hwnd);
        }
        _ => {}
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_COMMAND => {
            let id = (wparam & 0xffff) as u16;
            let code = ((wparam >> 16) & 0xffff) as u32;
            if code == BN_CLICKED || code == 0 {
                if let Some(context) = get_context(hwnd) {
                    handle_command(context, id);
                }
            }
            0
        }
        WM_TIMER => {
            if let Some(context) = get_context(hwnd) {
                let _ = update_ui(context);
            }
            0
        }
        WM_CTLCOLORSTATIC => {
            SetBkMode(wparam as HDC, TRANSPARENT as i32);
            GetSysColorBrush(COLOR_BTNFACE) as LRESULT
        }
        WM_DESTROY => {
            PostQuitMessage(0);
            0
        }
        _ => DefWindowProcW(hwnd, message, wparam, lparam),
    }
}

pub fn run(state: Arc<AppState>, runtime: Handle, mount: String) -> Result<()> {
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null()) as HINSTANCE;
        let class_name = wide(WINDOW_CLASS);
        let window_title = wide(WINDOW_TITLE);
        let window_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as isize as HBRUSH,
            lpszMenuName: std::ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
        };
        if RegisterClassExW(&window_class) == 0 {
            return Err(anyhow!("注册窗口类失败"));
        }
        let settings_name = wide(SETTINGS_CLASS);
        let settings_class = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(settings_wnd_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
            hCursor: LoadCursorW(std::ptr::null_mut(), IDC_ARROW),
            hbrBackground: (COLOR_BTNFACE + 1) as isize as HBRUSH,
            lpszMenuName: std::ptr::null(),
            lpszClassName: settings_name.as_ptr(),
            hIconSm: LoadIconW(std::ptr::null_mut(), IDI_APPLICATION),
        };
        if RegisterClassExW(&settings_class) == 0 {
            return Err(anyhow!("注册设置窗口类失败"));
        }
        let hwnd = CreateWindowExW(
            0,
            class_name.as_ptr(),
            window_title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN,
            100,
            100,
            WINDOW_WIDTH,
            WINDOW_HEIGHT,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        if hwnd.is_null() {
            return Err(anyhow!("创建窗口失败"));
        }

        let controls = create_controls(hwnd)?;
        let mut handles = std::collections::HashMap::new();
        let control_ids = [
            ID_CLIENT_LOGIN,
            ID_REFRESH,
            ID_LOGOUT,
            ID_SETTINGS,
            ID_EXIT,
            ID_STATUS,
            ID_QR_IMAGE,
            ID_QR_PLACEHOLDER,
            ID_QR_STATUS,
            ID_STATS,
            ID_MESSAGE,
            ID_TRACKS,
        ];
        for (id, control) in control_ids.iter().zip(controls.iter()) {
            handles.insert(*id, *control);
        }
        let font = make_font(15);
        set_default_font(&controls, font);
        let placeholder_font = make_font(22);
        if let Some(placeholder) = handles.get(&ID_QR_PLACEHOLDER) {
            SendMessageW(*placeholder, WM_SETFONT, placeholder_font as WPARAM, 1);
        }

        let shared = Arc::new(UiShared::new());
        let initial_generation = shared.generation.load(Ordering::SeqCst);
        let context = Box::new(UiContext {
            hwnd,
            state: state.clone(),
            runtime: runtime.clone(),
            shared: shared.clone(),
            mount: mount.clone(),
            status: *handles.get(&ID_STATUS).unwrap(),
            stats: *handles.get(&ID_STATS).unwrap(),
            message: *handles.get(&ID_MESSAGE).unwrap(),
            qr_image: *handles.get(&ID_QR_IMAGE).unwrap(),
            qr_placeholder: *handles.get(&ID_QR_PLACEHOLDER).unwrap(),
            qr_status: *handles.get(&ID_QR_STATUS).unwrap(),
            tracks: *handles.get(&ID_TRACKS).unwrap(),
            client_button: *handles.get(&ID_CLIENT_LOGIN).unwrap(),
            refresh_button: *handles.get(&ID_REFRESH).unwrap(),
            logout_button: *handles.get(&ID_LOGOUT).unwrap(),
            settings_window: std::ptr::null_mut(),
            settings_winfsp_status: std::ptr::null_mut(),
            settings_install_button: std::ptr::null_mut(),
            settings_uninstall_button: std::ptr::null_mut(),
            settings_message: std::ptr::null_mut(),
            revision: u64::MAX,
            user: None,
            payload: None,
            message_text: String::new(),
            qr_url: None,
            qr_message: String::new(),
            last_status: String::new(),
            last_stats: String::new(),
            last_message: String::new(),
            last_qr_status: String::new(),
            last_qr_url: None,
            last_qr_placeholder: String::new(),
            qr_image_visible: None,
            last_logged: None,
            last_settings_winfsp_label: String::new(),
            last_settings_winfsp_enabled: None,
            last_settings_uninstall_enabled: None,
            last_settings_status: String::new(),
            last_settings_message: String::new(),
            qr_bitmap: std::ptr::null_mut(),
        });
        let context_pointer = Box::into_raw(context);
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, context_pointer as isize);
        SetTimer(hwnd, TIMER_ID, 250, None);
        spawn_state_load(
            state,
            shared,
            runtime,
            initial_generation,
            "正在读取账号状态…",
        );
        ShowWindow(hwnd, SW_SHOW);
        UpdateWindow(hwnd);

        let mut message = MSG::default();
        while GetMessageW(&mut message, std::ptr::null_mut(), 0, 0) > 0 {
            TranslateMessage(&message);
            DispatchMessageW(&message);
        }
        Ok(())
    }
}

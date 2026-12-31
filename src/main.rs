#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod auth;
mod cache;
mod dataset;
mod fuse_fs;
mod install;
mod metadata;
mod model;
mod paths;
mod ui;

use anyhow::Result;
use std::sync::Arc;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match install::maybe_relocate(&args) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(err) => eprintln!("[install] {err:#}"),
    }
    if install::handle_maintenance(&args)? {
        return Ok(());
    }
    install::migrate_legacy_shortcuts();
    let data_dir = paths::data_dir();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let state = Arc::new(app::AppState::new(
        data_dir.clone(),
        runtime.handle().clone(),
    )?);
    println!(
        "[app] Rust 版网易云 GTA 自电台启动中; 数据目录={}",
        data_dir.display()
    );

    let mount = std::env::var("NETEASE_SELFRADIO_MOUNT").unwrap_or_else(|_| "N:".to_string());
    install::ensure_gta_shortcut(&mount);
    if !mount.trim().is_empty() && std::env::var_os("NETEASE_SELFRADIO_NO_MOUNT").is_none() {
        if fuse_fs::winfsp_dll_path().is_some() {
            if let Err(err) = fuse_fs::spawn(state.clone(), mount.clone()) {
                eprintln!("[winfsp] could not start mount thread: {err:#}");
            }
        } else {
            eprintln!("[winfsp] WinFsp 未安装，等待界面中的“安装 WinFsp”操作");
        }
    }

    ui::run(state, runtime.handle().clone(), mount)
}

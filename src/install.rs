use anyhow::{bail, Context, Result};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const WINFSP_MSI: &[u8] = include_bytes!("../vendor/winfsp-2.2.26323.msi");

fn quote_ps(value: &str) -> String {
    value.replace('\'', "''")
}

fn plain_path(path: PathBuf) -> PathBuf {
    let text = path.to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path
    }
}

fn target_exe_path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("NETEASE_SELFRADIO_INSTALL_DIR") {
        return Some(PathBuf::from(dir).join(crate::paths::APP_EXE_NAME));
    }
    dirs::data_local_dir().map(|dir| {
        dir.join(crate::paths::APP_NAME)
            .join(crate::paths::APP_EXE_NAME)
    })
}

pub fn maybe_relocate(args: &[String]) -> Result<bool> {
    if std::env::var_os("NETEASE_SELFRADIO_NO_RELOCATE").is_some() {
        return Ok(false);
    }
    let current = std::env::current_exe().context("读取当前 exe 路径失败")?;
    let current = current.canonicalize().unwrap_or(current);
    let target = target_exe_path().context("无法确定安装目录")?;
    if target
        .canonicalize()
        .map(|path| path == current)
        .unwrap_or(false)
    {
        return Ok(false);
    }
    let parent = target.parent().context("安装路径没有父目录")?;
    std::fs::create_dir_all(parent).context("创建安装目录失败")?;
    std::fs::copy(&current, &target).context("复制当前 exe 到安装目录失败")?;
    let mut command = Command::new(&target);
    command.args(args);
    command.current_dir(parent);
    command.spawn().context("启动安装目录中的程序失败")?;
    println!("[install] 已安装到 {} 并重新启动", target.display());
    Ok(true)
}

fn create_shortcut(
    shortcut: &Path,
    target: &Path,
    arguments: &str,
    working_dir: Option<&Path>,
) -> Result<()> {
    if let Some(parent) = shortcut.parent() {
        std::fs::create_dir_all(parent).context("创建快捷方式目录失败")?;
    }
    let working_dir = working_dir
        .map(|path| path.display().to_string())
        .unwrap_or_default();
    let script = format!(
        "$ErrorActionPreference = 'Stop'; $s = (New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath = '{}'; $s.Arguments = '{}'; $s.WorkingDirectory = '{}'; $s.Save()",
        quote_ps(&shortcut.display().to_string()),
        quote_ps(&target.display().to_string()),
        quote_ps(arguments),
        quote_ps(&working_dir)
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .context("启动 PowerShell 创建快捷方式失败")?;
    if !status.success() {
        bail!("创建快捷方式失败: {}", shortcut.display());
    }
    Ok(())
}

fn startup_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup")
            .join(format!("{}.lnk", crate::paths::APP_DISPLAY_NAME)),
    )
}

fn legacy_startup_shortcut_path() -> Option<PathBuf> {
    let appdata = std::env::var_os("APPDATA")?;
    Some(
        PathBuf::from(appdata)
            .join("Microsoft")
            .join("Windows")
            .join("Start Menu")
            .join("Programs")
            .join("Startup")
            .join("NeteaseSelfRadio.lnk"),
    )
}

fn gta_shortcut_path() -> Option<PathBuf> {
    let documents = dirs::document_dir()?;
    Some(
        documents
            .join("Rockstar Games")
            .join("GTAV Enhanced")
            .join("User Music")
            .join(format!("{}.lnk", crate::paths::APP_DISPLAY_NAME)),
    )
}

fn legacy_gta_shortcut_path() -> Option<PathBuf> {
    let documents = dirs::document_dir()?;
    Some(
        documents
            .join("Rockstar Games")
            .join("GTAV Enhanced")
            .join("User Music")
            .join("NeteaseSelfRadio.lnk"),
    )
}

pub fn migrate_legacy_shortcuts() {
    if let Some(old) = legacy_startup_shortcut_path() {
        if old.exists() {
            if let Some(new) = startup_shortcut_path() {
                if !new.exists() {
                    if let Ok(current) = std::env::current_exe() {
                        let current = plain_path(current);
                        if let Err(err) =
                            create_shortcut(&new, &current, "--startup", current.parent())
                        {
                            eprintln!("[install] 迁移开机自启失败: {err:#}");
                        }
                    }
                }
                if new.exists() {
                    let _ = std::fs::remove_file(&old);
                }
            }
        }
    }
}

pub fn handle_maintenance(args: &[String]) -> Result<bool> {
    let Some(action) = args.first().map(String::as_str) else {
        return Ok(false);
    };
    match action {
        "--install-startup" => {
            let shortcut = startup_shortcut_path().context("无法定位启动文件夹")?;
            let target = std::env::current_exe().context("读取当前 exe 路径失败")?;
            let target = plain_path(target);
            create_shortcut(&shortcut, &target, "--startup", target.parent())?;
            if let Some(old) = legacy_startup_shortcut_path() {
                if old.exists() {
                    let _ = std::fs::remove_file(&old);
                }
            }
            println!("[install] 已安装开机自启: {}", shortcut.display());
            Ok(true)
        }
        "--remove-startup" => {
            if let Some(shortcut) = startup_shortcut_path() {
                if shortcut.exists() {
                    std::fs::remove_file(&shortcut).context("移除开机自启失败")?;
                }
            }
            println!("[install] 已移除开机自启");
            Ok(true)
        }
        "--uninstall" => {
            for shortcut in [
                startup_shortcut_path(),
                legacy_startup_shortcut_path(),
                gta_shortcut_path(),
                legacy_gta_shortcut_path(),
            ]
            .into_iter()
            .flatten()
            {
                if shortcut.exists() {
                    let _ = std::fs::remove_file(&shortcut);
                }
            }
            println!("[install] 已移除开机自启和 GTA User Music 快捷方式");
            println!("[install] 未删除登录数据和 WinFsp（如需彻底移除请手动卸载 WinFsp）");
            Ok(true)
        }
        "--startup" => Ok(false),
        _ => Ok(false),
    }
}

pub fn ensure_winfsp() -> Result<()> {
    if crate::fuse_fs::winfsp_dll_path().is_some() {
        return Ok(());
    }
    let msi_path = std::env::temp_dir().join(format!(
        "{}-winfsp-2.2.26323.msi",
        crate::paths::APP_NAME
    ));
    std::fs::write(&msi_path, WINFSP_MSI).context("写入内嵌 WinFsp 安装包失败")?;
    println!("[winfsp] 正在安装内嵌的 WinFsp；如弹出 UAC，请允许安装。");
    let args = format!("/i \"{}\" /qn /norestart", msi_path.display());
    let script = format!(
        "$p = Start-Process -FilePath msiexec.exe -ArgumentList '{}' -Verb RunAs -Wait -PassThru; exit $p.ExitCode",
        quote_ps(&args)
    );
    let status = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
        .context("启动 WinFsp 安装程序失败")?;
    if !status.success() {
        let _ = std::fs::remove_file(&msi_path);
        bail!("WinFsp 安装未完成（需要批准管理员授权）");
    }
    std::thread::sleep(Duration::from_millis(800));
    let _ = std::fs::remove_file(&msi_path);
    if crate::fuse_fs::winfsp_dll_path().is_none() {
        bail!("WinFsp 安装完成后仍未找到 winfsp-x64.dll");
    }
    Ok(())
}

pub fn start_winfsp_uninstall() -> Result<()> {
    let script = r#"$ErrorActionPreference = 'Stop'
$roots = @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*','HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*')
$app = Get-ItemProperty $roots -ErrorAction SilentlyContinue | Where-Object { $_.DisplayName -like 'WinFsp*' -and $_.PSChildName -like '{*}' } | Select-Object -First 1
if (-not $app) { exit 2 }
try {
  Start-Process -FilePath msiexec.exe -ArgumentList ('/x ' + $app.PSChildName + ' /qn /norestart') -Verb RunAs -ErrorAction Stop | Out-Null
} catch {
  exit 1
}
"#;
    let status = Command::new("powershell")
        .args(["-NoProfile", "-WindowStyle", "Hidden", "-Command", script])
        .creation_flags(0x0800_0000)
        .status()
        .context("启动 WinFsp 卸载程序失败")?;
    if !status.success() {
        bail!("WinFsp 卸载未启动（需要批准管理员授权）");
    }
    Ok(())
}

pub fn ensure_gta_shortcut(mount: &str) {
    let Some(documents) = dirs::document_dir() else {
        return;
    };
    let user_music = documents
        .join("Rockstar Games")
        .join("GTAV Enhanced")
        .join("User Music");
    if !user_music.exists() {
        return;
    }
    let shortcut = user_music.join(format!("{}.lnk", crate::paths::APP_DISPLAY_NAME));
    let legacy = user_music.join("NeteaseSelfRadio.lnk");
    if shortcut.exists() {
        if legacy.exists() {
            let _ = std::fs::remove_file(&legacy);
        }
        return;
    }
    let target = if mount.ends_with(':') {
        format!("{mount}\\")
    } else {
        mount.to_string()
    };
    let script = format!(
        "$s = (New-Object -ComObject WScript.Shell).CreateShortcut('{}'); $s.TargetPath = '{}'; $s.Save()",
        quote_ps(&shortcut.display().to_string()),
        quote_ps(&target)
    );
    if let Err(err) = Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .status()
    {
        eprintln!("[shortcut] could not create GTA shortcut: {err}");
    }
    if shortcut.exists() && legacy.exists() {
        let _ = std::fs::remove_file(&legacy);
    }
}

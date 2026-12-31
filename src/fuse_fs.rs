use crate::app::AppState;
use crate::model::{Dataset, StationFile};
use anyhow::{anyhow, Context, Result};
use std::ffi::{CStr, CString};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::os::raw::{c_char, c_int, c_void};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

const ENOENT: c_int = 2;
const EIO: c_int = 5;
const EINVAL: c_int = 22;
const EROFS: c_int = 30;

const S_IFDIR: u32 = 0o040000;
const S_IFREG: u32 = 0o100000;

static FUSE_STATE: RwLock<Option<Arc<AppState>>> = RwLock::new(None);

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Stat {
    st_dev: u32,
    st_ino: u64,
    st_mode: u32,
    st_nlink: u16,
    st_uid: u32,
    st_gid: u32,
    st_rdev: u32,
    st_size: i64,
    st_atimespec: Timespec,
    st_mtimespec: Timespec,
    st_ctimespec: Timespec,
    st_blksize: i32,
    st_blocks: i64,
    st_birthtimespec: Timespec,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Statvfs {
    f_bsize: u64,
    f_frsize: u64,
    f_blocks: u64,
    f_bfree: u64,
    f_bavail: u64,
    f_files: u64,
    f_ffree: u64,
    f_favail: u64,
    f_fsid: u64,
    f_flag: u64,
    f_namemax: u64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct FuseFileInfo {
    flags: i32,
    fh_old: i32,
    writepage: i32,
    bits: u32,
    fh: u64,
    lock_owner: u64,
}

type Filler = unsafe extern "C" fn(*mut c_void, *const c_char, *const Stat, i64) -> c_int;

#[repr(C)]
struct FuseOperations {
    getattr: Option<unsafe extern "C" fn(*const c_char, *mut Stat) -> c_int>,
    readlink: Option<unsafe extern "C" fn()>,
    getdir: Option<unsafe extern "C" fn()>,
    mknod: Option<unsafe extern "C" fn()>,
    mkdir: Option<unsafe extern "C" fn()>,
    unlink: Option<unsafe extern "C" fn()>,
    rmdir: Option<unsafe extern "C" fn()>,
    symlink: Option<unsafe extern "C" fn()>,
    rename: Option<unsafe extern "C" fn()>,
    link: Option<unsafe extern "C" fn()>,
    chmod: Option<unsafe extern "C" fn()>,
    chown: Option<unsafe extern "C" fn()>,
    truncate: Option<unsafe extern "C" fn()>,
    utime: Option<unsafe extern "C" fn()>,
    open: Option<unsafe extern "C" fn(*const c_char, *mut FuseFileInfo) -> c_int>,
    read: Option<unsafe extern "C" fn(*const c_char, *mut c_char, usize, i64, *mut FuseFileInfo) -> c_int>,
    write: Option<unsafe extern "C" fn()>,
    statfs: Option<unsafe extern "C" fn(*const c_char, *mut Statvfs) -> c_int>,
    flush: Option<unsafe extern "C" fn()>,
    release: Option<unsafe extern "C" fn(*const c_char, *mut FuseFileInfo) -> c_int>,
    fsync: Option<unsafe extern "C" fn()>,
    setxattr: Option<unsafe extern "C" fn()>,
    getxattr: Option<unsafe extern "C" fn()>,
    listxattr: Option<unsafe extern "C" fn()>,
    removexattr: Option<unsafe extern "C" fn()>,
    opendir: Option<unsafe extern "C" fn()>,
    readdir: Option<unsafe extern "C" fn(*const c_char, *mut c_void, Filler, i64, *mut FuseFileInfo) -> c_int>,
    releasedir: Option<unsafe extern "C" fn()>,
    fsyncdir: Option<unsafe extern "C" fn()>,
    init: Option<unsafe extern "C" fn()>,
    destroy: Option<unsafe extern "C" fn()>,
    access: Option<unsafe extern "C" fn(*const c_char, c_int) -> c_int>,
    create: Option<unsafe extern "C" fn()>,
    ftruncate: Option<unsafe extern "C" fn()>,
    fgetattr: Option<unsafe extern "C" fn()>,
    lock: Option<unsafe extern "C" fn()>,
    utimens: Option<unsafe extern "C" fn()>,
    bmap: Option<unsafe extern "C" fn()>,
    flags: u32,
    ioctl: Option<unsafe extern "C" fn()>,
}

type FuseMainReal = unsafe extern "C" fn(
    c_int,
    *mut *mut c_char,
    *const FuseOperations,
    usize,
    *mut c_void,
) -> c_int;

fn state() -> Option<Arc<AppState>> {
    FUSE_STATE.read().ok().and_then(|state| state.clone())
}

unsafe fn path_string(path: *const c_char) -> Option<String> {
    if path.is_null() {
        return None;
    }
    let text = unsafe { CStr::from_ptr(path) }.to_string_lossy();
    let trimmed = text.trim_matches('/');
    if trimmed.contains('/') || trimmed.contains('\\') {
        return None;
    }
    Some(trimmed.to_string())
}

fn find_file(dataset: Option<&Dataset>, name: &str) -> Option<StationFile> {
    let dataset = dataset?;
    let needle = name.to_lowercase();
    dataset
        .station
        .iter()
        .find(|file| file.file.to_lowercase() == needle)
        .cloned()
}

fn current_time() -> Timespec {
    let duration = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Timespec {
        tv_sec: duration.as_secs() as i64,
        tv_nsec: duration.subsec_nanos() as i64,
    }
}

fn fill_common_stat(stat: &mut Stat, mode: u32, size: i64, directory: bool) {
    let now = current_time();
    *stat = Stat::default();
    stat.st_dev = 0;
    stat.st_ino = if directory { 1 } else { 2 };
    stat.st_mode = mode;
    stat.st_nlink = if directory { 2 } else { 1 };
    stat.st_uid = 0;
    stat.st_gid = 0;
    stat.st_rdev = 0;
    stat.st_size = size;
    stat.st_atimespec = now;
    stat.st_mtimespec = now;
    stat.st_ctimespec = now;
    stat.st_birthtimespec = now;
    stat.st_blksize = 4096;
    stat.st_blocks = if directory {
        0
    } else {
        (size + 511) / 512
    };
}

fn stat_for_file(file: &StationFile) -> Stat {
    let mut stat = Stat::default();
    fill_common_stat(
        &mut stat,
        S_IFREG | 0o444,
        file.size.min(i64::MAX as u64) as i64,
        false,
    );
    stat
}

unsafe extern "C" fn call_getattr(path: *const c_char, stat: *mut Stat) -> c_int {
    let Some(state) = state() else {
        return -EIO;
    };
    let Some(name) = (unsafe { path_string(path) }) else {
        return -EINVAL;
    };
    let dataset = state.dataset_snapshot();
    let result = if name.is_empty() {
        let mut value = Stat::default();
        fill_common_stat(&mut value, S_IFDIR | 0o555, 0, true);
        if !stat.is_null() {
            unsafe { *stat = value };
        }
        0
    } else if let Some(file) = find_file(dataset.as_deref(), &name) {
        if !stat.is_null() {
            unsafe { *stat = stat_for_file(&file) };
        }
        0
    } else {
        -ENOENT
    };
    result
}

unsafe extern "C" fn call_readdir(
    path: *const c_char,
    buffer: *mut c_void,
    filler: Filler,
    offset: i64,
    _file_info: *mut FuseFileInfo,
) -> c_int {
    let Some(state) = state() else {
        return -EIO;
    };
    let Some(name) = (unsafe { path_string(path) }) else {
        return -EINVAL;
    };
    if !name.is_empty() {
        return -ENOENT;
    }
    let dataset = state.dataset_snapshot();
    let mut entries: Vec<(String, Stat)> = Vec::new();
    let mut dir_stat = Stat::default();
    fill_common_stat(&mut dir_stat, S_IFDIR | 0o555, 0, true);
    entries.push((".".to_string(), dir_stat));
    entries.push(("..".to_string(), dir_stat));
    if let Some(dataset) = dataset {
        for file in &dataset.station {
            entries.push((file.file.clone(), stat_for_file(file)));
        }
    }

    let start = if offset <= 0 { 0usize } else { offset as usize };
    for (index, (name, stat)) in entries.iter().enumerate().skip(start) {
        let Ok(c_name) = CString::new(name.as_str()) else {
            continue;
        };
        let result = unsafe {
            filler(
                buffer,
                c_name.as_ptr(),
                stat as *const Stat,
                (index + 1) as i64,
            )
        };
        if result != 0 {
            break;
        }
    }
    0
}

unsafe extern "C" fn call_open(
    path: *const c_char,
    file_info: *mut FuseFileInfo,
) -> c_int {
    let Some(state) = state() else {
        return -EIO;
    };
    let Some(name) = (unsafe { path_string(path) }) else {
        return -EINVAL;
    };
    if name.is_empty() {
        return 0;
    }
    let dataset = state.dataset_snapshot();
    if find_file(dataset.as_deref(), &name).is_none() {
        return -ENOENT;
    }
    let flags = if file_info.is_null() {
        0
    } else {
        unsafe { (*file_info).flags }
    };
    if flags & 3 != 0 {
        return -EROFS;
    }
    0
}

fn read_cache_segment(path: &str, offset: u64, out: &mut [u8]) -> std::io::Result<usize> {
    let mut handle = File::open(path)?;
    handle.seek(SeekFrom::Start(offset))?;
    let mut read = 0usize;
    while read < out.len() {
        let got = handle.read(&mut out[read..])?;
        if got == 0 {
            break;
        }
        read += got;
    }
    for byte in &mut out[..read] {
        *byte ^= 0xa3;
    }
    Ok(read)
}

fn read_online_segment(
    state: &AppState,
    file: &StationFile,
    offset: u64,
    out: &mut [u8],
) -> std::result::Result<usize, ()> {
    if out.is_empty() {
        return Ok(0);
    }
    let br = if file.level == "standard" {
        "128000"
    } else {
        "320000"
    };
    let bytes = state
        .read_online_sync(&file.id, br, offset, out.len() as u64)
        .map_err(|_| ())?;
    let length = bytes.len().min(out.len());
    out[..length].copy_from_slice(&bytes[..length]);
    Ok(length)
}

unsafe extern "C" fn call_read(
    path: *const c_char,
    buffer: *mut c_char,
    size: usize,
    offset: i64,
    _file_info: *mut FuseFileInfo,
) -> c_int {
    let Some(state) = state() else {
        return -EIO;
    };
    let Some(name) = (unsafe { path_string(path) }) else {
        return -EINVAL;
    };
    if name.is_empty() {
        return -EINVAL;
    }
    if offset < 0 || buffer.is_null() {
        return -EINVAL;
    }
    let dataset = state.dataset_snapshot();
    let Some(file) = find_file(dataset.as_deref(), &name) else {
        return -ENOENT;
    };
    let offset = offset as u64;
    if offset >= file.size || size == 0 {
        return 0;
    }
    let wanted = size.min((file.size - offset) as usize);
    if wanted == 0 {
        return 0;
    }
    let out = unsafe { std::slice::from_raw_parts_mut(buffer as *mut u8, wanted) };
    let mut written = 0usize;

    if let Some(media) = file.media.as_ref() {
        let prefix_len = media.prefix.len() as u64;
        let mut logical = offset;
        if logical < prefix_len {
            let start = logical as usize;
            let take = ((prefix_len - logical) as usize).min(wanted);
            out[..take].copy_from_slice(&media.prefix[start..start + take]);
            written += take;
            logical += take as u64;
        }
        if written < wanted {
            let source_offset = media
                .source_start
                .saturating_add(logical.saturating_sub(prefix_len));
            let available = media.original_size.saturating_sub(source_offset);
            let take = (wanted - written).min(available as usize);
            if take > 0 {
                let result = if file.source == "cache" {
                    let Some(path) = &file.uc_path else {
                        return -EIO;
                    };
                    read_cache_segment(path, source_offset, &mut out[written..written + take])
                        .map_err(|_| ())
                } else {
                    read_online_segment(state.as_ref(), &file, source_offset, &mut out[written..written + take])
                };
                match result {
                    Ok(read) => written += read,
                    Err(()) => return -EIO,
                }
            }
        }
    } else {
        let result = if file.source == "cache" {
            let Some(path) = &file.uc_path else {
                return -EIO;
            };
            read_cache_segment(path, offset, &mut out[..wanted]).map_err(|_| ())
        } else {
            read_online_segment(state.as_ref(), &file, offset, &mut out[..wanted])
        };
        match result {
            Ok(read) => written = read,
            Err(()) => return -EIO,
        }
    }
    written.min(c_int::MAX as usize) as c_int
}

unsafe extern "C" fn call_release(
    _path: *const c_char,
    _file_info: *mut FuseFileInfo,
) -> c_int {
    0
}

unsafe extern "C" fn call_access(path: *const c_char, _mode: c_int) -> c_int {
    let Some(state) = state() else {
        return -EIO;
    };
    let Some(name) = (unsafe { path_string(path) }) else {
        return -EINVAL;
    };
    if name.is_empty() {
        return 0;
    }
    let dataset = state.dataset_snapshot();
    if find_file(dataset.as_deref(), &name).is_some() {
        0
    } else {
        -ENOENT
    }
}

unsafe extern "C" fn call_statfs(_path: *const c_char, out: *mut Statvfs) -> c_int {
    let Some(state) = state() else {
        return -EIO;
    };
    if out.is_null() {
        return -EINVAL;
    }
    let dataset = state.dataset_snapshot();
    let (total, files) = dataset
        .map(|dataset| {
            (
                dataset.station.iter().map(|file| file.size).sum::<u64>(),
                dataset.station.len() as u32,
            )
        })
        .unwrap_or((0, 0));
    let blocks = (total + 4095) / 4096;
    unsafe {
        *out = Statvfs {
            f_bsize: 4096,
            f_frsize: 4096,
            f_blocks: blocks,
            f_bfree: 0,
            f_bavail: 0,
            f_files: files as u64,
            f_ffree: 0,
            f_favail: 0,
            f_fsid: 0,
            f_flag: 0,
            f_namemax: 255,
        };
    }
    0
}

fn operations() -> FuseOperations {
    FuseOperations {
        getattr: Some(call_getattr),
        readlink: None,
        getdir: None,
        mknod: None,
        mkdir: None,
        unlink: None,
        rmdir: None,
        symlink: None,
        rename: None,
        link: None,
        chmod: None,
        chown: None,
        truncate: None,
        utime: None,
        open: Some(call_open),
        read: Some(call_read),
        write: None,
        statfs: Some(call_statfs),
        flush: None,
        release: Some(call_release),
        fsync: None,
        setxattr: None,
        getxattr: None,
        listxattr: None,
        removexattr: None,
        opendir: None,
        readdir: Some(call_readdir),
        releasedir: None,
        fsyncdir: None,
        init: None,
        destroy: None,
        access: Some(call_access),
        create: None,
        ftruncate: None,
        fgetattr: None,
        lock: None,
        utimens: None,
        bmap: None,
        flags: 0,
        ioctl: None,
    }
}

pub fn winfsp_dll_path() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("NETEASE_SELFRADIO_WINFSP_DLL") {
        let path = PathBuf::from(path);
        if path.exists() {
            return Some(path);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(parent) = exe.parent() {
            let candidate = parent.join("winfsp-x64.dll");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    for variable in ["ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(base) = std::env::var_os(variable) {
            let candidate = PathBuf::from(base).join("WinFsp").join("bin").join("winfsp-x64.dll");
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    None
}

fn run(state: Arc<AppState>, mount: String) -> Result<()> {
    *FUSE_STATE
        .write()
        .map_err(|_| anyhow!("FUSE 状态锁失败"))? = Some(state);
    let dll = winfsp_dll_path()
        .ok_or_else(|| anyhow!("没有找到 WinFsp FUSE 库 winfsp-x64.dll，请先安装 WinFsp"))?;
    let library = unsafe { libloading::Library::new(&dll) }
        .with_context(|| format!("加载 WinFsp FUSE 库失败: {}", dll.display()))?;
    let fuse_main: libloading::Symbol<FuseMainReal> = unsafe {
        library
            .get(b"fuse_main_real\0")
            .context("WinFsp FUSE 库中没有 fuse_main_real")?
    };

    let args = [
        "netease-gta-self-radio".to_string(),
        "-f".to_string(),
        "-o".to_string(),
        "fsname=NeteaseGtaSelfRadio".to_string(),
        mount.clone(),
    ];
    let c_args: Vec<CString> = args
        .iter()
        .map(|arg| CString::new(arg.as_str()))
        .collect::<Result<_, _>>()
        .context("FUSE 参数包含 NUL")?;
    let mut argv: Vec<*mut c_char> = c_args
        .iter()
        .map(|arg| arg.as_ptr() as *mut c_char)
        .collect();
    argv.push(std::ptr::null_mut());

    let ops = operations();
    eprintln!(
        "[fuse] ABI sizes: operations={} stat={} statvfs={}",
        std::mem::size_of::<FuseOperations>(),
        std::mem::size_of::<Stat>(),
        std::mem::size_of::<Statvfs>()
    );
    unsafe {
        let code = fuse_main(
            c_args.len() as c_int,
            argv.as_mut_ptr(),
            &ops,
            std::mem::size_of::<FuseOperations>(),
            std::ptr::null_mut(),
        );
        if code != 0 {
            return Err(anyhow!("WinFsp FUSE 返回错误码 {code}"));
        }
    }
    Ok(())
}

pub fn spawn(state: Arc<AppState>, mount: String) -> Result<()> {
    std::thread::Builder::new()
        .name("winfsp-fuse".to_string())
        .spawn(move || {
            if let Err(err) = run(state, mount) {
                eprintln!("[fuse] {err:#}");
            }
        })
        .context("启动 WinFsp FUSE 线程失败")?;
    Ok(())
}

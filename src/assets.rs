//! 内嵌资源按需解包（下载器、驱动、图标内嵌，开箱即用；固件不内嵌，必须手动加载）。
//! - 所有资源只按需解包到临时目录 `%TEMP%\Luat8910-<版本>-<pid>`（不可写时回退 %LOCALAPPDATA%\Luat8910\run-<pid>），
//!   关闭程序时整体删除；启动时顺带清理历史残留的 Luat8910-* / Air724UG-* 临时目录。
//! - 安装版：安装目录只保留必要的 logs / firmware / update / settings.json；
//!   绿化便携版：所有运行数据（settings.json / firmware / logs / 解包出的工具与驱动）都在本次运行的临时目录，退出即清理，
//!   exe 所在目录不产生任何文件。
//! - 只有真正用到的文件才会写到磁盘：开始刷机时才释放 sprdflash.exe，
//!   点「安装驱动」时才释放 driver/。
use crate::meta::APP_VERSION;
use flate2::read::ZlibDecoder;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

include!(concat!(env!("OUT_DIR"), "/assets_gen.rs"));

static CACHE: Mutex<Option<PathBuf>> = Mutex::new(None);

pub const ASSET_VERSION: &str = APP_VERSION;

/// 当前临时目录前缀；`Air724UG-` 为旧版前缀（仅用于启动时清理历史残留）。
pub const TEMP_PREFIX: &str = "Luat8910-";
const LEGACY_TEMP_PREFIX: &str = "Air724UG-";
/// %LOCALAPPDATA% 下的数据目录名；旧版为 `Air724UG`（仅用于兼容读取与清理）。
pub const LOCAL_DIR: &str = "Luat8910";
const LEGACY_LOCAL_DIR: &str = "Air724UG";

fn writable_dir(d: &Path) -> bool {
    if fs::create_dir_all(d).is_err() {
        return false;
    }
    let test = d.join(".wtest");
    if fs::write(&test, b"ok").is_ok() {
        let _ = fs::remove_file(&test);
        true
    } else {
        false
    }
}

fn run_dir() -> PathBuf {
    std::env::temp_dir().join(format!("{}{}-{}", TEMP_PREFIX, APP_VERSION, std::process::id()))
}

fn local_run_dir() -> Option<PathBuf> {
    let local = std::env::var("LOCALAPPDATA").ok()?;
    if local.is_empty() {
        return None;
    }
    Some(
        PathBuf::from(local)
            .join(LOCAL_DIR)
            .join(format!("run-{}", std::process::id())),
    )
}

/// 本次运行的临时解包目录（退出时整体清理）。
fn extract_dir() -> PathBuf {
    let d = run_dir();
    if writable_dir(&d) {
        return d;
    }
    if let Some(d2) = local_run_dir() {
        if writable_dir(&d2) {
            return d2;
        }
    }
    d
}

#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> *mut core::ffi::c_void;
    fn GetExitCodeProcess(hProcess: *mut core::ffi::c_void, lpExitCode: *mut u32) -> i32;
    fn CloseHandle(hObject: *mut core::ffi::c_void) -> i32;
}

/// 目录名末尾的进程号对应进程是否仍在运行。
/// 便携版的数据目录（settings.json / firmware / logs）就在 `Luat8910-<版本>-<pid>` 里，
/// 清理历史残留时必须跳过仍在运行的实例，避免第二个实例启动时误删第一个实例的数据。
fn owner_alive(name: &str) -> bool {
    let pid: u32 = match name.rsplit('-').next().and_then(|s| s.parse().ok()) {
        Some(p) => p,
        None => return false,
    };
    if pid == std::process::id() {
        return true;
    }
    unsafe {
        let h = OpenProcess(0x1000, 0, pid); // PROCESS_QUERY_LIMITED_INFORMATION
        if h.is_null() {
            return false;
        }
        let mut code: u32 = 0;
        let ok = GetExitCodeProcess(h, &mut code) != 0;
        CloseHandle(h);
        ok && code == 259 // STILL_ACTIVE
    }
}

/// 启动时清理历史残留的临时目录（仍在运行的实例目录跳过，其余整目录删除）。
/// 同时兼容清理旧版 `Air724UG-*` 残留。
pub fn sweep_stale_temp() {
    let tmp = std::env::temp_dir();
    let me = run_dir();
    let me_local = local_run_dir();
    if let Ok(rd) = fs::read_dir(&tmp) {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let ours = name.starts_with(TEMP_PREFIX) || name.starts_with(LEGACY_TEMP_PREFIX);
            let migrate_helper = name.starts_with("Luat8910Migrate-");
            if !(ours || migrate_helper) || p == me {
                continue;
            }
            // 迁移助手目录名末尾是主进程号（主进程此时已退出），不能据此判断助手是否仍在运行，
            // 因此交给助手自身退出后删除，这里仅清理一天前的残留
            if migrate_helper {
                let old = e
                    .metadata()
                    .and_then(|m| m.modified())
                    .ok()
                    .and_then(|t| t.elapsed().ok())
                    .map(|d| d.as_secs() > 86_400)
                    .unwrap_or(false);
                if old && p.is_dir() {
                    let _ = fs::remove_dir_all(&p);
                }
                continue;
            }
            if owner_alive(&name) {
                continue;
            }
            if p.is_dir() {
                let _ = fs::remove_dir_all(&p);
            }
        }
    }
    if let Some(local) = std::env::var("LOCALAPPDATA").ok().filter(|s| !s.is_empty()) {
        for dir_name in [LOCAL_DIR, LEGACY_LOCAL_DIR] {
            let base = PathBuf::from(&local).join(dir_name);
            if let Ok(rd) = fs::read_dir(&base) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let p = e.path();
                    if p.is_dir() && name.starts_with("run-") {
                        if let Some(m) = &me_local {
                            if p == *m {
                                continue;
                            }
                        }
                        if owner_alive(&name) {
                            continue;
                        }
                        let _ = fs::remove_dir_all(&p);
                    }
                }
            }
        }
    }
}

/// 清理旧版本（1.3.0 / 1.3.1）在安装目录与 LOCALAPPDATA 留下的持久解包缓存：
/// 这些目录里含有解包出来的固件、sprdflash.exe 与驱动源文件，升级后首次启动立即删除。
pub fn cleanup_legacy() {
    let _ = fs::remove_dir_all(crate::update::install_dir().join("cache"));
    if let Some(local) = std::env::var("LOCALAPPDATA").ok().filter(|s| !s.is_empty()) {
        for dir_name in [LOCAL_DIR, LEGACY_LOCAL_DIR] {
            let base = PathBuf::from(&local).join(dir_name);
            if let Ok(rd) = fs::read_dir(&base) {
                for e in rd.flatten() {
                    let name = e.file_name().to_string_lossy().into_owned();
                    let p = e.path();
                    if p.is_dir() && name.starts_with("assets-") {
                        let _ = fs::remove_dir_all(&p);
                    }
                }
            }
        }
    }
}

fn extract_one(dir: &Path, a: &Asset) -> bool {
    let dst = dir.join(a.rel);
    if let Ok(md) = fs::metadata(&dst) {
        if md.len() == a.size {
            return true;
        }
    }
    if let Some(parent) = dst.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut dec = ZlibDecoder::new(a.data);
    let mut out = Vec::with_capacity(a.size as usize);
    if dec.read_to_end(&mut out).is_err() {
        return false;
    }
    let tmp = dst.with_extension("part");
    if fs::write(&tmp, &out).is_ok() {
        let _ = fs::remove_file(&dst);
        let _ = fs::rename(&tmp, &dst);
        return true;
    }
    false
}

/// 返回本次运行的临时解包目录（只创建目录，不解压任何文件）。
pub fn ensure_assets() -> PathBuf {
    let mut g = CACHE.lock().unwrap();
    if let Some(p) = g.as_ref() {
        return p.clone();
    }
    let dir = extract_dir();
    *g = Some(dir.clone());
    dir
}

/// 按需解包单个内嵌资源，返回其在临时目录中的路径（未内嵌则返回 None）。
pub fn asset_file(rel: &str) -> Option<PathBuf> {
    let a = ASSETS.iter().find(|a| a.rel == rel)?;
    let dir = ensure_assets();
    if extract_one(&dir, a) {
        Some(dir.join(a.rel))
    } else {
        None
    }
}

/// 按需解包某一前缀目录下的全部资源（如 `driver/Win10/`），返回该目录路径。
pub fn asset_dir(prefix: &str) -> Option<PathBuf> {
    let dir = ensure_assets();
    let mut any = false;
    for a in ASSETS {
        if a.rel.starts_with(prefix) {
            extract_one(&dir, a);
            any = true;
        }
    }
    if any {
        Some(dir.join(prefix.trim_end_matches('/')))
    } else {
        None
    }
}

/// 关闭程序时调用：删除本次运行放在临时目录里的全部内容（settings.json / firmware / logs / 下载器 / 驱动）。
pub fn cleanup() {
    let dir = {
        let mut g = CACHE.lock().unwrap();
        g.take()
    };
    if let Some(dir) = dir {
        remove_run_dir(&dir);
    }
}

/// 崩溃兜底清理（panic hook 调用）：只尝试一次，拿不到锁就跳过，避免在 panic 路径上死锁。
pub fn cleanup_on_panic() {
    let mut g = match CACHE.try_lock() {
        Ok(g) => g,
        Err(std::sync::TryLockError::Poisoned(p)) => p.into_inner(),
        Err(_) => return,
    };
    if let Some(dir) = g.take() {
        let _ = fs::remove_dir_all(&dir);
    }
}

/// 删除本次运行的临时目录：
/// 1. 先原地重试几次（文件刚关闭、杀毒软件短暂扫描占用等，通常几十毫秒内就能删掉）；
/// 2. 仍删不掉（如驱动安装程序 DPInst 还在运行、占用着临时目录里的文件）时，
///    派生一个隐藏的 `--cleanup-dir` 辅助进程在后台等待占用解除后继续删除，避免退出后残留目录。
fn remove_run_dir(dir: &Path) {
    for _ in 0..4 {
        let _ = fs::remove_dir_all(dir);
        if !dir.exists() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(150));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        if let Ok(exe) = std::env::current_exe() {
            let _ = std::process::Command::new(exe)
                .arg("--cleanup-dir")
                .arg(dir)
                .arg("60000")
                .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
        }
    }
}

/// 读取图标等小资源（返回原始字节，不落盘）。
pub fn asset_bytes(rel: &str) -> Option<Vec<u8>> {
    let a = ASSETS.iter().find(|a| a.rel == rel)?;
    let mut dec = ZlibDecoder::new(a.data);
    let mut out = Vec::new();
    dec.read_to_end(&mut out).ok()?;
    Some(out)
}

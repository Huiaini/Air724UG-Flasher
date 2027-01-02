//! 版本更新通道 + 安装到任意磁盘 + 运行模式判断。
//!
//! - 更新清单（manifest.json）格式：
//!   ```json
//!   {
//!     "stable": { "version": "1.3.1", "url": "Luat8910-1.3.1.exe", "sha256": "…", "notes": "更新说明" },
//!     "beta":   { "version": "1.4.0-beta.1", "url": "https://…/Luat8910-1.4.0-beta.1.exe", "sha256": "…", "notes": "…" }
//!   }
//!   ```
//!   也兼容单通道扁平写法（顶层直接写 version / url / sha256 / notes）。
//!   更新源支持 http(s):// 地址、本地 manifest.json 路径，留空时自动查找
//!   `程序目录\update\manifest.json` 与 `D:\Luat8910\update\manifest.json`。
//! - 更新替换：下载并校验后，以 `--apply-update` 启动新版本自身作为替换器，
//!   等待旧进程退出 → 改名替换主程序 → 重新启动；不依赖 cmd 脚本，路径含中文/空格均安全。
//! - 兼容旧版命名（Air724UG）：旧资产名 `Air724UG-Flasher-v*.exe`、旧安装目录 `X:\Air724UG`、
//!   旧主程序名 `Air724UG一键刷机.exe`、旧快捷方式「Air724UG 一键刷机」均可平滑升级到新名称。
use crate::meta::{APP_TITLE, APP_VERSION, EXE_NAME};
use sha2::{Digest, Sha256};
use std::cell::Cell;
use std::ffi::c_void;
use std::fs;
use std::io::{Read, Seek, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const DETACHED_PROCESS: u32 = 0x0000_0008;

/// 新安装目录名：`<盘>:\Luat8910`。
pub const INSTALL_DIR_NAME: &str = "Luat8910";
/// 旧版安装目录名：`<盘>:\Air724UG`（升级后继续兼容识别）。
pub const LEGACY_INSTALL_DIR_NAME: &str = "Air724UG";
/// 发布资产前缀（新版）：`Luat8910-Flasher-v<版本>.exe`。
pub const ASSET_PREFIX: &str = "Luat8910-Flasher";
/// 旧版发布资产前缀（兼容老版本自动更新）：`Air724UG-Flasher-v<版本>.exe`。
pub const LEGACY_ASSET_PREFIX: &str = "Air724UG-Flasher";
/// 旧版软件标题 / 桌面快捷方式名，用于升级时清理旧快捷方式。
pub const LEGACY_APP_TITLE: &str = "Air724UG 一键刷机";

// ------------------------------------------------------------------ 运行模式 / 安装

pub fn current_exe() -> PathBuf {
    std::env::current_exe().unwrap_or_else(|_| PathBuf::from(EXE_NAME))
}

fn norm(p: &Path) -> String {
    p.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_ascii_lowercase()
}

/// 安装标记文件名（位于安装目录内），用于识别安装版。
pub const INSTALL_MARKER: &str = ".installed";

#[link(name = "kernel32")]
extern "system" {
    fn GetLogicalDrives() -> u32;
    fn GetDriveTypeW(lpRootPathName: *const u16) -> u32;
    fn GetDiskFreeSpaceExW(
        lpDirectoryName: *const u16,
        lpFreeBytesAvailableToCaller: *mut u64,
        lpTotalNumberOfBytes: *mut u64,
        lpTotalNumberOfFreeBytes: *mut u64,
    ) -> i32;
    fn GetVolumeInformationW(
        lpRootPathName: *const u16,
        lpVolumeNameBuffer: *mut u16,
        nVolumeNameSize: u32,
        lpVolumeSerialNumber: *mut u32,
        lpMaximumComponentLength: *mut u32,
        lpFileSystemFlags: *mut u32,
        lpFileSystemNameBuffer: *mut u16,
        nFileSystemNameSize: u32,
    ) -> i32;
}

/// 本地固定磁盘信息（用于安装时让用户选择安装到哪个磁盘）。
#[derive(Clone, Debug)]
pub struct DriveInfo {
    /// 盘符根路径，例如 "D://"
    pub root: String,
    /// 盘符字母，例如 'D'
    pub letter: char,
    /// 卷标（可能为空）
    pub label: String,
    pub total: u64,
    pub free: u64,
    /// 是否可在该磁盘根目录创建安装目录（系统盘无管理员权限时可能不可写）
    pub writable: bool,
}

/// 枚举本机固定磁盘；`check_write` 为 true 时探测根目录是否可创建目录。
pub fn fixed_drives(check_write: bool) -> Vec<DriveInfo> {
    let mut out = Vec::new();
    let mask = unsafe { GetLogicalDrives() };
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root = format!("{}:\\", letter);
        let wroot = wide(&root);
        let dtype = unsafe { GetDriveTypeW(wroot.as_ptr()) };
        if dtype != 3 {
            continue; // DRIVE_FIXED
        }
        let mut free_avail: u64 = 0;
        let mut total: u64 = 0;
        let mut free_total: u64 = 0;
        let ok = unsafe {
            GetDiskFreeSpaceExW(wroot.as_ptr(), &mut free_avail, &mut total, &mut free_total)
        } != 0;
        let mut label_buf = [0u16; 64];
        let mut fs_buf = [0u16; 32];
        let mut serial = 0u32;
        let mut max_comp = 0u32;
        let mut flags = 0u32;
        let has_vol = unsafe {
            GetVolumeInformationW(
                wroot.as_ptr(),
                label_buf.as_mut_ptr(),
                64,
                &mut serial,
                &mut max_comp,
                &mut flags,
                fs_buf.as_mut_ptr(),
                32,
            )
        } != 0;
        let label = if has_vol {
            let n = label_buf.iter().position(|&c| c == 0).unwrap_or(label_buf.len());
            String::from_utf16_lossy(&label_buf[..n])
        } else {
            String::new()
        };
        let writable = if check_write {
            let probe = format!("{}Luat8910_probe_{}", root, std::process::id());
            match fs::create_dir(&probe) {
                Ok(_) => {
                    let _ = fs::remove_dir(&probe);
                    true
                }
                Err(_) => {
                    let mut ok = false;
                    for dir_name in [INSTALL_DIR_NAME, LEGACY_INSTALL_DIR_NAME] {
                        let dir = PathBuf::from(&root).join(dir_name);
                        if dir.is_dir() {
                            let t = dir.join(".wtest");
                            if fs::write(&t, b"ok").is_ok() {
                                let _ = fs::remove_file(&t);
                                ok = true;
                                break;
                            }
                        }
                    }
                    ok
                }
            }
        } else {
            true
        };
        out.push(DriveInfo {
            root,
            letter,
            label,
            total: if ok { total } else { 0 },
            free: if ok { free_avail } else { 0 },
            writable,
        });
    }
    out
}

/// 默认安装磁盘根路径：优先第一个非系统盘（如 D:/），否则第一个固定盘，再否则 D:/。
pub fn default_install_drive() -> String {
    let drives = fixed_drives(false);
    let pick = drives
        .iter()
        .find(|d| !d.letter.eq_ignore_ascii_case(&'C'))
        .or_else(|| drives.first());
    pick.map(|d| d.root.clone()).unwrap_or_else(|| "D://".to_string())
}

/// 默认安装目录（未安装时的建议值，如 D:/Luat8910）。
pub fn default_install_dir() -> PathBuf {
    PathBuf::from(default_install_drive()).join(INSTALL_DIR_NAME)
}

/// 是否以「已安装」模式运行：exe 位于任意磁盘的 X:/Luat8910（或旧版 X:/Air724UG）目录，
/// 或同目录存在安装标记文件。
pub fn is_installed() -> bool {
    let cur = current_exe();
    let Some(dir) = cur.parent() else {
        return false;
    };
    if dir.join(INSTALL_MARKER).is_file() {
        return true;
    }
    let name_ok = dir
        .file_name()
        .map(|n| {
            let n = n.to_string_lossy();
            n.eq_ignore_ascii_case(INSTALL_DIR_NAME) || n.eq_ignore_ascii_case(LEGACY_INSTALL_DIR_NAME)
        })
        .unwrap_or(false);
    let at_drive_root = dir.parent().map(|p| p.parent().is_none()).unwrap_or(false);
    name_ok && at_drive_root
}

/// 当前安装目录：安装版 = 主程序所在目录；未安装时返回默认安装目录（仅用于查找更新清单等）。
pub fn install_dir() -> PathBuf {
    if is_installed() {
        if let Some(d) = current_exe().parent() {
            return d.to_path_buf();
        }
    }
    default_install_dir()
}

pub fn installed_exe() -> PathBuf {
    install_dir().join(EXE_NAME)
}

/// 安装到指定目录（一般为 X:/Luat8910），并创建桌面快捷方式。
/// 已在目标目录运行时只刷新标记与快捷方式。
pub fn install_to(dir: &Path) -> Result<PathBuf, String> {
    if dir.as_os_str().is_empty() {
        return Err("安装目录不能为空".to_string());
    }
    if !dir.exists() {
        fs::create_dir_all(dir).map_err(|e| {
            format!(
                "无法创建安装目录 {}：{}（请确认该磁盘可写；安装到系统盘根目录可能需要以管理员身份运行）",
                dir.display(),
                e
            )
        })?;
    }
    let cur = current_exe();
    let dst = dir.join(EXE_NAME);
    if norm(&cur) != norm(&dst) {
        let tmp = dir.join("Luat8910.installing.tmp");
        let _ = fs::remove_file(&tmp);
        fs::copy(&cur, &tmp)
            .map_err(|e| format!("复制主程序失败：{}（请确认该磁盘可写）", e))?;
        let _ = fs::remove_file(&dst);
        if let Err(e) = fs::rename(&tmp, &dst) {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "写入主程序失败：{}（若旧版本正在运行，请先关闭后重试）",
                e
            ));
        }
    }
    // 安装标记：后续以此识别安装版并固定数据目录
    let _ = fs::write(
        dir.join(INSTALL_MARKER),
        format!("installed {}\r\n", APP_VERSION),
    );
    // 固件目录：只建空目录 + 放置说明，固件本身不随安装写入
    let fw = dir.join("firmware");
    let _ = fs::create_dir_all(&fw);
    crate::firmware::ensure_readme(&fw);
    create_desktop_shortcut(&dst)?;
    remove_legacy_shortcut(&dst);
    Ok(dst)
}

fn ps_quote(s: &str) -> String {
    s.replace('\'', "''")
}

/// 指定进程是否仍在运行（用于卸载助手等待旧实例退出）。
pub fn pid_alive(pid: u32) -> bool {
    if pid == 0 || pid == std::process::id() {
        return false;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> *mut c_void;
        fn GetExitCodeProcess(hProcess: *mut c_void, lpExitCode: *mut u32) -> i32;
        fn CloseHandle(hObject: *mut c_void) -> i32;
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

/// 当前用户桌面（CSIDL_DESKTOPDIRECTORY）+ 公共桌面（CSIDL_COMMON_DESKTOPDIRECTORY）。
fn desktop_dirs() -> Vec<PathBuf> {
    #[link(name = "shell32")]
    extern "system" {
        fn SHGetFolderPathW(hwnd: isize, csidl: i32, token: isize, flags: u32, path: *mut u16) -> i32;
    }
    let mut out: Vec<PathBuf> = Vec::new();
    for csidl in [0x0010i32, 0x0019i32] {
        let mut buf = [0u16; 260];
        let hr = unsafe { SHGetFolderPathW(0, csidl, 0, 0, buf.as_mut_ptr()) };
        if hr != 0 {
            continue;
        }
        let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        if n == 0 {
            continue;
        }
        out.push(PathBuf::from(String::from_utf16_lossy(&buf[..n])));
    }
    out
}

/// `.lnk` 文件内容是否包含指定目录路径（UTF-16 与 ASCII 两种存储形式都检查）。
fn lnk_contains_dir(data: &[u8], dir: &Path) -> bool {
    let norm_s = dir.to_string_lossy().replace('/', "\\");
    let norm_s = norm_s.trim_end_matches('\\');
    if norm_s.is_empty() {
        return false;
    }
    let needle16: Vec<u8> = norm_s.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    let hit16 = !needle16.is_empty()
        && data.windows(needle16.len()).any(|w| w == needle16.as_slice());
    let hit8 = norm_s.is_ascii()
        && data.windows(norm_s.len()).any(|w| w == norm_s.as_bytes());
    hit16 || hit8
}

/// 删除指定标题、且指向本安装目录的桌面快捷方式（仅当 .lnk 内容里包含本安装目录路径时才删，避免误删其他位置的快捷方式）。
fn remove_shortcut_named(dir: &Path, title: &str) {
    let lnk_name = format!("{}.lnk", title);
    for d in desktop_dirs() {
        let lnk = d.join(&lnk_name);
        let Ok(data) = fs::read(&lnk) else { continue };
        if lnk_contains_dir(&data, dir) {
            let _ = fs::remove_file(&lnk);
        }
    }
}

/// 删除桌面上所有指向指定目录的快捷方式（不限快捷方式名称；用于旧安装目录迁移后清理旧快捷方式）。
fn remove_shortcuts_pointing_to(dir: &Path) {
    for d in desktop_dirs() {
        let Ok(rd) = fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if !p
                .extension()
                .map(|x| x.to_string_lossy().eq_ignore_ascii_case("lnk"))
                .unwrap_or(false)
            {
                continue;
            }
            let Ok(data) = fs::read(&p) else { continue };
            if lnk_contains_dir(&data, dir) {
                let _ = fs::remove_file(&p);
            }
        }
    }
}

/// 删除指向本安装目录的桌面快捷方式（当前名称）。
fn remove_shortcut_for(dir: &Path) {
    remove_shortcut_named(dir, APP_TITLE);
}

/// 删除旧版命名（「Air724UG 一键刷机」）指向本安装目录的桌面快捷方式，升级/更名后避免留下失效快捷方式。
pub fn remove_legacy_shortcut(dir: &Path) {
    remove_shortcut_named(dir, LEGACY_APP_TITLE);
}

/// 卸载清理：删除桌面快捷方式（指向本目录的）与整个安装目录
/// （主程序、.installed、settings.json、logs、update、firmware 里的固件等全部删除，不做保留）。
pub fn uninstall_cleanup(dir: &Path) -> Result<(), String> {
    remove_shortcut_for(dir);
    remove_legacy_shortcut(dir);
    if !dir.is_dir() {
        return Ok(());
    }
    let _ = fs::remove_dir_all(dir);
    if !dir.exists() {
        return Ok(());
    }
    // 个别文件刚释放句柄时再重试一次
    std::thread::sleep(Duration::from_millis(250));
    let _ = fs::remove_dir_all(dir);
    if !dir.exists() {
        return Ok(());
    }
    let mut leftover: Vec<String> = Vec::new();
    if let Ok(rd) = fs::read_dir(dir) {
        for e in rd.flatten() {
            leftover.push(e.file_name().to_string_lossy().into_owned());
        }
    }
    if leftover.is_empty() {
        let _ = fs::remove_dir(dir);
        if !dir.exists() {
            return Ok(());
        }
        return Err(format!("无法删除安装目录 {}", dir.display()));
    }
    Err(format!(
        "以下内容未能删除（可能仍被其他程序占用）：{}（位于 {}）",
        leftover.join("、"),
        dir.display()
    ))
}

/// 通过 WScript.Shell 创建桌面快捷方式（PowerShell 调用，UTF-16 传参，支持中文路径）。
/// 结果路径由 PowerShell 写入临时 UTF-8 文件回传（控制台管道编码为 OEM/GBK，直接读 stdout 会乱码）。
pub fn create_desktop_shortcut(target: &Path) -> Result<PathBuf, String> {
    let target_s = target.to_string_lossy().into_owned();
    let work_s = target
        .parent()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let desc = format!(
        "{} v{} - 作者 {}",
        crate::meta::APP_TITLE,
        APP_VERSION,
        crate::meta::APP_AUTHOR
    );
    let lnk_name = format!("{}.lnk", APP_TITLE);
    let out_file = std::env::temp_dir().join(format!("luat8910_lnk_{}.txt", std::process::id()));
    let _ = fs::remove_file(&out_file);
    let script = format!(
        "$ErrorActionPreference='Stop'; $ws=New-Object -ComObject WScript.Shell; $desk=[Environment]::GetFolderPath('Desktop'); $lnk=Join-Path $desk '{lnk}'; $s=$ws.CreateShortcut($lnk); $s.TargetPath='{t}'; $s.WorkingDirectory='{w}'; $s.IconLocation='{t},0'; $s.Description='{d}'; $s.Save(); if(-not (Test-Path -LiteralPath $lnk)){{ throw '快捷方式文件未生成' }}; [IO.File]::WriteAllText('{o}', $lnk, (New-Object Text.UTF8Encoding($false)))",
        lnk = ps_quote(&lnk_name),
        t = ps_quote(&target_s),
        w = ps_quote(&work_s),
        d = ps_quote(&desc),
        o = ps_quote(&out_file.to_string_lossy()),
    );
    let mut out = Command::new("powershell")
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("无法调用 PowerShell 创建快捷方式：{}", e))?;
    if !out.status.success() {
        // 个别环境下首次调用可能瞬时失败（如资源管理器/杀软占用桌面目录），稍后重试一次
        std::thread::sleep(Duration::from_millis(400));
        let _ = fs::remove_file(&out_file);
        if let Ok(o2) = Command::new("powershell")
            .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", &script])
            .creation_flags(CREATE_NO_WINDOW)
            .output()
        {
            out = o2;
        }
    }
    let lnk_path = fs::read_to_string(&out_file)
        .map(|s| s.trim().trim_start_matches('\u{feff}').to_string())
        .unwrap_or_default();
    let _ = fs::remove_file(&out_file);
    if !out.status.success() {
        let err = encoding_rs::GBK.decode(&out.stderr);
        let so = encoding_rs::GBK.decode(&out.stdout);
        let mut detail = err.0.trim().to_string();
        if detail.is_empty() {
            detail = so.0.trim().to_string();
        }
        if detail.is_empty() {
            detail = format!("PowerShell 退出码 {}", out.status.code().unwrap_or(-1));
        }
        return Err(format!("创建桌面快捷方式失败：{}", detail));
    }
    let p = PathBuf::from(&lnk_path);
    if lnk_path.is_empty() || !p.is_file() {
        return Err("创建桌面快捷方式失败：未生成 .lnk 文件".to_string());
    }
    Ok(p)
}

// ------------------------------------------------------------------ 版本比较

fn ver_key(v: &str) -> (Vec<u64>, Vec<String>) {
    let v = v.trim().trim_start_matches(['v', 'V']);
    let (core, pre) = match v.split_once('-') {
        Some((a, b)) => (a, Some(b)),
        None => (v, None),
    };
    let nums = core
        .split('.')
        .map(|s| {
            s.chars()
                .take_while(|c| c.is_ascii_digit())
                .collect::<String>()
                .parse::<u64>()
                .unwrap_or(0)
        })
        .collect();
    let pre = pre
        .map(|p| p.split('.').map(|s| s.to_string()).collect())
        .unwrap_or_default();
    (nums, pre)
}

fn cmp_pre(a: &str, b: &str) -> std::cmp::Ordering {
    match (a.parse::<u64>(), b.parse::<u64>()) {
        (Ok(x), Ok(y)) => x.cmp(&y),
        (Ok(_), Err(_)) => std::cmp::Ordering::Less,
        (Err(_), Ok(_)) => std::cmp::Ordering::Greater,
        (Err(_), Err(_)) => a.cmp(b),
    }
}

/// 语义化版本比较：`new_v` 是否比 `cur_v` 新（支持 1.4.0 / 1.4.0-beta.1）。
pub fn is_newer(new_v: &str, cur_v: &str) -> bool {
    let (a, ap) = ver_key(new_v);
    let (b, bp) = ver_key(cur_v);
    let n = a.len().max(b.len());
    for i in 0..n {
        let x = *a.get(i).unwrap_or(&0);
        let y = *b.get(i).unwrap_or(&0);
        if x != y {
            return x > y;
        }
    }
    if ap.is_empty() && bp.is_empty() {
        return false;
    }
    if ap.is_empty() {
        return true; // 正式版高于同号预发布版
    }
    if bp.is_empty() {
        return false;
    }
    for i in 0..ap.len().max(bp.len()) {
        match (ap.get(i), bp.get(i)) {
            (Some(x), Some(y)) => {
                let o = cmp_pre(x, y);
                if o != std::cmp::Ordering::Equal {
                    return o == std::cmp::Ordering::Greater;
                }
            }
            (Some(_), None) => return true,
            (None, Some(_)) => return false,
            (None, None) => break,
        }
    }
    false
}

// ------------------------------------------------------------------ 更新清单

/// 默认 GitHub 仓库：更新源留空且没有本地 update\manifest.json 时，直接从该仓库的 Releases 检查更新。
pub const GITHUB_REPO: &str = "Huiaini/Air724UG-Flasher";

#[derive(Clone, Debug)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub notes: String,
    /// 更新包大小（GitHub Release 资产 size / 清单 size 字段；下载时作为 Content-Length 缺失的兜底）
    pub size: Option<u64>,
}

pub fn channel_label(ch: &str) -> &'static str {
    if ch == "beta" {
        "测试版"
    } else {
        "稳定版"
    }
}

/// 默认更新源（GitHub Releases）。
pub fn default_source() -> String {
    format!("github:{}", GITHUB_REPO)
}

/// 识别 GitHub 仓库更新源，返回 `owner/repo`。
/// 支持 `github:owner/repo`、`https://github.com/owner/repo`（可带 `/releases` 等后缀或 `.git`）。
pub fn parse_github_source(src: &str) -> Option<String> {
    let s = src.trim();
    let rest = if let Some(r) = s.strip_prefix("github:") {
        r.trim().trim_matches('/').to_string()
    } else {
        let low = s.to_ascii_lowercase();
        let prefix = if low.starts_with("https://github.com/") {
            "https://github.com/"
        } else if low.starts_with("http://github.com/") {
            "http://github.com/"
        } else {
            return None;
        };
        let after = &s[prefix.len()..];
        let mut it = after.split('/');
        let owner = it.next()?.trim();
        let repo = it.next()?.trim().trim_end_matches(".git");
        if owner.is_empty() || repo.is_empty() {
            return None;
        }
        format!("{}/{}", owner, repo)
    };
    let mut it = rest.split('/');
    let owner = it.next()?.trim();
    let repo = it.next()?.trim().trim_end_matches(".git");
    if owner.is_empty() || repo.is_empty() || it.next().is_some() {
        return None;
    }
    Some(format!("{}/{}", owner, repo))
}

/// 更新源的人类可读说明（用于设置界面与命令行提示）。
pub fn source_label(src: &str) -> String {
    let s = src.trim();
    if let Some(repo) = parse_github_source(s) {
        format!("GitHub · {} Releases", repo)
    } else if s.is_empty() {
        format!("GitHub · {} Releases（默认）", GITHUB_REPO)
    } else if s.starts_with("http://") || s.starts_with("https://") {
        format!("自定义更新清单 · {}", s)
    } else {
        format!("本地更新清单 · {}", s)
    }
}

/// 解析更新源：用户填写优先；留空时优先使用程序目录\update\manifest.json（兼容离线/自建更新源），
/// 没有本地清单时默认对接 GitHub 仓库 Releases。
pub fn resolve_source(user_source: &str) -> String {
    let s = user_source.trim();
    if !s.is_empty() {
        return s.to_string();
    }
    let mut cands = vec![crate::settings::app_dir().join("update").join("manifest.json")];
    if let Some(p) = current_exe().parent() {
        cands.push(p.join("update").join("manifest.json"));
    }
    cands.push(install_dir().join("update").join("manifest.json"));
    for c in cands {
        if c.is_file() {
            return c.to_string_lossy().into_owned();
        }
    }
    default_source()
}

fn local_path_of(src: &str) -> Option<PathBuf> {
    let s = src.trim();
    if s.starts_with("http://") || s.starts_with("https://") {
        return None;
    }
    if let Some(rest) = s.strip_prefix("file:///") {
        return Some(PathBuf::from(rest.replace('/', "\\")));
    }
    if let Some(rest) = s.strip_prefix("file://") {
        return Some(PathBuf::from(rest));
    }
    Some(PathBuf::from(s))
}

fn join_url(base: &str, rel: &str) -> String {
    let rel = rel.trim_start_matches("./");
    let scheme_end = base.find("://").map(|i| i + 3).unwrap_or(0);
    if rel.starts_with('/') {
        if let Some(i) = base[scheme_end..].find('/').map(|j| scheme_end + j) {
            return format!("{}{}", &base[..i], rel);
        }
        return format!("{}{}", base.trim_end_matches('/'), rel);
    }
    match base.rfind('/') {
        Some(i) if i >= scheme_end => format!("{}/{}", &base[..i], rel),
        _ => format!("{}/{}", base.trim_end_matches('/'), rel),
    }
}

fn resolve_entry_url(manifest_src: &str, raw: &str, version: &str) -> String {
    let raw = raw.trim();
    let is_http = manifest_src.starts_with("http://") || manifest_src.starts_with("https://");
    if raw.is_empty() {
        if is_http {
            return join_url(manifest_src, &format!("Luat8910-{}.exe", version));
        }
        let dir = Path::new(manifest_src)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        return dir.join(EXE_NAME).to_string_lossy().into_owned();
    }
    if raw.starts_with("http://")
        || raw.starts_with("https://")
        || raw.starts_with("file://")
        || raw.starts_with("\\\\")
        || raw.as_bytes().get(1) == Some(&b':')
    {
        return raw.to_string();
    }
    if is_http {
        join_url(manifest_src, raw)
    } else {
        let dir = Path::new(manifest_src)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        dir.join(raw).to_string_lossy().into_owned()
    }
}

fn parse_manifest(bytes: &[u8], channel: &str, manifest_src: &str) -> Result<Option<UpdateInfo>, String> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let root: serde_json::Value =
        serde_json::from_str(text).map_err(|e| format!("更新清单不是有效的 JSON：{}", e))?;
    let entry = match root.get(channel) {
        Some(e) if e.is_object() => e.clone(),
        _ => {
            if root.get("version").is_some() {
                root.clone()
            } else {
                return Err(format!(
                    "更新清单中没有「{}」通道（{}）",
                    channel_label(channel),
                    channel
                ));
            }
        }
    };
    let version = entry
        .get("version")
        .and_then(|x| x.as_str())
        .map(|s| s.trim().trim_start_matches(['v', 'V']).to_string())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "更新清单缺少 version 字段".to_string())?;
    let notes = entry
        .get("notes")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    if !is_newer(&version, APP_VERSION) {
        return Ok(None);
    }
    let raw_url = entry
        .get("url")
        .and_then(|x| x.as_str())
        .or_else(|| entry.get("file").and_then(|x| x.as_str()))
        .unwrap_or("");
    let url = resolve_entry_url(manifest_src, raw_url, &version);
    let sha256 = entry
        .get("sha256")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    let size = entry.get("size").and_then(|x| x.as_u64());
    Ok(Some(UpdateInfo {
        version,
        url,
        sha256,
        notes,
        size,
    }))
}

// ------------------------------------------------------------------ GitHub Releases 更新源

fn is_sha256(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// 从 SHA256SUMS.txt 文本中找出指定文件名对应的 SHA-256（兼容 `hash  name` 与 `hash *name`）。
fn parse_sha256sums(text: &str, filename: &str) -> Option<String> {
    let want = filename.trim().to_ascii_lowercase();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut it = line.split_whitespace();
        let Some(hash) = it.next() else { continue };
        let rest = line[hash.len()..].trim().trim_start_matches('*').trim();
        let name = rest.rsplit('/').next().unwrap_or(rest);
        let h = hash.to_ascii_lowercase();
        if is_sha256(&h) && name.to_ascii_lowercase() == want {
            return Some(h);
        }
    }
    None
}

/// 把 GitHub Release 的 Markdown 说明转成界面易读的纯文本（去掉标题符号、图片、加粗、链接等标记）。
fn markdown_to_text(md: &str) -> String {
    fn strip_links(s: &str) -> String {
        let mut out = String::new();
        let mut rest = s;
        while let Some(i) = rest.find('[') {
            out.push_str(&rest[..i]);
            let after = &rest[i + 1..];
            if let Some(j) = after.find("](") {
                let label = &after[..j];
                let after_url = &after[j + 2..];
                if let Some(k) = after_url.find(')') {
                    out.push_str(label);
                    rest = &after_url[k + 1..];
                    continue;
                }
            }
            out.push('[');
            rest = after;
        }
        out.push_str(rest);
        out
    }

    let mut out: Vec<String> = Vec::new();
    for raw in md.lines() {
        let line = raw.trim();
        if line.is_empty() {
            if !out.last().map_or(true, |l| l.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        // 跳过图片、徽章、HTML 注释与分隔线
        if line.starts_with("![")
            || line.starts_with("[![")
            || line.starts_with("<!--")
            || line.starts_with("---")
            || line.starts_with("***")
            || line.starts_with("___")
        {
            continue;
        }
        let mut s = line.to_string();
        if s.starts_with('#') {
            s = s.trim_start_matches('#').trim_start().to_string();
        }
        if let Some(r) = s
            .strip_prefix("- ")
            .or_else(|| s.strip_prefix("* "))
            .or_else(|| s.strip_prefix("+ "))
        {
            s = format!("· {}", r);
        }
        s = strip_links(&s);
        s = s.replace("**", "").replace("__", "").replace('`', "");
        let s = s.trim().to_string();
        if !s.is_empty() {
            out.push(s);
        }
    }
    while out.last().map_or(false, |l| l.is_empty()) {
        out.pop();
    }
    let mut text = out.join("\n");
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    const MAX_CHARS: usize = 1800;
    if text.chars().count() > MAX_CHARS {
        text = text.chars().take(MAX_CHARS).collect::<String>() + "…";
    }
    text
}

fn gh_http_err(e: String, repo: &str) -> String {
    if e.contains("HTTP 403") {
        "GitHub API 访问受限（HTTP 403，未登录请求每小时限 60 次），请稍后再试；也可在「更新源」填写自定义 manifest.json"
            .to_string()
    } else if e.contains("HTTP 404") {
        format!("找不到 GitHub 仓库 {} 的发布信息（HTTP 404）", repo)
    } else if e.contains("HTTP 5") {
        format!("GitHub 服务器暂时不可用（{}），请稍后再试", e)
    } else {
        format!("检查 GitHub 更新失败：{}（请检查网络或系统代理）", e)
    }
}

/// 解析 GitHub Releases API 返回的 JSON 数组，选出指定通道中版本最高的发布。
/// `current` 为当前版本号（独立参数便于测试）；没有更新时返回 Ok(None)。
fn parse_github_releases(
    bytes: &[u8],
    channel: &str,
    current: &str,
) -> Result<Option<UpdateInfo>, String> {
    let root: serde_json::Value = serde_json::from_slice(bytes)
        .map_err(|e| format!("GitHub 返回的数据不是有效 JSON：{}", e))?;
    let arr = root.as_array().ok_or_else(|| {
        let msg = root
            .get("message")
            .and_then(|x| x.as_str())
            .unwrap_or("未知错误");
        format!("GitHub API 返回错误：{}", msg)
    })?;
    let want_pre = channel == "beta";
    let mut best: Option<(String, &serde_json::Value)> = None;
    for rel in arr {
        if rel.get("draft").and_then(|x| x.as_bool()).unwrap_or(false) {
            continue;
        }
        let is_pre = rel.get("prerelease").and_then(|x| x.as_bool()).unwrap_or(false);
        if is_pre && !want_pre {
            continue;
        }
        let tag = rel.get("tag_name").and_then(|x| x.as_str()).unwrap_or("");
        let ver = tag.trim().trim_start_matches(['v', 'V']).trim().to_string();
        if ver.is_empty()
            || !ver.chars().next().map_or(false, |c| c.is_ascii_digit())
            || !ver
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
        {
            continue;
        }
        let take = match &best {
            None => true,
            Some((bv, _)) => is_newer(&ver, bv),
        };
        if take {
            best = Some((ver, rel));
        }
    }
    let Some((ver, rel)) = best else {
        return Ok(None);
    };
    if !is_newer(&ver, current) {
        return Ok(None);
    }
    let assets = rel
        .get("assets")
        .and_then(|x| x.as_array())
        .cloned()
        .unwrap_or_default();
    let asset = pick_exe_asset(&assets, &ver)
        .ok_or_else(|| format!("v{} 的 GitHub Release 中没有找到可下载的 .exe 文件", ver))?;
    let url = asset
        .get("browser_download_url")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if url.is_empty() {
        return Err(format!("v{} 的 Release 资产缺少下载地址", ver));
    }
    let name = asset
        .get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    // 优先使用 GitHub 资产 digest（sha256:...），缺失时回退读取 Release 中的 SHA256SUMS.txt
    let mut sha256 = asset
        .get("digest")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if let Some(d) = sha256.strip_prefix("sha256:") {
        sha256 = d.trim().to_string();
    }
    if !is_sha256(&sha256) {
        sha256.clear();
    }
    if sha256.is_empty() {
        if let Some(sums) = assets.iter().find(|a| {
            a.get("name")
                .and_then(|x| x.as_str())
                .map(|n| n.eq_ignore_ascii_case("SHA256SUMS.txt"))
                .unwrap_or(false)
        }) {
            if let Some(su) = sums.get("browser_download_url").and_then(|x| x.as_str()) {
                if let Ok(b) = read_url_bytes(su, 256 * 1024) {
                    let text = String::from_utf8_lossy(&b);
                    if let Some(h) = parse_sha256sums(&text, &name) {
                        sha256 = h;
                    }
                }
            }
        }
    }
    let notes = markdown_to_text(rel.get("body").and_then(|x| x.as_str()).unwrap_or(""));
    let size = asset.get("size").and_then(|x| x.as_u64());
    Ok(Some(UpdateInfo {
        version: ver,
        url,
        sha256,
        notes,
        size,
    }))
}

fn check_github(repo: &str, channel: &str) -> Result<Option<UpdateInfo>, String> {
    let api = format!(
        "https://api.github.com/repos/{}/releases?per_page=20",
        repo
    );
    let api_res = read_url_bytes(&api, 4 * 1024 * 1024)
        .and_then(|bytes| parse_github_releases(&bytes, channel, APP_VERSION));
    match api_res {
        Ok(v) => Ok(v),
        Err(api_err) => {
            // GitHub API 未登录限 60 次/小时（共享出口 IP 很容易触发 403），
            // 失败时自动回退到 Releases 的 Atom 订阅源（普通网页接口，不受 API 限额影响）。
            let atom = format!("https://github.com/{}/releases.atom", repo);
            match read_url_bytes(&atom, 2 * 1024 * 1024).and_then(|b| {
                parse_github_atom(&String::from_utf8_lossy(&b), channel, APP_VERSION, repo)
            }) {
                Ok(v) => Ok(v),
                Err(atom_err) => Err(format!(
                    "{}；备用 Releases 订阅源也失败：{}",
                    gh_http_err(api_err, repo),
                    atom_err
                )),
            }
        }
    }
}

fn xml_unescape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    let mut i = 0;
    while i < s.len() {
        if bytes[i] == b'&' {
            if let Some(semi) = s[i..].find(';') {
                if semi <= 12 {
                    let ent = &s[i + 1..i + semi];
                    let rep: Option<char> = match ent {
                        "lt" => Some('<'),
                        "gt" => Some('>'),
                        "amp" => Some('&'),
                        "quot" => Some('"'),
                        "apos" => Some('\''),
                        "nbsp" => Some(' '),
                        _ if ent.starts_with("#x") || ent.starts_with("#X") => {
                            u32::from_str_radix(&ent[2..], 16)
                                .ok()
                                .and_then(char::from_u32)
                        }
                        _ if ent.starts_with('#') => {
                            ent[1..].parse::<u32>().ok().and_then(char::from_u32)
                        }
                        _ => None,
                    };
                    if let Some(c) = rep {
                        out.push(c);
                        i += semi + 1;
                        continue;
                    }
                }
            }
        }
        let ch = s[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn xml_tag_text(block: &str, tag: &str) -> Option<String> {
    let open = format!("<{}", tag);
    let start = block.find(&open)?;
    let gt = block[start..].find('>')? + start;
    if block[start..gt].trim_end().ends_with('/') {
        return None;
    }
    let close = format!("</{}>", tag);
    let end = block[gt + 1..].find(&close)? + gt + 1;
    Some(xml_unescape(&block[gt + 1..end]))
}

fn atom_entry_tag(block: &str) -> Option<String> {
    let key = "/releases/tag/";
    let i = block.find(key)?;
    let rest = &block[i + key.len()..];
    let end = rest
        .find(|c: char| c == '"' || c == '<' || c == '&' || c.is_whitespace())
        .unwrap_or(rest.len());
    let tag = &rest[..end];
    if tag.is_empty() {
        None
    } else {
        Some(tag.to_string())
    }
}

/// 把 GitHub Release 正文的 HTML 转成界面易读的纯文本。
fn html_to_text(html: &str) -> String {
    let mut s = String::with_capacity(html.len());
    let mut chars = html.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut tag = String::new();
            for c2 in chars.by_ref() {
                if c2 == '>' {
                    break;
                }
                tag.push(c2);
            }
            let t = tag.trim().to_ascii_lowercase();
            if t.starts_with("li") {
                s.push_str("\n· ");
            } else if t.starts_with("br")
                || t.starts_with("/p")
                || t.starts_with("/div")
                || t.starts_with("/h")
                || t.starts_with("/li")
                || t.starts_with("/tr")
                || t.starts_with("/ul")
                || t.starts_with("/ol")
                || t.starts_with("p")
                || t.starts_with("h1")
                || t.starts_with("h2")
                || t.starts_with("h3")
                || t.starts_with("ul")
                || t.starts_with("ol")
                || t.starts_with("blockquote")
                || t.starts_with("/blockquote")
            {
                s.push('\n');
            }
            continue;
        }
        s.push(c);
    }
    let s = xml_unescape(&s);
    let mut out: Vec<String> = Vec::new();
    for line in s.lines() {
        let line = line.trim();
        if line.is_empty() {
            if !out.last().map_or(true, |l| l.is_empty()) {
                out.push(String::new());
            }
            continue;
        }
        let line = line.replace("**", "").replace("__", "").replace('`', "");
        out.push(line);
    }
    while out.last().map_or(false, |l| l.is_empty()) {
        out.pop();
    }
    let mut text = out.join("\n");
    while text.contains("\n\n\n") {
        text = text.replace("\n\n\n", "\n\n");
    }
    const MAX_CHARS: usize = 1800;
    if text.chars().count() > MAX_CHARS {
        text = text.chars().take(MAX_CHARS).collect::<String>() + "…";
    }
    text
}

/// 从 Atom 订阅源中选出指定通道里版本最高的条目，返回 (版本号, 标签, 更新说明纯文本)。
fn atom_pick(xml: &str, channel: &str) -> Result<Option<(String, String, String)>, String> {
    if !xml.contains("<feed") {
        return Err("Releases 订阅源返回的内容无法识别".to_string());
    }
    let want_pre = channel == "beta";
    let mut best: Option<(String, String, String)> = None; // (version, tag, notes)
    let mut rest = xml;
    while let Some(i) = rest.find("<entry>") {
        let after = &rest[i + "<entry>".len()..];
        let Some(j) = after.find("</entry>") else {
            break;
        };
        let block = &after[..j];
        rest = &after[j + "</entry>".len()..];
        let Some(tag) = atom_entry_tag(block) else {
            continue;
        };
        let ver = tag.trim().trim_start_matches(['v', 'V']).trim().to_string();
        if ver.is_empty()
            || !ver.chars().next().map_or(false, |c| c.is_ascii_digit())
            || !ver
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
        {
            continue;
        }
        let is_pre = ver.contains('-');
        if is_pre && !want_pre {
            continue;
        }
        let take = match &best {
            None => true,
            Some((bv, _, _)) => is_newer(&ver, bv),
        };
        if take {
            let notes = xml_tag_text(block, "content")
                .map(|h| html_to_text(&h))
                .unwrap_or_default();
            best = Some((ver, tag, notes));
        }
    }
    Ok(best)
}

fn asset_name_of(a: &serde_json::Value) -> String {
    a.get("name")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

/// 在 Release 资产列表里挑选主程序 exe：
/// 优先新资产名 `Luat8910-Flasher-v<版本>.exe`，其次旧资产名 `Air724UG-Flasher-v<版本>.exe`（兼容旧 Release），
/// 再次名称含 luat8910 / air724 的 exe，最后任意 .exe。
fn pick_exe_asset<'a>(
    assets: &'a [serde_json::Value],
    ver: &str,
) -> Option<&'a serde_json::Value> {
    let new_name = format!("{}-v{}.exe", ASSET_PREFIX, ver).to_ascii_lowercase();
    let old_name = format!("{}-v{}.exe", LEGACY_ASSET_PREFIX, ver).to_ascii_lowercase();
    assets
        .iter()
        .find(|a| asset_name_of(a) == new_name)
        .or_else(|| assets.iter().find(|a| asset_name_of(a) == old_name))
        .or_else(|| {
            assets.iter().find(|a| {
                let n = asset_name_of(a);
                n.ends_with(".exe") && (n.contains("luat8910") || n.contains("air724"))
            })
        })
        .or_else(|| assets.iter().find(|a| asset_name_of(a).ends_with(".exe")))
}

/// 解析 Releases 的 Atom 订阅源（API 受限时的备用通道）。
/// 资产地址按仓库发布约定拼接：`releases/download/<tag>/Luat8910-Flasher-v<版本>.exe`
/// （兼容旧资产名 `Air724UG-Flasher-v<版本>.exe`），SHA-256 从同标签下的 `SHA256SUMS.txt` 读取。
fn parse_github_atom(
    xml: &str,
    channel: &str,
    current: &str,
    repo: &str,
) -> Result<Option<UpdateInfo>, String> {
    let Some((ver, tag, notes)) = atom_pick(xml, channel)? else {
        return Ok(None);
    };
    if !is_newer(&ver, current) {
        return Ok(None);
    }
    let new_asset = format!("{}-v{}.exe", ASSET_PREFIX, ver);
    let old_asset = format!("{}-v{}.exe", LEGACY_ASSET_PREFIX, ver);
    let sums_url = format!(
        "https://github.com/{}/releases/download/{}/SHA256SUMS.txt",
        repo, tag
    );
    let sums_text = read_url_bytes(&sums_url, 256 * 1024)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default();
    let mut asset_name = new_asset.clone();
    let mut sha256 = String::new();
    for cand in [&new_asset, &old_asset] {
        if let Some(h) = parse_sha256sums(&sums_text, cand) {
            asset_name = cand.clone();
            sha256 = h;
            break;
        }
    }
    let url = format!(
        "https://github.com/{}/releases/download/{}/{}",
        repo, tag, asset_name
    );
    Ok(Some(UpdateInfo {
        version: ver,
        url,
        sha256,
        notes,
        size: None,
    }))
}

/// 检查更新：返回 Ok(Some) 表示有新版本，Ok(None) 表示已是最新，Err 为错误说明。
/// 支持 `github:owner/repo` / `https://github.com/owner/repo`（GitHub Releases），
/// 以及自定义 `manifest.json` 的 http(s) 地址或本地路径。
pub fn check(source: &str, channel: &str) -> Result<Option<UpdateInfo>, String> {
    let src = source.trim();
    if src.is_empty() {
        return Err("未配置更新源：留空默认对接 GitHub Releases，请检查网络，或在「更新源」填写 manifest.json 地址".to_string());
    }
    if let Some(repo) = parse_github_source(src) {
        return check_github(&repo, channel);
    }
    let bytes = read_url_bytes(src, 2 * 1024 * 1024)?;
    parse_manifest(&bytes, channel, src)
}

// ------------------------------------------------------------------ 下载

/// 下载更新包到 `dir\Luat8910.new.exe`，校验 PE 头与 SHA256（清单提供时）。
pub fn download_to(
    info: &UpdateInfo,
    dir: &Path,
    progress: &mut dyn FnMut(u64, Option<u64>),
) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("无法创建暂存目录 {}：{}", dir.display(), e))?;
    let dst = dir.join("Luat8910.new.exe");
    let _ = fs::remove_file(&dst);

    if let Some(p) = local_path_of(&info.url) {
        let md = fs::metadata(&p).map_err(|e| format!("找不到更新文件 {}：{}", p.display(), e))?;
        let total = md.len();
        progress(0, Some(total));
        let mut src = fs::File::open(&p).map_err(|e| format!("无法读取更新文件：{}", e))?;
        let mut out = fs::File::create(&dst).map_err(|e| format!("无法写入暂存文件：{}", e))?;
        let mut buf = vec![0u8; 256 * 1024];
        let mut done = 0u64;
        loop {
            let n = src.read(&mut buf).map_err(|e| format!("读取更新文件失败：{}", e))?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(|e| format!("写入暂存文件失败：{}", e))?;
            done += n as u64;
            progress(done, Some(total));
        }
        out.flush().map_err(|e| format!("写入暂存文件失败：{}", e))?;
    } else {
        let mut file = fs::File::create(&dst).map_err(|e| format!("无法写入暂存文件：{}", e))?;
        // 优先使用响应头 Content-Length；重定向/分块传输拿不到时用 GitHub Release 资产 size 兜底
        let total = Cell::new(info.size);
        let mut done = 0u64;
        let res = http_fetch(
            &info.url,
            &mut |chunk| {
                file.write_all(chunk)
                    .map_err(|e| format!("写入暂存文件失败：{}", e))?;
                done += chunk.len() as u64;
                progress(done, total.get());
                Ok(())
            },
            &mut |t| {
                if let Some(v) = t {
                    if v > 0 {
                        total.set(Some(v));
                    }
                }
            },
        );
        if let Err(e) = res {
            drop(file);
            let _ = fs::remove_file(&dst);
            return Err(e);
        }
        file.flush().map_err(|e| format!("写入暂存文件失败：{}", e))?;
    }

    // 校验：PE 头 + SHA256
    let mut f = fs::File::open(&dst).map_err(|e| format!("无法读取暂存文件：{}", e))?;
    let mut head = [0u8; 2];
    if f.read_exact(&mut head).is_err() || &head != b"MZ" {
        drop(f);
        let _ = fs::remove_file(&dst);
        return Err("下载的文件不是有效的 Windows 程序，已丢弃".to_string());
    }
    if !info.sha256.is_empty() {
        f.seek(std::io::SeekFrom::Start(0)).ok();
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = f.read(&mut buf).map_err(|e| format!("校验失败：{}", e))?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        let got = h.finalize().iter().map(|b| format!("{:02x}", b)).collect::<String>();
        if !got.eq_ignore_ascii_case(&info.sha256) {
            drop(f);
            let _ = fs::remove_file(&dst);
            return Err(format!(
                "SHA256 校验不匹配，已丢弃下载文件（期望 {}…，实际 {}…）",
                &info.sha256[..info.sha256.len().min(12)],
                &got[..12]
            ));
        }
    }
    Ok(dst)
}

// ------------------------------------------------------------------ 应用更新（替换主程序）

/// 暂存目录：主程序同目录下的 `.update`（同盘改名替换最快且原子）。
pub fn stage_dir() -> PathBuf {
    current_exe()
        .parent()
        .map(|p| p.join(".update"))
        .unwrap_or_else(|| PathBuf::from(".update"))
}

/// 以新版本自身作为替换器启动（`--apply-update`），随后调用方应关闭当前进程。
pub fn apply_update_and_restart(staging: &Path) -> Result<(), String> {
    let target = current_exe();
    let pid = std::process::id();
    let mut cmd = Command::new(staging);
    cmd.arg("--apply-update")
        .arg(pid.to_string())
        .arg(target.as_os_str())
        .arg(staging.as_os_str())
        .arg("1")
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS);
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("无法启动更新程序：{}", e))
}

fn wait_pid_exit(pid: u32, timeout_ms: u32) {
    if pid == 0 {
        return;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(dwDesiredAccess: u32, bInheritHandle: i32, dwProcessId: u32) -> *mut c_void;
        fn WaitForSingleObject(hHandle: *mut c_void, dwMilliseconds: u32) -> u32;
        fn CloseHandle(hObject: *mut c_void) -> i32;
    }
    const SYNCHRONIZE: u32 = 0x0010_0000;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    let h = unsafe { OpenProcess(SYNCHRONIZE | PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if !h.is_null() {
        unsafe {
            WaitForSingleObject(h, timeout_ms);
            CloseHandle(h);
        }
    } else {
        std::thread::sleep(Duration::from_millis(300));
    }
}

/// `--apply-update <pid> <target_exe> <staging_exe> [relaunch:1/0]`：等待旧进程退出后替换主程序并重启。
pub fn run_apply_update(args: &[String]) -> i32 {
    if args.len() < 3 {
        return 2;
    }
    let pid: u32 = args[0].parse().unwrap_or(0);
    let target = PathBuf::from(&args[1]);
    let staging = PathBuf::from(&args[2]);
    let relaunch = args.get(3).map(|s| s == "1").unwrap_or(true);
    wait_pid_exit(pid, 20_000);

    let old_name = format!(
        "{}.old",
        target
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Luat8910.exe".to_string())
    );
    let old = target.with_file_name(old_name);
    let mut ok = false;
    for _ in 0..60 {
        let _ = fs::remove_file(&old);
        let moved_old = fs::rename(&target, &old).is_ok();
        // 优先改名（同一运行中的 exe 允许改名），失败则退回复制覆盖
        if fs::rename(&staging, &target).is_ok() || fs::copy(&staging, &target).is_ok() {
            ok = true;
            break;
        }
        if moved_old {
            let _ = fs::rename(&old, &target);
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    if !ok {
        return 1;
    }
    let _ = fs::remove_file(&old);
    if let Some(dir) = staging.parent() {
        let _ = fs::remove_dir(dir);
    }
    // 主程序改名（例如从旧版 Air724UG一键刷机.exe 升级到 合宙8910模块一键刷机.exe）
    let final_target = normalize_exe_name(&target);
    if relaunch {
        let mut cmd = Command::new(&final_target);
        if let Some(dir) = final_target.parent() {
            cmd.current_dir(dir);
        }
        let _ = cmd.spawn();
    }
    0
}

/// 若 `exe` 所在目录是安装目录且文件名不是当前 `EXE_NAME`，把文件改名为 `EXE_NAME`，
/// 并刷新桌面快捷方式、清理旧版快捷方式；返回最终路径（改名失败时返回原路径）。
fn normalize_exe_name(exe: &Path) -> PathBuf {
    let Some(dir) = exe.parent() else {
        return exe.to_path_buf();
    };
    let installed_here = dir.join(INSTALL_MARKER).is_file()
        || dir
            .file_name()
            .map(|n| {
                let n = n.to_string_lossy();
                n.eq_ignore_ascii_case(INSTALL_DIR_NAME)
                    || n.eq_ignore_ascii_case(LEGACY_INSTALL_DIR_NAME)
            })
            .unwrap_or(false);
    if !installed_here {
        return exe.to_path_buf();
    }
    let want = dir.join(EXE_NAME);
    if norm(exe) == norm(&want) {
        let _ = create_desktop_shortcut(&want);
        remove_legacy_shortcut(dir);
        return want;
    }
    // 目标名若已存在（旧版本残留）先删除；改名前重试几次（旧进程句柄释放需要一点时间）
    for _ in 0..20 {
        if want.exists() {
            let _ = fs::remove_file(&want);
        }
        if fs::rename(exe, &want).is_ok() {
            let _ = create_desktop_shortcut(&want);
            remove_legacy_shortcut(dir);
            return want;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
    exe.to_path_buf()
}

/// `--rename-exe <pid> <旧exe路径> <新exe路径>`：等待旧进程退出后把主程序改为新名称并刷新快捷方式。
/// 用于旧版更新器把新版程序仍以旧文件名替换后，首次启动时把文件名统一为当前名称。
pub fn run_rename_exe(args: &[String]) -> i32 {
    if args.len() < 3 {
        return 2;
    }
    let pid: u32 = args[0].parse().unwrap_or(0);
    let old = PathBuf::from(&args[1]);
    let new = PathBuf::from(&args[2]);
    wait_pid_exit(pid, 20_000);
    std::thread::sleep(Duration::from_millis(250));
    if !old.is_file() {
        return 0;
    }
    if norm(&old) == norm(&new) {
        return 0;
    }
    for _ in 0..40 {
        if new.exists() {
            let _ = fs::remove_file(&new);
        }
        if fs::rename(&old, &new).is_ok() {
            if let Some(dir) = new.parent() {
                let _ = create_desktop_shortcut(&new);
                remove_legacy_shortcut(dir);
            }
            return 0;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    1
}

/// 已安装模式下若当前 exe 仍是旧文件名（例如旧版更新器替换后），启动时派生 `--rename-exe`
/// 助手在进程退出后把文件名统一为当前 `EXE_NAME`；不阻塞当前运行。
pub fn schedule_self_rename_if_needed() {
    let cur = current_exe();
    let Some(dir) = cur.parent() else {
        return;
    };
    let installed_here = dir.join(INSTALL_MARKER).is_file()
        || dir
            .file_name()
            .map(|n| {
                let n = n.to_string_lossy();
                n.eq_ignore_ascii_case(INSTALL_DIR_NAME)
                    || n.eq_ignore_ascii_case(LEGACY_INSTALL_DIR_NAME)
            })
            .unwrap_or(false);
    if !installed_here {
        return;
    }
    let want = dir.join(EXE_NAME);
    if norm(&cur) == norm(&want) {
        return;
    }
    let mut cmd = Command::new(&cur);
    cmd.arg("--rename-exe")
        .arg(std::process::id().to_string())
        .arg(cur.as_os_str())
        .arg(want.as_os_str())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    let _ = cmd.spawn();
}

// ------------------------------------------------------------------ 旧版安装目录迁移（X:/Air724UG → X:/Luat8910）

/// 判断当前是否运行在旧版安装目录 `X:/Air724UG` 中、需要迁移到 `X:/Luat8910`。
/// 返回 Some((旧目录, 新目录))。
pub fn legacy_install_migration_target() -> Option<(PathBuf, PathBuf)> {
    let cur = current_exe();
    let dir = cur.parent()?.to_path_buf();
    let parent = dir.parent()?.to_path_buf();
    // 仅迁移位于磁盘根目录下的旧安装目录（如 D:/Air724UG → D:/Luat8910）
    if parent.parent().is_some() {
        return None;
    }
    let name = dir.file_name()?.to_string_lossy().into_owned();
    if !name.eq_ignore_ascii_case(LEGACY_INSTALL_DIR_NAME) {
        return None;
    }
    let new_dir = parent.join(INSTALL_DIR_NAME);
    if norm(&new_dir) == norm(&dir) {
        return None;
    }
    Some((dir, new_dir))
}

/// 若当前运行在旧版安装目录，则把自身复制到临时目录派生迁移助手并返回 true：
/// 调用方应立即退出当前进程；助手会等待退出后把旧目录整体改名为 `X:/Luat8910`、
/// 统一主程序名、刷新/清理桌面快捷方式，并从新目录重新启动程序。
pub fn schedule_install_migration() -> bool {
    let Some((old_dir, new_dir)) = legacy_install_migration_target() else {
        return false;
    };
    let cur = current_exe();
    let pid = std::process::id();
    let helper_dir = std::env::temp_dir().join(format!("Luat8910Migrate-{}", pid));
    let _ = fs::remove_dir_all(&helper_dir);
    if fs::create_dir_all(&helper_dir).is_err() {
        return false;
    }
    let helper = helper_dir.join("Luat8910Migrate.exe");
    if fs::copy(&cur, &helper).is_err() {
        let _ = fs::remove_dir_all(&helper_dir);
        return false;
    }
    let mut cmd = Command::new(&helper);
    cmd.arg("--migrate-install")
        .arg(pid.to_string())
        .arg(old_dir.as_os_str())
        .arg(new_dir.as_os_str())
        .arg(helper_dir.as_os_str())
        .current_dir(&helper_dir)
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    if cmd.spawn().is_err() {
        let _ = fs::remove_dir_all(&helper_dir);
        return false;
    }
    true
}

fn copy_file_overwrite(src: &Path, dst: &Path) -> std::io::Result<()> {
    if let Some(p) = dst.parent() {
        fs::create_dir_all(p)?;
    }
    fs::copy(src, dst)?;
    Ok(())
}

/// 递归复制目录：`only_missing=true` 时仅补齐目标不存在的文件（合并用）。
fn copy_dir_tree(src: &Path, dst: &Path, only_missing: bool) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for e in fs::read_dir(src)? {
        let e = e?;
        let sp = e.path();
        let dp = dst.join(e.file_name());
        if sp.is_dir() {
            copy_dir_tree(&sp, &dp, only_missing)?;
        } else if sp.is_file() {
            if only_missing && dp.exists() {
                continue;
            }
            copy_file_overwrite(&sp, &dp)?;
        }
    }
    Ok(())
}

/// 在目录顶层查找本程序的主程序（排除下载器 sprdflash.exe）：优先当前 `EXE_NAME`，
/// 其次旧文件名 `Air724UG一键刷机.exe` 或名称含 8910 / air724 / flasher / 刷机 的 exe。
fn find_exe_like(dir: &Path) -> Option<PathBuf> {
    let want = dir.join(EXE_NAME);
    if want.is_file() {
        return Some(want);
    }
    let rd = fs::read_dir(dir).ok()?;
    let mut cand: Option<PathBuf> = None;
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let is_exe = p
            .extension()
            .map(|x| x.to_string_lossy().eq_ignore_ascii_case("exe"))
            .unwrap_or(false);
        if !is_exe {
            continue;
        }
        let n = p
            .file_name()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if n == "sprdflash.exe" || n.starts_with("luat8910migrate") {
            continue;
        }
        if n.contains("8910") || n.contains("air724") || n.contains("flasher") || n.contains("刷机") {
            cand = Some(p);
            break;
        }
    }
    cand
}

/// 把目录顶层的主程序统一命名为 `EXE_NAME` 并返回其路径（已是新名称则直接返回）。
fn normalize_exe_in_dir(dir: &Path) -> Option<PathBuf> {
    let want = dir.join(EXE_NAME);
    if want.is_file() {
        return Some(want);
    }
    let old = find_exe_like(dir)?;
    let _ = fs::remove_file(&want);
    if fs::rename(&old, &want).is_ok() {
        Some(want)
    } else {
        Some(old)
    }
}

/// 修正 settings.json 中记录的旧目录绝对路径（如 firmware_path 指向 X:/Air724UG/firmware/...）。
fn fix_settings_paths(new_dir: &Path, old_dir: &Path) {
    let sp = new_dir.join("settings.json");
    let Ok(text) = fs::read_to_string(&sp) else {
        return;
    };
    let old_s = old_dir.to_string_lossy().replace('/', "\\");
    let old_s = old_s.trim_end_matches('\\');
    let new_s = new_dir.to_string_lossy().replace('/', "\\");
    let new_s = new_s.trim_end_matches('\\');
    if old_s.is_empty() || new_s.is_empty() {
        return;
    }
    let old_esc = old_s.replace('\\', "\\\\");
    let new_esc = new_s.replace('\\', "\\\\");
    let replaced = text.replace(&old_esc, &new_esc).replace(old_s, new_s);
    if replaced != text {
        let _ = fs::write(&sp, replaced);
    }
}

/// 让 cmd 在稍后（本进程退出后）删除目录（隐藏窗口运行）。
fn schedule_delete_dir(dir: &Path) {
    if !dir.exists() {
        return;
    }
    let mut c = Command::new("cmd");
    c.current_dir(std::env::temp_dir());
    c.raw_arg(format!(
        "/c ping -n 2 127.0.0.1 >nul & rmdir /s /q \"{}\"",
        dir.display()
    ));
    let _ = c
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// 删除目录（带重试，最多等待 `max_ms` 毫秒；旧目录为空时 remove_dir 也能清掉）。
fn remove_dir_wait(dir: &Path, max_ms: u64) {
    let t0 = std::time::Instant::now();
    loop {
        if !dir.exists() {
            return;
        }
        let _ = fs::remove_dir_all(dir);
        if !dir.exists() {
            return;
        }
        let _ = fs::remove_dir(dir);
        if !dir.exists() {
            return;
        }
        if t0.elapsed().as_millis() as u64 >= max_ms {
            return;
        }
        std::thread::sleep(Duration::from_millis(150));
    }
}

/// 迁移助手：等待主进程退出 → 把旧目录 `X:/Air724UG` 改名为 `X:/Luat8910`（失败时复制后删除旧目录）
/// → 统一主程序名、修正设置里的旧路径、清理指向旧目录的桌面快捷方式并新建快捷方式 → 从新目录启动。
/// 用法：`--migrate-install <等待退出的进程号> <旧目录> <新目录> [助手临时目录]`
pub fn run_migrate_install(args: &[String]) -> i32 {
    if args.len() < 3 {
        return 2;
    }
    let pid: u32 = args[0].parse().unwrap_or(0);
    let old_dir = PathBuf::from(&args[1]);
    let new_dir = PathBuf::from(&args[2]);
    let helper_dir = args.get(3).map(PathBuf::from);
    wait_pid_exit(pid, 30_000);
    std::thread::sleep(Duration::from_millis(350));
    let mut ok = false;
    if old_dir.is_dir() {
        if !new_dir.exists() {
            // 同盘改名最干净，完整保留固件、日志与设置；旧进程句柄释放可能稍有延迟，重试几次
            let mut renamed = false;
            for _ in 0..25 {
                if fs::rename(&old_dir, &new_dir).is_ok() {
                    renamed = true;
                    break;
                }
                std::thread::sleep(Duration::from_millis(120));
            }
            if renamed {
                ok = true;
            } else if copy_dir_tree(&old_dir, &new_dir, false).is_ok() {
                remove_dir_wait(&old_dir, 5000);
                ok = true;
            }
        } else {
            // 目标目录已存在（例如上次迁移中断）：仅补齐缺失文件，随后删除旧目录
            let merged = copy_dir_tree(&old_dir, &new_dir, true).is_ok();
            if merged {
                remove_dir_wait(&old_dir, 5000);
            }
            ok = new_dir.join(INSTALL_MARKER).is_file() || find_exe_like(&new_dir).is_some();
        }
    } else {
        ok = new_dir.is_dir()
            && (new_dir.join(INSTALL_MARKER).is_file() || find_exe_like(&new_dir).is_some());
    }
    // 兜底：旧目录即使已空也尽量删掉（含仅剩空目录的情况）
    if old_dir.exists() {
        remove_dir_wait(&old_dir, 2000);
    }
    let mut launched = false;
    if ok {
        if !new_dir.join(INSTALL_MARKER).is_file() {
            let _ = fs::write(
                new_dir.join(INSTALL_MARKER),
                format!("installed {}\r\n", APP_VERSION),
            );
        }
        fix_settings_paths(&new_dir, &old_dir);
        if let Some(exe) = normalize_exe_in_dir(&new_dir) {
            if exe.is_file() {
                let _ = create_desktop_shortcut(&exe);
                remove_shortcuts_pointing_to(&old_dir);
                remove_legacy_shortcut(&old_dir);
                let mut cmd = Command::new(&exe);
                cmd.current_dir(&new_dir);
                if cmd.spawn().is_ok() {
                    launched = true;
                }
            }
        }
    }
    if !launched {
        // 迁移未成功：回退启动旧目录里的程序，并跳过迁移避免反复重启
        if let Some(e) = find_exe_like(&old_dir) {
            let mut cmd = Command::new(&e);
            cmd.arg("--skip-migrate").current_dir(&old_dir);
            let _ = cmd.spawn();
        }
    }
    if let Some(hd) = helper_dir {
        schedule_delete_dir(&hd);
    }
    if ok {
        0
    } else {
        1
    }
}

// ------------------------------------------------------------------ HTTP(S)：WinHTTP（系统自带，无需额外依赖）

#[link(name = "winhttp")]
extern "system" {
    fn WinHttpOpen(
        pszAgentW: *const u16,
        dwAccessType: u32,
        pszProxyW: *const u16,
        pszProxyBypassW: *const u16,
        dwFlags: u32,
    ) -> *mut c_void;
    fn WinHttpConnect(
        hSession: *mut c_void,
        pszServerName: *const u16,
        nServerPort: u16,
        dwReserved: u32,
    ) -> *mut c_void;
    fn WinHttpOpenRequest(
        hConnect: *mut c_void,
        pwszVerb: *const u16,
        pwszObjectName: *const u16,
        pwszVersion: *const u16,
        pwszReferrer: *const u16,
        ppwszAcceptTypes: *const *const u16,
        dwFlags: u32,
    ) -> *mut c_void;
    fn WinHttpSendRequest(
        hRequest: *mut c_void,
        lpszHeaders: *const u16,
        dwHeadersLength: u32,
        lpOptional: *const c_void,
        dwOptionalLength: u32,
        dwTotalLength: u32,
        dwContext: usize,
    ) -> i32;
    fn WinHttpReceiveResponse(hRequest: *mut c_void, lpReserved: *mut c_void) -> i32;
    fn WinHttpQueryHeaders(
        hRequest: *mut c_void,
        dwInfoLevel: u32,
        pwszName: *const u16,
        lpBuffer: *mut c_void,
        lpdwBufferLength: *mut u32,
        lpdwIndex: *mut u32,
    ) -> i32;
    fn WinHttpReadData(
        hRequest: *mut c_void,
        lpBuffer: *mut c_void,
        dwNumberOfBytesToRead: u32,
        lpdwNumberOfBytesRead: *mut u32,
    ) -> i32;
    fn WinHttpSetOption(
        hInternet: *mut c_void,
        dwOption: u32,
        lpBuffer: *mut c_void,
        dwBufferLength: u32,
    ) -> i32;
    fn WinHttpSetTimeouts(
        hInternet: *mut c_void,
        dwResolveTimeout: i32,
        dwConnectTimeout: i32,
        dwSendTimeout: i32,
        dwReceiveTimeout: i32,
    ) -> i32;
    fn WinHttpCloseHandle(hInternet: *mut c_void) -> i32;
}

struct WinHandle(*mut c_void);
impl Drop for WinHandle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe {
                WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

fn parse_url(url: &str) -> Result<(bool, String, u16, String), String> {
    let (scheme, rest) = url
        .split_once("://")
        .ok_or_else(|| "更新源地址无效（需以 http:// 或 https:// 开头，或为本地文件路径）".to_string())?;
    let tls = match scheme.to_ascii_lowercase().as_str() {
        "http" => false,
        "https" => true,
        _ => return Err(format!("不支持的地址协议：{}", scheme)),
    };
    let (hostport, path) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let hostport = hostport.rsplit('@').next().unwrap_or(hostport);
    let (host, port) = if let Some(stripped) = hostport.strip_prefix('[') {
        let (h, after) = stripped
            .split_once(']')
            .ok_or_else(|| "URL 主机格式错误".to_string())?;
        let port = after
            .strip_prefix(':')
            .and_then(|p| p.parse::<u16>().ok())
            .unwrap_or(if tls { 443 } else { 80 });
        (h.to_string(), port)
    } else if let Some((h, p)) = hostport.rsplit_once(':') {
        (
            h.to_string(),
            p.parse::<u16>().map_err(|_| "URL 端口无效".to_string())?,
        )
    } else {
        (hostport.to_string(), if tls { 443 } else { 80 })
    };
    if host.is_empty() {
        return Err("URL 缺少主机名".to_string());
    }
    Ok((tls, host, port, encode_path(path)))
}

/// 对路径中的非 ASCII / 空格等字符做百分号编码，其余保持原样。
fn encode_path(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for b in path.bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b'/' | b'-' | b'_' | b'.' | b'~' | b'?' | b'&' | b'=' | b'%' | b'+' | b'#' | b':' | b'@' | b'!' | b'$' | b'\'' | b'(' | b')' | b'*' | b',' | b';'
            );
        if keep {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

/// GET 下载：分块回调 sink，on_total 在拿到 Content-Length 时回调（未知为 None）。
/// 手动跟随 3xx 重定向：GitHub Release 资产会 302 到 release-assets.githubusercontent.com，
/// 302 响应的 Content-Length 为 0，只有最终 200 响应的 Content-Length 才是真实文件大小。
fn http_fetch(
    url: &str,
    sink: &mut dyn FnMut(&[u8]) -> Result<(), String>,
    on_total: &mut dyn FnMut(Option<u64>),
) -> Result<(), String> {
    let agent = wide(&format!("{}/{}", ASSET_PREFIX, APP_VERSION));
    let mut session = unsafe { WinHttpOpen(agent.as_ptr(), 4, std::ptr::null(), std::ptr::null(), 0) };
    if session.is_null() {
        session = unsafe { WinHttpOpen(agent.as_ptr(), 0, std::ptr::null(), std::ptr::null(), 0) };
    }
    if session.is_null() {
        return Err("无法初始化 WinHTTP 会话".to_string());
    }
    let session = WinHandle(session);
    unsafe {
        WinHttpSetTimeouts(session.0, 10_000, 10_000, 20_000, 20_000);
    }
    let mut current = url.to_string();
    for _hop in 0..6 {
        let (tls, host, port, path) = parse_url(&current)?;
        let host_w = wide(&host);
        let conn = unsafe { WinHttpConnect(session.0, host_w.as_ptr(), port, 0) };
        if conn.is_null() {
            return Err(format!("无法连接服务器 {}:{}", host, port));
        }
        let conn = WinHandle(conn);
        let verb = wide("GET");
        let obj = wide(&path);
        let flags = if tls { 0x0080_0000u32 } else { 0 }; // WINHTTP_FLAG_SECURE
        let req = unsafe {
            WinHttpOpenRequest(
                conn.0,
                verb.as_ptr(),
                obj.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                std::ptr::null(),
                flags,
            )
        };
        if req.is_null() {
            return Err("无法创建 HTTP 请求".to_string());
        }
        let req = WinHandle(req);
        // 禁止 WinHTTP 自动重定向（WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW = 0），
        // 由本函数手动跟随并读取最终响应的 Content-Length。
        let mut policy: u32 = 0;
        unsafe {
            WinHttpSetOption(req.0, 88, &mut policy as *mut u32 as *mut c_void, 4);
        }
        if unsafe { WinHttpSendRequest(req.0, std::ptr::null(), 0, std::ptr::null(), 0, 0, 0) } == 0 {
            return Err(format!("请求失败：无法连接 {}:{}", host, port));
        }
        if unsafe { WinHttpReceiveResponse(req.0, std::ptr::null_mut()) } == 0 {
            return Err(format!("请求失败：{} 未响应", host));
        }
        let status = query_status_code(req.0);
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if let Some(loc) = query_location(req.0) {
                current = resolve_redirect(&current, &loc);
                continue;
            }
            return Err(format!("服务器返回 HTTP {}（缺少跳转地址）", status));
        }
        if status != 200 {
            return Err(format!("服务器返回 HTTP {}", status));
        }
        let clen = query_content_length(req.0);
        on_total(clen);

        let mut buf = vec![0u8; 128 * 1024];
        loop {
            let mut got: u32 = 0;
            let ok = unsafe {
                WinHttpReadData(
                    req.0,
                    buf.as_mut_ptr() as *mut c_void,
                    buf.len() as u32,
                    &mut got,
                )
            };
            if ok == 0 {
                return Err("下载中断：读取数据失败".to_string());
            }
            if got == 0 {
                break;
            }
            sink(&buf[..got as usize])?;
        }
        return Ok(());
    }
    Err("重定向次数过多".to_string())
}

fn query_status_code(req: *mut c_void) -> u32 {
    let mut status: u32 = 0;
    let mut len: u32 = 4;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            0x2000_0000 | 19, // WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER
            std::ptr::null(),
            &mut status as *mut u32 as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        0
    } else {
        status
    }
}

fn query_location(req: *mut c_void) -> Option<String> {
    let mut buf = vec![0u16; 4096];
    let mut len: u32 = (buf.len() * 2) as u32;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            33, // WINHTTP_QUERY_LOCATION
            std::ptr::null(),
            buf.as_mut_ptr() as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 || len < 2 {
        return None;
    }
    let n = ((len as usize) / 2).min(buf.len());
    let s = String::from_utf16_lossy(&buf[..n])
        .trim_matches('\0')
        .trim()
        .to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// 读取响应头 Content-Length：先按 32 位数值读取，失败时回退读取原始字符串头再解析。
fn query_content_length(req: *mut c_void) -> Option<u64> {
    let mut clen: u32 = 0;
    let mut len: u32 = 4;
    let ok = unsafe {
        WinHttpQueryHeaders(
            req,
            0x2000_0000 | 5, // WINHTTP_QUERY_CONTENT_LENGTH | WINHTTP_QUERY_FLAG_NUMBER
            std::ptr::null(),
            &mut clen as *mut u32 as *mut c_void,
            &mut len,
            std::ptr::null_mut(),
        )
    };
    if ok != 0 && clen > 0 {
        return Some(clen as u64);
    }
    let mut buf = [0u16; 64];
    let mut len2: u32 = (buf.len() * 2) as u32;
    let ok2 = unsafe {
        WinHttpQueryHeaders(
            req,
            5, // WINHTTP_QUERY_CONTENT_LENGTH（原始字符串）
            std::ptr::null(),
            buf.as_mut_ptr() as *mut c_void,
            &mut len2,
            std::ptr::null_mut(),
        )
    };
    if ok2 != 0 && len2 >= 2 {
        let n = ((len2 as usize) / 2).min(buf.len());
        let s = String::from_utf16_lossy(&buf[..n]);
        if let Ok(v) = s.trim_matches('\0').trim().parse::<u64>() {
            if v > 0 {
                return Some(v);
            }
        }
    }
    None
}

/// 解析重定向 Location（支持绝对地址、协议相对、站点根路径与相对路径）。
fn resolve_redirect(base: &str, loc: &str) -> String {
    let loc = loc.trim();
    if loc.starts_with("http://") || loc.starts_with("https://") {
        return loc.to_string();
    }
    let Ok((tls, host, port, path)) = parse_url(base) else {
        return loc.to_string();
    };
    let scheme = if tls { "https" } else { "http" };
    let default_port = if tls { 443 } else { 80 };
    let hostport = if port == default_port {
        host.clone()
    } else {
        format!("{}:{}", host, port)
    };
    if let Some(rest) = loc.strip_prefix("//") {
        return format!("{}://{}", scheme, rest);
    }
    if loc.starts_with('/') {
        return format!("{}://{}{}", scheme, hostport, loc);
    }
    let base_dir = match path.rfind('/') {
        Some(i) => &path[..=i],
        None => "/",
    };
    format!("{}://{}{}{}", scheme, hostport, base_dir, loc)
}

fn read_url_bytes(url: &str, max: usize) -> Result<Vec<u8>, String> {
    if let Some(p) = local_path_of(url) {
        let md = fs::metadata(&p).map_err(|e| format!("无法读取更新清单 {}：{}", p.display(), e))?;
        if md.len() as usize > max {
            return Err("更新清单文件过大".to_string());
        }
        return fs::read(&p).map_err(|e| format!("无法读取更新清单 {}：{}", p.display(), e));
    }
    let mut out: Vec<u8> = Vec::new();
    http_fetch(
        url,
        &mut |chunk| {
            if out.len() + chunk.len() > max {
                return Err("更新清单内容过大".to_string());
            }
            out.extend_from_slice(chunk);
            Ok(())
        },
        &mut |_| {},
    )?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r###"[
      {
        "tag_name": "v1.4.0-beta.1",
        "draft": false,
        "prerelease": true,
        "body": "## v1.4.0-beta.1\n\n- **新功能**：支持 [GitHub](https://github.com) 更新\n- 修复 `bug`",
        "assets": [
          { "name": "Air724UG-Flasher-v1.4.0-beta.1.exe", "browser_download_url": "https://example.com/beta.exe", "digest": "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb" }
        ]
      },
      {
        "tag_name": "v1.3.21",
        "draft": false,
        "prerelease": false,
        "body": "## Air724UG 一键刷机 v1.3.21\n\n### 更新\n- 对接 GitHub Releases\n![预览](https://example.com/a.png)",
        "assets": [
          { "name": "SHA256SUMS.txt", "browser_download_url": "https://example.com/sums.txt" },
          { "name": "Air724UG-Flasher-v1.3.21.exe", "browser_download_url": "https://example.com/a.exe", "digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" }
        ]
      },
      { "tag_name": "v1.9.9", "draft": true, "prerelease": false, "assets": [] }
    ]"###;

    #[test]
    fn manifest_size_and_github_size() {
        let mf = r#"{"stable":{"version":"9.9.9","url":"https://example.com/a.exe","sha256":"","notes":"x","size":16065024}}"#;
        let info = parse_manifest(mf.as_bytes(), "stable", r"C://update//manifest.json")
            .unwrap()
            .unwrap();
        assert_eq!(info.size, Some(16065024));
        let gh = r#"[{"tag_name":"v9.9.9","draft":false,"prerelease":false,"body":"x","assets":[{"name":"Luat8910-Flasher-v9.9.9.exe","browser_download_url":"https://example.com/a.exe","size":123456,"digest":"sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"}]}]"#;
        let gi = parse_github_releases(gh.as_bytes(), "stable", "1.4.3")
            .unwrap()
            .unwrap();
        assert_eq!(gi.size, Some(123456));
    }

    #[test]
    fn github_source_variants() {
        assert_eq!(parse_github_source("github:foo/bar").as_deref(), Some("foo/bar"));
        assert_eq!(
            parse_github_source("https://github.com/foo/bar").as_deref(),
            Some("foo/bar")
        );
        assert_eq!(
            parse_github_source("https://github.com/foo/bar/releases/tag/v1.0.0").as_deref(),
            Some("foo/bar")
        );
        assert_eq!(parse_github_source("https://example.com/manifest.json"), None);
        assert_eq!(parse_github_source("C:\\update\\manifest.json"), None);
    }

    #[test]
    fn github_releases_pick_channel() {
        let stable = parse_github_releases(SAMPLE.as_bytes(), "stable", "1.3.20")
            .unwrap()
            .unwrap();
        assert_eq!(stable.version, "1.3.21");
        assert_eq!(stable.url, "https://example.com/a.exe");
        assert_eq!(stable.sha256, "a".repeat(64));
        assert!(!stable.notes.contains("**"));
        assert!(!stable.notes.contains("!["));
        assert!(stable.notes.contains("对接 GitHub Releases"));

        let beta = parse_github_releases(SAMPLE.as_bytes(), "beta", "1.3.20")
            .unwrap()
            .unwrap();
        assert_eq!(beta.version, "1.4.0-beta.1");
        assert_eq!(beta.url, "https://example.com/beta.exe");
        assert_eq!(beta.sha256, "b".repeat(64));

        assert!(parse_github_releases(SAMPLE.as_bytes(), "stable", "1.3.21")
            .unwrap()
            .is_none());
        assert!(parse_github_releases(SAMPLE.as_bytes(), "beta", "1.4.0-beta.1")
            .unwrap()
            .is_none());
    }

    #[test]
    fn sums_and_notes() {
        let sums = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa  Air724UG-Flasher-v1.3.21.exe\nbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb *other.exe\n";
        assert_eq!(
            parse_sha256sums(sums, "Air724UG-Flasher-v1.3.21.exe").as_deref(),
            Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")
        );
        assert_eq!(parse_sha256sums(sums, "missing.exe"), None);

        let txt = markdown_to_text("## 标题\n\n- **加粗** 与 `代码`\n- [链接](https://x.y)\n![图](https://x.y/a.png)");
        assert_eq!(txt, "标题\n\n· 加粗 与 代码\n· 链接");
    }

    #[test]
    fn github_atom_fallback() {
        let xml = r###"<?xml version="1.0"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry>
    <id>tag:github.com,2008:Repository/1/v1.4.0-beta.1</id>
    <link rel="alternate" type="text/html" href="https://github.com/foo/bar/releases/tag/v1.4.0-beta.1"/>
    <title>v1.4.0-beta.1</title>
    <content type="html">&lt;h2&gt;测试&lt;/h2&gt;&lt;ul&gt;&lt;li&gt;&lt;strong&gt;加粗&lt;/strong&gt; 内容&lt;/li&gt;&lt;/ul&gt;</content>
  </entry>
  <entry>
    <id>tag:github.com,2008:Repository/1/v1.3.21</id>
    <link rel="alternate" type="text/html" href="https://github.com/foo/bar/releases/tag/v1.3.21"/>
    <title>v1.3.21</title>
    <content type="html">&lt;h2&gt;标题&lt;/h2&gt;&lt;p&gt;修复 &amp;lt;版本&amp;gt; 问题&lt;/p&gt;</content>
  </entry>
</feed>"###;
        let stable = atom_pick(xml, "stable").unwrap().unwrap();
        assert_eq!(stable.0, "1.3.21");
        assert_eq!(stable.1, "v1.3.21");
        assert!(stable.2.contains("标题"));
        assert!(stable.2.contains("修复 <版本> 问题"));
        let beta = atom_pick(xml, "beta").unwrap().unwrap();
        assert_eq!(beta.0, "1.4.0-beta.1");
        assert!(beta.2.contains("· 加粗 内容"));
    }
}

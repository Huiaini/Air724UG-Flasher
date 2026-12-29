//! 刷机引擎核心：1:1 移植原版 engine.pyc 的全部行为
//! （工作目录/固件快照/下载器准备/端口识别/FlashEngine 状态机/驱动安装/测试模式/开机信息查询）。
use crate::ports::{
    comports, comports_checked, is_at_port, is_download_port, is_luat_port, port_key, PortInfo,
};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// 未加载固件时的占位文件名（仅用于界面显示占位路径，程序不内置任何固件）。
pub const DEFAULT_PAC_NAME: &str = "firmware.pac";

/// 刷机工作目录名（纯英文，合宙下载器对中文路径敏感）。
pub const WORKDIR_NAME: &str = "Luat8910Flash";
/// 旧版工作目录名，仅用于退出时清理历史残留。
const LEGACY_WORKDIR_NAME: &str = "Air724UGFlash";

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x08000000;

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

fn mtime_secs(md: &fs::Metadata) -> i64 {
    md.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

fn no_window(cmd: &mut Command) {
    #[cfg(windows)]
    {
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    #[cfg(not(windows))]
    {
        let _ = cmd;
    }
}

fn set_mtime_like(dst: &Path, src_md: &fs::Metadata) -> std::io::Result<()> {
    if let Ok(modified) = src_md.modified() {
        let f = fs::OpenOptions::new().write(true).open(dst)?;
        let times = fs::FileTimes::new().set_modified(modified);
        f.set_times(times)?;
    }
    Ok(())
}

// --------------------------------------------------------------------------- //
// 资源目录 / 文件工具
// --------------------------------------------------------------------------- //
pub fn resource_root() -> PathBuf {
    crate::settings::data_dir()
}

pub fn assets_dir() -> PathBuf {
    crate::assets::ensure_assets()
}

pub fn sha256_file(path: &Path) -> String {
    let mut h = Sha256::new();
    if let Ok(mut f) = fs::File::open(path) {
        let mut buf = [0u8; 65536];
        loop {
            match f.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => h.update(&buf[..n]),
                Err(_) => break,
            }
        }
    }
    let out = h.finalize();
    out.iter().map(|b| format!("{:02x}", b)).collect()
}

fn is_ascii_path(p: &Path) -> bool {
    p.to_string_lossy().is_ascii()
}

/// 找一个纯英文可写工作目录（合宙下载器对中文路径敏感）。
pub fn pick_ascii_workdir() -> Result<PathBuf, String> {
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Ok(public) = std::env::var("PUBLIC") {
        if !public.is_empty() {
            cands.push(PathBuf::from(public).join(WORKDIR_NAME));
        }
    }
    if cands.is_empty() {
        cands.push(PathBuf::from(r"C:\Users\Public").join(WORKDIR_NAME));
    }
    cands.push(PathBuf::from(r"C:\ProgramData").join(WORKDIR_NAME));
    cands.push(PathBuf::from(r"C:\").join(WORKDIR_NAME));
    for dir in cands {
        if !is_ascii_path(&dir) {
            continue;
        }
        if fs::create_dir_all(&dir).is_err() {
            continue;
        }
        let test = dir.join(".write_test");
        let ok = fs::write(&test, b"ok").is_ok();
        if ok {
            let _ = fs::remove_file(&test);
            return Ok(dir);
        }
    }
    Err(format!(
        "无法创建纯英文工作目录（C:\\Users\\Public\\{}）",
        WORKDIR_NAME
    ))
}

/// 把固件快照到工作目录 firmware/ 下，返回快照路径。
pub fn snapshot_pac(pac: &Path, workdir: &Path) -> Result<PathBuf, String> {
    let raw_name = pac
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut safe: String = raw_name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect();
    if safe.is_empty() {
        safe = "firmware.pac".to_string();
    }
    if !safe.to_lowercase().ends_with(".pac") {
        safe.push_str(".pac");
    }
    let dir = workdir.join("firmware");
    fs::create_dir_all(&dir).map_err(|e| format!("创建固件目录失败: {}", e))?;
    let dst = dir.join(&safe);
    let src_md = fs::metadata(pac).map_err(|e| format!("读取固件失败: {}", e))?;
    let mut skip = false;
    if let Ok(dmd) = fs::metadata(&dst) {
        if dmd.len() == src_md.len() && mtime_secs(&dmd) == mtime_secs(&src_md) {
            skip = true;
        }
    }
    if !skip {
        fs::copy(pac, &dst).map_err(|e| format!("复制固件失败: {}", e))?;
        let _ = set_mtime_like(&dst, &src_md);
        if let Ok(dmd) = fs::metadata(&dst) {
            if dmd.len() != src_md.len() {
                return Err(format!("固件复制不完整: {}", dst.display()));
            }
        }
    }
    Ok(dst)
}

/// 把内置 sprdflash.exe 按需解包到缓存并准备到工作目录（只有真正刷机时才释放到磁盘）。
pub fn prepare_sprdflash(workdir: &Path) -> Result<PathBuf, String> {
    let src = crate::assets::asset_file("sprdflash.exe")
        .ok_or_else(|| "内置下载器 sprdflash.exe 缺失".to_string())?;
    let md = fs::metadata(&src).map_err(|_| format!("内置下载器缺失: {}", src.display()))?;
    let sig = format!("{}:{}", md.len(), mtime_secs(&md));
    let sig_path = workdir.join(".sprdflash_sig");
    let _ = fs::write(&sig_path, &sig);
    let dst = workdir.join("sprdflash.exe");
    let mut skip = false;
    if dst.exists() {
        if let Ok(old) = fs::read_to_string(&sig_path) {
            // 注意：上面刚覆盖写入签名，这里改为比较目标文件大小/时间
            let _ = old;
        }
        if let Ok(dmd) = fs::metadata(&dst) {
            if dmd.len() == md.len() && mtime_secs(&dmd) == mtime_secs(&md) {
                skip = true;
            }
        }
    }
    if !skip {
        fs::copy(&src, &dst).map_err(|e| format!("复制下载器失败: {}", e))?;
        let _ = set_mtime_like(&dst, &md);
    }
    Ok(dst)
}

/// 清理刷机工作目录里临时复制/解包出来的工具与固件快照
/// （sprdflash.exe、driver_install、firmware 快照），避免源文件残留在磁盘上被分发。
/// 同时清理旧版 `Air724UGFlash` 工作目录里的历史残留。
pub fn cleanup_workdir_tools() {
    let mut dirs: Vec<PathBuf> = Vec::new();
    let bases: Vec<PathBuf> = {
        let mut b = Vec::new();
        if let Ok(public) = std::env::var("PUBLIC") {
            if !public.is_empty() {
                b.push(PathBuf::from(public));
            }
        }
        b.push(PathBuf::from(r"C:\Users\Public"));
        b.push(PathBuf::from(r"C:\ProgramData"));
        b.push(PathBuf::from(r"C:\"));
        b
    };
    for base in &bases {
        for name in [WORKDIR_NAME, LEGACY_WORKDIR_NAME] {
            dirs.push(base.join(name));
        }
    }
    for d in dirs {
        if !d.is_dir() {
            continue;
        }
        let _ = fs::remove_dir_all(d.join("driver_install"));
        let _ = fs::remove_dir_all(d.join("firmware"));
        let _ = fs::remove_file(d.join("sprdflash.exe"));
        let _ = fs::remove_file(d.join(".sprdflash_sig"));
        // 目录已空则一并删除（旧版 Air724UGFlash 残留目录彻底清掉；非空时 remove_dir 会失败并保留）
        let _ = fs::remove_dir(&d);
    }
}

/// 结束可能占用串口的旧工具进程。
pub fn kill_stale_processes() -> Vec<String> {
    let mut killed = Vec::new();
    for name in ["sprdflash.exe", "Luatools_v3.exe", "CmdDloader.exe", "ResearchDownload.exe"] {
        let mut cmd = Command::new("taskkill");
        cmd.args(["/F", "/T", "/IM", name])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        no_window(&mut cmd);
        if let Ok(mut child) = cmd.spawn() {
            let t0 = Instant::now();
            loop {
                match child.try_wait() {
                    Ok(Some(st)) => {
                        if st.success() {
                            killed.push(name.to_string());
                        }
                        break;
                    }
                    Ok(None) => {
                        if t0.elapsed().as_secs_f64() > 10.0 {
                            let _ = child.kill();
                            let _ = child.wait();
                            break;
                        }
                        thread::sleep(Duration::from_millis(20));
                    }
                    Err(_) => break,
                }
            }
        }
    }
    killed
}

pub fn decode_console(raw: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(raw) {
        return s.to_string();
    }
    let (cow, _, had_err) = encoding_rs::GBK.decode(raw);
    if !had_err {
        return cow.into_owned();
    }
    let (cow, _, _) = encoding_rs::WINDOWS_1252.decode(raw);
    cow.into_owned()
}

// --------------------------------------------------------------------------- //
// 驱动安装 / 驱动签名
// --------------------------------------------------------------------------- //
fn copy_dir_all(src: &Path, dst: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dst)?;
    for entry in fs::read_dir(src)? {
        let entry = entry?;
        let ty = entry.file_type()?;
        let to = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir_all(&entry.path(), &to)?;
        } else {
            fs::copy(entry.path(), &to)?;
        }
    }
    Ok(())
}

fn is_64bit() -> bool {
    std::mem::size_of::<usize>() == 8
}

// --------------------------------------------------------------------------- //
// 系统版本识别 + 驱动包选择
// --------------------------------------------------------------------------- //

#[derive(Clone, Debug)]
pub struct OsInfo {
    pub major: u32,
    pub minor: u32,
    pub build: u32,
    pub arch_64: bool,
    /// 例如 Windows 10 / Windows 11 / Windows 7
    pub name: String,
    /// 内置驱动包资源前缀："driver/Win10/" 或 "driver/Win7/"
    pub driver_pkg: &'static str,
    /// 驱动包说明（用于日志与界面）
    pub driver_label: &'static str,
}

impl OsInfo {
    pub fn version_text(&self) -> String {
        format!(
            "{}.{}.{} {} 位",
            self.major,
            self.minor,
            self.build,
            if self.arch_64 { "64" } else { "32" }
        )
    }
}

#[repr(C)]
struct OsVersionInfoW {
    dw_os_version_info_size: u32,
    dw_major_version: u32,
    dw_minor_version: u32,
    dw_build_number: u32,
    dw_platform_id: u32,
    sz_csd_version: [u16; 128],
    w_service_pack_major: u16,
    w_service_pack_minor: u16,
    w_suite_mask: u16,
    w_product_type: u8,
    w_reserved: u8,
    dw_architecture: u32,
}

#[cfg(windows)]
#[link(name = "ntdll")]
extern "system" {
    fn RtlGetVersion(lp_version_information: *mut OsVersionInfoW) -> i32;
}

/// 按 (major, minor, build) 选择内置驱动包：
/// - Windows 10 / 11（10.0+）：driver/Win10/ —— 官方 2.20.11.133，微软 WHQL 签名，无需关闭驱动签名
/// - Windows 7 / 8 / 8.1（6.1 ~ 6.3）：driver/Win7/ —— 官方 Win7/8 专用签名包
/// - 其他（如 Vista 6.0）：回退 Win7/8 包
pub fn pick_driver_pkg(major: u32, minor: u32) -> (&'static str, &'static str, &'static str) {
    if major >= 10 {
        (
            "driver/Win10/",
            "Win10/11 驱动包（微软 WHQL 签名）",
            "Windows 10/11 驱动（WHQL 已签名）",
        )
    } else if major == 6 && minor <= 0 {
        (
            "driver/Win7/",
            "Win7/8/8.1 驱动包（官方签名）",
            "Windows Vista/7/8 驱动（官方签名）",
        )
    } else {
        (
            "driver/Win7/",
            "Win7/8/8.1 驱动包（官方签名）",
            "Windows 7/8/8.1 驱动（官方签名）",
        )
    }
}

/// 获取当前 Windows 版本（用 RtlGetVersion，不受 exe 清单兼容性影响，Win10 上不会误报 6.2）。
/// 测试用：可设环境变量 LUAT8910_OS_OVERRIDE=6.1 或 10.0.19045 模拟其他系统版本
/// （兼容旧变量名 AIR724UG_OS_OVERRIDE）。
pub fn os_info() -> OsInfo {
    let mut major = 10u32;
    let mut minor = 0u32;
    let mut build = 0u32;
    #[cfg(windows)]
    unsafe {
        let mut info: OsVersionInfoW = std::mem::zeroed();
        info.dw_os_version_info_size = std::mem::size_of::<OsVersionInfoW>() as u32;
        if RtlGetVersion(&mut info) == 0 {
            major = info.dw_major_version;
            minor = info.dw_minor_version;
            build = info.dw_build_number;
        }
    }
    if let Ok(v) = std::env::var("LUAT8910_OS_OVERRIDE").or_else(|_| std::env::var("AIR724UG_OS_OVERRIDE")) {
        let parts: Vec<&str> = v.trim().split('.').collect();
        if let Some(a) = parts.first().and_then(|s| s.parse::<u32>().ok()) {
            major = a;
            minor = parts.get(1).and_then(|s| s.parse::<u32>().ok()).unwrap_or(0);
            let b = parts.get(2).and_then(|s| s.parse::<u32>().ok());
            build = b.unwrap_or(match (major, minor) {
                (6, 1) => 7601,
                (6, 2) => 9200,
                (6, 3) => 9600,
                _ => 19045,
            });
        }
    }
    let name = match (major, minor) {
        (10, _) => {
            if build >= 22000 {
                "Windows 11".to_string()
            } else {
                "Windows 10".to_string()
            }
        }
        (6, 3) => "Windows 8.1".to_string(),
        (6, 2) => "Windows 8".to_string(),
        (6, 1) => "Windows 7".to_string(),
        (6, 0) => "Windows Vista".to_string(),
        _ => format!("Windows {}.{}", major, minor),
    };
    let (driver_pkg, driver_label, _) = pick_driver_pkg(major, minor);
    OsInfo {
        major,
        minor,
        build,
        arch_64: is_64bit(),
        name,
        driver_pkg,
        driver_label,
    }
}

/// 解析 DPInst 返回码（DWORD 0xWWXXYYZZ）：
/// WW 最高位 0x80 = 有驱动包安装失败，0x40 = 需要重启；XX = 失败个数；YY = 仅写入驱动库未绑定设备；ZZ = 已绑定设备个数。
/// 返回 (是否成功, 失败数, 写入驱动库数, 绑定设备数, 是否需要重启)。
pub fn parse_dpinst_rc(rc: i32) -> (bool, u32, u32, u32, bool) {
    let code = rc as u32;
    let any_fail = (code & 0x8000_0000) != 0;
    let reboot = (code & 0x4000_0000) != 0;
    let fail_n = (code >> 16) & 0xFF;
    let store_n = (code >> 8) & 0xFF;
    let dev_n = code & 0xFF;
    let ok = !any_fail && fail_n == 0 && rc >= 0;
    (ok, fail_n, store_n, dev_n, reboot)
}

/// 安装内置合宙 8910 USB 驱动（自动按系统版本选择 Win10/11 或 Win7/8 驱动包）。
/// 返回 (rc, 是否成功, 是否识别到设备, 说明文字)。
pub fn do_install_driver() -> (Option<i32>, bool, bool, String) {
    let os = os_info();
    if !is_admin() {
        return (
            None,
            false,
            false,
            format!(
                "需要管理员权限才能安装驱动：请关闭程序，右键 exe 选「以管理员身份运行」后再点「安装驱动」（当前系统：{} {}）。",
                os.name,
                os.version_text()
            ),
        );
    }
    // 只有点击「安装驱动」时才把对应系统的内置驱动按需解包到临时目录
    let Some(src) = crate::assets::asset_dir(os.driver_pkg) else {
        return (
            None,
            false,
            false,
            format!("内置驱动资源缺失（{}，{}）", os.name, os.driver_pkg),
        );
    };
    if !src.is_dir() {
        return (
            None,
            false,
            false,
            format!("内置驱动目录缺失: {}", src.display()),
        );
    }
    let workdir = match pick_ascii_workdir() {
        Ok(w) => w,
        Err(e) => return (None, false, false, e),
    };
    let dst = workdir.join("driver_install");
    if dst.exists() {
        let _ = fs::remove_dir_all(&dst);
    }
    if let Err(e) = copy_dir_all(&src, &dst) {
        return (None, false, false, format!("复制驱动文件失败: {}", e));
    }
    let exe_name = if os.arch_64 {
        "DPInst64.exe"
    } else {
        "DPInst32.exe"
    };
    let exe = dst.join(exe_name);
    if !exe.is_file() {
        let _ = fs::remove_dir_all(&dst);
        return (
            None,
            false,
            false,
            format!("驱动安装程序缺失: {}", exe.display()),
        );
    }
    let mut cmd = Command::new(&exe);
    cmd.args(["/S", "/SE", "/SW"])
        .current_dir(&dst)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    no_window(&mut cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let _ = fs::remove_dir_all(&dst);
            return (None, false, false, format!("驱动安装程序启动失败: {}", e));
        }
    };
    let t0 = Instant::now();
    let rc: i32;
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                rc = st.code().unwrap_or(-1);
                break;
            }
            Ok(None) => {
                if t0.elapsed().as_secs_f64() > 240.0 {
                    let _ = child.kill();
                    let _ = child.wait();
                    let _ = fs::remove_dir_all(&dst);
                    return (
                        None,
                        false,
                        false,
                        "驱动安装超时（240s），请查看 C:\\Windows\\DPInst.log 或重新插拔模块后再试"
                            .to_string(),
                    );
                }
                thread::sleep(Duration::from_millis(50));
            }
            Err(e) => {
                let _ = fs::remove_dir_all(&dst);
                return (None, false, false, format!("驱动安装程序启动失败: {}", e));
            }
        }
    }
    // 安装完成后立即删除工作目录里的驱动源文件（驱动已由系统 DPInst 安装到驱动库）
    let _ = fs::remove_dir_all(&dst);
    thread::sleep(Duration::from_millis(500));
    let detected = comports()
        .iter()
        .any(|p| is_luat_port(p) || is_download_port(p));
    let (ok, fail_n, store_n, dev_n, reboot) = parse_dpinst_rc(rc);
    let pkg_short = if os.driver_pkg.contains("Win10") {
        "Win10/11"
    } else {
        "Win7/8"
    };
    let msg = if ok {
        let mut s = format!(
            "{} 驱动包安装完成（{} {}，{}）：写入驱动库 {} 个、匹配设备 {} 个",
            pkg_short,
            os.name,
            os.version_text(),
            os.driver_label,
            store_n,
            dev_n
        );
        if reboot {
            s.push_str("；系统提示重启后生效");
        }
        if detected {
            s.push_str("；已识别到模块端口 √");
        } else {
            s.push_str("；当前未检测到模块，请插上模块或重新插拔后再试");
        }
        s
    } else {
        format!(
            "{} 驱动包未能安装（{} {}，返回码 0x{:08X}，失败 {} 个）。若提示数字签名问题：Win7 请先安装系统更新 KB4474419（SHA-2 签名支持）；仍失败可点「驱动帮助」查看排查步骤或查看 C:\\Windows\\DPInst.log。",
            pkg_short,
            os.name,
            os.version_text(),
            (rc as u32) & 0xFFFF_FFFF,
            fail_n.max(1)
        )
    };
    (Some(rc), ok, detected, msg)
}

#[cfg(windows)]
#[link(name = "shell32")]
extern "system" {
    fn IsUserAnAdmin() -> i32;
    fn ShellExecuteW(
        hwnd: *mut std::ffi::c_void,
        lp_operation: *const u16,
        lp_file: *const u16,
        lp_parameters: *const u16,
        lp_directory: *const u16,
        n_show_cmd: i32,
    ) -> *mut std::ffi::c_void;
}

pub fn is_admin() -> bool {
    #[cfg(windows)]
    unsafe {
        IsUserAnAdmin() != 0
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// 打开 Windows 设备管理器（查看串口 / 驱动状态）。
/// 用完整路径 `%SystemRoot%\System32\devmgmt.msc` 交给 shell 打开：
/// 只传相对名 `devmgmt.msc` 在部分系统上会被 mmc 误开成「计算机管理」。
pub fn open_device_manager() -> Result<(), String> {
    #[cfg(windows)]
    {
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".to_string());
        let msc = PathBuf::from(&root).join("System32").join("devmgmt.msc");
        let target = if msc.is_file() {
            msc.to_string_lossy().to_string()
        } else {
            "devmgmt.msc".to_string()
        };
        // cmd /C start "" "<msc>"：与双击 devmgmt.msc 一致，兼容 Win7 ~ Win11
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg("start").arg("").arg(&target);
        no_window(&mut cmd);
        if cmd.spawn().is_ok() {
            return Ok(());
        }
        // 兜底：ShellExecuteW 直接打开
        let op: Vec<u16> = "open\0".encode_utf16().collect();
        let file: Vec<u16> = format!("{}\0", target).encode_utf16().collect();
        let r = unsafe {
            ShellExecuteW(
                std::ptr::null_mut(),
                op.as_ptr(),
                file.as_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
            )
        } as isize;
        if r > 32 {
            Ok(())
        } else {
            Err(format!("无法打开设备管理器（错误码 {}）", r))
        }
    }
    #[cfg(not(windows))]
    {
        Err("仅 Windows 支持打开设备管理器".to_string())
    }
}

fn run_capture(cmd: &mut Command, timeout_secs: f64) -> (bool, String) {
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    no_window(cmd);
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, format!("执行失败: {}", e)),
    };
    let t0 = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(st)) => {
                let mut out = Vec::new();
                if let Some(mut so) = child.stdout.take() {
                    let _ = so.read_to_end(&mut out);
                }
                return (st.success(), decode_console(&out).trim().to_string());
            }
            Ok(None) => {
                if t0.elapsed().as_secs_f64() > timeout_secs {
                    let _ = child.kill();
                    let _ = child.wait();
                    return (false, "执行超时".to_string());
                }
                thread::sleep(Duration::from_millis(30));
            }
            Err(e) => return (false, format!("执行失败: {}", e)),
        }
    }
}

fn run_bcdedit(args: &[&str]) -> (bool, String) {
    let mut cmd = Command::new("bcdedit");
    cmd.args(args);
    match run_capture(&mut cmd, 30.0) {
        (ok, out) => {
            if out == "执行超时" {
                (false, "bcdedit 执行超时".to_string())
            } else if out.starts_with("执行失败: ") {
                (false, out)
            } else {
                (ok, out)
            }
        }
    }
}

/// 查询驱动签名状态：{"is64", "testsigning": Option<bool>, "secureboot": Option<bool>}
#[derive(Clone, Debug, Default)]
pub struct SigningInfo {
    pub is64: bool,
    pub testsigning: Option<bool>,
    pub secureboot: Option<bool>,
}

pub fn check_driver_signing() -> SigningInfo {
    let mut info = SigningInfo {
        is64: is_64bit(),
        ..Default::default()
    };
    let (ok, out) = run_bcdedit(&["/enum", "{current}"]);
    if ok {
        let low = out.to_lowercase();
        let has_ts = low.contains("testsigning");
        let yes = out.lines().any(|l| {
            l.to_lowercase().contains("testsigning")
                && l.split_whitespace().any(|w| w.eq_ignore_ascii_case("yes"))
        });
        if has_ts {
            info.testsigning = Some(yes);
        }
    }
    let mut ps = Command::new("powershell");
    ps.args([
        "-NoProfile",
        "-Command",
        "Confirm-SecureBootUEFI",
    ]);
    let (ok, _out) = run_capture(&mut ps, 30.0);
    if ok {
        info.secureboot = Some(true);
    }
    info
}

/// 开关测试模式，返回 (ok, msg)。
pub fn set_test_mode(enable: bool) -> (bool, String) {
    if !is_admin() {
        return (
            false,
            "需要管理员权限，请右键「以管理员身份运行」本工具。".to_string(),
        );
    }
    let arg = if enable { "on" } else { "off" };
    let (ok, out) = run_bcdedit(&["/set", "testsigning", arg]);
    if ok {
        return (true, format!("已设置测试模式为 {}。重启电脑后生效。", arg.to_uppercase()));
    }
    let low = out.to_lowercase();
    if out.contains("拒绝") || low.contains("denied") || out.contains("权限") {
        return (false, format!("权限不足：{}", out));
    }
    (false, format!("设置失败：{}", out))
}

// --------------------------------------------------------------------------- //
// 开机信息查询（AT 指令）
// --------------------------------------------------------------------------- //
fn at_send(ser: &mut Box<dyn serialport::SerialPort>, cmd: &str, wait: f64) -> String {
    let _ = ser.clear(serialport::ClearBuffer::Input);
    let payload = format!("{}\r\n", cmd);
    if ser.write_all(payload.as_bytes()).is_err() {
        return String::new();
    }
    let _ = ser.flush();
    thread::sleep(Duration::from_secs_f64(wait));
    let mut raw: Vec<u8> = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(1500);
    let mut buf = [0u8; 4096];
    while Instant::now() < deadline {
        let n = ser.bytes_to_read().unwrap_or(0) as usize;
        if n > 0 {
            let want = n.min(buf.len());
            match ser.read(&mut buf[..want]) {
                Ok(k) if k > 0 => raw.extend_from_slice(&buf[..k]),
                _ => {}
            }
            // 已收到完整应答（OK / ERROR）立即结束，不再固定等满 1.5 秒
            let got = String::from_utf8_lossy(&raw);
            if got.contains("OK") || got.contains("ERROR") {
                break;
            }
        } else {
            thread::sleep(Duration::from_millis(50));
        }
    }
    if raw.is_empty() {
        return String::new();
    }
    let text = String::from_utf8_lossy(&raw).to_string();
    let text = text.replace("\r\n", "\n").replace('\r', "\n");
    let out: Vec<&str> = text
        .split('\n')
        .filter(|ln| ln.trim() != cmd.trim())
        .collect();
    out.join("\n").trim().to_string()
}

fn find_digits_token(s: &str, min_len: usize, max_len: usize) -> Option<String> {
    let mut cur = String::new();
    let check = |cur: &mut String| -> Option<String> {
        let l = cur.len();
        if l >= min_len && l <= max_len && cur.chars().all(|c| c.is_ascii_digit()) {
            let v = cur.clone();
            cur.clear();
            Some(v)
        } else {
            cur.clear();
            None
        }
    };
    for ch in s.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            cur.push(ch);
        } else if let Some(v) = check(&mut cur) {
            return Some(v);
        }
    }
    check(&mut cur)
}

fn parse_csq(r: &str) -> Option<(i32, Option<i32>, String)> {
    let idx = r.find("+CSQ:")?;
    let rest = &r[idx + 5..];
    let rest = rest.trim_start();
    let digits: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
    if digits.is_empty() {
        return None;
    }
    let rssi: i32 = digits.parse().ok()?;
    let mut ber = None;
    let after = &rest[digits.len()..];
    if let Some(stripped) = after.strip_prefix(',') {
        let d2: String = stripped
            .trim_start()
            .chars()
            .take_while(|c| c.is_ascii_digit())
            .collect();
        if !d2.is_empty() {
            ber = d2.parse::<i32>().ok();
        }
    }
    let raw = format!("+CSQ: {}", digits);
    Some((rssi, ber, raw))
}

fn parse_oper(r: &str) -> String {
    let Some(idx) = r.find("+COPS:") else {
        return String::new();
    };
    let rest = r[idx + 6..].trim_start();
    // \d+,\d+,"([^"]*)"
    let mut it = rest.chars().peekable();
    let mut n1 = 0;
    while let Some(&c) = it.peek() {
        if c.is_ascii_digit() {
            it.next();
            n1 += 1;
        } else {
            break;
        }
    }
    if n1 == 0 || it.next() != Some(',') {
        return String::new();
    }
    let mut n2 = 0;
    while let Some(&c) = it.peek() {
        if c.is_ascii_digit() {
            it.next();
            n2 += 1;
        } else {
            break;
        }
    }
    if n2 == 0 || it.next() != Some(',') || it.next() != Some('"') {
        return String::new();
    }
    let mut out = String::new();
    for c in it {
        if c == '"' {
            return out;
        }
        out.push(c);
    }
    String::new()
}

fn parse_cgmr(r: &str) -> String {
    if let Some(idx) = r.find("+CGMR:") {
        let rest = r[idx + 6..].trim_start();
        let line = rest.lines().next().unwrap_or("").trim();
        if !line.is_empty() {
            return line.to_string();
        }
    }
    r.lines().last().unwrap_or("").trim().to_string()
}

fn parse_cpin(r: &str) -> String {
    if let Some(idx) = r.find("+CPIN:") {
        let rest = r[idx + 6..].trim_start();
        let tok: String = rest.chars().take_while(|c| !c.is_whitespace()).collect();
        if !tok.is_empty() {
            return tok;
        }
    }
    r.trim().to_string()
}

/// 读取模块开机信息。返回 map（键：imei/imsi/iccid/csq/csq_dbm/csq_raw/oper/model/fw/sim_state/sn/error）。
pub fn query_device_info(device: &str, baud: u32) -> HashMap<String, Option<String>> {
    let mut info: HashMap<String, Option<String>> = HashMap::new();
    info.insert("error".to_string(), None);
    let mut ser = match serialport::new(device, baud)
        .timeout(Duration::from_millis(400))
        .open()
    {
        Ok(s) => s,
        Err(e) => {
            info.insert("error".to_string(), Some(format!("打开串口失败: {}", e)));
            return info;
        }
    };
    let r = at_send(&mut ser, "AT", 0.3);
    if !r.to_uppercase().contains("OK") {
        info.insert("error".to_string(), Some("AT 无响应".to_string()));
        return info;
    }

    let r = at_send(&mut ser, "AT+CGSN", 0.4);
    let imei = find_digits_token(&r, 15, 15).unwrap_or_else(|| {
        if !r.is_empty() {
            r.lines().last().unwrap_or("").to_string()
        } else {
            String::new()
        }
    });
    info.insert("imei".to_string(), Some(imei));

    let r = at_send(&mut ser, "AT+CIMI", 0.4);
    info.insert(
        "imsi".to_string(),
        Some(find_digits_token(&r, 10, 15).unwrap_or_default()),
    );

    let r = at_send(&mut ser, "AT+CCID", 0.4);
    info.insert(
        "iccid".to_string(),
        Some(crate::at_panel::find_iccid_token(&r).unwrap_or_default()),
    );

    let r = at_send(&mut ser, "AT+CSQ", 0.4);
    if let Some((rssi, _ber, raw)) = parse_csq(&r) {
        info.insert("csq".to_string(), Some(rssi.to_string()));
        if rssi == 99 {
            info.insert("csq_dbm".to_string(), Some("无信号".to_string()));
        } else {
            info.insert(
                "csq_dbm".to_string(),
                Some(format!("{} dBm", 2 * rssi - 113)),
            );
        }
        info.insert("csq_raw".to_string(), Some(raw));
    } else {
        info.insert("csq".to_string(), None);
        info.insert("csq_dbm".to_string(), Some(String::new()));
    }

    let r = at_send(&mut ser, "AT+COPS?", 0.4);
    info.insert("oper".to_string(), Some(parse_oper(&r)));

    let r = at_send(&mut ser, "ATI", 0.4);
    let model = if !r.is_empty() {
        r.lines().next().unwrap_or("").trim().to_string()
    } else {
        String::new()
    };
    info.insert("model".to_string(), Some(model));

    let r = at_send(&mut ser, "AT+CGMR", 0.4);
    info.insert("fw".to_string(), Some(parse_cgmr(&r)));

    let r = at_send(&mut ser, "AT+CPIN?", 0.3);
    let pin = parse_cpin(&r);
    let up = pin.to_uppercase();
    let sim_state = if up == "READY" {
        "已就绪".to_string()
    } else if up == "SIM PIN" {
        "需要 PIN".to_string()
    } else if up == "SIM PUK" {
        "需要 PUK".to_string()
    } else if pin.is_empty() {
        String::new()
    } else {
        pin.clone()
    };
    info.insert("sim_state".to_string(), Some(sim_state));

    let r = at_send(&mut ser, "AT*SN", 0.4);
    if r.to_uppercase().contains("ERROR") || r.is_empty() {
        let r2 = at_send(&mut ser, "AT+CGSN=0", 0.4);
        info.insert(
            "sn".to_string(),
            Some(find_digits_token(&r2, 10, usize::MAX).unwrap_or_default()),
        );
    } else {
        let sn = find_digits_token(&r, 10, usize::MAX).unwrap_or_else(|| r.trim().to_string());
        info.insert("sn".to_string(), Some(sn));
    }
    drop(ser);
    info
}

/// 通过 AT+CGSN 读取模块 IMEI（读不到返回空串）。
fn query_imei(ser: &mut dyn serialport::SerialPort) -> String {
    let _ = ser.clear(serialport::ClearBuffer::Input);
    if ser.write_all(b"AT+CGSN\r\n").is_err() {
        return String::new();
    }
    let _ = ser.flush();
    let mut raw: Vec<u8> = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(700);
    let mut buf = [0u8; 512];
    while Instant::now() < deadline {
        match ser.read(&mut buf) {
            Ok(n) if n > 0 => {
                raw.extend_from_slice(&buf[..n]);
                let s = String::from_utf8_lossy(&raw).to_uppercase();
                if s.contains("OK") || s.contains("ERROR") {
                    break;
                }
            }
            _ => thread::sleep(Duration::from_millis(20)),
        }
    }
    let s = String::from_utf8_lossy(&raw);
    find_digits_token(&s, 15, 15).unwrap_or_default()
}

/// 打开指定 AT 串口读取模块 IMEI（失败返回空串）。
fn read_imei(device: &str) -> String {
    match serialport::new(device, 115200)
        .timeout(Duration::from_millis(200))
        .open()
    {
        Ok(mut ser) => query_imei(ser.as_mut()),
        Err(_) => String::new(),
    }
}

// --------------------------------------------------------------------------- //
// 刷机引擎
// --------------------------------------------------------------------------- //
#[derive(Clone, Debug)]
pub enum EngineEvent {
    Log(String, String),
    State(String, String),
    Progress(u32),
    Stats(usize, usize),
    Finished {
        success: usize,
        fail: usize,
        elapsed: f64,
        reason: String,
        log_path: String,
    },
}

pub type EmitFn = Box<dyn Fn(EngineEvent) + Send + Sync>;

pub struct FlashEngine {
    pac: PathBuf,
    count: usize,
    emit_fn: EmitFn,
    log_dir: Option<PathBuf>,
    timeout: f64,
    reboot_timeout: f64,
    trigger_timeout: f64,
    max_attempts: u32,
    trigger_retries: u32,
    baud: u32,

    done: Mutex<HashSet<String>>,
    failed: Mutex<HashSet<String>>,
    /// 触发下载前读到的模块 IMEI（按 USB 位置键）：用于识别烧录完成后重启回来的是不是同一块模块
    imei_before: Mutex<HashMap<String, String>>,
    attempts: Mutex<HashMap<String, u32>>,
    at_attempts: Mutex<HashMap<String, u32>>,
    next_try: Mutex<HashMap<String, f64>>,
    busy_log_at: Mutex<HashMap<String, f64>>,
    dl_seen_at: Mutex<HashMap<String, f64>>,
    dl_stable_ms: f64,

    pub success: AtomicUsize,
    pub fail_cnt: AtomicUsize,
    stop_event: AtomicBool,
    pause_event: AtomicBool,

    proc: Mutex<Option<Child>>,
    log_fh: Mutex<Option<fs::File>>,
    log_path: Mutex<Option<PathBuf>>,
    pac_ascii: Mutex<Option<PathBuf>>,
    sprdflash: Mutex<Option<PathBuf>>,
    workdir: Mutex<Option<PathBuf>>,
    finished_emitted: AtomicBool,
    idle_announced: AtomicBool,
    was_busy: AtomicBool,
}

impl FlashEngine {
    pub fn new(pac: &Path, count: usize, emit: EmitFn, log_dir: Option<PathBuf>) -> Self {
        FlashEngine {
            pac: pac.to_path_buf(),
            count,
            emit_fn: emit,
            log_dir,
            timeout: 240.0,
            // 烧录完成后等待模块重启回 AT 模式的最长时间：期间保持完成标记不被清除，
            // 避免模块重启稍慢时被误判成已拔下/新设备而重复烧录
            reboot_timeout: 15.0,
            trigger_timeout: 30.0,
            max_attempts: 2,
            trigger_retries: 2,
            baud: 115200,
            done: Mutex::new(HashSet::new()),
            failed: Mutex::new(HashSet::new()),
            imei_before: Mutex::new(HashMap::new()),
            attempts: Mutex::new(HashMap::new()),
            at_attempts: Mutex::new(HashMap::new()),
            next_try: Mutex::new(HashMap::new()),
            busy_log_at: Mutex::new(HashMap::new()),
            dl_seen_at: Mutex::new(HashMap::new()),
            dl_stable_ms: 600.0,
            success: AtomicUsize::new(0),
            fail_cnt: AtomicUsize::new(0),
            stop_event: AtomicBool::new(false),
            pause_event: AtomicBool::new(false),
            proc: Mutex::new(None),
            log_fh: Mutex::new(None),
            log_path: Mutex::new(None),
            pac_ascii: Mutex::new(None),
            sprdflash: Mutex::new(None),
            workdir: Mutex::new(None),
            finished_emitted: AtomicBool::new(false),
            idle_announced: AtomicBool::new(false),
            was_busy: AtomicBool::new(false),
        }
    }

    pub fn request_stop(&self) {
        self.stop_event.store(true, Ordering::SeqCst);
    }

    pub fn pause(&self) {
        self.pause_event.store(true, Ordering::SeqCst);
    }

    pub fn resume(&self) {
        self.pause_event.store(false, Ordering::SeqCst);
    }

    /// 暂停时原地等待（每 80ms 检查一次）；收到停止请求会立即退出等待。
    fn wait_if_paused(&self) {
        if !self.pause_event.load(Ordering::SeqCst) {
            return;
        }
        while self.pause_event.load(Ordering::SeqCst) && !self.stop_event.load(Ordering::SeqCst) {
            thread::sleep(Duration::from_millis(80));
        }
    }

    fn emit(&self, ev: EngineEvent) {
        (self.emit_fn)(ev);
    }

    fn log(&self, msg: &str, level: &str) {
        if let Some(fh) = self.log_fh.lock().unwrap().as_mut() {
            let ts = chrono::Local::now().format("%H:%M:%S");
            let _ = writeln!(fh, "[{}] {}", ts, msg);
            let _ = fh.flush();
        }
        self.emit(EngineEvent::Log(msg.to_string(), level.to_string()));
    }

    fn state(&self, text: &str, kind: &str) {
        self.emit(EngineEvent::State(text.to_string(), kind.to_string()));
    }

    fn prepare(&self) -> Result<(), String> {
        if !self.pac.is_file() {
            return Err(format!("固件不存在: {}", self.pac.display()));
        }
        let workdir = pick_ascii_workdir()?;
        let pac_ascii = snapshot_pac(&self.pac, &workdir)?;
        let sprdflash = prepare_sprdflash(&workdir)?;
        let mut log_dir: Option<PathBuf> = None;
        let mut cands: Vec<PathBuf> = Vec::new();
        if let Some(d) = &self.log_dir {
            cands.push(d.clone());
        }
        cands.push(crate::settings::logs_dir());
        cands.push(workdir.join("logs"));
        for d in cands {
            if fs::create_dir_all(&d).is_err() {
                continue;
            }
            let test = d.join(".wtest");
            if fs::write(&test, b"ok").is_ok() {
                let _ = fs::remove_file(&test);
                log_dir = Some(d);
                break;
            }
        }
        let Some(log_dir) = log_dir else {
            return Err("没有可写的日志目录".to_string());
        };
        let name = format!("flash_{}.log", chrono::Local::now().format("%Y%m%d_%H%M%S"));
        let log_path = log_dir.join(name);
        let fh = fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(&log_path)
            .map_err(|e| format!("无法创建日志文件: {}", e))?;
        *self.log_fh.lock().unwrap() = Some(fh);
        *self.log_path.lock().unwrap() = Some(log_path);
        *self.pac_ascii.lock().unwrap() = Some(pac_ascii);
        *self.sprdflash.lock().unwrap() = Some(sprdflash);
        *self.workdir.lock().unwrap() = Some(workdir);
        Ok(())
    }

    /// 主循环（阻塞，应在工作线程中调用）。
    pub fn run(&self) {
        let t0 = Instant::now();
        let mut reason = "stopped".to_string();
        let prep = self.prepare();
        if let Err(e) = prep {
            reason = "error".to_string();
            self.log(&format!("启动/运行失败: {}", e), "err");
        } else {
            let size_mb = fs::metadata(&self.pac).map(|m| m.len()).unwrap_or(0) as f64 / 1048576.0;
            let sha = sha256_file(&self.pac);
            let pac_name = self
                .pac
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            self.log(
                &format!("{} v{}", crate::meta::APP_TITLE, crate::meta::APP_VERSION),
                "dim",
            );
            self.log(
                "适用平台: 合宙展锐 8910 系列模组（Air724UG / Air720UG / Air720UH / Air722UG / Air820UG / Air795UG 等）",
                "dim",
            );
            self.log(
                &format!(
                    "固件: {} ({:.2} MB)  SHA256 {}...",
                    pac_name,
                    size_mb,
                    &sha[..sha.len().min(16)]
                ),
                "info",
            );
            let mode_txt = if self.count == 1 {
                "单次刷机（成功 1 台后自动结束）".to_string()
            } else if self.count > 1 {
                format!("连续刷机（成功 {} 台后自动结束）", self.count)
            } else {
                "连续刷机（烧完拔下换下一块，自动等待新设备）".to_string()
            };
            self.log(&format!("模式: {}", mode_txt), "info");
            let wd = self.workdir.lock().unwrap().clone().unwrap_or_default();
            self.log(&format!("工作目录: {}", wd.display()), "dim");
            let killed = kill_stale_processes();
            if !killed.is_empty() {
                self.log(
                    &format!("已关闭占用串口的程序: {}", killed.join(", ")),
                    "warn",
                );
                thread::sleep(Duration::from_millis(500));
            }
            self.log("已就绪，开始监听设备 ...", "ok");
            self.state("正在监听设备 ...", "accent");

            'outer: while !self.stop_event.load(Ordering::SeqCst) {
                let s = self.success.load(Ordering::SeqCst);
                if self.count > 0 && s >= self.count {
                    break;
                }
                if self.pause_event.load(Ordering::SeqCst) {
                    while self.pause_event.load(Ordering::SeqCst)
                        && !self.stop_event.load(Ordering::SeqCst)
                    {
                        thread::sleep(Duration::from_millis(100));
                    }
                    if self.stop_event.load(Ordering::SeqCst) {
                        break;
                    }
                }
                match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.tick())) {
                    Ok(()) => {}
                    Err(_) => {
                        self.log("内部异常: tick panic", "err");
                        thread::sleep(Duration::from_secs(1));
                        continue 'outer;
                    }
                }
                thread::sleep(Duration::from_millis(250));
            }
            let s = self.success.load(Ordering::SeqCst);
            if self.count > 0 && s >= self.count {
                reason = if self.count == 1 {
                    "single_done".to_string()
                } else {
                    "done".to_string()
                };
            } else if !self.stop_event.load(Ordering::SeqCst) {
                reason = "stopped".to_string();
            }
        }
        let dur = t0.elapsed().as_secs_f64();
        self.finished_emitted.store(true, Ordering::SeqCst);
        let s = self.success.load(Ordering::SeqCst);
        let f = self.fail_cnt.load(Ordering::SeqCst);
        {
            let mut guard = self.log_fh.lock().unwrap();
            if let Some(fh) = guard.as_mut() {
                let _ = writeln!(
                    fh,
                    "\n[汇总] 成功 {} 台 / 失败 {} 台 / 用时 {:.1}s / 结束原因 {}\n",
                    s, f, dur, reason
                );
                let _ = fh.flush();
            }
            *guard = None;
        }
        let log_path = self
            .log_path
            .lock()
            .unwrap()
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        self.emit(EngineEvent::Finished {
            success: s,
            fail: f,
            elapsed: dur,
            reason,
            log_path,
        });
    }

    fn forget(&self, key: &str) {
        self.done.lock().unwrap().remove(key);
        self.failed.lock().unwrap().remove(key);
        self.imei_before.lock().unwrap().remove(key);
        self.attempts.lock().unwrap().remove(key);
        self.at_attempts.lock().unwrap().remove(key);
        self.next_try.lock().unwrap().remove(key);
        self.busy_log_at.lock().unwrap().remove(key);
        self.dl_seen_at.lock().unwrap().remove(key);
    }

    /// 设备去抖状态清理。
    ///
    /// 已刷完（done）/ 已跳过（failed）的模块只要还插在同一个 USB 位置（仍能枚举到该位置键），
    /// 就一直保留标记，绝不再次触发下载/烧录（连续刷机模式下模块刷完自动重启回到 AT 模式时，
    /// 不会被误判成新设备而二次烧录）。只有当该 USB 位置确实枚举不到（模块已拔下）时，
    /// 才清除标记，允许同一位置接入下一块模块；拔插后重插同一块也可重新尝试。
    fn reap(&self, keys_now: &HashSet<String>) {
        let tracked: Vec<String> = {
            let done = self.done.lock().unwrap();
            let failed = self.failed.lock().unwrap();
            done.iter().chain(failed.iter()).cloned().collect()
        };
        for k in tracked {
            if !keys_now.contains(&k) {
                self.log(
                    &format!("检测到 USB 位置 {} 的模块已拔出，等待下一块设备接入", k),
                    "dim",
                );
                self.forget(&k);
            }
        }
        // 清理不在 keys_now 里的去抖计时（下载口稳定计时）
        let dl_stale: Vec<String> = self
            .dl_seen_at
            .lock()
            .unwrap()
            .keys()
            .filter(|k| !keys_now.contains(*k))
            .cloned()
            .collect();
        for k in dl_stale {
            self.dl_seen_at.lock().unwrap().remove(&k);
        }
    }

    fn idle(&self) {
        let announced = self.idle_announced.load(Ordering::SeqCst);
        let was_busy = self.was_busy.load(Ordering::SeqCst);
        if announced && was_busy {
            self.idle_announced.store(true, Ordering::SeqCst);
            self.was_busy.store(false, Ordering::SeqCst);
            let has_done = !self.done.lock().unwrap().is_empty();
            if has_done {
                self.state(
                    "烧录完成，请拔下已刷模块，接入下一块将自动开始 ...",
                    "muted",
                );
            } else {
                self.state("等待设备接入 ...（插上模块 USB 即可自动开始）", "muted");
            }
        }
    }

    fn tick(&self) {
        // 暂停期间不扫描新设备、不触发下载模式、不开始新的烧录
        self.wait_if_paused();
        if self.stop_event.load(Ordering::SeqCst) {
            return;
        }
        // 串口枚举失败（瞬时错误）时跳过本轮，避免误判「设备已拔出」而清掉已完成标记
        let Some(all_ports) = comports_checked() else {
            return;
        };
        let keys_now: HashSet<String> = all_ports.iter().map(port_key).collect();
        self.reap(&keys_now);
        if all_ports.is_empty() {
            self.idle();
            return;
        }
        let is_done_or_failed = |k: &str| {
            self.done.lock().unwrap().contains(k) || self.failed.lock().unwrap().contains(k)
        };
        let cands: Vec<PortInfo> = all_ports
            .iter()
            .filter(|p| !is_done_or_failed(&port_key(p)))
            .cloned()
            .collect();
        if let Some(dl) = cands.iter().find(|p| is_download_port(p)) {
            self.handle_download_target(dl.clone());
            return;
        }
        let at: Vec<PortInfo> = cands
            .iter()
            .filter(|p| is_luat_port(p) && !is_download_port(p))
            .cloned()
            .collect();
        let mut ats: Vec<PortInfo> = at.iter().filter(|p| is_at_port(p)).cloned().collect();
        if ats.is_empty() && at.len() == 1 {
            ats = at.clone();
        }
        if !ats.is_empty() {
            self.handle_at_target(&ats);
            return;
        }
        self.idle();
    }

    fn handle_download_target(&self, port: PortInfo) {
        self.wait_if_paused();
        if self.stop_event.load(Ordering::SeqCst) {
            return;
        }
        self.was_busy.store(true, Ordering::SeqCst);
        let key = port_key(&port);
        let now = now_secs();
        if now < *self.next_try.lock().unwrap().get(&key).unwrap_or(&0.0) {
            return;
        }
        let dev = port.device.clone();
        let first = self.dl_seen_at.lock().unwrap().get(&key).copied();
        let Some(first) = first else {
            self.dl_seen_at.lock().unwrap().insert(key.clone(), now);
            return;
        };
        if (now - first) * 1000.0 < self.dl_stable_ms {
            return;
        }
        if !self.port_openable(&dev) {
            self.log(
                &format!(
                    "下载口 {} 尚不可用（可能是上一个模块拔下后的残留口），稍后重试 ...",
                    dev
                ),
                "dim",
            );
            self.next_try.lock().unwrap().insert(key, now + 0.8);
            return;
        }
        let attempt = *self.attempts.lock().unwrap().get(&key).unwrap_or(&0) + 1;
        if attempt > self.max_attempts {
            self.failed.lock().unwrap().insert(key);
            return;
        }
        self.attempts.lock().unwrap().insert(key.clone(), attempt);
        let desc = port.description.trim().to_string();
        self.log(
            &format!(
                "发现下载模式设备 {}（{}），开始烧录（第 {}/{} 次）",
                dev, desc, attempt, self.max_attempts
            ),
            "accent",
        );
        self.state(&format!("正在烧录 {} ...", dev), "accent");
        self.emit(EngineEvent::Progress(0));
        let (ok, dur, detail, interrupted) = self.run_sprdflash(&dev, &dev, true);
        if interrupted {
            self.attempts.lock().unwrap().remove(&key);
            self.log(
                "已手动停止烧录（模块可能仍在下载模式，重新开始可继续烧录该模块）",
                "warn",
            );
            return;
        }
        if ok {
            let s = self.success.fetch_add(1, Ordering::SeqCst) + 1;
            let f = self.fail_cnt.load(Ordering::SeqCst);
            self.attempts.lock().unwrap().remove(&key);
            self.at_attempts.lock().unwrap().remove(&key);
            self.emit(EngineEvent::Progress(100));
            self.emit(EngineEvent::Stats(s, f));
            self.log(
                &format!(
                    "第 {} 台 烧录成功 √  用时 {:.1}s ({})  累计成功 {} 台 / 失败 {} 台",
                    s, dur, dev, s, f
                ),
                "ok",
            );
            self.state(&format!("烧录成功（{}），等待模块重启 ...", dev), "ok");
            self.post_flash(&key, &dev);
            return;
        }
        let still = comports().iter().any(|q| port_key(q) == key);
        if !still {
            self.attempts.lock().unwrap().remove(&key);
            self.log(
                &format!("烧录中断：设备已从 USB 断开 ({}) — {}", dev, detail),
                "err",
            );
            self.state("设备已断开，等待重新接入 ...", "muted");
            return;
        }
        let cur_attempt = *self.attempts.lock().unwrap().get(&key).unwrap_or(&0);
        if cur_attempt >= self.max_attempts {
            self.failed.lock().unwrap().insert(key.clone());
            let f = self.fail_cnt.fetch_add(1, Ordering::SeqCst) + 1;
            let s = self.success.load(Ordering::SeqCst);
            self.attempts.lock().unwrap().remove(&key);
            self.emit(EngineEvent::Stats(s, f));
            self.log(
                &format!(
                    "烧录失败（已重试 {} 次）{}: {}",
                    self.max_attempts, dev, detail
                ),
                "err",
            );
            self.log(
                "该模块已跳过（拔下后重插同一 USB 口可重新尝试），请换下一块或检查模块/数据线",
                "warn",
            );
            self.state("烧录失败，请拔下该模块换下一块", "err");
            return;
        }
        self.log(
            &format!(
                "本次烧录未成功（第 {} 次）{}: {}，自动重试 ...",
                cur_attempt, dev, detail
            ),
            "warn",
        );
        self.next_try.lock().unwrap().insert(key, now + 0.8);
    }

    fn handle_at_target(&self, ats: &[PortInfo]) {
        self.wait_if_paused();
        if self.stop_event.load(Ordering::SeqCst) {
            return;
        }
        self.was_busy.store(true, Ordering::SeqCst);
        let now = now_secs();
        {
            let nt = self.next_try.lock().unwrap();
            if ats
                .iter()
                .all(|p| now < *nt.get(&port_key(p)).unwrap_or(&0.0))
            {
                return;
            }
        }
        let blind = ats.len() == 1;
        let mut chosen: Option<PortInfo> = None;
        for p in ats {
            let key = port_key(p);
            if now < *self.next_try.lock().unwrap().get(&key).unwrap_or(&0.0) {
                continue;
            }
            self.wait_if_paused();
            if self.stop_event.load(Ordering::SeqCst) {
                return;
            }
            let (status, resp) = self.try_trigger(p, blind);
            if status == "sent" {
                chosen = Some(p.clone());
                break;
            } else if status == "busy" {
                let last = *self.busy_log_at.lock().unwrap().get(&key).unwrap_or(&0.0);
                if now - last > 3.0 {
                    self.busy_log_at.lock().unwrap().insert(key.clone(), now);
                    self.log(
                        &format!(
                            "串口 {} 暂时无法使用（{}），2 秒后重试 ...",
                            p.device, resp
                        ),
                        "warn",
                    );
                    self.next_try.lock().unwrap().insert(key, now + 2.0);
                }
            }
        }
        if chosen.is_none() && !blind {
            let all_free = ats
                .iter()
                .all(|p| *self.next_try.lock().unwrap().get(&port_key(p)).unwrap_or(&0.0) <= now);
            if all_free {
                self.wait_if_paused();
                if self.stop_event.load(Ordering::SeqCst) {
                    return;
                }
                let p0 = &ats[0];
                let k0 = port_key(p0);
                let (status, resp) = self.try_trigger(p0, true);
                if status == "sent" {
                    chosen = Some(p0.clone());
                } else {
                    let last = *self.busy_log_at.lock().unwrap().get(&k0).unwrap_or(&0.0);
                    if now - last > 3.0 {
                        self.busy_log_at.lock().unwrap().insert(k0.clone(), now);
                        let r = if resp.is_empty() { status } else { &resp };
                        self.log(
                            &format!("串口 {} 暂时无法使用（{}），2 秒后重试 ...", p0.device, r),
                            "warn",
                        );
                        self.next_try.lock().unwrap().insert(k0, now + 2.0);
                    }
                }
            }
        }
        let Some(chosen) = chosen else { return };
        let key = port_key(&chosen);
        let prev_dl: HashSet<String> = comports()
            .iter()
            .filter(|q| is_download_port(q))
            .map(port_key)
            .collect();
        self.log(
            &format!(
                "发现设备 {}（{}），发送 AT*DOWNLOAD=1 进入下载模式 ...",
                chosen.device, chosen.description
            ),
            "accent",
        );
        self.state(
            &format!("发现模块 {}，正在切换下载模式 ...", chosen.device),
            "accent",
        );
        let dl = self.wait_for_download(&key, &prev_dl, self.trigger_timeout);
        let Some(dl) = dl else {
            if self.stop_event.load(Ordering::SeqCst) {
                return;
            }
            let cnt = *self.at_attempts.lock().unwrap().get(&key).unwrap_or(&0) + 1;
            let still_there = comports().iter().any(|q| port_key(q) == key);
            if !still_there {
                self.at_attempts.lock().unwrap().remove(&key);
                self.log(
                    &format!("设备 {} 已断开，未进入下载模式", chosen.device),
                    "warn",
                );
                return;
            }
            if cnt >= self.trigger_retries {
                self.at_attempts.lock().unwrap().remove(&key);
                self.failed.lock().unwrap().insert(key);
                let f = self.fail_cnt.fetch_add(1, Ordering::SeqCst) + 1;
                let s = self.success.load(Ordering::SeqCst);
                self.emit(EngineEvent::Stats(s, f));
                self.log(
                    &format!(
                        "设备 {} 未能进入下载模式（已尝试 {} 次），跳过该模块；拔下重插可重新尝试",
                        chosen.device, cnt
                    ),
                    "err",
                );
                return;
            }
            self.log(
                &format!(
                    "设备 {} 未进入下载模式（第 {} 次），重试 ...",
                    chosen.device, cnt
                ),
                "warn",
            );
            self.next_try.lock().unwrap().insert(key, now + 1.0);
            return;
        };
        self.at_attempts.lock().unwrap().remove(&key);
        self.log(
            &format!(
                "模块已进入下载模式: {}（{}）",
                dl.device, dl.description
            ),
            "ok",
        );
        self.handle_download_target(dl);
    }

    /// 尝试让 AT 口模块进入下载模式：返回 ("sent"|"noat"|"busy", resp)。
    fn try_trigger(&self, p: &PortInfo, blind: bool) -> (&'static str, String) {
        let device = p.device.as_str();
        let mut ser = match serialport::new(device, self.baud)
            .timeout(Duration::from_millis(400))
            .open()
        {
            Ok(s) => s,
            Err(e) => return ("busy", e.to_string()),
        };
        let _ = ser.clear(serialport::ClearBuffer::Input);
        let _ = ser.clear(serialport::ClearBuffer::Output);
        // 注意：Windows 的串口驱动不支持 FlushFileBuffers（flush() 固定返回 ERROR_INVALID_FUNCTION=1），
        // write_all 已把数据交给驱动发送缓冲，不能把 flush 失败当成写入失败，否则永远无法进入下载模式。
        if let Err(e) = ser.write_all(b"AT\r\n") {
            return ("busy", format!("写入失败: {}", e));
        }
        let _ = ser.flush();
        thread::sleep(Duration::from_millis(350));
        let mut buf = [0u8; 4096];
        let mut r1: Vec<u8> = Vec::new();
        if let Ok(n) = ser.read(&mut buf) {
            r1.extend_from_slice(&buf[..n]);
        }
        if !blind && String::from_utf8_lossy(&r1).to_uppercase().contains("OK") {
            return ("noat", String::new());
        }
        // 进入下载模式前记录模块 IMEI：烧录完成后用它判断重启回来的是同一块模块还是新换上的模块
        let imei = query_imei(ser.as_mut());
        if !imei.is_empty() {
            self.imei_before.lock().unwrap().insert(port_key(p), imei);
        }
        if let Err(e) = ser.write_all(b"AT*DOWNLOAD=1\r\n") {
            return ("busy", format!("写入失败: {}", e));
        }
        let _ = ser.flush();
        thread::sleep(Duration::from_millis(400));
        let _ = ser.read(&mut buf);
        ("sent", String::new())
    }

    fn port_openable(&self, device: &str) -> bool {
        match serialport::new(device, self.baud)
            .timeout(Duration::from_millis(300))
            .open()
        {
            Ok(_s) => true,
            Err(_) => false,
        }
    }

    fn wait_for_download(
        &self,
        key: &str,
        prev_dl: &HashSet<String>,
        timeout: f64,
    ) -> Option<PortInfo> {
        let mut deadline = now_secs() + timeout;
        while now_secs() < deadline {
            if self.stop_event.load(Ordering::SeqCst) {
                return None;
            }
            // 暂停期间不判定超时：等待时长不计入 timeout，避免暂停导致误报“未进入下载模式”
            if self.pause_event.load(Ordering::SeqCst) {
                let p0 = now_secs();
                self.wait_if_paused();
                if self.stop_event.load(Ordering::SeqCst) {
                    return None;
                }
                deadline += now_secs() - p0;
            }
            for p in comports() {
                if is_download_port(&p) {
                    let k = port_key(&p);
                    if k == key || !prev_dl.contains(&k) {
                        return Some(p);
                    }
                }
            }
            thread::sleep(Duration::from_millis(300));
        }
        None
    }

    fn post_flash(&self, key: &str, _dev: &str) {
        // 先打上完成标记：只要模块还插在同一个 USB 位置，就不会被再次触发下载/烧录
        self.done.lock().unwrap().insert(key.to_string());
        let mut deadline = now_secs() + self.reboot_timeout;
        let mut at_seen: Option<PortInfo> = None;
        while now_secs() < deadline {
            if self.stop_event.load(Ordering::SeqCst) {
                break;
            }
            if self.pause_event.load(Ordering::SeqCst) {
                let p0 = now_secs();
                self.wait_if_paused();
                if self.stop_event.load(Ordering::SeqCst) {
                    break;
                }
                deadline += now_secs() - p0;
            }
            let ports = comports();
            let mine: Vec<&PortInfo> = ports.iter().filter(|p| port_key(p) == key).collect();
            let ats: Vec<&PortInfo> = mine.iter().copied().filter(|p| is_at_port(p)).collect();
            if let Some(p) = ats.first() {
                at_seen = Some((*p).clone());
                break;
            }
            thread::sleep(Duration::from_millis(300));
        }
        if let Some(p) = at_seen {
            // 核对重启后回到 AT 模式的模块是不是刚烧录的那一块：
            // 若 IMEI 与原模块不同，说明操作员在模块重启期间已换上下一块模块，清除完成标记让新模块立即开始烧录
            let before = self
                .imei_before
                .lock()
                .unwrap()
                .get(key)
                .cloned()
                .unwrap_or_default();
            if !before.is_empty() {
                let mut after = String::new();
                let t_wait = Instant::now();
                while t_wait.elapsed().as_secs_f64() < 3.0 {
                    if self.stop_event.load(Ordering::SeqCst) {
                        break;
                    }
                    after = read_imei(&p.device);
                    if !after.is_empty() {
                        break;
                    }
                    thread::sleep(Duration::from_millis(250));
                }
                if !after.is_empty() && after != before {
                    self.log(
                        &format!(
                            "检测到 USB 位置 {} 已换上新的模块（IMEI {} → {}），继续烧录下一块 ...",
                            key, before, after
                        ),
                        "accent",
                    );
                    self.forget(key);
                    self.was_busy.store(true, Ordering::SeqCst);
                    return;
                }
            }
            self.log(
                &format!(
                    "模块已重启回到正常工作模式: {} → 请拔下模块，换下一块",
                    p.device
                ),
                "dim",
            );
            self.state(&format!("烧录完成，可拔下 {} 换下一块", p.device), "ok");
        } else if !self.stop_event.load(Ordering::SeqCst) {
            self.log(
                "未检测到模块重启回 AT 模式（可能已拔下或未自动重启）",
                "dim",
            );
            self.state("等待下一块设备接入 ...", "muted");
        }
    }

    /// 运行 sprdflash 烧录。返回 (ok, dur, detail, interrupted)。
    fn run_sprdflash(&self, port_num: &str, tag: &str, already_download: bool) -> (bool, f64, String, bool) {
        let sprdflash = match self.sprdflash.lock().unwrap().clone() {
            Some(p) => p,
            None => {
                return (
                    false,
                    0.0,
                    "启动下载器失败: 下载器路径未准备".to_string(),
                    false,
                )
            }
        };
        let pac_ascii = self.pac_ascii.lock().unwrap().clone().unwrap_or_default();
        let mut args: Vec<String> = vec!["flash".to_string()];
        if already_download && !port_num.is_empty() {
            args.push("--port".to_string());
            args.push(port_num.to_string());
        } else {
            args.push("--enter-download".to_string());
        }
        args.push("--format".to_string());
        args.push("--no-verify".to_string());
        args.push(pac_ascii.to_string_lossy().to_string());

        if let Some(fh) = self.log_fh.lock().unwrap().as_mut() {
            let _ = writeln!(fh, "RUN: {} {}", sprdflash.display(), args.join(" "));
            let _ = fh.flush();
        }

        // 暂停期间不启动新的烧录进程；已开始的烧录会安全跑完（不中途打断，避免模块变砖）
        self.wait_if_paused();
        if self.stop_event.load(Ordering::SeqCst) {
            return (false, 0.0, "已停止".to_string(), true);
        }
        let t0 = Instant::now();
        let mut cmd = Command::new(&sprdflash);
        cmd.args(&args)
            .current_dir(sprdflash.parent().unwrap_or(Path::new(".")))
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        no_window(&mut cmd);
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => {
                return (
                    false,
                    0.0,
                    format!("启动下载器失败: {}", e),
                    false,
                )
            }
        };
        let buf: Arc<Mutex<Vec<u8>>> = Arc::new(Mutex::new(Vec::new()));
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let b1 = buf.clone();
        let t_out = thread::spawn(move || {
            if let Some(mut so) = stdout {
                let mut tmp = [0u8; 4096];
                loop {
                    match so.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => b1.lock().unwrap().extend_from_slice(&tmp[..n]),
                    }
                }
            }
        });
        let b2 = buf.clone();
        let t_err = thread::spawn(move || {
            if let Some(mut se) = stderr {
                let mut tmp = [0u8; 4096];
                loop {
                    match se.read(&mut tmp) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => b2.lock().unwrap().extend_from_slice(&tmp[..n]),
                    }
                }
            }
            let _ = done_tx.send(());
        });
        *self.proc.lock().unwrap() = Some(child);

        let mut interrupted = false;
        let mut timed_out = false;
        let mut last_pct: i64 = -1;
        let mut last_pct_at = Instant::now() - Duration::from_secs(10);
        loop {
            let exited = {
                let mut guard = self.proc.lock().unwrap();
                match guard.as_mut() {
                    Some(c) => match c.try_wait() {
                        Ok(Some(_)) => true,
                        Ok(None) => false,
                        Err(_) => true,
                    },
                    None => true,
                }
            };
            if exited {
                break;
            }
            if self.stop_event.load(Ordering::SeqCst) {
                interrupted = true;
                if let Some(c) = self.proc.lock().unwrap().as_mut() {
                    let _ = c.kill();
                }
                break;
            }
            if t0.elapsed().as_secs_f64() > self.timeout {
                timed_out = true;
                if let Some(c) = self.proc.lock().unwrap().as_mut() {
                    let _ = c.kill();
                }
                break;
            }
            if last_pct_at.elapsed().as_millis() >= 400 {
                last_pct_at = Instant::now();
                let pct = {
                    let g = buf.lock().unwrap();
                    let start = g.len().saturating_sub(8192);
                    last_percent(&g[start..])
                };
                if let Some(p) = pct {
                    let p = p as i64;
                    if p != last_pct {
                        last_pct = p;
                        let p = p.clamp(0, 100) as u32;
                        self.emit(EngineEvent::Progress(p));
                        self.state(&format!("正在烧录 {} ... {}%", tag, p), "accent");
                    }
                }
            }
            thread::sleep(Duration::from_millis(100));
        }
        // 回收子进程（最多等 5 秒）
        let returncode: i32;
        {
            let mut guard = self.proc.lock().unwrap();
            if let Some(c) = guard.as_mut() {
                let t_wait = Instant::now();
                loop {
                    match c.try_wait() {
                        Ok(Some(st)) => {
                            returncode = st.code().unwrap_or(-1);
                            break;
                        }
                        Ok(None) => {
                            if t_wait.elapsed().as_secs_f64() > 5.0 {
                                let _ = c.kill();
                                returncode = c.wait().ok().and_then(|s| s.code()).unwrap_or(-1);
                                break;
                            }
                            thread::sleep(Duration::from_millis(30));
                        }
                        Err(_) => {
                            returncode = -1;
                            break;
                        }
                    }
                }
            } else {
                returncode = -1;
            }
            *guard = None;
        }
        let _ = done_rx.recv_timeout(Duration::from_millis(1500));
        let _ = t_out.join();
        let _ = t_err.join();
        let dur = t0.elapsed().as_secs_f64();
        let raw = buf.lock().unwrap().clone();
        let text = decode_console(&raw);
        let lines: Vec<String> = text
            .split('\n')
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        {
            let mut guard = self.log_fh.lock().unwrap();
            if let Some(fh) = guard.as_mut() {
                let _ = writeln!(
                    fh,
                    "EXIT: code={} elapsed={:.1}s timeout={} interrupted={}",
                    returncode, dur, timed_out, interrupted
                );
                if !lines.is_empty() {
                    let _ = writeln!(fh, "OUTPUT:\n{}", lines.join("\n"));
                }
                let _ = fh.flush();
            }
        }
        if interrupted {
            return (false, dur, "已手动停止".to_string(), true);
        }
        if timed_out {
            return (
                false,
                dur,
                format!("超时（{:.0}s 内未完成）", self.timeout),
                false,
            );
        }
        let low = text.to_lowercase();
        let done = low.contains("done:");
        let ok = returncode == 0 && done;
        if ok {
            return (true, dur, String::new(), false);
        }
        let keys = [
            "fail",
            "error",
            "timeout",
            "invalid",
            "usage",
            "no download port",
            "not found",
        ];
        let err_lines: Vec<String> = lines
            .iter()
            .filter(|ln| {
                let l = ln.to_lowercase();
                keys.iter().any(|k| l.contains(k))
            })
            .cloned()
            .collect();
        let picked: Vec<String> = if !err_lines.is_empty() {
            err_lines[err_lines.len().saturating_sub(3)..].to_vec()
        } else {
            lines[lines.len().saturating_sub(4)..].to_vec()
        };
        let joined = picked.join(" / ");
        let mut detail: String = joined.chars().take(300).collect();
        if detail.is_empty() {
            detail = format!("下载器退出码 {}", returncode);
        }
        if returncode != 0 {
            detail = format!("退出码 {}; {}", returncode, detail);
        }
        (false, dur, detail, false)
    }
}

/// 取字节窗口里最后一个 `(\d{1,3})\s*%` 的数字。
pub fn last_percent(window: &[u8]) -> Option<u32> {
    let mut best: Option<u32> = None;
    for (i, &b) in window.iter().enumerate() {
        if b == b'%' {
            let mut j = i;
            while j > 0 && (window[j - 1] as char).is_whitespace() {
                j -= 1;
            }
            let end = j;
            let mut start = j;
            while start > 0 && (end - start) < 3 && window[start - 1].is_ascii_digit() {
                start -= 1;
            }
            if start < end {
                if let Ok(s) = std::str::from_utf8(&window[start..end]) {
                    if let Ok(v) = s.parse::<u32>() {
                        best = Some(v.min(100));
                    }
                }
            }
        }
    }
    best
}


//! 固件解析：程序不内置任何固件，必须由用户手动加载（点「选择固件…」选择 .pac）。
//! - 安装版：固件目录为安装目录\firmware（如 D:\Air724UG\firmware）
//! - 绿化便携版：固件目录为本次运行临时目录\firmware（%TEMP%\Air724UG-<版本>-<pid>\firmware，退出即清理）
//! 解析顺序：
//!   ① 用户在「选择固件…」中手动选择并记住的路径（settings.firmware_path，文件仍存在时）；
//!   ② 固件目录中的 `.pac`（优先 air724ug-v1.1.0-device.pac，否则取最新修改的一个）。
//! 未找到固件时返回 None，界面提示用户手动加载。
use crate::engine::DEFAULT_PAC_NAME;
use crate::settings::app_dir;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// 固件存放目录：
/// - 安装版：安装目录\firmware（如 D:\Air724UG\firmware）；
/// - 绿化便携版：本次运行的临时目录\firmware（%TEMP%\Air724UG-<版本>-<pid>\firmware），退出即清理，
///   不会在 exe 所在目录创建 firmware 文件夹。
pub fn firmware_dir() -> PathBuf {
    crate::settings::data_dir().join("firmware")
}

/// 候选固件目录（去重，保持优先级顺序）。仅读取，不会在这些目录写入任何文件。
pub fn firmware_dirs() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    let mut push = |p: PathBuf| {
        let s = p.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
        if !out.iter().any(|x| x.to_string_lossy().replace('/', "\\").to_ascii_lowercase() == s) {
            out.push(p);
        }
    };
    push(firmware_dir());
    // 兼容：exe 同目录手动放置的 firmware / fw 文件夹（只读查找，不创建）
    push(app_dir().join("firmware"));
    push(app_dir().join("fw"));
    if crate::update::is_installed() {
        push(crate::update::install_dir().join("fw"));
    }
    out
}

/// 确保固件目录存在（失败时忽略，例如便携版放在只读目录）。
pub fn ensure_dir() -> PathBuf {
    let d = firmware_dir();
    let _ = fs::create_dir_all(&d);
    d
}

/// 在固件目录放一份说明（内容变化时自动更新）。
pub fn ensure_readme(dir: &PathBuf) {
    let text = "把固件（.pac 文件）放到本目录，然后在程序里点「选择固件…」手动加载即可；\r\n\
本程序不内置任何固件，必须手动加载 .pac 才能刷机。\r\n\
多个 .pac 时优先加载 air724ug-v1.1.0-device.pac，否则加载最新修改的一个；\r\n\
也可以在程序里点「选择固件…」手动选择任意位置的 .pac（会记住该路径）。\r\n\
程序不会把任何固件、下载器或驱动解压到安装目录，内置的下载器/驱动只在运行时临时解包，退出即清理。\r\n";
    let path = dir.join("放置固件说明.txt");
    if let Ok(old) = fs::read_to_string(&path) {
        if old == text {
            return;
        }
    }
    let _ = fs::write(&path, text);
}

fn newest_pac_in(dir: &Path) -> Option<(SystemTime, PathBuf)> {
    let rd = fs::read_dir(dir).ok()?;
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for e in rd.flatten() {
        let p = e.path();
        if !p.is_file() {
            continue;
        }
        let is_pac = p
            .extension()
            .map(|x| x.to_string_lossy().eq_ignore_ascii_case("pac"))
            .unwrap_or(false);
        if !is_pac {
            continue;
        }
        let t = fs::metadata(&p)
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        if best.as_ref().map(|(bt, _)| t > *bt).unwrap_or(true) {
            best = Some((t, p));
        }
    }
    best
}

/// 解析当前应使用的固件路径（仅限外部固件，程序不内置固件）。
pub fn resolve(preferred: &str) -> Option<PathBuf> {
    let pref = preferred.trim();
    if !pref.is_empty() {
        let p = PathBuf::from(pref);
        if p.is_file() {
            return Some(p);
        }
    }
    let dirs = firmware_dirs();
    // 固件目录：优先固定文件名
    for d in &dirs {
        let p = d.join(DEFAULT_PAC_NAME);
        if p.is_file() {
            return Some(p);
        }
    }
    // 固件目录：否则取各目录中最新修改的 .pac
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for d in &dirs {
        if let Some((t, p)) = newest_pac_in(d) {
            if best.as_ref().map(|(bt, _)| t > *bt).unwrap_or(true) {
                best = Some((t, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// 给界面用的一行提示：固件目录路径。
pub fn hint_text() -> String {
    format!(
        "未加载固件：请点「选择固件…」手动加载 .pac（也可将 .pac 放入 {}）",
        firmware_dir().display()
    )
}

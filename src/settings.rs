//! 界面设置（窗口大小 / 字体缩放）读写：与 Python 版 settings.json 完全兼容。
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

pub const FONT_SCALE_MIN: f32 = 0.8;
pub const FONT_SCALE_MAX: f32 = 1.4;
pub const WIN_MIN_W: i32 = 600;
pub const WIN_MIN_H: i32 = 500;
pub const WIN_MAX_W: i32 = 4000;
pub const WIN_MAX_H: i32 = 2400;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Settings {
    #[serde(default = "default_w")]
    pub window_width: i32,
    #[serde(default = "default_h")]
    pub window_height: i32,
    #[serde(default = "default_scale")]
    pub font_scale: f32,
    /// 更新通道：stable（稳定版）/ beta（测试版）
    #[serde(default = "default_channel")]
    pub update_channel: String,
    /// 更新源：manifest.json 的 URL 或本地路径；留空则自动查找 update\manifest.json
    #[serde(default)]
    pub update_source: String,
    /// 首次启动时已选择过运行方式（安装到磁盘 / 绿化便携），之后不再询问
    #[serde(default)]
    pub skip_install_prompt: bool,
    /// 手动选择的固件路径（「选择固件…」后记住；留空则自动从固件目录加载）
    #[serde(default)]
    pub firmware_path: String,
    /// 已自动展示过「模块支持说明」的版本号（每个版本首次启动展示一次）
    #[serde(default)]
    pub support_intro_seen: String,
}

fn default_w() -> i32 {
    1000
}
fn default_h() -> i32 {
    600
}
fn default_scale() -> f32 {
    1.0
}
fn default_channel() -> String {
    "stable".to_string()
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            window_width: 1000,
            window_height: 600,
            font_scale: 1.0,
            update_channel: default_channel(),
            update_source: String::new(),
            skip_install_prompt: false,
            firmware_path: String::new(),
            support_intro_seen: String::new(),
        }
    }
}

impl Settings {
    pub fn clean(mut self) -> Self {
        self.window_width = self.window_width.clamp(WIN_MIN_W, WIN_MAX_W);
        self.window_height = self.window_height.clamp(WIN_MIN_H, WIN_MAX_H);
        let mut s = self.font_scale;
        if !s.is_finite() {
            s = 1.0;
        }
        s = (s * 1000.0).round() / 1000.0;
        self.font_scale = s.clamp(FONT_SCALE_MIN, FONT_SCALE_MAX);
        self.update_channel = if self.update_channel.trim().eq_ignore_ascii_case("beta") {
            "beta".to_string()
        } else {
            "stable".to_string()
        };
        self.update_source = self.update_source.trim().to_string();
        self.firmware_path = self.firmware_path.trim().to_string();
        self.support_intro_seen = self.support_intro_seen.trim().to_string();
        self
    }
}

/// 程序所在目录（exe 同目录）。
pub fn app_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|p| p.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// 运行数据目录：
/// - 安装版：主程序所在的安装目录（X://Luat8910，旧版安装目录 X://Air724UG 同样兼容），settings.json / firmware / logs 都在这里持久保存；
/// - 绿化便携版：本次运行的临时目录 `%TEMP%\Luat8910-<版本>-<pid>`（随程序退出整体清理），
///   不会在 exe 所在目录留下 settings.json / firmware / logs 等任何文件。
pub fn data_dir() -> PathBuf {
    if crate::update::is_installed() {
        app_dir()
    } else {
        crate::assets::ensure_assets()
    }
}

/// 日志目录（安装版在安装目录下 logs；便携版在临时目录下 logs，退出即清理）。
pub fn logs_dir() -> PathBuf {
    data_dir().join("logs")
}

/// 绿化便携版「已选择过不安装」标记文件路径（仅记录首次启动的选择，避免每次启动重复询问）。
/// 放在 %LOCALAPPDATA%\Luat8910\portable.flag，不在 exe 目录产生任何文件。
pub fn portable_marker_path() -> Option<PathBuf> {
    let base = std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("APPDATA").ok().filter(|s| !s.is_empty()))?;
    Some(
        PathBuf::from(base)
            .join(crate::assets::LOCAL_DIR)
            .join("portable.flag"),
    )
}

/// 旧版（Air724UG 命名时期）的便携标记路径，仅用于兼容读取。
fn legacy_portable_marker_path() -> Option<PathBuf> {
    let base = std::env::var("LOCALAPPDATA")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("APPDATA").ok().filter(|s| !s.is_empty()))?;
    Some(PathBuf::from(base).join("Air724UG").join("portable.flag"))
}

pub fn portable_chosen() -> bool {
    portable_marker_path().map(|p| p.is_file()).unwrap_or(false)
        || legacy_portable_marker_path().map(|p| p.is_file()).unwrap_or(false)
}

pub fn mark_portable_chosen() {
    if let Some(p) = portable_marker_path() {
        if let Some(parent) = p.parent() {
            let _ = fs::create_dir_all(parent);
        }
        let _ = fs::write(&p, "portable");
    }
}

pub fn settings_paths() -> Vec<PathBuf> {
    let mut out = vec![data_dir().join("settings.json")];
    if let Ok(appdata) = std::env::var("APPDATA") {
        if !appdata.is_empty() {
            out.push(
                PathBuf::from(&appdata)
                    .join(crate::assets::LOCAL_DIR)
                    .join("settings.json"),
            );
            // 兼容旧版（Air724UG 命名时期）留在 %APPDATA%\Air724UG 下的设置
            out.push(PathBuf::from(appdata).join("Air724UG").join("settings.json"));
        }
    }
    out
}

pub fn load_settings() -> Settings {
    for p in settings_paths() {
        if p.is_file() {
            if let Ok(text) = fs::read_to_string(&p) {
                if let Ok(s) = serde_json::from_str::<Settings>(&text) {
                    return s.clean();
                }
            }
        }
    }
    Settings::default()
}

pub fn save_settings(s: &Settings) -> bool {
    let s = s.clone().clean();
    for p in settings_paths() {
        let ok = (|| -> std::io::Result<()> {
            if let Some(parent) = p.parent() {
                fs::create_dir_all(parent)?;
            }
            let tmp = p.with_extension("json.tmp");
            let text = serde_json::to_string_pretty(&s).unwrap_or_default();
            fs::write(&tmp, text)?;
            fs::rename(&tmp, &p)?;
            Ok(())
        })();
        if ok.is_ok() {
            return true;
        }
    }
    false
}

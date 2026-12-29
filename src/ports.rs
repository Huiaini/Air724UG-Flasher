//! 串口枚举与设备分类（与原版 engine.pyc / at_engine.py 保持同一套 VID/PID 规则）。
use serialport::SerialPortType;
use std::sync::{Mutex, OnceLock};
use std::thread;
use std::time::Duration;

pub const LUAT_VID: u16 = 0x1782;
pub const DOWNLOAD_VIDPIDS: &[(u16, u16)] = &[(0x0525, 0xA4A7)];
pub const DEMO_DEVICE: &str = "DEMO";

#[derive(Clone, Debug, Default)]
pub struct PortInfo {
    pub device: String,
    pub description: String,
    pub hwid: String,
    pub manufacturer: String,
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    /// USB 复合设备接口号（bInterfaceNumber）：PID 0x4e00 下 2=脚本日志口 3=AT口 4=AP日志口 5=CP日志口
    pub interface: Option<u8>,
    pub location: Option<String>,
}

/// 枚举本机串口；枚举失败返回 None（用于区分「确实没有串口」与「枚举瞬时失败」）。
pub fn comports_checked() -> Option<Vec<PortInfo>> {
    let ports = serialport::available_ports().ok()?;
    let mut out = Vec::new();
    for p in ports {
        let mut info = PortInfo {
            device: p.port_name.clone(),
            ..Default::default()
        };
        if let SerialPortType::UsbPort(u) = p.port_type {
            info.vid = Some(u.vid);
            info.pid = Some(u.pid);
            info.manufacturer = u.manufacturer.unwrap_or_default();
            info.description = u.product.unwrap_or_default().trim().to_string();
            info.hwid = u.serial_number.unwrap_or_default();
            info.interface = u.interface;
            info.location = u.location.map(|l| l.to_string());
        }
        out.push(info);
    }
    Some(out)
}

/// 枚举本机串口（失败返回空列表，不抛错）。
pub fn comports() -> Vec<PortInfo> {
    comports_checked().unwrap_or_default()
}

/// 刷机工具用的端口文本：device + description + hwid + manufacturer（大写）。
pub fn ptext(p: &PortInfo) -> String {
    format!(
        "{} {} {} {}",
        p.device, p.description, p.hwid, p.manufacturer
    )
    .to_uppercase()
}

pub fn is_download_port(p: &PortInfo) -> bool {
    if let (Some(v), Some(d)) = (p.vid, p.pid) {
        if DOWNLOAD_VIDPIDS.contains(&(v, d)) {
            return true;
        }
    }
    let t = format!("{} {}", p.device, p.description).to_uppercase();
    ["SPRD", "U2S", "UNISOC", "DOWNLOAD"]
        .iter()
        .any(|k| t.contains(k))
}

/// 合宙 / 展锐 8910 系列模组常见的 USB 描述关键字（主要靠合宙 VID 0x1782 识别，文字仅作兜底）。
const LUAT_MODEL_TOKENS: &[&str] = &[
    "LUAT", "AIR724", "AIR 724", "AIR720", "AIR 720", "AIR722", "AIR 722", "AIR820", "AIR 820",
    "AIR795", "AIR 795",
];

pub fn is_luat_port(p: &PortInfo) -> bool {
    if p.vid == Some(LUAT_VID) {
        return true;
    }
    let t = ptext(p);
    LUAT_MODEL_TOKENS.iter().any(|k| t.contains(k))
}

pub fn is_at_port(p: &PortInfo) -> bool {
    !is_download_port(p) && is_luat_port(p) && format!(" {}", ptext(p)).contains(" AT")
}

/// 从固件版本字符串（AT+CGMR / ATI 返回，如 AirM2M_Air724UG_V401874_LTE_AT）中识别当前连接的
/// 合宙模组型号（仅识别本工具支持的展锐 8910 系列）；识别不到返回 None。
pub fn detect_model(text: &str) -> Option<&'static str> {
    let up = text.to_uppercase();
    crate::meta::MODEL_TOKENS
        .iter()
        .find(|(token, _)| up.contains(token))
        .map(|(_, name)| *name)
}

pub const LUAT_AIR_PID: u16 = 0x4e00;

/// 脚本日志口（LuatOS user_log）：PID 0x4e00 复合设备的 USB 接口 2（Windows 下显示为
/// “LUAT USB Device 0 Modem”）。打开并拉高 DTR/RTS 后，模块以纯文本输出 Lua 脚本日志
/// （[I]-[tag] 内容 / [ril.sendat] / [socket:...] 等，与 Luatools 日志窗口的脚本日志一致）。
pub fn is_user_log_port(p: &PortInfo) -> bool {
    if p.vid != Some(LUAT_VID) {
        return false;
    }
    if p.pid == Some(LUAT_AIR_PID) {
        if p.interface == Some(2) {
            return true;
        }
        let t = ptext(p);
        return t.contains("MODEM") && t.contains("LUAT");
    }
    false
}

/// 查找当前连接的脚本日志口（找不到返回 None）。
pub fn find_user_log_port() -> Option<String> {
    comports()
        .into_iter()
        .find(|p| is_user_log_port(p))
        .map(|p| p.device)
}

/// USB 物理位置键（拔插后 COM 号变化也能认回同一口）。
pub fn port_key(p: &PortInfo) -> String {
    match &p.location {
        Some(loc) if !loc.is_empty() => loc.split(':').next().unwrap_or(loc).to_string(),
        _ => p.device.clone(),
    }
}

pub fn com_number(device: &str) -> String {
    let d: String = device.chars().filter(|c| c.is_ascii_digit()).collect();
    if d.is_empty() {
        device.to_string()
    } else {
        d
    }
}

// --------------------------------------------------------------------------- //
// AT 面板用的分类（kind: at / luat / download / other / demo）
// --------------------------------------------------------------------------- //
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PortKind {
    At,
    Luat,
    Other,
    Download,
    Demo,
}

impl PortKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            PortKind::At => "at",
            PortKind::Luat => "luat",
            PortKind::Other => "other",
            PortKind::Download => "download",
            PortKind::Demo => "demo",
        }
    }
    fn order(&self) -> u8 {
        match self {
            PortKind::At => 0,
            PortKind::Luat => 1,
            PortKind::Other => 2,
            PortKind::Download => 3,
            PortKind::Demo => 4,
        }
    }
}

#[derive(Clone, Debug)]
pub struct AtPortInfo {
    pub device: String,
    pub description: String,
    pub hwid: String,
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub kind: PortKind,
    pub label: String,
}

fn at_ptext(p: &PortInfo) -> String {
    format!("{} {}", p.description, p.manufacturer).to_uppercase()
}

pub fn classify_port(p: &PortInfo) -> PortKind {
    let desc_text = format!("{} {}", p.device, p.description).to_uppercase();
    if let (Some(v), Some(d)) = (p.vid, p.pid) {
        if DOWNLOAD_VIDPIDS.contains(&(v, d)) {
            return PortKind::Download;
        }
    }
    if ["SPRD", "U2S", "UNISOC", "DOWNLOAD"]
        .iter()
        .any(|k| desc_text.contains(k))
    {
        return PortKind::Download;
    }
    let t = at_ptext(p);
    if p.vid == Some(LUAT_VID) || LUAT_MODEL_TOKENS.iter().any(|k| t.contains(k)) {
        return if format!(" {}", t).contains(" AT") {
            PortKind::At
        } else {
            PortKind::Luat
        };
    }
    PortKind::Other
}

pub fn friendly_label(device: &str, kind: PortKind, desc: &str) -> String {
    let desc = desc.trim();
    let suffix = if desc.is_empty() {
        String::new()
    } else {
        format!("（{}）", desc)
    };
    match kind {
        PortKind::At => format!("{} · AT 口{}", device, suffix),
        PortKind::Luat => format!("{} · Luat 串口{}", device, suffix),
        PortKind::Download => format!("{} · 下载口{}", device, suffix),
        PortKind::Demo => format!("{} · 虚拟 8910 模块（演示）", device),
        PortKind::Other => format!("{} · {}", device, if desc.is_empty() { "串口" } else { desc }),
    }
}

fn com_sort_key(device: &str) -> u32 {
    let digits: String = device
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    digits.parse::<u32>().unwrap_or(9999)
}

/// 枚举并分类排序：AT 口 → Luat 串口 → 其它 → 下载口 →（演示）。
pub fn list_serial_ports(include_demo: bool) -> Vec<AtPortInfo> {
    list_serial_ports_from(&comports(), include_demo)
}

/// 用后台缓存的串口列表分类排序（不阻塞界面线程）。
pub fn list_serial_ports_cached(include_demo: bool) -> Vec<AtPortInfo> {
    list_serial_ports_from(&cached_comports(), include_demo)
}

pub fn list_serial_ports_from(ports: &[PortInfo], include_demo: bool) -> Vec<AtPortInfo> {
    let mut out: Vec<AtPortInfo> = Vec::new();
    for p in ports {
        let kind = classify_port(p);
        let desc = p.description.trim().to_string();
        out.push(AtPortInfo {
            label: friendly_label(&p.device, kind, &desc),
            device: p.device.clone(),
            description: desc,
            hwid: p.hwid.clone(),
            vid: p.vid,
            pid: p.pid,
            kind,
        });
    }
    if include_demo {
        out.push(AtPortInfo {
            device: DEMO_DEVICE.to_string(),
            description: "虚拟 8910 模块".to_string(),
            hwid: String::new(),
            vid: None,
            pid: None,
            kind: PortKind::Demo,
            label: friendly_label(DEMO_DEVICE, PortKind::Demo, ""),
        });
    }
    out.sort_by(|a, b| {
        (a.kind.order(), com_sort_key(&a.device)).cmp(&(b.kind.order(), com_sort_key(&b.device)))
    });
    out
}

// --------------------------------------------------------------------------- //
// 串口列表后台缓存：枚举一次约 20ms，放到后台线程周期刷新，界面线程只读缓存
// --------------------------------------------------------------------------- //
static PORT_CACHE: OnceLock<Mutex<Vec<PortInfo>>> = OnceLock::new();

fn port_cache() -> &'static Mutex<Vec<PortInfo>> {
    PORT_CACHE.get_or_init(|| Mutex::new(comports()))
}

/// 启动后台串口枚举线程（每 800ms 刷新一次缓存，进程内只启动一次）。
pub fn start_port_watcher() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    let _ = port_cache();
    let _ = thread::Builder::new()
        .name("port-watcher".to_string())
        .spawn(|| loop {
            thread::sleep(Duration::from_millis(800));
            let fresh = comports();
            if let Ok(mut g) = port_cache().lock() {
                *g = fresh;
            }
        });
}

/// 最近一次后台枚举结果（不阻塞）。
pub fn cached_comports() -> Vec<PortInfo> {
    port_cache()
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default()
}

/// 立即重新枚举并更新缓存（仅允许在后台线程或低频操作里调用）。
pub fn refresh_port_cache_now() {
    let fresh = comports();
    if let Ok(mut g) = port_cache().lock() {
        *g = fresh;
    }
}

/// 把串口异常翻译成一句人话。
pub fn short_error(msg: &str) -> String {
    let s = msg.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = s.to_lowercase();
    if low.contains("permissionerror")
        || low.contains("access is denied")
        || low.contains("access denied")
        || low.contains("拒绝访问")
        || low.contains("os error 5")
    {
        return "串口被占用（可能正被 SecureCRT 或刷机工具打开）".to_string();
    }
    if low.contains("filenotfound")
        || low.contains("cannot find")
        || low.contains("系统找不到")
        || low.contains("os error 2")
        || low.contains("not found")
    {
        return "串口不存在（设备可能已拔出）".to_string();
    }
    if low.contains("timeout") || low.contains("timed out") {
        return "串口写入超时".to_string();
    }
    if s.is_empty() {
        "未知串口错误".to_string()
    } else {
        s.chars().take(120).collect()
    }
}

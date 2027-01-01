//! AT 实时终端面板（LT-Next 风格）：连接工具条 + 实时数据日志卡 + AT 控制台卡。
use crate::at_engine::{
    now_secs, strip_ansi, AtEvent, AtTerminal,
};
use crate::ports::{list_serial_ports, list_serial_ports_cached, AtPortInfo, PortKind, DEMO_DEVICE};
use crate::theme::*;
use eframe::egui::{
    self, Align, Color32, FontId, Layout, Margin, Rect, Rounding, ScrollArea, Sense, Stroke,
    TextFormat, Ui, Vec2,
};
use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;

pub const BAUDS: [&str; 8] = [
    "9600", "19200", "38400", "57600", "115200", "230400", "460800", "921600",
];
pub const EOLS: [(&str, &str); 4] = [
    ("CRLF  \\r\\n", "\r\n"),
    ("CR  \\r", "\r"),
    ("LF  \\n", "\n"),
    ("无换行", ""),
];
/// 快捷指令（全部取自合宙官方《上海合宙 Cat.1 模组(展锐 8910 平台系列) AT 命令手册》，适用于展锐 8910 系列模组）：
/// 已剔除 4G Cat.1 纯 LTE 模组（如 Air724UG）用不上的 2G/GSM 指令（如 AT+CREG?）与 2G PDP 指令（AT+CGDCONT?）。
pub struct QuickCmd {
    pub cmd: &'static str,
    /// 单元格第二行：一句话说明（含关键返回/取值）
    pub brief: &'static str,
    /// 悬停详细说明：官方功能描述
    pub detail: &'static str,
    /// 返回示例
    pub sample: &'static str,
    /// 使用提示 / 解析要点
    pub tip: &'static str,
}

pub const QUICK_CMDS: [QuickCmd; 18] = [
    QuickCmd {
        cmd: "AT",
        brief: "通讯测试：模块在线返回 OK",
        detail: "测试串口通讯与波特率是否正常；模块在线时返回 OK，无响应请检查串口、波特率或供电。",
        sample: "AT\nOK",
        tip: "上电后先发 AT，确认模块在线再发其他指令",
    },
    QuickCmd {
        cmd: "ATI",
        brief: "产品信息：厂商 + 型号 + 固件版本",
        detail: "查询产品信息，返回厂商与固件版本字符串，例如 AirM2M_Air724UG_V401874_LTE_AT。",
        sample: "AirM2M_Air724UG_V401874_LTE_AT\nOK",
        tip: "确认模块型号与 AT 固件版本",
    },
    QuickCmd {
        cmd: "AT+CGMR",
        brief: "软件版本标识（+CGMR: \"...\"）",
        detail: "查询模块软件版本标识，返回带 +CGMR: 前缀的版本字符串，内容与 AT+VER 一致。",
        sample: "+CGMR: \"AirM2M_Air724UG_V401874_LTE_AT\"\nOK",
        tip: "排查/核对固件版本时使用",
    },
    QuickCmd {
        cmd: "AT+CGSN",
        brief: "设备 IMEI：15 位数字",
        detail: "查询模块 IMEI（国际移动设备识别码），返回 15 位数字。",
        sample: "359759002514931\nOK",
        tip: "设备身份核对、物联网卡绑定常用",
    },
    QuickCmd {
        cmd: "AT+CCID",
        brief: "SIM 卡 ICCID：20 位卡号",
        detail: "查询 SIM 卡 ICCID（集成电路卡识别码），一般 20 位；官方同时支持 AT+ICCID（返回带 +ICCID: 前缀）。",
        sample: "89860117831003134201\nOK",
        tip: "ICCID 是 SIM 卡唯一编号，不是手机号；未插卡会返回 ERROR",
    },
    QuickCmd {
        cmd: "AT+CIMI",
        brief: "用户识别码 IMSI：460 开头 15 位",
        detail: "查询 IMSI（国际移动用户识别码），15 位数字，前 3 位 460 表示中国。",
        sample: "460001841426414\nOK",
        tip: "IMSI 存在 SIM 卡里，未插卡/未读卡会返回 ERROR",
    },
    QuickCmd {
        cmd: "AT+CPIN?",
        brief: "SIM 卡状态：READY 正常 / 未插卡报错",
        detail: "查询 SIM 卡与 PIN 码状态：READY 卡正常；SIM PIN 需解锁；SIM REMOVED 未检测到卡；+CME ERROR: 10 表示未插卡。",
        sample: "+CPIN: READY\nOK",
        tip: "未插卡或接触不良常返回 +CME ERROR: 10",
    },
    QuickCmd {
        cmd: "AT+CSQ",
        brief: "信号强度：0~31 有效（99 未知），越大越好",
        detail: "查询信号质量：+CSQ: <rssi>,<ber>；rssi 0~31 有效（31 最强，99 未知/无信号），ber 仅通话时有效。",
        sample: "+CSQ: 19,99\nOK",
        tip: "看 4G 具体 RSRP/RSRQ 请用 AT+CESQ",
    },
    QuickCmd {
        cmd: "AT+CESQ",
        brief: "扩展信号：RSRQ / RSRP 等 4G 指标",
        detail: "查询扩展信号质量：+CESQ: <rxlev>,<ber>,<rscp>,<ecno>,<rsrq>,<rsrp>；4G 看最后两位（255 表示不可用）。",
        sample: "+CESQ: 99,99,255,255,25,52\nOK",
        tip: "rsrq 0~34、rsrp 0~97 为有效索引，数值越大信号越好",
    },
    QuickCmd {
        cmd: "AT+CEREG?",
        brief: "LTE 注册：0,1 本地 / 0,5 漫游",
        detail: "查询 E-UTRAN(LTE) 网络注册状态：+CEREG: <n>,<stat>[,\"<tac>\",\"<ci>\",<AcT>]；stat 1 本地已注册、5 漫游、2 搜索中、3 被拒、0 未注册。",
        sample: "+CEREG: 0,1\nOK",
        tip: "展锐 8910 系列（如 Air724UG）是 4G Cat.1 纯 LTE 模组，驻网看 CEREG 即可",
    },
    QuickCmd {
        cmd: "AT+CGATT?",
        brief: "PS 域附着：1 已附着 / 0 未附着",
        detail: "查询 GPRS/PS 域附着状态：+CGATT: 1 表示已附着数据网络，0 表示未附着。",
        sample: "+CGATT: 1\nOK",
        tip: "已注册但上不了网时，检查这里是否为 1",
    },
    QuickCmd {
        cmd: "AT+COPS?",
        brief: "当前运营商：MCC+MNC 或名称",
        detail: "查询当前注册的运营商：+COPS: <mode>,<format>,\"<oper>\",<AcT>；format=2 返回数字 MCC+MNC（如 46000 中国移动），AcT=7 表示 E-UTRAN(4G)。",
        sample: "+COPS: 0,2,\"46000\",7\nOK",
        tip: "46000/46002/46004/46007/46008 移动；46001/46006/46009 联通；46003/46005/46011 电信",
    },
    QuickCmd {
        cmd: "AT^SYSINFO",
        brief: "系统综合状态：服务 / 网络模式 / SIM 状态",
        detail: "查询系统信息：^SYSINFO: <srv_status>,<srv_domain>,<roam>,<sys_mode>,<sim_state>,<sub_mode>；sys_mode 17=LTE，sim_state 1=有效、255=未插卡或 PIN 未解锁。",
        sample: "^SYSINFO: 2,3,0,17,1,7\nOK",
        tip: "一条命令快速判断是否驻网（17=LTE）与 SIM 是否有效",
    },
    QuickCmd {
        cmd: "AT+CGCONTRDP",
        brief: "当前 APN、分配的 IP 与 DNS",
        detail: "查询当前已激活承载的上下文参数：+CGCONTRDP: <cid>,<bearer>,\"<apn>\",\"<local IP>\",\"<subnet>\",\"<gateway>\",\"<DNS1>\",\"<DNS2>\"...",
        sample: "+CGCONTRDP: 1,5,\"CMNET\",\"10.12.34.56\",\"0.0.0.0\",\"10.12.34.1\",\"211.136.17.107\",\"211.136.20.203\"\nOK",
        tip: "需已激活数据承载（能上网）才有内容；看实际 APN/IP 比 AT+CGDCONT? 更实用",
    },
    QuickCmd {
        cmd: "AT*I",
        brief: "一键查询：厂商/型号/版本/IMEI/ICCID/IMSI",
        detail: "一次返回模块全部身份信息：Manufacturer、Model、Revision、ATVer、HWVer、Buildtime、IMEI、ICCID、IMSI。",
        sample: "Manufacturer: AirM2M\nModel: Air724UG\nRevision: AirM2M_Air724UG_V670_LTE_AT\nIMEI: 866714043071637\n...\nOK",
        tip: "出厂检验/登记设备信息最省事",
    },
    QuickCmd {
        cmd: "ATE0",
        brief: "关闭命令回显：只返回结果",
        detail: "关闭命令回显：发送指令后模块不再原样回显指令内容，只返回结果，适合 MCU/脚本解析。",
        sample: "ATE0\nOK",
        tip: "MCU/脚本自动发指令前建议先发 ATE0",
    },
    QuickCmd {
        cmd: "ATE1",
        brief: "打开命令回显：原样显示发送的指令",
        detail: "打开命令回显（默认状态）：发送的指令会原样回显在返回中，便于人工调试。",
        sample: "ATE1\nOK",
        tip: "人工调试时打开，MCU 解析时关闭",
    },
    QuickCmd {
        cmd: "AT+RESET",
        brief: "重启模块：返回 OK 后重新开机",
        detail: "重启模块；返回 OK 后模块重新启动，会短暂掉线并自动重连，重启后等待 2~5 秒再发 AT。",
        sample: "AT+RESET\nOK",
        tip: "重启期间串口可能短暂断开，等待自动重连即可",
    },
];

pub const POLL_CMDS: [(&str, &str); 5] = [
    ("AT+CPIN?", "+CPIN:"),
    ("AT+CSQ", "+CSQ:"),
    ("AT+CESQ", "+CESQ:"),
    ("AT+CEREG?", "+CEREG:"),
    ("AT+COPS?", "+COPS:"),
];
pub const POLL_INTERVAL: f64 = 10.0;
/// 供电电压 / 射频温度查询：变化较慢，独立慢速轮询（每 VT_INTERVAL 秒一轮），不占用主轮询节奏。
pub const VT_CMDS: [(&str, &str); 2] = [
    ("AT+CBC", "+CBC:"),
    ("AT+RFTEMPERATURE?", "+RFTEMPERATURE:"),
];
pub const VT_INTERVAL: f64 = 20.0;
/// 连接后先发一次的初始化指令（对齐官方工具：开启带 TAC/小区 ID 的注册主动上报）
pub const INIT_CMDS: [&str; 3] = ["AT+CREG=2", "AT+CGREG=2", "AT+CEREG=2"];
/// 状态栏悬浮详情的补充查询（与官方工具刷新参数对齐：ICCID / 本机号码 / 承载上下文（APN + 完整
/// IPv4/IPv6 + DNS，AT+CGCONTRDP）/ 网络 IP / IMSI / PDP 上下文 / 模块时间 / 扩展网络信息），每 60 秒顺带查询一轮
pub const DETAIL_CMDS: [(&str, &str); 8] = [
    ("AT+ICCID", "+ICCID:"),
    ("AT+CNUM", "+CNUM:"),
    ("AT+CGCONTRDP", "+CGCONTRDP:"),
    ("AT+CGPADDR", "+CGPADDR:"),
    ("AT+CIMI", "+CIMI:"),
    ("AT+CGDCONT?", "+CGDCONT:"),
    ("AT+CCLK?", "+CCLK:"),
    ("AT+EEMGINFO?", "+EEMGINFO:"),
];
pub const DETAIL_INTERVAL: f64 = 60.0;
/// 尚未拿到网络 IP 时的快速重试间隔（模块重启/刚注册后 PDP 激活有延迟）
pub const DETAIL_RETRY_INTERVAL: f64 = 8.0;

/// AT+CESQ 扩展信号质量（3GPP TS 27.007 §8.69）：
/// rxlev 0~63 / ber 0~7 / rscp 0~96 / ecno 0~49 / rsrq 0~34 / rsrp 0~97，99 或 255 表示不可用
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cesq {
    pub rxlev: Option<i32>,
    pub ber: Option<i32>,
    pub rscp: Option<i32>,
    pub ecno: Option<i32>,
    pub rsrq: Option<i32>,
    pub rsrp: Option<i32>,
}

/// 状态栏悬浮信息（标题 + 键值行 + 底部说明）
pub struct StatusTip {
    pub title: String,
    pub rows: Vec<(String, String)>,
    pub note: String,
}

fn act_label(act: i32) -> String {
    let name = match act {
        0 => "GSM",
        1 => "GSM Compact",
        2 => "UTRAN (3G)",
        3 => "GSM w/EGPRS",
        4 => "UTRAN w/HSDPA",
        5 => "UTRAN w/HSUPA",
        6 => "UTRAN w/HSDPA+HSUPA",
        7 => "LTE (4G)",
        8 => "EC-GSM-IoT",
        9 => "LTE-M (eMTC)",
        10 => "NB-IoT",
        11 => "NR (5G)",
        _ => return format!("未知（{}）", act),
    };
    format!("{}（{}）", name, act)
}

/// 提取字符串中所有双引号包裹的字段（如 `+CGPADDR: 1,"10.0.0.1","2409::1"`）。
fn quoted_tokens(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut inside = false;
    for c in s.chars() {
        match c {
            '"' => {
                if inside {
                    out.push(std::mem::take(&mut cur));
                }
                inside = !inside;
            }
            _ => {
                if inside {
                    cur.push(c);
                }
            }
        }
    }
    out
}

/// 在字符串中找出 ICCID：长度 18~22、由数字/字母组成且至少 14 位数字的令牌。
/// 真实模组的 ICCID 可能含字母（如 898604A31925C0037631），不能只取纯数字。
pub fn find_iccid_token(s: &str) -> Option<String> {
    let mut best: Option<String> = None;
    let mut cur = String::new();
    let mut check = |cur: &mut String, best: &mut Option<String>| {
        let len = cur.len();
        let digits = cur.chars().filter(|c| c.is_ascii_digit()).count();
        if (18..=22).contains(&len)
            && digits >= 14
            && cur.chars().all(|c| c.is_ascii_alphanumeric())
        {
            if best.as_ref().map_or(true, |b| len > b.len()) {
                *best = Some(cur.to_ascii_uppercase());
            }
        }
        cur.clear();
    };
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            cur.push(c);
        } else {
            check(&mut cur, &mut best);
        }
    }
    check(&mut cur, &mut best);
    best
}

/// 解析 IPv4（兼容 8 段“地址.掩码”形式，如 10.1.2.3.255.255.255.255）。
fn parse_ipv4_like(s: &str) -> Result<std::net::Ipv4Addr, ()> {
    let s = s.trim().trim_matches('"');
    if let Ok(a) = s.parse::<std::net::Ipv4Addr>() {
        return Ok(a);
    }
    if s.split('.').count() == 8 {
        let first4: Vec<&str> = s.split('.').take(4).collect();
        if let Ok(a) = first4.join(".").parse::<std::net::Ipv4Addr>() {
            return Ok(a);
        }
    }
    Err(())
}

fn parse_ipv6_like(s: &str) -> Option<std::net::Ipv6Addr> {
    let t = s.trim().trim_matches('"');
    let t = t.split('/').next().unwrap_or(t);
    match t.parse::<std::net::Ipv6Addr>() {
        Ok(a) if !a.is_unspecified() && !a.is_loopback() => Some(a),
        _ => None,
    }
}

/// 解析 UNISOC 8910 的 `IPV6:` 字段（AT+CGPADDR / AT+CGDCONT?）：
/// 实测该字段只包含 IPv6 地址的后 64 位接口标识（IID），前 64 位前缀被 `::` 省略，例如
///   `IPV6:::1`                    → IID `::1`（对应完整地址 2409:8d50:fc4:7a4::1）
///   `IPV6:::18F4:CF5F:393A:B953`  → IID `::18f4:cf5f:393a:b953`
///   `IPV6:  ::`（未拨号/未分配）  → None
/// 因此这里不能把 `::1` 当成“未分配/环回地址”而丢弃，它只是接口标识，完整地址由 AT+CGCONTRDP 给出。
fn parse_ipv6_iid(s: &str) -> Option<String> {
    let t = s.trim().trim_matches('"');
    if t.is_empty() {
        return None;
    }
    let a: std::net::Ipv6Addr = t.parse().ok()?;
    if a.is_unspecified() {
        return None;
    }
    Some(a.to_string())
}

/// 解析 AT+CGCONTRDP 的本地地址字段（UNISOC 8910 用“点分字节”把 IPv4 与 IPv6 打包在一起）：
///   "10.4.83.143.36.9.137.80.155.136.4.75.24.244.248.37.158.217.62.50"
///     = IPv4 10.4.83.143 + IPv6 16 字节 24 09 8d 50 9b 88 04 4b 18 f4 f8 25 9e d9 3e 32
///     = 2409:8950:9b88:44b:18f4:f825:9ed9:3e32（实测正常卡返回）
///   仅 16 字节 = 纯 IPv6 上下文；8 字节 = IPv4 + 掩码；4 字节 = 仅 IPv4；IPv6 全 0 视为未分配。
fn decode_cgcontrdp_addr(s: &str) -> (String, String) {
    let raw = s.trim().trim_matches('"');
    let parts: Vec<&str> = raw.split('.').collect();
    let bytes: Option<Vec<u8>> = parts.iter().map(|p| p.trim().parse::<u8>().ok()).collect();
    let Some(b) = bytes else {
        // 非点分字节格式（如标准 "10.1.2.3/24"）：回退到普通地址解析
        let a = raw.split('/').next().unwrap_or(raw).trim();
        if let Ok(v4) = parse_ipv4_like(a) {
            if !v4.is_unspecified() {
                return (v4.to_string(), String::new());
            }
        }
        if let Some(v6) = parse_ipv6_like(a) {
            return (String::new(), v6.to_string());
        }
        return (String::new(), String::new());
    };
    let mut v4 = String::new();
    let mut v6 = String::new();
    let v4_from = |x: &[u8]| -> String {
        if x.len() >= 4 && x[0..4].iter().any(|&v| v != 0) {
            std::net::Ipv4Addr::new(x[0], x[1], x[2], x[3]).to_string()
        } else {
            String::new()
        }
    };
    if b.len() >= 20 {
        v4 = v4_from(&b[0..4]);
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&b[4..20]);
        let a = std::net::Ipv6Addr::from(arr);
        if !a.is_unspecified() {
            v6 = a.to_string();
        }
    } else if b.len() == 16 {
        let mut arr = [0u8; 16];
        arr.copy_from_slice(&b[0..16]);
        let a = std::net::Ipv6Addr::from(arr);
        if !a.is_unspecified() {
            v6 = a.to_string();
        }
    } else {
        v4 = v4_from(&b);
    }
    (v4, v6)
}

/// 从候选字段中提取 IPv4 / 完整 IPv6 / 接口标识（兼容 +CGPADDR 与 +CGDCONT 的两种格式）：
///   "IPV4:10.92.217.162    IPV6:::1"（单字段合并，Air724UG 实测：IPV6 后只有后 64 位 IID）
///   "10.12.34.56","2409:..."（地址分字段，第二字段是完整 IPv6）
/// 返回 (ipv4, ipv6_full, ipv6_iid)
fn extract_ip_pair(cands: &[String]) -> (String, String, String) {
    let mut v4 = String::new();
    let mut v6 = String::new();
    let mut iid = String::new();
    for cand in cands {
        let up = cand.to_uppercase();
        if up.contains("IPV4:") || up.contains("IPV6:") {
            if let Some(pos) = up.find("IPV4:") {
                let after = &cand[pos + 5..];
                let tok = after.split_whitespace().next().unwrap_or("");
                if let Ok(a) = parse_ipv4_like(tok) {
                    if !a.is_unspecified() {
                        v4 = a.to_string();
                    }
                }
            }
            if let Some(pos) = up.find("IPV6:") {
                let after = &cand[pos + 5..];
                let tok = after.split_whitespace().next().unwrap_or("");
                if let Some(i) = parse_ipv6_iid(tok) {
                    iid = i;
                }
            }
            continue;
        }
        let t = cand.trim();
        if t.is_empty() {
            continue;
        }
        if let Ok(a) = parse_ipv4_like(t) {
            if !a.is_unspecified() {
                v4 = a.to_string();
            }
        } else if let Some(a) = parse_ipv6_like(t) {
            v6 = a.to_string();
        }
    }
    (v4, v6, iid)
}

/// 格式化 AT+CCLK? 的模块时间：`26/12/26,21:02:41+32` → `2026-12-26 21:02:41（UTC+08:00）`
/// 时区以 15 分钟为单位（+32 = UTC+8，-20 = UTC-5）。
fn fmt_cclk(s: &str) -> Option<String> {
    let s = s.trim().trim_matches('"');
    let (date, time) = s.split_once(',')?;
    let d: Vec<&str> = date.split('/').collect();
    if d.len() != 3 {
        return None;
    }
    let yy: i32 = d[0].trim().parse().ok()?;
    let mo: u32 = d[1].trim().parse().ok()?;
    let da: u32 = d[2].trim().parse().ok()?;
    let year = if yy < 100 { 2000 + yy } else { yy };
    let time = time.trim();
    if time.len() < 8 || !time.is_char_boundary(8) {
        return None;
    }
    let hms = &time[..8];
    let tz = time[8..].trim();
    let mut out = format!("{:04}-{:02}-{:02} {}", year, mo, da, hms);
    if !tz.is_empty() {
        if let Ok(q) = tz.parse::<i32>() {
            let mins = q * 15;
            let sign = if mins < 0 { '-' } else { '+' };
            let am = mins.abs();
            out.push_str(&format!("（UTC{}{:02}:{:02}）", sign, am / 60, am % 60));
        }
    }
    Some(out)
}

pub fn map_oper(code: &str) -> &str {
    match code {
        "46000" | "46002" | "46004" | "46007" | "46008" => "中国移动",
        "46001" | "46006" | "46009" | "46010" => "中国联通",
        "46003" | "46005" | "46011" | "46012" | "46015" => "中国电信",
        "CHINA MOBILE" | "CMCC" | "CHINA MOBILE COMMUNICATIONS" => "中国移动",
        "CHINA UNICOM" | "UNICOM" | "CHINA UNICOM GSM" => "中国联通",
        "CHINA TELECOM" | "CTCC" | "CHINA TELECOM CORPORATION" => "中国电信",
        _ => code,
    }
}

pub fn fmt_bytes(n: u64) -> String {
    if n < 1024 {
        format!("{} B", n)
    } else if n < 1024 * 1024 {
        format!("{:.1} KB", n as f64 / 1024.0)
    } else {
        format!("{:.2} MB", n as f64 / 1024.0 / 1024.0)
    }
}

pub fn classify_rx(line: &str) -> &'static str {
    let u = line.trim().to_uppercase();
    if u == "OK" {
        return "ok";
    }
    if u == "ERROR"
        || u.starts_with("+CME ERROR")
        || u.starts_with("+CMS ERROR")
        || u == "NO CARRIER"
        || u == "CONNECT FAIL"
    {
        return "err";
    }
    if u.starts_with('+') || u.starts_with("AT") {
        return "resp";
    }
    if ["RDY", "SMS READY", "RING", "CONNECT", "NORMAL POWER DOWN", "UNDER-VOLTAGE WARNNING"]
        .contains(&u.as_str())
    {
        return "resp";
    }
    "rx"
}

pub fn fmt_ts() -> String {
    let now = now_secs();
    let ms = ((now * 1000.0) as i64).rem_euclid(1000);
    let dt = chrono::Local::now();
    format!("{}.{:03}", dt.format("%H:%M:%S"), ms)
}

#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Color32,
    pub fg: Color32,
    pub ts: Color32,
    pub tx: Color32,
    pub rx: Color32,
    pub resp: Color32,
    pub ok: Color32,
    pub err: Color32,
    pub warn: Color32,
    pub note: Color32,
    pub oknote: Color32,
    pub errnote: Color32,
    /// 脚本日志（LuatOS user_log）正文颜色与原始/续行颜色
    pub script: Color32,
    pub script_raw: Color32,
    pub log_border: Color32,
}

pub fn palette(crt: bool) -> Palette {
    if crt {
        Palette {
            bg: Color32::from_rgb(0x02, 0x0B, 0x05),
            fg: Color32::from_rgb(0x3D, 0xFF, 0x7A),
            ts: Color32::from_rgb(0x1C, 0x7A, 0x3F),
            tx: Color32::from_rgb(0x9B, 0xFF, 0xC0),
            rx: Color32::from_rgb(0x3D, 0xFF, 0x7A),
            resp: Color32::from_rgb(0xFF, 0xE4, 0x5C),
            ok: Color32::from_rgb(0x3D, 0xFF, 0x7A),
            err: Color32::from_rgb(0xFF, 0x6B, 0x6B),
            warn: Color32::from_rgb(0xFF, 0xD2, 0x4A),
            note: Color32::from_rgb(0x66, 0xE0, 0xFF),
            oknote: Color32::from_rgb(0x3D, 0xFF, 0x7A),
            errnote: Color32::from_rgb(0xFF, 0x6B, 0x6B),
            script: Color32::from_rgb(0x7C, 0xE8, 0xFF),
            script_raw: Color32::from_rgb(0x4F, 0xB8, 0x9A),
            log_border: Color32::from_rgb(0x0E, 0x3A, 0x1E),
        }
    } else {
        Palette {
            bg: Color32::from_rgb(0xFC, 0xFD, 0xFF),
            fg: Color32::from_rgb(0x1F, 0x24, 0x30),
            ts: Color32::from_rgb(0x8A, 0x93, 0xA6),
            tx: Color32::from_rgb(0x51, 0x5D, 0xD9),
            rx: Color32::from_rgb(0x1F, 0x24, 0x30),
            resp: Color32::from_rgb(0x0F, 0x76, 0x6E),
            ok: Color32::from_rgb(0x08, 0x77, 0x50),
            err: Color32::from_rgb(0xD6, 0x45, 0x45),
            warn: Color32::from_rgb(0xB4, 0x53, 0x09),
            note: Color32::from_rgb(0x51, 0x5D, 0xD9),
            oknote: Color32::from_rgb(0x08, 0x77, 0x50),
            errnote: Color32::from_rgb(0xD6, 0x45, 0x45),
            script: Color32::from_rgb(0x7C, 0x3A, 0xED),
            script_raw: Color32::from_rgb(0x64, 0x74, 0x8B),
            log_border: Color32::from_rgb(0xED, 0xF0, 0xF6),
        }
    }
}

/// 日志行类型（颜色在绘制时按当前主题计算，切换 CRT 主题后历史行也会一起换色）
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LineKind {
    Tx,
    /// 0 普通接收 / 1 OK / 2 ERROR / 3 应答行
    Rx(u8),
    /// 0 普通注释 / 1 成功 / 2 警告 / 3 错误
    Note(u8),
    /// LuatOS 脚本日志（user_log 口）：0 Info(I) / 1 Warn(W) / 2 Error(E) / 3 Debug(D/V) / 4 续行或原始行
    Script(u8),
}

/// 单行实时数据（紧凑存储：不再保存颜色分段，绘制可见行时再生成，可长期保留全部内容不丢失）
pub struct AtLogLine {
    pub ts: Box<str>,
    pub kind: LineKind,
    pub text: Box<str>,
    /// 折行缓存：上次计算时的列宽 / 是否显示时间戳 / 视觉行数
    pub cached_cols: usize,
    pub cached_rows: usize,
    pub cached_ts: bool,
}

impl AtLogLine {
    pub fn new(ts: String, kind: LineKind, text: String) -> Self {
        AtLogLine {
            ts: ts.into_boxed_str(),
            kind,
            text: text.into_boxed_str(),
            cached_cols: 0,
            cached_rows: 0,
            cached_ts: false,
        }
    }
    /// 正文起始列：时间戳(14 列，可选) + 固定 5 列前缀
    pub fn msg_col(&self, chip_ts: bool) -> usize {
        let base = if matches!(self.kind, LineKind::Script(_)) {
            6
        } else {
            5
        };
        if chip_ts {
            14 + base
        } else {
            base
        }
    }
    /// 生成用于绘制的带颜色分段（仅可见行调用）
    fn segs(&self, chip_ts: bool, pal: &Palette) -> Vec<(String, Color32)> {
        let mut v: Vec<(String, Color32)> = Vec::with_capacity(3);
        if chip_ts {
            v.push((format!("{}  ", self.ts), pal.ts));
        }
        match self.kind {
            LineKind::Tx => {
                v.push(("TX → ".to_string(), pal.tx));
                v.push((self.text.to_string(), pal.tx));
            }
            LineKind::Rx(k) => {
                let color = match k {
                    1 => pal.ok,
                    2 => pal.err,
                    3 => pal.resp,
                    _ => pal.rx,
                };
                v.push(("RX ← ".to_string(), pal.ts));
                v.push((self.text.to_string(), color));
            }
            LineKind::Note(l) => {
                let color = match l {
                    1 => pal.oknote,
                    2 => pal.warn,
                    3 => pal.errnote,
                    _ => pal.note,
                };
                v.push(("──   ".to_string(), color));
                v.push((format!("{} ──", self.text), color));
            }
            LineKind::Script(l) => {
                let color = match l {
                    1 => pal.warn,
                    2 => pal.err,
                    3 => pal.script_raw,
                    4 => pal.script_raw,
                    _ => pal.script,
                };
                v.push(("LOG ← ".to_string(), pal.ts));
                v.push((self.text.to_string(), color));
            }
        }
        v
    }
    /// 纯文本形式（复制全部 / 保存日志 / 落盘日志用，始终带时间戳）
    pub fn plain(&self) -> String {
        match self.kind {
            LineKind::Tx => format!("{}  TX → {}", self.ts, self.text),
            LineKind::Rx(_) => format!("{}  RX ← {}", self.ts, self.text),
            LineKind::Note(_) => format!("{}  ── {} ──", self.ts, self.text),
            LineKind::Script(_) => format!("{}  LOG ← {}", self.ts, self.text),
        }
    }
}

pub enum PausedChunk {
    Rx(String),
    Tx(String),
    Note(String, String),
    Script(String),
}

pub struct AtPanel {
    pub term: AtTerminal,
    pub ports: Vec<AtPortInfo>,
    pub sel: Option<usize>,
    pub state: String,
    pub fw: String,
    pub stats: [(&'static str, String, Color32); 4],
    pub baud_idx: usize,
    pub eol_idx: usize,
    pub chip_ts: bool,
    pub chip_tx: bool,
    /// 是否显示 LuatOS 脚本日志（user_log 口）
    pub chip_script: bool,
    pub chip_scroll: bool,
    pub chip_poll: bool,
    pub chip_crt: bool,
    pub lines: VecDeque<AtLogLine>,
    pub rx_buf: String,
    pub rx_last: f64,
    /// 脚本日志（user_log 口）行缓冲与最近到达时间
    pub script_buf: String,
    pub script_last: f64,
    pub paused: bool,
    pub paused_chunks: VecDeque<PausedChunk>,
    pub rx_bytes: u64,
    pub tx_bytes: u64,
    pub history: Vec<String>,
    pub hist_pos: i32,
    pub hist_draft: String,
    pub input: String,
    pub creg: Option<i32>,
    pub cereg: Option<i32>,
    pub poll_idx: usize,
    pub poll_next: f64,
    pub poll_inflight: Option<(String, String, f64)>,
    pub last_user_tx: f64,
    pub log_fh: Option<File>,
    pub log_broken: bool,
    pub log_dirty: bool,
    pub log_last_flush: f64,
    pub demo: bool,
    pub resume: Option<(String, u32, bool)>,
    // ---- 状态栏悬浮详情（None = 尚未查询，Some("") = 已查询但未获取到）
    pub det_cpin: Option<String>,
    pub det_iccid: Option<String>,
    pub det_phone: Option<String>,
    pub det_imsi: Option<String>,
    pub det_ipv4: Option<String>,
    pub det_ipv6: Option<String>,
    /// AT+CGPADDR / AT+CGDCONT? 的 IPV6 字段在 UNISOC 8910 上只返回 IPv6 地址的后 64 位接口标识
    /// （格式 `IPV6:::1` / `IPV6:::18F4:CF5F:393A:B953`，前 64 位前缀被 `::` 省略）；
    /// 完整 IPv6 地址由 AT+CGCONTRDP 的本地地址字段（点分字节打包 IPv4+IPv6）提供。
    pub det_ipv6_iid: Option<String>,
    /// AT+CGCONTRDP 返回的 DNS 服务器
    pub det_dns: Option<String>,
    pub det_tac: Option<String>,
    pub det_ci: Option<String>,
    pub det_act: Option<i32>,
    pub det_cops_mode: Option<i32>,
    pub det_cops_fmt: Option<i32>,
    pub det_cops_act: Option<i32>,
    pub det_cops_raw: String,
    pub det_oper_raw: String,
    pub det_csq_rssi: Option<i32>,
    pub det_csq_ber: Option<i32>,
    pub det_csq_dbm: Option<i32>,
    /// AT+CESQ 扩展信号（LTE RSRQ / RSRP 等）
    pub det_cesq: Option<Cesq>,
    pub det_cesq_raw: String,
    /// AT+RFTEMPERATURE? 射频温度（℃）
    pub det_temp: Option<f32>,
    /// AT+CBC 供电电压（mV）
    pub det_vbat_mv: Option<u32>,
    /// AT+CBC 电池电量百分比与充电状态（<bcs>,<bcl>）
    pub det_bat_pct: Option<u32>,
    pub det_bat_bcs: Option<u32>,
    /// AT+EEMGINFO? 扩展信息（原样显示）
    pub det_eem_raw: String,
    /// AT+CGDCONT? / *CGEV 上报的 APN
    pub det_apn: Option<String>,
    /// AT+CCLK? 模块时间（格式化后）与原始返回
    pub det_cclk: Option<String>,
    pub det_cclk_raw: String,
    pub det_poll_next: f64,
    pub det_idx: usize,
    /// 电压 / 温度慢速轮询（AT+CBC / AT+RFTEMPERATURE?）
    pub vt_poll_next: f64,
    pub vt_idx: usize,
    /// 连接后初始化指令（INIT_CMDS）的发送进度
    pub init_idx: usize,
    // UI 交互标志
    pub focus_input: bool,
    pub open_quick: bool,
    pub want_save_log: bool,
    pub quick_btn_rect: Option<Rect>,
}

impl AtPanel {
    pub fn new(term: AtTerminal, demo: bool) -> Self {
        AtPanel {
            term,
            ports: Vec::new(),
            sel: None,
            state: "idle".to_string(),
            fw: String::new(),
            stats: [
                ("sim", "—".to_string(), DIM),
                ("sig", "—".to_string(), DIM),
                ("reg", "—".to_string(), DIM),
                ("oper", "—".to_string(), DIM),
            ],
            baud_idx: 4, // 115200
            eol_idx: 0,
            chip_ts: true,
            chip_tx: true,
            chip_script: true,
            chip_scroll: true,
            chip_poll: true,
            chip_crt: false,
            lines: VecDeque::new(),
            rx_buf: String::new(),
            rx_last: 0.0,
            script_buf: String::new(),
            script_last: 0.0,
            paused: false,
            paused_chunks: VecDeque::new(),
            rx_bytes: 0,
            tx_bytes: 0,
            history: Vec::new(),
            hist_pos: -1,
            hist_draft: String::new(),
            input: String::new(),
            creg: None,
            cereg: None,
            poll_idx: 0,
            poll_next: 0.0,
            poll_inflight: None,
            last_user_tx: 0.0,
            log_fh: None,
            log_broken: false,
            log_dirty: false,
            log_last_flush: 0.0,
            demo,
            resume: None,
            det_cpin: None,
            det_iccid: None,
            det_phone: None,
            det_imsi: None,
            det_ipv4: None,
            det_ipv6: None,
            det_ipv6_iid: None,
            det_dns: None,
            det_tac: None,
            det_ci: None,
            det_act: None,
            det_cops_mode: None,
            det_cops_fmt: None,
            det_cops_act: None,
            det_cops_raw: String::new(),
            det_oper_raw: String::new(),
            det_csq_rssi: None,
            det_csq_ber: None,
            det_csq_dbm: None,
            det_cesq: None,
            det_cesq_raw: String::new(),
            det_temp: None,
            det_vbat_mv: None,
            det_bat_pct: None,
            det_bat_bcs: None,
            det_eem_raw: String::new(),
            det_apn: None,
            det_cclk: None,
            det_cclk_raw: String::new(),
            det_poll_next: 0.0,
            det_idx: 0,
            vt_poll_next: 0.0,
            vt_idx: 0,
            init_idx: 0,
            focus_input: false,
            open_quick: false,
            want_save_log: false,
            quick_btn_rect: None,
        }
    }

    pub fn baud(&self) -> u32 {
        BAUDS[self.baud_idx.min(BAUDS.len() - 1)].parse().unwrap_or(115200)
    }

    pub fn eol(&self) -> &'static str {
        EOLS[self.eol_idx.min(EOLS.len() - 1)].1
    }

    pub fn selected_port(&self) -> Option<&AtPortInfo> {
        self.sel.and_then(|i| self.ports.get(i))
    }

    pub fn selected_device(&self) -> Option<String> {
        self.selected_port().map(|p| p.device.clone())
    }

    pub fn select_device(&mut self, device: &str) -> bool {
        for (i, p) in self.ports.iter().enumerate() {
            if p.device == device {
                self.sel = Some(i);
                return true;
            }
        }
        false
    }

    pub fn is_idle(&self) -> bool {
        self.state == "idle"
    }

    pub fn stat(&self, key: &str) -> (String, Color32) {
        for (k, t, c) in &self.stats {
            if *k == key {
                return (t.clone(), *c);
            }
        }
        ("—".to_string(), DIM)
    }

    fn set_stat(&mut self, key: &str, text: &str, color: Color32) {
        for (k, t, c) in self.stats.iter_mut() {
            if *k == key {
                if *t != text || *c != color {
                    *t = text.to_string();
                    *c = color;
                }
                return;
            }
        }
    }

    fn reset_status(&mut self) {
        self.creg = None;
        self.cereg = None;
        self.det_cpin = None;
        self.det_iccid = None;
        self.det_phone = None;
        self.det_imsi = None;
        self.det_ipv4 = None;
        self.det_ipv6 = None;
        self.det_ipv6_iid = None;
        self.det_dns = None;
        self.det_tac = None;
        self.det_ci = None;
        self.det_act = None;
        self.det_cops_mode = None;
        self.det_cops_fmt = None;
        self.det_cops_act = None;
        self.det_cops_raw.clear();
        self.det_oper_raw.clear();
        self.det_csq_rssi = None;
        self.det_csq_ber = None;
        self.det_csq_dbm = None;
        self.det_cesq = None;
        self.det_cesq_raw.clear();
        self.det_temp = None;
        self.det_vbat_mv = None;
        self.det_bat_pct = None;
        self.det_bat_bcs = None;
        self.det_eem_raw.clear();
        self.det_apn = None;
        self.det_cclk = None;
        self.det_cclk_raw.clear();
        self.det_idx = 0;
        self.vt_idx = 0;
        for (_, t, c) in self.stats.iter_mut() {
            *t = "—".to_string();
            *c = DIM;
        }
    }

    pub fn refresh_ports(&mut self, init_port: Option<&str>) {
        let prev = self.selected_device();
        let ports = list_serial_ports(self.demo);
        let labels: Vec<String> = ports.iter().map(|p| p.label.clone()).collect();
        self.ports = ports;
        let mut target: Option<String> = None;
        if let Some(ip) = init_port {
            if let Some(p) = self
                .ports
                .iter()
                .find(|p| p.device.eq_ignore_ascii_case(ip))
            {
                target = Some(p.device.clone());
            }
        }
        if target.is_none() {
            if let Some(prev) = &prev {
                if self.ports.iter().any(|p| &p.device == prev) {
                    target = Some(prev.clone());
                }
            }
        }
        if target.is_none() && self.demo && self.ports.iter().any(|p| p.kind == PortKind::Demo) {
            target = Some(DEMO_DEVICE.to_string());
        }
        if target.is_none() {
            if let Some(p) = self.ports.iter().find(|p| p.kind == PortKind::At) {
                target = Some(p.device.clone());
            } else if let Some(p) = self.ports.first() {
                target = Some(p.device.clone());
            }
        }
        match target {
            Some(dev) => {
                if !self.select_device(&dev) {
                    self.sel = if labels.is_empty() { None } else { Some(0) };
                }
            }
            None => self.sel = None,
        }
    }

    /// 静默刷新串口列表（设备列表没变就不动当前选择）。使用后台缓存，不阻塞界面。
    pub fn auto_refresh(&mut self) {
        let ports = list_serial_ports_cached(self.demo);
        let same = ports.len() == self.ports.len()
            && ports
                .iter()
                .zip(self.ports.iter())
                .all(|(a, b)| a.device == b.device && a.label == b.label && a.kind == b.kind);
        if same {
            return;
        }
        let prev = self.selected_device();
        self.ports = ports;
        let mut target: Option<String> = None;
        if let Some(prev) = &prev {
            if self.ports.iter().any(|p| &p.device == prev) {
                target = Some(prev.clone());
            }
        }
        if target.is_none() && self.demo && self.ports.iter().any(|p| p.kind == PortKind::Demo) {
            target = Some(DEMO_DEVICE.to_string());
        }
        if target.is_none() {
            if let Some(p) = self.ports.iter().find(|p| p.kind == PortKind::At) {
                target = Some(p.device.clone());
            } else if let Some(p) = self.ports.first() {
                target = Some(p.device.clone());
            }
        }
        if let Some(dev) = target {
            self.select_device(&dev);
        } else {
            self.sel = None;
        }
    }

    // ------------------------------------------------------------------ 状态机
    fn set_state(&mut self, state: &str, _text: &str, device: Option<&str>) {
        let state = if state == "disconnected" { "idle" } else { state };
        let prev = self.state.clone();
        self.state = state.to_string();
        if state == "idle" && matches!(prev.as_str(), "connected" | "connecting" | "reconnecting")
        {
            self.reset_status();
            self.fw.clear();
        }
        if state == "connected" {
            self.poll_idx = 0;
            self.poll_next = now_secs() + 0.3;
            self.poll_inflight = None;
            self.init_idx = 0;
            self.det_idx = 0;
            self.det_poll_next = now_secs() + 0.8;
            self.vt_idx = 0;
            self.vt_poll_next = now_secs() + 0.5;
            self.focus_input = true;
        } else if state == "idle" {
            self.poll_inflight = None;
            self.det_idx = 0;
            self.vt_idx = 0;
            self.init_idx = 0;
        }
        if let Some(dev) = device {
            if !dev.is_empty() && self.selected_device().as_deref() != Some(dev) {
                if !self.select_device(dev) {
                    self.refresh_ports(None);
                    self.select_device(dev);
                }
            }
        }
    }

    fn toggle_conn(&mut self) {
        if self.state != "idle" {
            self.set_state("idle", "正在断开 …", None);
            self.term.disconnect(false);
            return;
        }
        let Some(p) = self.selected_port().cloned() else {
            self.emit_note("warn", "未检测到串口：请插入模块 USB 后点「刷新」");
            return;
        };
        let baud = self.baud();
        self.reset_status();
        self.fw.clear();
        self.set_state("connecting", &format!("正在连接 {} …", p.device), Some(&p.device));
        self.term.connect(&p.device, baud, p.kind == PortKind::Demo);
    }

    /// 演示模式启动时自动连接虚拟模块（等同用户手动点「连接」）。
    pub fn set_state_for_demo_connect(&mut self, device: &str, baud: u32) {
        self.reset_status();
        self.fw.clear();
        self.set_state("connecting", &format!("正在连接 {} …", device), Some(device));
        self.term.connect(device, baud, true);
    }

    pub fn release_for_flasher(&mut self) -> bool {
        if self.state == "idle" {
            return false;
        }
        let dev = {
            let d = self.term.device();
            if d.is_empty() {
                self.selected_device().unwrap_or_default()
            } else {
                d
            }
        };
        let demo = dev == DEMO_DEVICE
            || self
                .ports
                .iter()
                .any(|p| p.kind == PortKind::Demo && p.device == dev);
        // 若当前选中的不是 AT 口（例如模块重启瞬间串口列表里只剩下载口），
        // 不记住该端口，刷机结束后由 resume_after_flasher 自动选回 AT 口
        let is_at_like = demo
            || self
                .ports
                .iter()
                .any(|p| p.device == dev && matches!(p.kind, PortKind::At | PortKind::Demo));
        let dev = if is_at_like { dev } else { String::new() };
        let baud = self.baud();
        self.resume = Some((dev, baud, demo));
        self.emit_note("warn", "刷机工具需要占用串口，AT 终端已暂时断开；结束后自动重连");
        self.set_state("idle", "已暂时断开", None);
        self.term.disconnect(true);
        true
    }

    pub fn resume_after_flasher(&mut self) {
        let Some((mut dev, baud, mut demo)) = self.resume.take() else {
            return;
        };
        self.refresh_ports(None);
        if !(!dev.is_empty() && self.select_device(&dev)) {
            let ats: Vec<AtPortInfo> = self
                .ports
                .iter()
                .filter(|p| p.kind == PortKind::At || (demo && p.kind == PortKind::Demo))
                .cloned()
                .collect();
            if ats.is_empty() {
                self.emit_note(
                    "warn",
                    &format!("未找到可重连的串口（{}），请插入模块后点「刷新」", dev),
                );
                return;
            }
            dev = ats[0].device.clone();
            self.select_device(&dev);
            demo = ats[0].kind == PortKind::Demo;
        }
        self.reset_status();
        self.fw.clear();
        self.set_state("connecting", &format!("正在重连 {} …", dev), Some(&dev));
        self.emit_note("info", &format!("刷机工具已释放串口，AT 终端自动重连 {} …", dev));
        self.term.connect(&dev, baud, demo);
    }

    pub fn shutdown(&mut self) {
        self.term.disconnect(true);
        if let Some(fh) = self.log_fh.as_mut() {
            let _ = fh.flush();
        }
        self.log_fh = None;
    }

    // ------------------------------------------------------------------ 事件
    pub fn handle_event(&mut self, ev: AtEvent) {
        match ev {
            AtEvent::Rx { text, nbytes } => {
                self.rx_bytes += nbytes as u64;
                if self.paused {
                    // 暂停期间不丢内容：全部缓存，点「继续」后按顺序补齐
                    self.paused_chunks.push_back(PausedChunk::Rx(text));
                    return;
                }
                self.rx_buf.push_str(&text);
                self.rx_last = now_secs();
                self.drain_rx_lines();
            }
            AtEvent::Tx { text, nbytes } => {
                self.tx_bytes += nbytes as u64;
                if self.paused {
                    self.paused_chunks.push_back(PausedChunk::Tx(text));
                    return;
                }
                if !self.chip_tx {
                    return;
                }
                self.emit_tx_line(&text);
            }
            AtEvent::Note { level, text } => {
                if self.paused {
                    self.paused_chunks.push_back(PausedChunk::Note(level, text));
                } else {
                    self.emit_note(&level, &text);
                }
            }
            AtEvent::Script { text } => {
                if self.paused {
                    // 暂停期间同样缓存脚本日志，继续后按顺序补齐
                    self.paused_chunks.push_back(PausedChunk::Script(text));
                    return;
                }
                if !self.chip_script {
                    return;
                }
                self.script_buf.push_str(&text);
                self.script_last = now_secs();
                self.drain_script_lines();
            }
            AtEvent::State { state, text, device } => {
                self.set_state(&state, &text, device.as_deref());
            }
        }
    }

    pub fn tick(&mut self, now: f64) {
        if !self.rx_buf.is_empty() && !self.paused && (now - self.rx_last) > 0.12 {
            let line = std::mem::take(&mut self.rx_buf);
            self.process_rx_line(&line);
        }
        if !self.script_buf.is_empty() && !self.paused && (now - self.script_last) > 0.12 {
            // 脚本日志口可能输出不带换行的残行（如仅 "\r" 进度提示），超时后也直接显示
            let line = std::mem::take(&mut self.script_buf);
            self.process_script_line(&line);
        }
        self.poll_status_tick(now);
        if self.log_dirty && self.log_fh.is_some() && now - self.log_last_flush > 0.4 {
            if let Some(fh) = self.log_fh.as_mut() {
                let _ = fh.flush();
            }
            self.log_dirty = false;
            self.log_last_flush = now;
        }
    }

    /// 从接收缓冲中切出全部完整行并逐行处理（单次扫描，避免大块数据反复 drain 造成卡顿）。
    fn drain_rx_lines(&mut self) {
        if self.rx_buf.is_empty() {
            return;
        }
        let buf = std::mem::take(&mut self.rx_buf);
        let mut rest = buf.as_str();
        while let Some(pos) = rest.find('\n') {
            let line = &rest[..pos];
            self.process_rx_line(line);
            rest = &rest[pos + 1..];
        }
        if !rest.is_empty() {
            self.rx_buf.push_str(rest);
        }
    }

    /// 完整数据流：所有收到的行都原样显示（不再吞掉回显 / 轮询应答），
    /// 仅跳过纯空行；状态解析与轮询节奏观察在显示前完成。
    fn process_rx_line(&mut self, raw: &str) {
        let cleaned = strip_ansi(raw);
        let line = cleaned.trim_end();
        if line.trim().is_empty() {
            return;
        }
        let probe = line.trim();
        self.parse_status(probe);
        self.poll_observe(probe);
        self.emit_rx_line(line);
    }

    /// 从脚本日志缓冲中切出完整行并显示（脚本日志不参与 AT 状态解析，避免污染 AT 状态栏）。
    fn drain_script_lines(&mut self) {
        if self.script_buf.is_empty() {
            return;
        }
        let buf = std::mem::take(&mut self.script_buf);
        let mut rest = buf.as_str();
        while let Some(pos) = rest.find('\n') {
            let line = &rest[..pos];
            self.process_script_line(line);
            rest = &rest[pos + 1..];
        }
        if !rest.is_empty() {
            self.script_buf.push_str(rest);
        }
    }

    /// 单行脚本日志：去掉 ANSI 与行尾空白，跳过纯空行。
    fn process_script_line(&mut self, raw: &str) {
        let cleaned = strip_ansi(raw);
        let line = cleaned.trim_end();
        if line.trim().is_empty() {
            return;
        }
        self.emit_script_line(line);
    }

    /// 按 LuatOS 日志级别前缀分类显示：`[I]-` 信息 / `[W]-` 警告 / `[E]-` 错误 / `[D]-`·`[V]-` 调试 / 其余为续行或原始输出。
    fn emit_script_line(&mut self, line: &str) {
        let t = line.trim_start();
        let lvl = if t.starts_with("[W]-") {
            1
        } else if t.starts_with("[E]-") {
            2
        } else if t.starts_with("[D]-") || t.starts_with("[V]-") {
            3
        } else if t.starts_with("[I]-") {
            0
        } else {
            4
        };
        self.push_line(LineKind::Script(lvl), line.to_string());
    }

    fn parse_status(&mut self, s: &str) {
        let low = s.to_lowercase();
        if low.starts_with("+cgmr:") {
            let v = s[6..].trim().to_string();
            self.set_fw(&v);
            return;
        }
        if s.starts_with("LuatOS-Air") {
            self.set_fw(s);
            return;
        }
        if low.starts_with("+cpin:") {
            let raw = s[6..].trim();
            let v = raw.to_uppercase();
            self.det_cpin = Some(raw.to_string());
            if v == "READY" {
                self.set_stat("sim", "就绪", GREEN);
            } else if v.contains("NOT INSERTED") {
                self.set_stat("sim", "未插卡", RED);
                // 卡被拔出：清空卡相关信息，避免悬浮信息显示过期数据
                self.det_iccid = Some(String::new());
                self.det_phone = Some(String::new());
                self.det_imsi = Some(String::new());
                self.det_ipv4 = Some(String::new());
                self.det_ipv6 = Some(String::new());
                self.det_ipv6_iid = None;
                self.det_dns = None;
                self.det_apn = None;
            } else if v.contains("SIM PIN") || v.contains("SIM PUK") {
                self.set_stat("sim", "需要 PIN", AMBER);
            } else if v.contains("NOT READY") {
                self.set_stat("sim", "未就绪", AMBER);
            } else {
                let short: String = raw.chars().take(12).collect();
                self.set_stat("sim", &short, AMBER);
            }
            return;
        }
        // ---- 悬浮详情：ICCID（AT+CCID / AT*I / AT+ICCID 都可能带回）
        if low.starts_with("+ccid:") || low.starts_with("+iccid:") || low.starts_with("iccid:") {
            let rest = match s.find(':') {
                Some(i) => &s[i + 1..],
                None => s,
            };
            self.det_iccid = Some(find_iccid_token(rest).unwrap_or_default());
            return;
        }
        {
            let t = s.trim();
            if (18..=22).contains(&t.len())
                && t.chars().all(|c| c.is_ascii_alphanumeric())
                && t.chars().filter(|c| c.is_ascii_digit()).count() >= 14
            {
                self.det_iccid = Some(t.to_ascii_uppercase());
                return;
            }
        }
        // ---- 悬浮详情：IMSI（AT+CIMI 返回 15 位数字，或带 +CIMI: 前缀）
        if low.starts_with("+cimi:") {
            let rest = &s[6..];
            let digits: String = rest.chars().filter(|c| c.is_ascii_digit()).collect();
            self.det_imsi = Some(if digits.len() == 15 { digits } else { String::new() });
            return;
        }
        {
            let t = s.trim();
            let asking_cimi = matches!(
                &self.poll_inflight,
                Some((c, _, _)) if c == "AT+CIMI"
            );
            if asking_cimi
                && t.len() == 15
                && t.chars().all(|c| c.is_ascii_digit())
            {
                self.det_imsi = Some(t.to_string());
                return;
            }
        }
        // ---- 悬浮详情：本机号码（AT+CNUM，SIM 卡未写入号码时为空）
        if low.starts_with("+cnum:") {
            let rest = &s[6..];
            let q = quoted_tokens(rest);
            let num = if q.len() >= 2 {
                q[1].trim().to_string()
            } else {
                // 兼容不带引号的返回：+CNUM: ,13800138000,129
                let parts: Vec<&str> = rest.split(',').collect();
                if parts.len() >= 2 {
                    parts[1].trim().trim_matches('"').to_string()
                } else {
                    String::new()
                }
            };
            self.det_phone = Some(num);
            return;
        }
        // ---- 悬浮详情：网络 IP 地址（AT+CGPADDR）
        // 兼容两种真实返回：
        //   +CGPADDR: 1,"10.12.34.56","2409:..."            （地址分字段，第二字段为完整 IPv6）
        //   +CGPADDR: 5,"IPV4:10.92.217.162    IPV6:::1"    （合并在一个字段，Air724UG 实测格式；
        //                                                     IPV6 后只有后 64 位接口标识 IID，不是完整地址）
        if low.starts_with("+cgpaddr:") {
            let rest = &s[9..];
            let mut cands = quoted_tokens(rest);
            for part in rest.split(',') {
                let t = part.trim().trim_matches('"').trim();
                if !t.is_empty() {
                    cands.push(t.to_string());
                }
            }
            let (v4, v6, iid) = extract_ip_pair(&cands);
            if !v4.is_empty() {
                self.det_ipv4 = Some(v4);
            } else if self.det_ipv4.is_none() {
                self.det_ipv4 = Some(String::new());
            }
            // CGPADDR 的 IPV6 字段只有 IID：完整地址保留 AT+CGCONTRDP 的解析结果，不被覆盖
            if !v6.is_empty() {
                self.det_ipv6 = Some(v6);
            }
            self.det_ipv6_iid = if iid.is_empty() { None } else { Some(iid) };
            return;
        }
        // ---- 悬浮详情：PDP 上下文（AT+CGDCONT? 返回：cid,"PDP_type","APN","address",...）
        // 官方工具用它在 PDP 激活时同时拿到 APN 与真实 IPv4 / IPv6：
        //   +CGDCONT: 5,"IPV4V6","cmiot","IPV4:10.129.131.34    IPV6:::18F4:CF5F:393A:B953",0,0
        // 注意：这里的 IPV6 字段同样只有后 64 位接口标识（IID），完整 IPv6 地址以 AT+CGCONTRDP 为准。
        if low.starts_with("+cgdcont:") {
            let rest = &s[9..];
            // 去掉前面的 cid（不带引号），剩余引号字段为：<PDP_type>,"<APN>","<address>",...
            let body = rest.split_once(',').map(|(_, b)| b).unwrap_or(rest);
            let toks = quoted_tokens(body);
            let apn = toks.get(1).map(|x| x.trim().to_string()).unwrap_or_default();
            let cands: Vec<String> = toks.iter().skip(2).cloned().collect();
            let (v4, v6, iid) = extract_ip_pair(&cands);
            if !v4.is_empty() {
                self.det_ipv4 = Some(v4);
            }
            if !v6.is_empty() {
                self.det_ipv6 = Some(v6);
            }
            self.det_ipv6_iid = if iid.is_empty() { None } else { Some(iid) };
            if !apn.is_empty() {
                self.det_apn = Some(apn);
            }
            return;
        }
        // ---- 悬浮详情：PDP 激活主动上报 *CGEV: ACT,<cid>,"<APN>","<IP>"（即时更新 APN / IP）
        if low.starts_with("*cgev:") {
            let rest = s[6..].trim();
            if rest.to_uppercase().starts_with("ACT") {
                let toks = quoted_tokens(rest);
                if let Some(apn) = toks.get(0) {
                    let apn = apn.trim();
                    if !apn.is_empty() {
                        self.det_apn = Some(apn.to_string());
                    }
                }
                if let Some(addr) = toks.get(1) {
                    let addr = addr.trim();
                    if let Ok(v4) = parse_ipv4_like(addr) {
                        if !v4.is_unspecified() {
                            self.det_ipv4 = Some(v4.to_string());
                        }
                    } else if let Some(v6) = parse_ipv6_like(addr) {
                        self.det_ipv6 = Some(v6.to_string());
                    }
                }
            }
            return;
        }
        // ---- 悬浮详情：承载上下文（AT+CGCONTRDP）——完整 IPv4 / IPv6 与 DNS 的可靠来源
        // UNISOC 8910 实测返回（正常卡，APN CMIOT，双栈）：
        //   +CGCONTRDP: 5,7,"CMIOT.MNC002.MCC460.GPRS","10.4.83.143.36.9.137.80.155.136.4.75.24.244.248.37.158.217.62.50","0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0",,"36.158.169.100","36.158.151.124"
        // 引号字段依次为：<APN>、<本地地址(点分字节：IPv4+IPv6)>、<网关>、<DNS1>、<DNS2>
        if low.starts_with("+cgcontrdp:") {
            let rest = &s[11..];
            let toks = quoted_tokens(rest);
            if let Some(apn) = toks.get(0) {
                let apn = apn.trim();
                if !apn.is_empty() {
                    self.det_apn = Some(apn.to_string());
                }
            }
            if let Some(local) = toks.get(1) {
                let (v4, v6) = decode_cgcontrdp_addr(local.trim());
                self.det_ipv4 = Some(v4);
                self.det_ipv6 = Some(v6);
            }
            let mut dns: Vec<String> = Vec::new();
            for t in toks.iter().skip(3) {
                let t = t.trim();
                if !t.is_empty() && t != "0.0.0.0" && t != "::" && !dns.iter().any(|x| x == t) {
                    dns.push(t.to_string());
                }
            }
            if !dns.is_empty() {
                self.det_dns = Some(dns.join(" / "));
            }
            return;
        }
        if low.starts_with("+csq:") {
            let rest = s[5..].trim_start();
            let d1: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            let after = &rest[d1.len()..];
            let after = after.trim_start();
            if let Some(rest2) = after.strip_prefix(',') {
                let d2: String = rest2
                    .trim_start()
                    .chars()
                    .take_while(|c| c.is_ascii_digit())
                    .collect();
                if !d1.is_empty() && !d2.is_empty() {
                    let rssi: i32 = d1.parse().unwrap_or(99);
                    self.det_csq_rssi = Some(rssi);
                    self.det_csq_ber = d2.parse::<i32>().ok();
                    if rssi == 0 || rssi == 99 {
                        self.det_csq_dbm = None;
                        self.set_stat("sig", "无信号", DIM);
                    } else {
                        let dbm = -113 + 2 * rssi;
                        self.det_csq_dbm = Some(dbm);
                        self.set_stat(
                            "sig",
                            &format!("{}（{} dBm）", rssi, dbm),
                            if rssi >= 12 { GREEN } else { AMBER },
                        );
                    }
                    return;
                }
            }
        }
        // ---- 扩展信号（AT+CESQ）：+CESQ: <rxlev>,<ber>,<rscp>,<ecno>,<rsrq>,<rsrp>
        if low.starts_with("+cesq:") {
            let rest = s[6..].trim();
            let vals: Vec<Option<i32>> = rest
                .split(',')
                .map(|x| x.trim().parse::<i32>().ok())
                .collect();
            if vals.len() >= 6 {
                self.det_cesq = Some(Cesq {
                    rxlev: vals[0],
                    ber: vals[1],
                    rscp: vals[2],
                    ecno: vals[3],
                    rsrq: vals[4],
                    rsrp: vals[5],
                });
                self.det_cesq_raw = s.trim().to_string();
            }
            return;
        }
        // ---- 电池 / 供电（AT+CBC）：+CBC: <bcs>,<bcl>,<voltage(mV)>，如 +CBC: 1,65,3871
        if low.starts_with("+cbc:") {
            let rest = s[4..].trim(); // s[4..] 从 ':' 之后? "+CBC:" 长度为 5
            let rest = rest.strip_prefix(':').unwrap_or(rest).trim();
            let vals: Vec<u32> = rest
                .split(',')
                .filter_map(|x| {
                    let t = x.trim();
                    if t.is_empty() {
                        None
                    } else {
                        t.parse::<u32>().ok()
                    }
                })
                .collect();
            if vals.len() >= 2 {
                self.det_bat_bcs = Some(vals[0]);
                self.det_bat_pct = Some(vals[1]);
            }
            if vals.len() >= 3 && vals[2] > 0 {
                self.det_vbat_mv = Some(vals[2]);
            }
            return;
        }
        // ---- 射频温度（AT+RFTEMPERATURE?）：+RFTEMPERATURE: 17.85
        if low.starts_with("+rftemperature:") {
            let rest = s[15..].trim();
            let tok = rest
                .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == '+'))
                .find(|t| !t.is_empty());
            self.det_temp = tok.and_then(|t| t.parse::<f32>().ok());
            return;
        }
        // ---- 扩展信息（AT+EEMGINFO?）：+EEMGINFO: 3, 2（原样保存显示）
        if low.starts_with("+eemginfo:") {
            let rest = s[10..].trim();
            if !rest.is_empty() {
                self.det_eem_raw = rest.to_string();
            }
            return;
        }
        // ---- 模块时间（AT+CCLK?）：+CCLK: "26/12/26,21:02:41+32"
        if low.starts_with("+cclk:") {
            let rest = s[6..].trim().trim_matches('"');
            if let Some(fmt) = fmt_cclk(rest) {
                self.det_cclk = Some(fmt);
                self.det_cclk_raw = rest.to_string();
            }
            return;
        }
        if low.starts_with("+cereg:") || low.starts_with("+creg:") {
            let is_cereg = low.starts_with("+cereg:");
            let off = if is_cereg { 7 } else { 6 };
            let rest = s[off..].trim();
            // 两种格式都要兼容：
            //   查询应答：+CEREG: <n>,<stat>[,"<tac>","<ci>",<act>]
            //   主动上报 URC：+CEREG: <stat>[,"<tac>","<ci>",<act>]
            let mut parts = rest.splitn(2, ',');
            let first = parts.next().unwrap_or("").trim();
            let tail = parts.next().unwrap_or("").trim();
            let Some(first_num) = first.parse::<i32>().ok() else {
                return;
            };
            let second = tail.split(',').next().unwrap_or("").trim();
            let (stat, rest_tail): (i32, &str) = match second.parse::<i32>() {
                Ok(st2) => {
                    let after = tail[second.len()..].trim_start();
                    (st2, after)
                }
                Err(_) => (first_num, tail),
            };
            let prev = if is_cereg { self.cereg } else { self.creg };
            if is_cereg {
                self.cereg = Some(stat);
            } else {
                self.creg = Some(stat);
            }
            if is_cereg {
                if stat == 1 || stat == 5 {
                    // 已注册：解析 TAC / 小区 ID / 接入技术
                    let toks = quoted_tokens(rest_tail);
                    if let Some(t) = toks.get(0) {
                        let t = t.trim();
                        if !t.is_empty() && t != "0000" {
                            self.det_tac = Some(t.to_string());
                        }
                    }
                    if let Some(c) = toks.get(1) {
                        let c = c.trim();
                        if !c.is_empty() && c != "00000000" {
                            self.det_ci = Some(c.to_string());
                        }
                    }
                    if let Some(pos) = rest_tail.rfind('"') {
                        let after = rest_tail[pos + 1..]
                            .trim_start()
                            .trim_start_matches(',')
                            .trim();
                        let a = after.split(',').next().unwrap_or("").trim();
                        if let Ok(v) = a.parse::<i32>() {
                            if v > 0 {
                                self.det_act = Some(v);
                            }
                        }
                    }
                } else {
                    // 未注册 / 搜索中 / 被拒绝：清掉小区信息，避免显示 0000 占位或旧小区
                    self.det_tac = None;
                    self.det_ci = None;
                    self.det_act = None;
                }
                // 由未注册变为已注册：尽快补查一次网络 IP（PDP 激活有延迟）
                if (stat == 1 || stat == 5) && !matches!(prev, Some(1) | Some(5)) {
                    let t = now_secs() + 0.8;
                    if t < self.det_poll_next || self.det_poll_next == 0.0 {
                        self.det_poll_next = t;
                    }
                }
            }
            self.refresh_reg();
            return;
        }
        if low.starts_with("+cops:") {
            // 格式：+COPS: <mode>,<format>,"<oper>",<act>
            let rest = s[6..].trim();
            let mut parts = rest.splitn(3, ',');
            let mode = parts.next().and_then(|x| x.trim().parse::<i32>().ok());
            let fmt = parts.next().and_then(|x| x.trim().parse::<i32>().ok());
            let tail = parts.next().unwrap_or("").trim();
            let mut name = String::new();
            let mut after = "";
            if let Some(stripped) = tail.strip_prefix('"') {
                if let Some(end) = stripped.find('"') {
                    name = stripped[..end].to_string();
                    after = stripped[end + 1..].trim();
                } else {
                    name = stripped.trim_end_matches('"').to_string();
                }
            } else {
                let mut sp = tail.splitn(2, ',');
                name = sp.next().unwrap_or("").trim().to_string();
                after = sp.next().unwrap_or("").trim();
            }
            let act = after
                .trim_start_matches(',')
                .split(',')
                .next()
                .and_then(|x| x.trim().parse::<i32>().ok());
            self.det_cops_mode = mode;
            self.det_cops_fmt = fmt;
            self.det_cops_act = act;
            self.det_cops_raw = s.trim().to_string();
            let name = name.trim();
            self.det_oper_raw = name.to_string();
            if name.is_empty() {
                self.set_stat("oper", "未注册", DIM);
            } else {
                self.set_stat("oper", map_oper(name), TEXT);
            }
            return;
        }
    }

    fn refresh_reg(&mut self) {
        let stat = match self.cereg {
            Some(v) if v != 0 && v != 4 => Some(v),
            _ => match self.creg {
                Some(v) => Some(v),
                // 没有 2G 注册信息时仍用 CEREG 的状态（0 显示“未注册”，4 显示“未知”），不要显示成 —
                None => self.cereg,
            },
        };
        let Some(stat) = stat else {
            self.set_stat("reg", "—", DIM);
            return;
        };
        let (txt, col) = match stat {
            0 => ("未注册".to_string(), DIM),
            1 => ("已注册（本地）".to_string(), GREEN),
            2 => ("搜索中 …".to_string(), AMBER),
            3 => ("注册被拒绝".to_string(), RED),
            4 => ("未知".to_string(), DIM),
            5 => ("已注册（漫游）".to_string(), GREEN),
            other => (format!("状态 {}", other), AMBER),
        };
        self.set_stat("reg", &txt, col);
    }

    fn set_fw(&mut self, text: &str) {
        let text = text.trim();
        if !text.is_empty() && text != self.fw {
            self.fw = text.to_string();
        }
    }

    // ------------------------------------------------------------------ 终端输出
    /// 追加一行实时数据：不设行数上限（与官方工具一致，历史内容一直保留到用户点「清屏」），
    /// 单行结构紧凑，长期运行内存占用可控。
    fn push_line(&mut self, kind: LineKind, text: String) {
        let ts = fmt_ts();
        let plain = match kind {
            LineKind::Tx => format!("{}  TX → {}", ts, text),
            LineKind::Rx(_) => format!("{}  RX ← {}", ts, text),
            LineKind::Note(_) => format!("{}  ── {} ──", ts, text),
            LineKind::Script(_) => format!("{}  LOG ← {}", ts, text),
        };
        self.lines.push_back(AtLogLine::new(ts, kind, text));
        self.write_log_line(&plain);
    }

    fn write_log_line(&mut self, plain: &str) {
        self.ensure_log();
        if let Some(fh) = self.log_fh.as_mut() {
            if fh.write_all(format!("{}\r\n", plain).as_bytes()).is_err() {
                self.log_fh = None;
            } else {
                self.log_dirty = true;
            }
        }
    }

    fn ensure_log(&mut self) {
        if self.log_fh.is_some() || self.log_broken {
            return;
        }
        let dir = crate::settings::logs_dir();
        if std::fs::create_dir_all(&dir).is_err() {
            self.log_broken = true;
            return;
        }
        let path = dir.join(format!("at_{}.log", chrono::Local::now().format("%Y%m%d")));
        let is_new = !path.exists();
        match std::fs::OpenOptions::new().create(true).append(true).open(&path) {
            Ok(mut fh) => {
                if is_new {
                    let header = format!(
                        "===== 合宙 8910 模块 AT 实时终端 · {} =====\r\n",
                        chrono::Local::now().format("%Y-%m-%d %H:%M:%S")
                    );
                    let _ = fh.write_all(header.as_bytes());
                    let _ = fh.flush();
                }
                self.log_fh = Some(fh);
            }
            Err(_) => {
                self.log_broken = true;
                self.log_fh = None;
            }
        }
    }

    fn emit_tx_line(&mut self, text: &str) {
        self.push_line(LineKind::Tx, text.to_string());
    }

    fn emit_rx_line(&mut self, line: &str) {
        let kind = match classify_rx(line) {
            "ok" => 1,
            "err" => 2,
            "resp" => 3,
            _ => 0,
        };
        self.push_line(LineKind::Rx(kind), line.to_string());
    }

    pub fn emit_note(&mut self, level: &str, text: &str) {
        let l = match level {
            "ok" => 1,
            "warn" => 2,
            "err" => 3,
            _ => 0,
        };
        self.push_line(LineKind::Note(l), text.to_string());
    }

    // ------------------------------------------------------------------ 发送 / 历史
    fn send_command(&mut self, text: &str) -> bool {
        if self.state != "connected" {
            return false;
        }
        let payload = format!("{}{}", text, self.eol());
        self.last_user_tx = now_secs();
        if !self.term.send(payload.as_bytes(), Some(text)) {
            self.emit_note("err", &format!("发送失败：{}", text));
            return false;
        }
        true
    }

    fn restart_module(&mut self) {
        if self.state != "connected" {
            self.emit_note("warn", "尚未连接串口：无法重启模块");
            return;
        }
        if self.send_command("AT+RESET") {
            self.emit_note(
                "info",
                "已发送 AT+RESET 重启模块；模块重启后会短暂掉线并自动重连",
            );
        }
    }

    pub fn quick_send(&mut self, cmd: &str) {
        if self.state == "connected" {
            self.push_history(cmd);
            self.send_command(cmd);
        } else {
            self.input = cmd.to_string();
            self.focus_input = true;
            self.emit_note(
                "warn",
                &format!("尚未连接串口：已把 {} 填入输入框，连接后回车发送", cmd),
            );
        }
    }

    fn send_input(&mut self) {
        let text = self.input.trim().to_string();
        if text.is_empty() {
            return;
        }
        self.push_history(&text);
        self.input.clear();
        if !self.send_command(&text) {
            self.input = text.clone();
            self.emit_note("warn", &format!("尚未连接串口，无法发送：{}", text));
        }
    }

    fn push_history(&mut self, text: &str) {
        if self.history.last().map(|s| s.as_str()) == Some(text) {
            self.hist_pos = -1;
            return;
        }
        self.history.push(text.to_string());
        if self.history.len() > 200 {
            self.history.remove(0);
        }
        self.hist_pos = -1;
        self.hist_draft.clear();
    }

    fn history_prev(&mut self) {
        if self.history.is_empty() {
            return;
        }
        if self.hist_pos == -1 {
            self.hist_draft = self.input.clone();
            self.hist_pos = (self.history.len() - 1) as i32;
        } else if self.hist_pos > 0 {
            self.hist_pos -= 1;
        }
        if let Some(v) = self.history.get(self.hist_pos.max(0) as usize) {
            self.input = v.clone();
        }
    }

    fn history_next(&mut self) {
        if self.hist_pos == -1 {
            return;
        }
        if (self.hist_pos as usize) < self.history.len().saturating_sub(1) {
            self.hist_pos += 1;
            self.input = self.history[self.hist_pos as usize].clone();
        } else {
            self.hist_pos = -1;
            self.input = self.hist_draft.clone();
        }
    }

    // ------------------------------------------------------------------ 轮询
    fn poll_status_tick(&mut self, now: f64) {
        let kind_at = self
            .selected_port()
            .map(|p| matches!(p.kind, PortKind::At | PortKind::Demo))
            .unwrap_or(false);
        if !self.chip_poll || self.state != "connected" || self.paused || !kind_at {
            self.poll_inflight = None;
            return;
        }
        if let Some((_, _, deadline)) = self.poll_inflight.clone() {
            if now > deadline {
                self.poll_inflight = None;
                self.poll_next = now + 0.15;
            } else {
                return;
            }
        }
        if now - self.last_user_tx < 1.5 {
            return;
        }
        if now < self.poll_next {
            return;
        }
        // 连接后先发一次初始化指令（AT+CREG=2 / AT+CGREG=2 / AT+CEREG=2，与官方工具一致），
        // 开启带 TAC / 小区 ID 的注册主动上报；模块返回 OK 或 ERROR 都继续下一条。
        if self.poll_idx == 0 && self.init_idx < INIT_CMDS.len() {
            let cmd = INIT_CMDS[self.init_idx];
            let payload = format!("{}{}", cmd, self.eol());
            if self.term.send(payload.as_bytes(), Some(cmd)) {
                self.init_idx += 1;
                self.poll_inflight = Some((cmd.to_string(), cmd.to_string(), now + 0.7));
            } else {
                self.poll_next = now + 0.5;
            }
            return;
        }
        if self.poll_idx >= POLL_CMDS.len() {
            // 电压 / 温度慢速轮询：每 VT_INTERVAL 秒连发 AT+CBC 与 AT+RFTEMPERATURE?，不增加主轮询负担
            if now >= self.vt_poll_next && self.vt_idx < VT_CMDS.len() {
                let (cmd, prefix) = VT_CMDS[self.vt_idx];
                self.vt_idx += 1;
                if self.vt_idx >= VT_CMDS.len() {
                    self.vt_idx = 0;
                    self.vt_poll_next = now + VT_INTERVAL;
                }
                let payload = format!("{}{}", cmd, self.eol());
                if self.term.send(payload.as_bytes(), Some(cmd)) {
                    self.poll_inflight = Some((cmd.to_string(), prefix.to_string(), now + 1.2));
                } else {
                    self.poll_next = now + 0.5;
                }
                return;
            }
            // 主轮询完成：到时间就顺带查询一次悬浮详情（ICCID / 手机号 / 网络 IP / IMSI）
            if now >= self.det_poll_next && self.det_idx < DETAIL_CMDS.len() {
                let (cmd, prefix) = DETAIL_CMDS[self.det_idx];
                self.det_idx += 1;
                if self.det_idx >= DETAIL_CMDS.len() {
                    self.det_idx = 0;
                    // 还没拿到 IPv4（模块刚重启 / PDP 尚未激活）时用较短间隔重试，拿到后恢复 60 秒
                    let has_ip = self
                        .det_ipv4
                        .as_ref()
                        .map_or(false, |v| !v.is_empty());
                    let iv = if has_ip {
                        DETAIL_INTERVAL
                    } else {
                        DETAIL_RETRY_INTERVAL
                    };
                    self.det_poll_next = now + iv;
                }
                if cmd == "AT+CGCONTRDP" {
                    // 查询前先清空旧 IP，避免模块重启后 PDP 未激活时继续显示上一次的过期地址
                    // （紧随其后的 AT+CGPADDR 只补充 IPv4 与接口标识，不再清空）
                    self.det_ipv4 = None;
                    self.det_ipv6 = None;
                    self.det_ipv6_iid = None;
                    self.det_dns = None;
                }
                let payload = format!("{}{}", cmd, self.eol());
                if self.term.send(payload.as_bytes(), Some(cmd)) {
                    self.poll_inflight = Some((cmd.to_string(), prefix.to_string(), now + 1.5));
                } else {
                    self.poll_next = now + 0.5;
                }
                return;
            }
            self.poll_idx = 0;
            self.poll_next = now + POLL_INTERVAL;
            return;
        }
        let (cmd, prefix) = POLL_CMDS[self.poll_idx];
        self.poll_idx += 1;
        let payload = format!("{}{}", cmd, self.eol());
        // 与手动发送一致：轮询指令同样产生 TX 行并计入 TX 字节，实时数据完整可见
        if self.term.send(payload.as_bytes(), Some(cmd)) {
            self.poll_inflight = Some((cmd.to_string(), prefix.to_string(), now + 0.7));
        } else {
            self.poll_next = now + 0.5;
        }
    }

    /// 观察轮询应答以推进轮询节奏（OK/ERROR 结束本次查询），但不再吞掉任何行。
    fn poll_observe(&mut self, s: &str) {
        let Some((cmd, prefix, deadline)) = self.poll_inflight.clone() else {
            return;
        };
        let now = now_secs();
        if now > deadline {
            self.poll_inflight = None;
            return;
        }
        let up = s.trim().to_uppercase();
        if up.starts_with(&prefix) {
            return;
        }
        if up == "OK"
            || up == "ERROR"
            || up.starts_with("+CME ERROR")
            || up.starts_with("+CMS ERROR")
        {
            // 补充查询以 OK/ERROR 结束：若此前没有解析到内容，标记为“已查询但未获取”
            match cmd.as_str() {
                "AT+CCID" | "AT+ICCID" => {
                    if self.det_iccid.is_none() {
                        self.det_iccid = Some(String::new());
                    }
                }
                "AT+CNUM" => {
                    if self.det_phone.is_none() {
                        self.det_phone = Some(String::new());
                    }
                }
                "AT+CGCONTRDP" | "AT+CGPADDR" => {
                    if self.det_ipv4.is_none() {
                        self.det_ipv4 = Some(String::new());
                    }
                    if self.det_ipv6.is_none() {
                        self.det_ipv6 = Some(String::new());
                    }
                }
                "AT+CIMI" => {
                    if self.det_imsi.is_none() {
                        self.det_imsi = Some(String::new());
                    }
                }
                _ => {}
            }
            self.poll_inflight = None;
            self.poll_next = now + 0.18;
            return;
        }
        if up == cmd.to_uppercase() {
            return;
        }
    }

    // ------------------------------------------------------------------ 暂停/清屏/保存
    fn toggle_pause(&mut self) {
        self.paused = !self.paused;
        if self.paused {
            self.emit_note("info", "已暂停显示（后台仍在接收并计数，点「继续」补齐）");
            return;
        }
        self.emit_note("info", "已恢复显示");
        let chunks: Vec<PausedChunk> = self.paused_chunks.drain(..).collect();
        for item in chunks {
            match item {
                PausedChunk::Rx(t) => {
                    self.rx_buf.push_str(&t);
                    self.drain_rx_lines();
                }
                PausedChunk::Note(level, text) => self.emit_note(&level, &text),
                PausedChunk::Tx(t) => {
                    if self.chip_tx {
                        self.emit_tx_line(&t);
                    }
                }
                PausedChunk::Script(t) => {
                    if self.chip_script {
                        self.script_buf.push_str(&t);
                        self.drain_script_lines();
                    }
                }
            }
        }
        if !self.rx_buf.is_empty() {
            let line = std::mem::take(&mut self.rx_buf);
            self.process_rx_line(&line);
        }
        if !self.script_buf.is_empty() {
            let line = std::mem::take(&mut self.script_buf);
            self.process_script_line(&line);
        }
    }

    fn clear_term(&mut self) {
        self.lines.clear();
        self.rx_buf.clear();
        self.script_buf.clear();
    }

    /// 全部实时数据的纯文本（复制全部 / 保存日志共用）
    pub fn all_text(&self) -> String {
        let mut out = String::new();
        for l in &self.lines {
            out.push_str(&l.plain());
            out.push_str("\r\n");
        }
        out
    }

    pub fn save_log_to(&mut self, path: &str) {
        let text = self.all_text();
        match std::fs::write(path, text) {
            Ok(_) => self.emit_note("ok", &format!("日志已保存：{}", path)),
            Err(e) => self.emit_note("err", &format!("保存失败：{}", e)),
        }
    }

    // ------------------------------------------------------------------ 状态栏悬浮详情
    pub fn tooltip_sim(&self) -> StatusTip {
        let (sim_t, _) = self.stat("sim");
        let connected = self.state == "connected";
        let state_txt = if !connected && sim_t == "—" {
            "未连接（连接模块后自动查询）".to_string()
        } else {
            match sim_t.as_str() {
                "就绪" => "已插卡 · 就绪".to_string(),
                "未插卡" => "未插卡".to_string(),
                "未就绪" => "已插卡 · 未就绪".to_string(),
                "需要 PIN" => "已插卡 · 需要 PIN 解锁".to_string(),
                "—" => "等待查询 …".to_string(),
                other => format!("已插卡 · {}", other),
            }
        };
        let cpin = match &self.det_cpin {
            Some(v) if !v.is_empty() => format!("（+CPIN: {}）", v),
            _ => String::new(),
        };
        let iccid = match &self.det_iccid {
            Some(v) if !v.is_empty() => v.clone(),
            Some(_) => "未获取（未插卡或模块未返回）".to_string(),
            None => "等待查询 …".to_string(),
        };
        let phone = match &self.det_phone {
            Some(v) if !v.is_empty() => v.clone(),
            Some(_) => "未获取（模块 AT+CNUM 未返回号码，SIM 卡未写入本机号码）".to_string(),
            None => "等待查询 …".to_string(),
        };
        let imsi = match &self.det_imsi {
            Some(v) if !v.is_empty() => v.clone(),
            Some(_) => "未获取".to_string(),
            None => "等待查询 …".to_string(),
        };
        StatusTip {
            title: "SIM 卡".to_string(),
            rows: vec![
                ("卡状态".to_string(), format!("{}{}", state_txt, cpin)),
                ("ICCID".to_string(), iccid),
                ("IMSI".to_string(), imsi),
                ("手机号".to_string(), phone),
            ],
            note: "随详情查询每 60 秒自动刷新 · 数据来自 AT+CPIN? / AT+ICCID / AT+CIMI / AT+CNUM".to_string(),
        }
    }

    pub fn tooltip_sig(&self) -> StatusTip {
        let mut rows: Vec<(String, String)> = Vec::new();
        match self.det_csq_rssi {
            Some(rssi) => {
                if rssi == 0 || rssi == 99 {
                    rows.push(("信号强度".to_string(), format!("{}（无信号 / 未知）", rssi)));
                    rows.push(("接收功率".to_string(), "—".to_string()));
                } else {
                    let dbm = self.det_csq_dbm.unwrap_or(-113 + 2 * rssi);
                    rows.push(("信号强度".to_string(), format!("CSQ {} / 31", rssi)));
                    rows.push(("接收功率".to_string(), format!("{} dBm", dbm)));
                }
                let ber = match self.det_csq_ber {
                    Some(99) => "99（未知 / 不可测）".to_string(),
                    Some(v) => format!("{}", v),
                    None => "—".to_string(),
                };
                rows.push(("误码率 BER".to_string(), ber));
            }
            None => rows.push((
                "信号强度".to_string(),
                if self.state == "connected" {
                    "等待查询 …".to_string()
                } else {
                    "未连接".to_string()
                },
            )),
        }
        rows.push(("换算公式".to_string(), "dBm = -113 + 2 × CSQ".to_string()));
        // ---- 官方工具同款扩展信号刷新：AT+CESQ（LTE RSRP / RSRQ）
        let connected = self.state == "connected";
        match self.det_cesq {
            Some(c) => {
                let rsrp = match c.rsrp {
                    Some(v) if (0..=97).contains(&v) => {
                        format!("{}（{} dBm）", v, v - 140)
                    }
                    Some(255) => "不可用（255）".to_string(),
                    Some(v) => format!("{}（无效）", v),
                    None => "—".to_string(),
                };
                let rsrq = match c.rsrq {
                    Some(v) if (0..=34).contains(&v) => {
                        format!("{}（{:.1} dB）", v, v as f64 / 2.0 - 19.5)
                    }
                    Some(255) => "不可用（255）".to_string(),
                    Some(v) => format!("{}（无效）", v),
                    None => "—".to_string(),
                };
                rows.push(("LTE 信号 RSRP".to_string(), rsrp));
                rows.push(("LTE 质量 RSRQ".to_string(), rsrq));
                if !self.det_cesq_raw.is_empty() {
                    rows.push(("扩展信号原始".to_string(), self.det_cesq_raw.clone()));
                }
            }
            None => rows.push((
                "LTE 扩展信号".to_string(),
                if connected {
                    "等待查询 …".to_string()
                } else {
                    "未连接".to_string()
                },
            )),
        }
        // ---- 官方工具同款射频温度刷新：AT+RFTEMPERATURE?
        let temp = match self.det_temp {
            Some(t) => format!("{:.2} ℃", t),
            None if connected => "等待查询 …".to_string(),
            None => "未连接".to_string(),
        };
        rows.push(("射频温度".to_string(), temp));
        StatusTip {
            title: "信号 CSQ".to_string(),
            rows,
            note: "信号强度每 10 秒刷新（AT+CSQ / AT+CESQ）· 射频温度每 20 秒刷新（AT+RFTEMPERATURE?）"
                .to_string(),
        }
    }

    /// 概览卡「电压 · 温度」的悬浮详情。
    pub fn tooltip_vt(&self) -> StatusTip {
        let connected = self.state == "connected";
        let mut rows: Vec<(String, String)> = Vec::new();
        let vbat = match self.det_vbat_mv {
            Some(mv) if mv > 0 => format!("{:.3} V（{} mV）", mv as f64 / 1000.0, mv),
            _ if connected => "等待查询 …".to_string(),
            _ => "未连接".to_string(),
        };
        rows.push(("供电电压".to_string(), vbat));
        let pct = match self.det_bat_pct {
            Some(p) if p <= 100 => format!("{}%", p),
            _ if connected => "—".to_string(),
            _ => "未连接".to_string(),
        };
        let bcs = match self.det_bat_bcs {
            Some(0) => "未接充电器",
            Some(1) => "充电中",
            Some(2) => "未充电",
            Some(_) => "—",
            None if connected => "等待查询 …",
            None => "未连接",
        };
        rows.push(("电池电量".to_string(), format!("{}（{}）", pct, bcs)));
        let temp = match self.det_temp {
            Some(t) => format!("{:.2} ℃", t),
            None if connected => "等待查询 …".to_string(),
            None => "未连接".to_string(),
        };
        rows.push(("射频温度".to_string(), temp));
        StatusTip {
            title: "电压 · 温度".to_string(),
            rows,
            note: "电压 / 电池电量每 20 秒刷新（AT+CBC）· 射频温度每 20 秒刷新（AT+RFTEMPERATURE?）".to_string(),
        }
    }

    pub fn tooltip_reg(&self) -> StatusTip {
        let (reg_t, _) = self.stat("reg");
        let reg_txt = if reg_t == "—" {
            if self.state == "connected" {
                "等待查询 …".to_string()
            } else {
                "未连接".to_string()
            }
        } else {
            reg_t.clone()
        };
        let mut rows: Vec<(String, String)> = vec![("注册状态".to_string(), reg_txt)];
        if let Some(a) = self.det_act {
            rows.push(("接入技术".to_string(), act_label(a)));
        }
        if let Some(t) = &self.det_tac {
            rows.push(("位置区 TAC".to_string(), t.clone()));
        }
        if let Some(c) = &self.det_ci {
            rows.push(("小区 ID".to_string(), c.clone()));
        }
        let ip4 = match &self.det_ipv4 {
            Some(v) if !v.is_empty() => v.clone(),
            Some(_) => "未获取（未拨号或未分配）".to_string(),
            None => "等待查询 …".to_string(),
        };
        let ip6 = match &self.det_ipv6 {
            Some(v) if !v.is_empty() => v.clone(),
            Some(_) => match &self.det_ipv6_iid {
                // CGPADDR/CGDCONT 只返回后 64 位接口标识（如 ::1），完整地址由 AT+CGCONTRDP 提供
                Some(iid) if !iid.is_empty() => format!(
                    "完整地址未获取（AT+CGPADDR 仅返回后 64 位接口标识 {}，完整地址见 AT+CGCONTRDP）",
                    iid
                ),
                _ => "未分配（模块返回 IPV6: ::，当前仅 IPv4）".to_string(),
            },
            None => "等待查询 …".to_string(),
        };
        if let Some(apn) = &self.det_apn {
            if !apn.is_empty() {
                rows.push(("APN".to_string(), apn.clone()));
            }
        }
        rows.push(("网络 IP v4".to_string(), ip4));
        rows.push(("网络 IP v6".to_string(), ip6));
        if let Some(dns) = &self.det_dns {
            if !dns.is_empty() {
                rows.push(("DNS 服务器".to_string(), dns.clone()));
            }
        }
        if let Some(t) = &self.det_cclk {
            rows.push(("模块时间".to_string(), t.clone()));
        }
        if !self.det_eem_raw.is_empty() {
            rows.push(("扩展信息 EEMGINFO".to_string(), self.det_eem_raw.clone()));
        }
        StatusTip {
            title: "网络注册".to_string(),
            rows,
            note: "注册状态每 10 秒刷新（含主动上报）· APN / IP / DNS / 时间每 60 秒刷新，未拿到 IP 时 8 秒重试 · 数据来自 AT+CEREG? / AT+CGCONTRDP / AT+CGPADDR / AT+CGDCONT? / *CGEV / AT+CCLK? / AT+EEMGINFO?".to_string(),
        }
    }

    pub fn tooltip_oper(&self) -> StatusTip {
        let (oper_t, _) = self.stat("oper");
        let oper_txt = if oper_t == "—" {
            if self.state == "connected" {
                "等待查询 …".to_string()
            } else {
                "未连接".to_string()
            }
        } else {
            oper_t.clone()
        };
        let mut rows: Vec<(String, String)> = vec![("运营商".to_string(), oper_txt.clone())];
        let raw_name = self.det_oper_raw.trim();
        if !raw_name.is_empty() && raw_name != oper_txt {
            rows.push(("模块原始名称".to_string(), raw_name.to_string()));
        }
        if raw_name.len() >= 5
            && raw_name.len() <= 6
            && raw_name.chars().all(|c| c.is_ascii_digit())
        {
            rows.push((
                "MCC / MNC".to_string(),
                format!("MCC {} / MNC {}", &raw_name[..3], &raw_name[3..]),
            ));
        }
        if let Some(m) = self.det_cops_mode {
            let s = match m {
                0 => "自动",
                1 => "手动",
                2 => "注销",
                3 => "仅设置格式",
                4 => "自动/手动",
                _ => "未知",
            };
            rows.push(("选择模式".to_string(), format!("{}（{}）", s, m)));
        }
        if let Some(f) = self.det_cops_fmt {
            let s = match f {
                0 => "长格式（名称）",
                1 => "短格式",
                2 => "数字格式（MCC/MNC）",
                _ => "未知",
            };
            rows.push(("名称格式".to_string(), format!("{}（{}）", s, f)));
        }
        if let Some(a) = self.det_cops_act {
            rows.push(("接入技术".to_string(), act_label(a)));
        }
        if !self.det_cops_raw.is_empty() {
            rows.push(("模块原始返回".to_string(), self.det_cops_raw.clone()));
        }
        StatusTip {
            title: "运营商".to_string(),
            rows,
            note: "获取到什么就显示什么 · 每 10 秒自动刷新 · 数据来自 AT+COPS?".to_string(),
        }
    }

    // ------------------------------------------------------------------ 绘制
    pub fn show(&mut self, ui: &mut Ui) {
        egui::TopBottomPanel::top("at_toolbar_panel")
            .show_separator_line(false)
            .frame(
                egui::Frame::none()
                    .fill(PAGE_BG)
                    .inner_margin(Margin {
                        left: 0.0,
                        right: 0.0,
                        top: 0.0,
                        bottom: 8.0,
                    }),
            )
            .show_inside(ui, |ui| self.toolbar_ui(ui));
        egui::TopBottomPanel::bottom("at_console_panel")
            .show_separator_line(false)
            .frame(egui::Frame::none().fill(PAGE_BG).inner_margin(Margin::ZERO))
            .show_inside(ui, |ui| self.console_ui(ui));
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(PAGE_BG).inner_margin(Margin::ZERO))
            .show_inside(ui, |ui| self.log_ui(ui));
    }

    fn toolbar_ui(&mut self, ui: &mut Ui) {
        card_frame(14.0, 10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let avail_w = ui.available_width();

            // ---- 第 1 行：串口 / 刷新 / 连接 / 状态点
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(egui::RichText::new("串口").font(font(FS9)).color(SUB));
                let conn_text = if self.state == "idle" { "连接" } else { "断开" };
                let conn_w = text_w(ui, conn_text, bold(FS9)) + 36.0;
                let refresh_w = text_w(ui, "刷新", font(FS9)) + 24.0;
                let state_short = match self.state.as_str() {
                    "connecting" => "连接中 …",
                    "connected" => "已连接",
                    "reconnecting" => "等待重连 …",
                    _ => "未连接",
                };
                let state_w = text_w(ui, state_short, font(FS9));
                let combo_w = (avail_w - 36.0 - refresh_w - conn_w - 10.0 - 5.0 - state_w - 42.0)
                    .max(90.0);
                let labels: Vec<String> = self.ports.iter().map(|p| p.label.clone()).collect();
                let sel_text = self
                    .selected_port()
                    .map(|p| fit_label(ui, &p.label, mono(FS10), combo_w - 34.0))
                    .unwrap_or_else(|| "未检测到串口".to_string());
                let items = if labels.is_empty() {
                    vec!["未检测到串口".to_string()]
                } else {
                    labels.clone()
                };
                let _sel_idx = self.sel.unwrap_or(0).min(items.len().saturating_sub(1));
                if let Some(i) = combo(ui, "cb_port", combo_w, &sel_text, &items, self.state == "idle")
                {
                    if i < self.ports.len() {
                        self.sel = Some(i);
                    }
                }
                if button(ui, "刷新", BtnKind::Ghost, self.state == "idle", font(FS9), 12.0, 5.0, 0.0, 8.0)
                    .clicked()
                {
                    self.refresh_ports(None);
                }
                let kind = if self.state == "idle" {
                    BtnKind::Primary
                } else {
                    BtnKind::Danger
                };
                if button(ui, conn_text, kind, true, bold(FS9), 18.0, 5.0, 0.0, 8.0).clicked() {
                    self.toggle_conn();
                }
                // 状态点 + 文字
                let (dot_color, txt_color) = match self.state.as_str() {
                    "connected" => (GREEN, GREEN),
                    "connecting" | "reconnecting" => (AMBER, AMBER),
                    _ => (DIM, SUB),
                };
                let (rect, _) = ui.allocate_exact_size(Vec2::new(10.0, 10.0), Sense::hover());
                ui.painter()
                    .circle_filled(rect.center(), 4.0, dot_color);
                ui.label(
                    egui::RichText::new(state_short)
                        .font(font(FS9))
                        .color(txt_color),
                );
            });

            // ---- 第 2 行：波特率 / 换行符 / 重启 / 设备管理器 / 提示
            ui.add_space(4.0);
            let row2_need = 436.0;
            let show_hint = avail_w >= row2_need + 106.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(egui::RichText::new("波特率").font(font(FS9)).color(SUB));
                let bauds: Vec<String> = BAUDS.iter().map(|s| s.to_string()).collect();
                if let Some(i) = combo(
                    ui,
                    "cb_baud",
                    74.0,
                    BAUDS[self.baud_idx],
                    &bauds,
                    self.state == "idle",
                ) {
                    self.baud_idx = i;
                }
                ui.add_space(4.0);
                ui.label(egui::RichText::new("换行符").font(font(FS9)).color(SUB));
                let eols: Vec<String> = EOLS.iter().map(|e| e.0.to_string()).collect();
                if let Some(i) = combo(ui, "cb_eol", 112.0, EOLS[self.eol_idx].0, &eols, true) {
                    self.eol_idx = i;
                }
                if button(
                    ui,
                    "重启",
                    BtnKind::Ghost,
                    self.state == "connected",
                    font(FS9),
                    12.0,
                    5.0,
                    0.0,
                    8.0,
                )
                .clicked()
                {
                    self.restart_module();
                }
                if button(
                    ui,
                    "设备管理器",
                    BtnKind::Ghost,
                    true,
                    font(FS9),
                    12.0,
                    5.0,
                    0.0,
                    8.0,
                )
                .on_hover_text("打开 Windows 设备管理器，查看串口与驱动状态")
                .clicked()
                {
                    match crate::engine::open_device_manager() {
                        Ok(()) => self.emit_note(
                            "info",
                            "已打开设备管理器：可在「端口 (COM 和 LPT)」或「通用串行总线控制器」查看模块",
                        ),
                        Err(e) => self.emit_note("err", &e),
                    }
                }
                if show_hint {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            egui::RichText::new("换行符即指令结尾")
                                .font(font(FS8))
                                .color(MUTED),
                        );
                    });
                }
            });

            // ---- 第 3 行：显示开关
            ui.add_space(4.0);
            let show_crt = avail_w >= 430.0;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if chip(ui, "时间戳", self.chip_ts).clicked() {
                    self.chip_ts = !self.chip_ts;
                }
                if chip(ui, "发送回显", self.chip_tx).clicked() {
                    self.chip_tx = !self.chip_tx;
                }
                if chip(ui, "脚本日志", self.chip_script).clicked() {
                    self.chip_script = !self.chip_script;
                    let msg = if self.chip_script {
                        "已开启脚本日志显示（LuatOS user_log 口，脚本 log 打印实时显示）"
                    } else {
                        "已隐藏脚本日志显示（后台仍正常读取）"
                    };
                    self.emit_note("info", msg);
                }
                if chip(ui, "自动滚动", self.chip_scroll).clicked() {
                    self.chip_scroll = !self.chip_scroll;
                }
                if chip(ui, "自动轮询", self.chip_poll).clicked() {
                    self.chip_poll = !self.chip_poll;
                    self.poll_idx = 0;
                    self.poll_next = now_secs() + 0.1;
                    self.poll_inflight = None;
                    let msg = if self.chip_poll {
                        "已开启状态自动轮询（每 10 秒查询，收发数据完整显示）"
                    } else {
                        "已关闭状态自动轮询（仍解析手动查询结果）"
                    };
                    self.emit_note("info", msg);
                }
                if show_crt && chip(ui, "CRT 主题", self.chip_crt).clicked() {
                    self.chip_crt = !self.chip_crt;
                    let msg = if self.chip_crt {
                        "已切换 CRT 荧光绿主题"
                    } else {
                        "已切换 LT-Next 浅色日志主题"
                    };
                    self.emit_note("info", msg);
                }
            });
        });
    }

    fn log_ui(&mut self, ui: &mut Ui) {
        let pal = palette(self.chip_crt);
        card_frame(14.0, 10.0).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            let avail_w = ui.available_width();
            // 头部
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                icon_badge(
                    ui,
                    22.0,
                    6.0,
                    ACCENT_SOFT,
                    None,
                    ">_",
                    ACCENT,
                    mono_bold(FS8),
                );
                ui.label(egui::RichText::new("实时数据").font(bold(FS10)).color(TEXT));
                let (live_text, live_bg, live_fg) = match self.state.as_str() {
                    "connected" => ("● LIVE", GREEN_SOFT, GREEN),
                    "connecting" | "reconnecting" => ("● 连接中", AMBER_SOFT, AMBER),
                    _ => ("○ 离线", Color32::from_rgb(0xF1, 0xF3, 0xF8), MUTED),
                };
                pill(ui, live_text, live_bg, live_fg, bold(FS8), 8.0, 3.0);
                if avail_w >= 520.0 {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!(
                            "RX {}  ·  TX {}",
                            fmt_bytes(self.rx_bytes),
                            fmt_bytes(self.tx_bytes)
                        ))
                        .font(mono(FS8))
                        .color(MUTED),
                    );
                }
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if button(ui, "保存日志", BtnKind::Ghost, true, font(FS8), 10.0, 3.0, 0.0, 6.0)
                        .clicked()
                    {
                        self.want_save_log = true;
                    }
                    if button(ui, "清屏", BtnKind::Ghost, true, font(FS8), 10.0, 3.0, 0.0, 6.0)
                        .clicked()
                    {
                        self.clear_term();
                    }
                    let pause_text = if self.paused { "继续" } else { "暂停" };
                    if button(ui, pause_text, BtnKind::Ghost, true, font(FS8), 10.0, 3.0, 0.0, 6.0)
                        .clicked()
                    {
                        self.toggle_pause();
                    }
                });
            });
            ui.add_space(4.0);

            // 日志区域
            let area_size = ui.available_size();
            let area_rect = ui.allocate_space(area_size).1;
            let p = ui.painter();
            p.rect_filled(area_rect, Rounding::same(6.0), pal.bg);
            let inner_rect = area_rect.shrink2(Vec2::new(1.0, 1.0));
            let mut child = ui.child_ui(
                inner_rect,
                Layout::top_down(Align::Min),
                None,
            );
            let mut ctx_actions: Vec<&'static str> = Vec::new();
            egui::Frame::none()
                .inner_margin(Margin::symmetric(12.0, 8.0))
                .show(&mut child, |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    let total = self.lines.len();
                    let row_h = (19.0 * crate::theme::font_scale()).max(15.0);
                    let font = mono(FS10);
                    let scroll = ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(self.chip_scroll);
                    // 虚拟滚动 + 自动折行：长行在显示框内折行（续行按正文列缩进），不会越界裁切
                    let out = scroll.show_viewport(ui, |ui, viewport| {
                        let content_w = ui.available_width().max(60.0);
                        let cell_w = ui.fonts(|f| f.glyph_width(&font, '0')).max(3.0);
                        let max_cols = ((content_w / cell_w).floor() as usize).max(12);
                        let chip_ts = self.chip_ts;
                        let mut row_counts: Vec<usize> = Vec::with_capacity(total);
                        let mut total_rows = 0usize;
                        for line in self.lines.iter_mut() {
                            let n = if line.cached_rows > 0
                                && line.cached_cols == max_cols
                                && line.cached_ts == chip_ts
                            {
                                line.cached_rows
                            } else {
                                let n = line_visual_rows(line, max_cols, chip_ts);
                                line.cached_cols = max_cols;
                                line.cached_ts = chip_ts;
                                line.cached_rows = n;
                                n
                            };
                            row_counts.push(n);
                            total_rows += n;
                        }
                        let total_h = total_rows as f32 * row_h;
                        ui.set_height(total_h);
                        let top0 = ui.max_rect().top();
                        let left0 = ui.max_rect().left();
                        let vis_min = viewport.min.y - row_h;
                        let vis_max = viewport.max.y + row_h;
                        let mut y = 0.0f32;
                        for (idx, line) in self.lines.iter().enumerate() {
                            let rows = row_counts.get(idx).copied().unwrap_or(1);
                            let h = rows as f32 * row_h;
                            if y + h >= vis_min && y <= vis_max {
                                let segs = line.segs(chip_ts, &pal);
                                let msg_col = line.msg_col(chip_ts);
                                let chunks = wrap_segments(&segs, msg_col, max_cols);
                                let indent = msg_col.min(max_cols.saturating_sub(8));
                                let base_color = segs.first().map(|s| s.1).unwrap_or(TEXT);
                                for (ri, segs) in chunks.iter().enumerate() {
                                    let mut job = egui::text::LayoutJob::default();
                                    job.wrap.max_width = f32::INFINITY;
                                    if ri > 0 && indent > 0 {
                                        job.append(
                                            &" ".repeat(indent),
                                            0.0,
                                            TextFormat {
                                                font_id: font.clone(),
                                                color: base_color,
                                                ..Default::default()
                                            },
                                        );
                                    }
                                    for (t, c) in segs {
                                        job.append(
                                            t,
                                            0.0,
                                            TextFormat {
                                                font_id: font.clone(),
                                                color: *c,
                                                ..Default::default()
                                            },
                                        );
                                    }
                                    let galley = ui.painter().layout_job(job);
                                    let row_top = top0 + y + ri as f32 * row_h;
                                    let pos = egui::pos2(
                                        left0,
                                        row_top + ((row_h - galley.size().y) * 0.5).max(0.0),
                                    );
                                    ui.painter().galley(pos, galley, base_color);
                                }
                            }
                            y += h;
                            if y > vis_max {
                                break;
                            }
                        }
                        total_rows
                    });
                    let resp = ui.interact(
                        out.inner_rect,
                        ui.id().with("at_log_ctx"),
                        Sense::click(),
                    );
                    resp.context_menu(|ui| {
                        if ui.button("复制全部").clicked() {
                            ctx_actions.push("copy");
                            ui.close_menu();
                        }
                        if ui.button("清屏").clicked() {
                            ctx_actions.push("clear");
                            ui.close_menu();
                        }
                        if ui.button("保存日志…").clicked() {
                            ctx_actions.push("save");
                            ui.close_menu();
                        }
                        if ui.button("切换 CRT 主题").clicked() {
                            ctx_actions.push("crt");
                            ui.close_menu();
                        }
                    });
                });
            for act in ctx_actions {
                match act {
                    "copy" => {
                        let text = self.all_text();
                        ui.ctx().copy_text(text);
                    }
                    "clear" => self.clear_term(),
                    "save" => self.want_save_log = true,
                    "crt" => {
                        self.chip_crt = !self.chip_crt;
                        let msg = if self.chip_crt {
                            "已切换 CRT 荧光绿主题"
                        } else {
                            "已切换 LT-Next 浅色日志主题"
                        };
                        self.emit_note("info", msg);
                    }
                    _ => {}
                }
            }
        });
    }

    fn console_ui(&mut self, ui: &mut Ui) {
        card_frame(14.0, 10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                icon_badge(
                    ui,
                    22.0,
                    6.0,
                    ACCENT_SOFT,
                    None,
                    "›_",
                    ACCENT,
                    mono_bold(FS8),
                );
                ui.label(egui::RichText::new("AT 控制台").font(bold(FS10)).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = button(
                        ui,
                        "快捷指令",
                        BtnKind::Ghost,
                        true,
                        font(FS8),
                        10.0,
                        4.0,
                        0.0,
                        7.0,
                    );
                    if r.clicked() {
                        self.open_quick = true;
                    }
                    self.quick_btn_rect = Some(r.rect);
                });
            });
            ui.add_space(6.0);
            // 输入行
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let send_w = text_w(ui, "发送", bold(FS9)) + 36.0;
                let input_w = (ui.available_width() - send_w - 8.0).max(120.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(input_w, 32.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        let focused = ui.memory(|m| m.has_focus(egui::Id::new("at_input")));
                        let border = if focused {
                            ACCENT
                        } else {
                            Color32::from_rgb(0xDE, 0xE2, 0xEA)
                        };
                        egui::Frame::none()
                            .fill(Color32::WHITE)
                            .stroke(Stroke::new(1.0, border))
                            .rounding(Rounding::same(7.0))
                            .inner_margin(Margin {
                                left: 8.0,
                                right: 4.0,
                                top: 3.0,
                                bottom: 3.0,
                            })
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 4.0;
                                    ui.label(
                                        egui::RichText::new("›")
                                            .font(mono_bold(FS12))
                                            .color(ACCENT),
                                    );
                                    let edit_w = (ui.available_width() - 22.0).max(60.0);
                                    let resp = ui.add(
                                        egui::TextEdit::singleline(&mut self.input)
                                            .id(egui::Id::new("at_input"))
                                            .font(mono(FS11))
                                            .text_color(TEXT)
                                            .frame(false)
                                            .desired_width(edit_w)
                                            .margin(Margin::symmetric(2.0, 4.0)),
                                    );
                                    if self.focus_input {
                                        resp.request_focus();
                                        self.focus_input = false;
                                    }
                                    if resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                    {
                                        self.send_input();
                                        resp.request_focus();
                                    }
                                    if resp.has_focus() {
                                        if ui.input(|i| i.key_pressed(egui::Key::ArrowUp)) {
                                            self.history_prev();
                                        }
                                        if ui.input(|i| i.key_pressed(egui::Key::ArrowDown)) {
                                            self.history_next();
                                        }
                                        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                                            self.input.clear();
                                        }
                                    }
                                    let x = ui.add(
                                        egui::Label::new(
                                            egui::RichText::new("×")
                                                .font(font(FS12))
                                                .color(if self.input.is_empty() { MUTED } else { SUB }),
                                        )
                                        .sense(Sense::click()),
                                    );
                                    if x.clicked() {
                                        self.input.clear();
                                    }
                                });
                            });
                    },
                );
                if button(ui, "发送", BtnKind::Primary, true, bold(FS9), 18.0, 6.0, 0.0, 8.0)
                    .clicked()
                {
                    self.send_input();
                }
            });
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new("回车发送 · ↑↓ 历史指令 · 右键复制 / 保存 · 自动落盘 logs/")
                    .font(font(FS8))
                    .color(Color32::from_rgb(0x98, 0xA2, 0xB3)),
            );
        });
    }
}

/// 估算字符在等宽日志中的显示列数（ASCII / 箭头 / 制表符按 1 列，中文及全角符号按 2 列）。
fn char_cols(c: char) -> usize {
    let u = c as u32;
    if u < 0x80 {
        1
    } else if (0x2190..=0x21FF).contains(&u)
        || (0x2500..=0x257F).contains(&u)
        || u == 0x00B7
    {
        1
    } else {
        2
    }
}

/// 一行日志在给定列宽下折行后的视觉行数（与 `wrap_segments` 的分行规则保持一致）。
fn line_visual_rows(line: &AtLogLine, max_cols: usize, chip_ts: bool) -> usize {
    let msg_col = line.msg_col(chip_ts);
    let indent = msg_col.min(max_cols.saturating_sub(8));
    let mut rows = 1usize;
    let mut cur = 0usize;
    let mut cap = max_cols.max(8);
    let mut feed = |w: usize, cur: &mut usize, rows: &mut usize, cap: &mut usize| {
        if *cur + w > *cap && *cur > 0 {
            *rows += 1;
            *cap = max_cols.saturating_sub(indent).max(8);
            *cur = 0;
        }
        *cur += w;
    };
    // 时间戳(可选) + 固定 5 列前缀，全部是 1 列宽字符
    for _ in 0..msg_col {
        feed(1, &mut cur, &mut rows, &mut cap);
    }
    for ch in line.text.chars() {
        let ch = if ch == '\t' { ' ' } else { ch };
        feed(char_cols(ch), &mut cur, &mut rows, &mut cap);
    }
    // 注释行正文末尾还有 " ──"（3 列）
    if matches!(line.kind, LineKind::Note(_)) {
        for _ in 0..3 {
            feed(1, &mut cur, &mut rows, &mut cap);
        }
    }
    rows
}

/// 把一行日志按显示列宽拆成多个视觉行（保留各段颜色）。
fn wrap_segments(
    segs: &[(String, Color32)],
    msg_col: usize,
    max_cols: usize,
) -> Vec<Vec<(String, Color32)>> {
    let indent = msg_col.min(max_cols.saturating_sub(8));
    let mut out: Vec<Vec<(String, Color32)>> = Vec::new();
    let mut cur: Vec<(String, Color32)> = Vec::new();
    let mut cur_cols = 0usize;
    let mut cap = max_cols.max(8);
    for (text, color) in segs {
        let mut buf = String::new();
        for ch in text.chars() {
            let ch = if ch == '\t' { ' ' } else { ch };
            let w = char_cols(ch);
            if cur_cols + w > cap && cur_cols > 0 {
                if !buf.is_empty() {
                    cur.push((std::mem::take(&mut buf), *color));
                }
                out.push(std::mem::take(&mut cur));
                cap = max_cols.saturating_sub(indent).max(8);
                cur_cols = 0;
            }
            buf.push(ch);
            cur_cols += w;
        }
        if !buf.is_empty() {
            cur.push((buf, *color));
        }
    }
    if !cur.is_empty() || out.is_empty() {
        out.push(cur);
    }
    out
}

/// 把过长的串口标签截断为 `…` 结尾。
pub fn fit_label(ui: &Ui, text: &str, font_id: FontId, max_w: f32) -> String {
    if text_w(ui, text, font_id.clone()) <= max_w {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.len() > 3 {
        chars.pop();
        let s: String = chars.iter().collect();
        if text_w(ui, &format!("{}…", s), font_id.clone()) <= max_w {
            let trimmed = s.trim_end_matches(|c| c == ' ' || c == '·' || c == '(');
            return format!("{}…", trimmed);
        }
    }
    "…".to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;

    fn panel() -> AtPanel {
        let (tx, _rx) = channel();
        let mut p = AtPanel::new(AtTerminal::new(tx), false);
        p.state = "connected".to_string();
        p
    }

    #[test]
    fn cereg_response_and_urc() {
        let mut p = panel();
        // 模块重启后尚未注册：应显示“未注册”，且不显示 0000 占位/GSM(0)
        p.parse_status("+CEREG: 2,0,\"0000\",\"00000000\",0,0,0");
        assert_eq!(p.stat("reg").0, "未注册");
        assert!(p.det_tac.is_none());
        assert!(p.det_ci.is_none());
        assert!(p.det_act.is_none());
        // 主动上报 URC（只有一个前导状态位）：注册状态与小区信息应即时更新
        p.parse_status("+CEREG: 1,\"e3d0\",\"00dc7304\",7");
        assert_eq!(p.stat("reg").0, "已注册（本地）");
        assert_eq!(p.det_tac.as_deref(), Some("e3d0"));
        assert_eq!(p.det_ci.as_deref(), Some("00dc7304"));
        assert_eq!(p.det_act, Some(7));
        // 查询应答（<n>,<stat>,...）
        p.parse_status("+CEREG: 2,1,\"1a2b\",\"03c9d4e1\",7");
        assert_eq!(p.det_tac.as_deref(), Some("1a2b"));
        assert_eq!(p.det_ci.as_deref(), Some("03c9d4e1"));
        assert_eq!(p.stat("reg").0, "已注册（本地）");
    }

    #[test]
    fn iccid_phone_imsi_ip_parsing() {
        let mut p = panel();
        p.parse_status("898604A31925C0037631");
        assert_eq!(p.det_iccid.as_deref(), Some("898604A31925C0037631"));
        p.parse_status("+CCID: 89860412345678901234");
        assert_eq!(p.det_iccid.as_deref(), Some("89860412345678901234"));
        p.parse_status("+CNUM: ,\"+8613800138000\",129");
        assert_eq!(p.det_phone.as_deref(), Some("+8613800138000"));
        p.poll_inflight = Some(("AT+CIMI".to_string(), "+CIMI:".to_string(), 9999999999.0));
        p.parse_status("460082306235303");
        assert_eq!(p.det_imsi.as_deref(), Some("460082306235303"));
        p.parse_status("+CGPADDR: 5,\"IPV4:10.63.50.91    IPV6:::1\"");
        assert_eq!(p.det_ipv4.as_deref(), Some("10.63.50.91"));
        // CGPADDR 的 IPV6 字段只有后 64 位接口标识 ::1，不能当作“未分配”，也不当作完整 IPv6 地址
        assert_eq!(p.det_ipv6.as_deref(), None);
        assert_eq!(p.det_ipv6_iid.as_deref(), Some("::1"));
        p.parse_status("+CGPADDR: 1,\"10.12.34.56\",\"2409:8900:1234:5678::1\"");
        assert_eq!(p.det_ipv4.as_deref(), Some("10.12.34.56"));
        assert_eq!(p.det_ipv6.as_deref(), Some("2409:8900:1234:5678::1"));
        p.parse_status("+CGPADDR: 5,\"IPV4:10.64.238.250 IPV6:::2:1:6E0A:A885\"");
        assert_eq!(p.det_ipv4.as_deref(), Some("10.64.238.250"));
        assert_eq!(p.det_ipv6_iid.as_deref(), Some("::2:1:6e0a:a885"));
        // 未拨号/未分配：IPV6:  :: → 没有接口标识
        p.parse_status("+CGPADDR: 5,\"IPV4:0.0.0.0    IPV6:  ::\"");
        assert_eq!(p.det_ipv6_iid, None);
    }

    #[test]
    fn cops_variants() {
        let mut p = panel();
        p.parse_status("+COPS: 0,2,\"46000\",7");
        assert_eq!(p.stat("oper").0, "中国移动");
        assert_eq!(p.det_cops_mode, Some(0));
        assert_eq!(p.det_cops_fmt, Some(2));
        assert_eq!(p.det_cops_act, Some(7));
        p.parse_status("+COPS: 0");
        assert_eq!(p.stat("oper").0, "未注册");
    }

    #[test]
    fn wrap_rows_match_segments() {
        let pal = palette(false);
        let cases: [(LineKind, &str); 7] = [
            (LineKind::Tx, "AT+CPIN?"),
            (LineKind::Rx(0), "+CEREG: 2,1,\"e3d0\",\"00dc7304\",7"),
            (LineKind::Rx(1), "OK"),
            (
                LineKind::Note(0),
                "这是一条很长的中文注释行，用来测试折行逻辑是否与视觉行数一致，包含 English symbols → ← ── 1234567890",
            ),
            (LineKind::Note(2), "短"),
            (
                LineKind::Script(0),
                "[I]-[socket:connect] 连接服务器 tcp://106.12.34.56:8080 成功，开始透传 → 1234567890",
            ),
            (LineKind::Script(4), "续行：+EEMGINFOSVC 1234567890"),
        ];
        for chip_ts in [true, false] {
            for max_cols in [12usize, 20, 33, 60, 120] {
                for (kind, text) in &cases {
                    let line =
                        AtLogLine::new("20:41:55.123".to_string(), *kind, text.to_string());
                    let segs = line.segs(chip_ts, &pal);
                    let chunks = wrap_segments(&segs, line.msg_col(chip_ts), max_cols);
                    assert_eq!(
                        line_visual_rows(&line, max_cols, chip_ts),
                        chunks.len(),
                        "kind={:?} chip_ts={} max_cols={}",
                        kind,
                        chip_ts,
                        max_cols
                    );
                }
            }
        }
    }

    #[test]
    fn plain_text_roundtrip() {
        let l = AtLogLine::new("17:38:53.043".to_string(), LineKind::Rx(1), "OK".to_string());
        assert_eq!(l.plain(), "17:38:53.043  RX ← OK");
        let n = AtLogLine::new("17:38:53.043".to_string(), LineKind::Note(0), "已就绪".to_string());
        assert_eq!(n.plain(), "17:38:53.043  ── 已就绪 ──");
        let s = AtLogLine::new(
            "17:38:53.043".to_string(),
            LineKind::Script(0),
            "[I]-[ril.sendat] AT+CSQ".to_string(),
        );
        assert_eq!(s.plain(), "17:38:53.043  LOG ← [I]-[ril.sendat] AT+CSQ");
    }

    #[test]
    fn script_log_levels_and_isolation() {
        let mut p = panel();
        // 脚本日志口数据：按前缀分级，且不参与 AT 状态解析
        p.handle_event(AtEvent::Script {
            text: "[I]-[ril.proatc] +CSQ: 24,0\r\n[W]-[audio] FILE priority error\r\n[E]-[net] fail\r\n[D]-[dbg] x\r\n  续行内容\r\n\r\n".to_string(),
        });
        let kinds: Vec<LineKind> = p.lines.iter().map(|l| l.kind).collect();
        assert_eq!(
            kinds,
            vec![
                LineKind::Script(0),
                LineKind::Script(1),
                LineKind::Script(2),
                LineKind::Script(3),
                LineKind::Script(4)
            ]
        );
        assert!(p.det_csq_rssi.is_none(), "脚本日志不应被当作 AT 应答解析");
        assert_eq!(p.lines[0].text.as_ref(), "[I]-[ril.proatc] +CSQ: 24,0");
        // 无换行残行：tick 超时后也会成行显示
        p.handle_event(AtEvent::Script {
            text: "[I]-[partial] tail".to_string(),
        });
        assert_eq!(p.lines.len(), 5);
        p.script_last = 0.0;
        p.tick(10.0);
        assert_eq!(p.lines.len(), 6);
        assert_eq!(p.lines[5].kind, LineKind::Script(0));
        // 暂停期间缓存，继续后补齐
        p.paused = true;
        p.handle_event(AtEvent::Script {
            text: "[W]-[pause] queued\r\n".to_string(),
        });
        assert_eq!(p.lines.len(), 6);
        p.toggle_pause(); // 暂停 → 恢复，按顺序补齐缓存
        assert!(!p.paused);
        assert!(p.lines.iter().any(|l| l.text.as_ref() == "[W]-[pause] queued"));
        // 关闭「脚本日志」开关后不再显示
        p.chip_script = false;
        let n = p.lines.len();
        p.handle_event(AtEvent::Script {
            text: "[I]-[hidden] x\r\n".to_string(),
        });
        assert_eq!(p.lines.len(), n);
    }

    #[test]
    fn official_refresh_params_parsing() {
        let mut p = panel();
        // AT+CESQ（官方日志真实返回）
        p.parse_status("+CESQ: 99,99,255,255,22,45");
        let c = p.det_cesq.expect("cesq");
        assert_eq!(c.rsrq, Some(22));
        assert_eq!(c.rsrp, Some(45));
        assert_eq!(p.det_cesq_raw, "+CESQ: 99,99,255,255,22,45");
        let tip = p.tooltip_sig();
        let text: Vec<String> = tip.rows.iter().map(|(k, v)| format!("{}={}", k, v)).collect();
        assert!(text.iter().any(|r| r.contains("RSRP=45（-95 dBm）")), "{:?}", text);
        assert!(text.iter().any(|r| r.contains("RSRQ=22（-8.5 dB）")), "{:?}", text);
        // AT+RFTEMPERATURE?
        p.parse_status("+RFTEMPERATURE: 17.85");
        assert_eq!(p.det_temp, Some(17.85));
        assert!(p
            .tooltip_sig()
            .rows
            .iter()
            .any(|(k, v)| k == "射频温度" && v == "17.85 ℃"));
        // AT+CBC（实测：+CBC: 1,65,3871 → 充电中、电量 65%、电压 3871 mV）
        p.parse_status("+CBC: 1,65,3871");
        assert_eq!(p.det_bat_bcs, Some(1));
        assert_eq!(p.det_bat_pct, Some(65));
        assert_eq!(p.det_vbat_mv, Some(3871));
        assert!(p
            .tooltip_vt()
            .rows
            .iter()
            .any(|(k, v)| k == "供电电压" && v.contains("3.871 V")));
        // AT+EEMGINFO?
        p.parse_status("+EEMGINFO: 3, 2");
        assert_eq!(p.det_eem_raw, "3, 2");
        // AT+CCLK?（时区以 15 分钟为单位：+32 = UTC+8）
        p.parse_status("+CCLK: \"26/12/26,21:02:41+32\"");
        assert_eq!(p.det_cclk.as_deref(), Some("2026-12-26 21:02:41（UTC+08:00）"));
        assert_eq!(fmt_cclk("26/12/26,21:02:41-20").as_deref(), Some("2026-12-26 21:02:41（UTC-05:00）"));
        // AT+CGDCONT?（官方日志真实返回，含 APN；IPV6 字段只有后 64 位接口标识）
        p.parse_status("+CGDCONT: 1,\"IPV4V6\",\"\",\"0.0.0.0\",0,0");
        assert_eq!(p.det_apn, None);
        p.parse_status("+CGDCONT: 5,\"IPV4V6\",\"cmiot\",\"IPV4:10.129.131.34    IPV6:::18F4:CF5F:393A:B953\",0,0");
        assert_eq!(p.det_apn.as_deref(), Some("cmiot"));
        assert_eq!(p.det_ipv4.as_deref(), Some("10.129.131.34"));
        assert_eq!(p.det_ipv6_iid.as_deref(), Some("::18f4:cf5f:393a:b953"));
        // *CGEV 主动上报（PDP 激活）：即时更新 APN / IPv4
        p.det_apn = None;
        p.det_ipv4 = None;
        p.parse_status("*CGEV: ACT,5,\"cmiot.MNC004.MCC460.GPRS\",\"10.129.131.34\"");
        assert_eq!(p.det_apn.as_deref(), Some("cmiot.MNC004.MCC460.GPRS"));
        assert_eq!(p.det_ipv4.as_deref(), Some("10.129.131.34"));
    }

    #[test]
    fn cgcontrdp_full_ipv6_parsing() {
        let mut p = panel();
        // 实测（正常卡，APN CMIOT，双栈）：点分字节打包 IPv4 + 16 字节 IPv6
        p.parse_status("+CGCONTRDP: 5,7,\"CMIOT.MNC002.MCC460.GPRS\",\"10.4.83.143.36.9.137.80.155.136.4.75.24.244.248.37.158.217.62.50\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\",,\"36.158.169.100\",\"36.158.151.124\"");
        assert_eq!(p.det_apn.as_deref(), Some("CMIOT.MNC002.MCC460.GPRS"));
        assert_eq!(p.det_ipv4.as_deref(), Some("10.4.83.143"));
        assert_eq!(p.det_ipv6.as_deref(), Some("2409:8950:9b88:44b:18f4:f825:9ed9:3e32"));
        assert_eq!(p.det_dns.as_deref(), Some("36.158.169.100 / 36.158.151.124"));
        // 实测：CGPADDR 显示 IPV6:::1 时，CGCONTRDP 给出完整地址 2409:8d50:fc4:7a4::1
        p.parse_status("+CGPADDR: 5,\"IPV4:10.86.128.135    IPV6:::1\"");
        assert_eq!(p.det_ipv6_iid.as_deref(), Some("::1"));
        p.parse_status("+CGCONTRDP: 5,5,\"CMIOT.MNC008.MCC460.GPRSM\",\"10.86.128.135.36.9.141.80.15.196.7.164.0.0.0.0.0.0.0.1\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\",,\"36.158.151.124\",\"36.158.169.100\"");
        assert_eq!(p.det_ipv4.as_deref(), Some("10.86.128.135"));
        assert_eq!(p.det_ipv6.as_deref(), Some("2409:8d50:fc4:7a4::1"));
        // 随后到达的 CGPADDR（只有 IID）不应覆盖完整 IPv6 地址
        p.parse_status("+CGPADDR: 5,\"IPV4:10.86.128.135    IPV6:::1\"");
        assert_eq!(p.det_ipv6.as_deref(), Some("2409:8d50:fc4:7a4::1"));
        // 纯 IPv6 上下文（16 字节）且 IID 全 0：按已分配前缀显示
        p.parse_status("+CGCONTRDP: 6,6,\"CMIOT.MNC008.MCC460.GPRS\",\"36.9.141.80.15.196.7.167.0.0.0.0.0.0.0.0\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\",,\"\",\"\"");
        assert_eq!(p.det_ipv4.as_deref(), Some(""));
        assert_eq!(p.det_ipv6.as_deref(), Some("2409:8d50:fc4:7a7::"));
        // 本地地址全 0（未拨号）：IPv4 / IPv6 均为空
        let (v4, v6) = decode_cgcontrdp_addr("0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0");
        assert_eq!(v4, "");
        assert_eq!(v6, "");
        // 悬浮窗：拿到完整 IPv6 时直接显示；只有 IID 时给出明确说明而不是误报“单栈 IPv4”
        p.det_ipv6 = Some("2409:8d50:fc4:7a4::1".to_string());
        p.det_ipv6_iid = Some("::1".to_string());
        let tip = p.tooltip_reg();
        assert!(tip.rows.iter().any(|(k, v)| k == "网络 IP v6" && v == "2409:8d50:fc4:7a4::1"));
        p.det_ipv6 = Some(String::new());
        let tip = p.tooltip_reg();
        assert!(tip
            .rows
            .iter()
            .any(|(k, v)| k == "网络 IP v6" && v.contains("接口标识 ::1")));
    }
}

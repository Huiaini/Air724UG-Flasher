//! AT 实时终端串口引擎：后台读线程 + 断线自动重连 + 演示模式（虚拟 8910 模块）。
use crate::ports::{
    classify_port, comports, find_user_log_port, list_serial_ports, short_error, AtPortInfo,
    PortInfo, PortKind, DEMO_DEVICE,
};
use std::collections::VecDeque;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub fn now_secs() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// AT 终端事件（对应 Python 版的 queue 元组）。
#[derive(Clone, Debug)]
pub enum AtEvent {
    State {
        state: String,
        text: String,
        device: Option<String>,
    },
    Note {
        level: String,
        text: String,
    },
    Rx {
        text: String,
        nbytes: usize,
    },
    Tx {
        text: String,
        nbytes: usize,
    },
    /// LuatOS 脚本日志（来自独立 user_log 口，纯文本行：[I]-[tag] 内容）
    Script {
        text: String,
    },
}

/// 去掉 ANSI 转义序列。
pub fn strip_ansi(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == 0x1b && i + 1 < b.len() && b[i + 1] == b'[' {
            let mut j = i + 2;
            while j < b.len() && (b[j].is_ascii_digit() || b[j] == b';' || b[j] == b'?') {
                j += 1;
            }
            // 中间参数字节 0x20-0x2F
            while j < b.len() && (0x20..=0x2f).contains(&b[j]) {
                j += 1;
            }
            if j < b.len() && (0x40..=0x7e).contains(&b[j]) {
                i = j + 1;
                continue;
            }
        }
        // 安全复制一个 UTF-8 字符
        let ch_len = utf8_char_len(b[i]);
        let end = (i + ch_len).min(b.len());
        out.push_str(&s[i..end]);
        i = end;
    }
    out
}

fn utf8_char_len(b: u8) -> usize {
    if b < 0x80 {
        1
    } else if b >> 5 == 0b110 {
        2
    } else if b >> 4 == 0b1110 {
        3
    } else if b >> 3 == 0b11110 {
        4
    } else {
        1
    }
}

/// 增量 UTF-8 解码（跨 chunk 的多字节字符安全）。
pub struct Utf8Stream {
    pending: Vec<u8>,
}

impl Utf8Stream {
    pub fn new() -> Self {
        Utf8Stream {
            pending: Vec::new(),
        }
    }
    pub fn feed(&mut self, data: &[u8]) -> String {
        self.pending.extend_from_slice(data);
        let mut out = String::new();
        loop {
            match std::str::from_utf8(&self.pending) {
                Ok(s) => {
                    out.push_str(s);
                    self.pending.clear();
                    break;
                }
                Err(e) => {
                    let valid = e.valid_up_to();
                    if valid > 0 {
                        out.push_str(std::str::from_utf8(&self.pending[..valid]).unwrap_or(""));
                    }
                    match e.error_len() {
                        Some(bad) => {
                            out.push('\u{FFFD}');
                            self.pending.drain(..valid + bad);
                        }
                        None => {
                            self.pending.drain(..valid);
                            break;
                        }
                    }
                }
            }
        }
        out
    }
}

/// 换行归一：\r\n、\r 统一为 \n（跨 chunk 正确处理）。
pub struct NlNorm {
    pending_cr: bool,
}

impl NlNorm {
    pub fn new() -> Self {
        NlNorm { pending_cr: false }
    }
    pub fn feed(&mut self, s: &str) -> String {
        let mut out = String::with_capacity(s.len());
        for ch in s.chars() {
            if ch == '\r' {
                out.push('\n');
                self.pending_cr = true;
            } else if ch == '\n' {
                if self.pending_cr {
                    self.pending_cr = false;
                } else {
                    out.push('\n');
                }
            } else {
                self.pending_cr = false;
                out.push(ch);
            }
        }
        out
    }
}

// --------------------------------------------------------------------------- //
// 演示模式：虚拟 8910 模块（模拟型号 Air724UG 的 AT 返回）
// --------------------------------------------------------------------------- //
static DEMO_ABSENT_UNTIL: Mutex<f64> = Mutex::new(0.0);

const BOOT_BANNER: &[u8] = b"\r\nRDY\r\n+CPIN: READY\r\nSMS Ready\r\n";
const URCS: [&[u8]; 3] = [
    b"\r\n+CEREG: 1,\"1A2B\",\"03C9D4E1\",7\r\n",
    b"\r\n*CGEV: ACT,5,\"cmiot.MNC004.MCC460.GPRS\",\"10.92.217.162\"\r\n",
    b"\r\n+QIURC: \"recv\",0\r\n",
];

struct DemoState {
    out: VecDeque<u8>,
    pending: Vec<(f64, Vec<u8>)>,
    line: String,
    echo: bool,
    closed: bool,
    dead: bool,
    csq: i32,
    rng: u32,
    boot_at: f64,
    next_urc: f64,
    urc_idx: i32,
}

struct DemoSerial {
    baud: u32,
    st: Mutex<DemoState>,
    cv: Condvar,
}

fn demo_absent_until() -> f64 {
    *DEMO_ABSENT_UNTIL.lock().unwrap()
}

fn set_demo_absent_until(v: f64) {
    *DEMO_ABSENT_UNTIL.lock().unwrap() = v;
}

fn open_demo(baud: u32) -> Result<DemoSerial, String> {
    if now_secs() < demo_absent_until() {
        return Err("虚拟模块重启中，设备暂时离线".to_string());
    }
    let now = now_secs();
    Ok(DemoSerial {
        baud,
        st: Mutex::new(DemoState {
            out: VecDeque::new(),
            pending: Vec::new(),
            line: String::new(),
            echo: true,
            closed: false,
            dead: false,
            csq: 24,
            rng: 0x724,
            boot_at: now + 0.35,
            next_urc: now + 9.0,
            urc_idx: -1,
        }),
        cv: Condvar::new(),
    })
}

impl DemoState {
    fn next_rand(&mut self) -> f64 {
        // xorshift32 → [0,1)
        let mut x = self.rng;
        x ^= x << 13;
        x ^= x >> 17;
        x ^= x << 5;
        self.rng = x;
        (x as f64) / (u32::MAX as f64)
    }
    fn push(&mut self, payload: &[u8]) {
        if self.closed || self.dead {
            return;
        }
        self.out.extend(payload.iter().copied());
    }
    fn on_cmd(&mut self, cmd: &str) {
        let now = now_secs();
        if self.echo {
            let echo = format!("{}\r", cmd);
            self.push(echo.as_bytes());
        }
        let up = cmd.trim().to_uppercase();
        let (lines, delay, reboot) = self.reply(&up);
        let body = if lines.is_empty() {
            Vec::new()
        } else {
            format!("\r\n{}\r\n", lines.join("\r\n")).into_bytes()
        };
        if reboot {
            self.pending.push((now + 0.04, body));
            self.pending.push((now + 0.32, b"__REBOOT__".to_vec()));
        } else {
            self.pending.push((now + delay, body));
        }
    }
    fn reply(&mut self, up: &str) -> (Vec<String>, f64, bool) {
        let delay = 0.035 + (up.len().min(40) as f64) * 0.0008;
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        match up {
            "AT" => (s(&["OK"]), delay, false),
            "ATI" => (
                s(&["AirM2M_Air724UG_V401874_LTE_AT", "OK"]),
                delay,
                false,
            ),
            "AT+CGMR" => (
                s(&["+CGMR: \"AirM2M_Air724UG_V401874_LTE_AT\"", "OK"]),
                delay,
                false,
            ),
            "AT+CGMI" => (s(&["+CGMI: \"AirM2M\"", "OK"]), delay, false),
            "AT+CGMM" => {
                // 演示模式默认 Air724UG；可用环境变量 LUAT8910_DEMO_MODEL 模拟其它支持型号（测试机型自动切换）
                let m = std::env::var("LUAT8910_DEMO_MODEL").unwrap_or_else(|_| "Air724UG".to_string());
                (
                    vec![format!("+CGMM: \"{}\"", m.trim()), "OK".to_string()],
                    delay,
                    false,
                )
            }
            "AT+VER" => (
                s(&["AirM2M_Air724UG_V401874_LTE_AT", "OK"]),
                delay,
                false,
            ),
            "AT^HVER" => (s(&["^HVER: RDA8910", "OK"]), delay, false),
            "AT*I" => (
                s(&[
                    "Manufacturer: AirM2M",
                    "Model: Air724UG",
                    "Revision: AirM2M_Air724UG_V401874_LTE_AT",
                    "ATVer: 193",
                    "HWVer: A10",
                    "Buildtime: Jun 13 2020 17:55:20",
                    "IMEI: 866425031234567",
                    "ICCID: 89860412345678901234",
                    "IMSI: 460041234567890",
                    "OK",
                ]),
                delay,
                false,
            ),
            "AT+CGSN" => (s(&["866425031234567", "OK"]), delay, false),
            "AT+CIMI" => (s(&["460041234567890", "OK"]), delay, false),
            "AT+CCID" => (s(&["898604A31925C0037631", "OK"]), delay, false),
            "AT+ICCID" => (s(&["+ICCID: 898604A31925C0037631", "OK"]), delay, false),
            "AT+CNUM" => (s(&["+CNUM: ,\"+8613800138000\",129", "OK"]), delay, false),
            "AT+CGPADDR" => (
                s(&["+CGPADDR: 5,\"IPV4:10.92.217.162    IPV6:::1\"", "OK"]),
                delay,
                false,
            ),
            "AT+CPIN?" => (s(&["+CPIN: READY", "OK"]), delay, false),
            "AT+CSQ" => {
                let delta = (self.next_rand() * 3.0) as i32 - 1;
                self.csq = (self.csq + delta).clamp(16, 28);
                (vec![format!("+CSQ: {},0", self.csq), "OK".to_string()], delay, false)
            }
            "AT+CREG?" => (
                s(&["+CREG: 2,1,\"e3d0\",\"00dc7304\",7", "OK"]),
                delay,
                false,
            ),
            "AT+CESQ" => (
                s(&["+CESQ: 99,99,255,255,25,52", "OK"]),
                delay,
                false,
            ),
            "AT^SYSINFO" => (
                s(&["^SYSINFO: 2,3,0,17,1,7", "OK"]),
                delay,
                false,
            ),
            "AT+CGCONTRDP" => (
                s(&[
                    "+CGCONTRDP: 5,5,\"CMIOT.MNC008.MCC460.GPRS\",\"10.92.217.162.36.9.141.80.15.196.7.164.0.0.0.0.0.0.0.1\",\"0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0.0\",,\"36.158.151.124\",\"36.158.169.100\"",
                    "OK",
                ]),
                delay,
                false,
            ),
            "AT+CEREG?" => (
                s(&["+CEREG: 2,1,\"e3d0\",\"00dc7304\",7", "OK"]),
                delay,
                false,
            ),
            "AT+CREG=2" | "AT+CGREG=2" | "AT+CEREG=2" => (s(&["OK"]), delay, false),
            "AT+RFTEMPERATURE?" => (s(&["+RFTEMPERATURE: 17.85", "OK"]), delay, false),
            "AT+CBC" => (s(&["+CBC: 1,65,3871", "OK"]), delay, false),
            "AT+EEMOPT=1" => (s(&["OK"]), delay, false),
            "AT+EEMGINFO?" => (s(&["+EEMGINFO: 3, 2", "OK"]), delay, false),
            "AT+CCLK?" => (
                s(&["+CCLK: \"26/12/26,21:02:41+32\"", "OK"]),
                delay,
                false,
            ),
            "AT+CGATT?" => (s(&["+CGATT: 1", "OK"]), delay, false),
            "AT+COPS?" => (s(&["+COPS: 0,2,\"46000\",7", "OK"]), delay, false),
            "AT+IPR?" => (s(&["+IPR: 115200", "OK"]), delay, false),
            "AT+CGDCONT?" => (
                s(&[
                    "+CGDCONT: 1,\"IPV4V6\",\"\",\"0.0.0.0\",0,0",
                    "+CGDCONT: 5,\"IPV4V6\",\"cmiot\",\"IPV4:10.92.217.162    IPV6:::1\",0,0",
                    "OK",
                ]),
                delay,
                false,
            ),
            "ATE0" => {
                self.echo = false;
                (s(&["OK"]), delay, false)
            }
            "ATE1" => {
                self.echo = true;
                (s(&["OK"]), delay, false)
            }
            "AT+RESET" | "AT+RST" | "AT+CRESET" | "AT+CFUN=1,1" => {
                (s(&["OK"]), delay, true)
            }
            _ => (s(&["ERROR"]), delay, false),
        }
    }
    /// 推进虚拟时钟：开机 URC、待发送应答、周期 URC。
    fn pump(&mut self) {
        let now = now_secs();
        if !self.dead && self.boot_at > 0.0 && now >= self.boot_at {
            self.out.extend(BOOT_BANNER.iter().copied());
            self.boot_at = 0.0;
        }
        if !self.dead && !self.pending.is_empty() {
            let mut due: Vec<(f64, Vec<u8>)> = Vec::new();
            let mut rest: Vec<(f64, Vec<u8>)> = Vec::new();
            for item in self.pending.drain(..) {
                if item.0 <= now {
                    due.push(item);
                } else {
                    rest.push(item);
                }
            }
            self.pending = rest;
            for (_, payload) in due {
                if payload == b"__REBOOT__" {
                    set_demo_absent_until(now + 1.9);
                    self.dead = true;
                    self.out.clear();
                    break;
                }
                if !self.dead {
                    self.out.extend(payload.iter().copied());
                }
            }
        }
        if !self.dead && now >= self.next_urc {
            let r = self.next_rand();
            self.next_urc = now + 9.0 + r * 6.0;
            self.urc_idx = (self.urc_idx + 1) % URCS.len() as i32;
            self.out.extend(URCS[self.urc_idx as usize].iter().copied());
        }
    }
}

impl DemoSerial {
    fn read(&self, size: usize) -> Result<Vec<u8>, String> {
        let mut st = self.st.lock().unwrap();
        if st.dead {
            return Err("虚拟模块重启中，串口已断开".to_string());
        }
        st.pump();
        if st.out.is_empty() && !st.closed && !st.dead {
            let (mut g, _) = self
                .cv
                .wait_timeout(st, Duration::from_millis(12))
                .unwrap();
            g.pump();
            st = g;
        }
        if st.dead {
            return Err("虚拟模块重启中，串口已断开".to_string());
        }
        let n = size.max(1).min(st.out.len());
        let data: Vec<u8> = st.out.drain(..n).collect();
        Ok(data)
    }
    fn write(&self, data: &[u8]) -> Result<usize, String> {
        let mut st = self.st.lock().unwrap();
        if st.dead || st.closed {
            return Err("串口已关闭".to_string());
        }
        let text = String::from_utf8_lossy(data).to_string();
        for ch in text.chars() {
            if ch == '\r' || ch == '\n' {
                if !st.line.is_empty() {
                    let cmd = std::mem::take(&mut st.line);
                    st.on_cmd(&cmd);
                }
            } else {
                st.line.push(ch);
            }
        }
        self.cv.notify_all();
        Ok(data.len())
    }
    fn reset_input_buffer(&self) {
        let mut st = self.st.lock().unwrap();
        st.out.clear();
    }
    fn close(&self) {
        let mut st = self.st.lock().unwrap();
        st.closed = true;
        self.cv.notify_all();
    }
}

enum Stream {
    Real(Box<dyn serialport::SerialPort>),
    Demo(DemoSerial),
}

impl Stream {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, std::io::Error> {
        match self {
            Stream::Real(s) => s.read(buf),
            Stream::Demo(d) => match d.read(buf.len()) {
                Ok(v) => {
                    let n = v.len();
                    buf[..n].copy_from_slice(&v);
                    Ok(n)
                }
                Err(e) => Err(std::io::Error::new(std::io::ErrorKind::Other, e)),
            },
        }
    }
    fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        match self {
            Stream::Real(s) => {
                s.write_all(data).map_err(|e| e.to_string())?;
                let _ = s.flush();
                Ok(())
            }
            Stream::Demo(d) => {
                d.write(data)?;
                Ok(())
            }
        }
    }
    fn bytes_to_read(&mut self) -> usize {
        match self {
            Stream::Real(s) => s.bytes_to_read().unwrap_or(0) as usize,
            Stream::Demo(d) => d.st.lock().unwrap().out.len(),
        }
    }
    fn reset_input_buffer(&mut self) {
        match self {
            Stream::Real(s) => {
                let _ = s.clear(serialport::ClearBuffer::Input);
            }
            Stream::Demo(d) => d.reset_input_buffer(),
        }
    }
    fn close(&mut self) {
        if let Stream::Demo(d) = self {
            d.close();
        }
    }
}

// --------------------------------------------------------------------------- //
// 串口收发引擎
// --------------------------------------------------------------------------- //
struct TermInner {
    tx: Sender<AtEvent>,
    want: AtomicBool,
    connected: AtomicBool,
    device: Mutex<String>,
    /// 待发送队列：UI 线程只入队（不阻塞），串口读写全部由终端线程完成。
    write_q: Mutex<VecDeque<u8>>,
    reboot_ms: AtomicU32, // 最近发送重启指令的毫秒时间戳（低 32 位，仅用于 10s 窗口判断）
    thread: Mutex<Option<JoinHandle<()>>>,
    /// 脚本日志读取线程（独立 user_log 口）
    log_thread: Mutex<Option<JoinHandle<()>>>,
}

pub struct AtTerminal {
    inner: Arc<TermInner>,
}

fn now_ms32() -> u32 {
    (now_secs() * 1000.0) as u64 as u32
}

fn ms_since(stamp: u32) -> f64 {
    let now = (now_secs() * 1000.0) as u64 as u32;
    now.wrapping_sub(stamp) as f64 / 1000.0
}

impl AtTerminal {
    pub fn new(tx: Sender<AtEvent>) -> Self {
        AtTerminal {
            inner: Arc::new(TermInner {
                tx,
                want: AtomicBool::new(false),
                connected: AtomicBool::new(false),
                device: Mutex::new(String::new()),
                write_q: Mutex::new(VecDeque::new()),
                reboot_ms: AtomicU32::new(0),
                thread: Mutex::new(None),
                log_thread: Mutex::new(None),
            }),
        }
    }

    pub fn connected(&self) -> bool {
        self.inner.connected.load(Ordering::SeqCst)
    }

    pub fn device(&self) -> String {
        self.inner.device.lock().unwrap().clone()
    }

    fn emit(&self, ev: AtEvent) {
        let _ = self.inner.tx.send(ev);
    }

    pub fn connect(&self, device: &str, baud: u32, demo: bool) {
        self.disconnect(true);
        let demo = demo || device == DEMO_DEVICE;
        *self.inner.device.lock().unwrap() = device.to_string();
        self.inner.want.store(true, Ordering::SeqCst);
        let inner = self.inner.clone();
        let dev = device.to_string();
        let handle = thread::Builder::new()
            .name("at-terminal".to_string())
            .spawn(move || run_terminal(inner, dev, baud, demo))
            .ok();
        *self.inner.thread.lock().unwrap() = handle;
        // 脚本日志线程：独立打开 user_log 口（COM6），与 AT 口互不影响
        let log_inner = self.inner.clone();
        let log_handle = thread::Builder::new()
            .name("script-log".to_string())
            .spawn(move || run_script_log(log_inner, demo))
            .ok();
        *self.inner.log_thread.lock().unwrap() = log_handle;
    }

    pub fn disconnect(&self, quiet: bool) {
        let was = self.inner.connected.swap(false, Ordering::SeqCst);
        self.inner.want.store(false, Ordering::SeqCst);
        self.inner.write_q.lock().unwrap().clear();
        // 终端线程读超时只有十几毫秒，这里等它退出并关闭串口句柄，确保刷机工具能立刻打开串口
        let handle = self.inner.thread.lock().unwrap().take();
        if let Some(h) = handle {
            if h.thread().id() != thread::current().id() {
                let _ = h.join();
            }
        }
        // 脚本日志线程同样退出并释放 user_log 口（刷机/断开时一起释放）
        let log_handle = self.inner.log_thread.lock().unwrap().take();
        if let Some(h) = log_handle {
            if h.thread().id() != thread::current().id() {
                let _ = h.join();
            }
        }
        if !quiet {
            if was {
                self.emit(AtEvent::Note {
                    level: "info".to_string(),
                    text: "已断开连接".to_string(),
                });
            }
            self.emit(AtEvent::State {
                state: "disconnected".to_string(),
                text: "未连接".to_string(),
                device: None,
            });
        }
    }

    /// 非阻塞发送：只把数据放进发送队列，真正的串口写入由终端线程完成，
    /// 避免界面线程等待串口锁/写超时导致掉帧卡顿。
    pub fn send(&self, payload: &[u8], echo_text: Option<&str>) -> bool {
        if !self.inner.connected.load(Ordering::SeqCst) {
            return false;
        }
        if let Some(t) = echo_text {
            self.emit(AtEvent::Tx {
                text: t.to_string(),
                nbytes: payload.len(),
            });
        }
        {
            let mut q = self.inner.write_q.lock().unwrap();
            if q.len() > 128 * 1024 {
                return false;
            }
            q.extend(payload.iter().copied());
        }
        let up = String::from_utf8_lossy(payload).to_uppercase();
        if ["AT+RESET", "AT+RST", "AT+CRESET", "AT+CFUN=1,1"]
            .iter()
            .any(|k| up.contains(k))
        {
            self.inner.reboot_ms.store(now_ms32(), Ordering::SeqCst);
        }
        true
    }

    fn find_replacement(device: &str) -> Option<String> {
        let ports = list_serial_ports(false);
        if ports.iter().any(|p| p.device == device) {
            return None;
        }
        ports
            .iter()
            .find(|p| p.kind == PortKind::At)
            .map(|p| p.device.clone())
    }
}

fn reboot_window(inner: &TermInner) -> bool {
    let stamp = inner.reboot_ms.load(Ordering::SeqCst);
    stamp != 0 && ms_since(stamp) < 10.0
}

fn open_stream(device: &str, baud: u32, demo: bool) -> Result<Stream, String> {
    if demo || device == DEMO_DEVICE {
        return open_demo(baud).map(Stream::Demo);
    }
    let ser = serialport::new(device, baud)
        .data_bits(serialport::DataBits::Eight)
        .parity(serialport::Parity::None)
        .stop_bits(serialport::StopBits::One)
        .timeout(Duration::from_millis(15))
        .open()
        .map_err(|e| e.to_string())?;
    Ok(Stream::Real(ser))
}

fn open_fail_reason(device: &str, err: &str) -> String {
    if device != DEMO_DEVICE && comports().iter().all(|p| p.device != device) {
        return "串口不存在（设备可能已拔出）".to_string();
    }
    short_error(err)
}

/// 可被断开信号打断的休眠（避免 disconnect 长时间 join 阻塞界面）。
fn sleep_want(inner: &TermInner, ms: u64) -> bool {
    let deadline = std::time::Instant::now() + Duration::from_millis(ms);
    while std::time::Instant::now() < deadline {
        if !inner.want.load(Ordering::SeqCst) {
            return false;
        }
        thread::sleep(Duration::from_millis(10));
    }
    inner.want.load(Ordering::SeqCst)
}

fn run_terminal(inner: Arc<TermInner>, mut device: String, baud: u32, demo: bool) {
    let emit = |ev: AtEvent| {
        let _ = inner.tx.send(ev);
    };
    let mut attempts = 0u32;
    let mut ever_connected = false;
    emit(AtEvent::State {
        state: "connecting".to_string(),
        text: format!("正在连接 {} …", device),
        device: Some(device.clone()),
    });

    while inner.want.load(Ordering::SeqCst) {
        attempts += 1;
        let mut stream = match open_stream(&device, baud, demo) {
            Ok(s) => s,
            Err(err) => {
                if attempts == 1 && !ever_connected {
                    emit(AtEvent::State {
                        state: "reconnecting".to_string(),
                        text: format!("等待 {} 接入 …", device),
                        device: Some(device.clone()),
                    });
                    emit(AtEvent::Note {
                        level: "warn".to_string(),
                        text: format!(
                            "无法打开 {}：{}；等待设备接入 …",
                            device,
                            open_fail_reason(&device, &err)
                        ),
                    });
                } else if reboot_window(&inner) {
                    if attempts == 1 {
                        emit(AtEvent::Note {
                            level: "info".to_string(),
                            text: format!("模块正在重启，等待 {} 重新接入 …", device),
                        });
                    }
                } else if attempts % 16 == 0 {
                    emit(AtEvent::Note {
                        level: "warn".to_string(),
                        text: format!("仍在等待 {} 重新接入 …", device),
                    });
                }
                if !demo && attempts % 4 == 0 {
                    if let Some(new_dev) = AtTerminal::find_replacement(&device) {
                        if new_dev != device {
                            emit(AtEvent::Note {
                                level: "info".to_string(),
                                text: format!("检测到新的 AT 口 {}，自动切换并重连", new_dev),
                            });
                            device = new_dev;
                            *inner.device.lock().unwrap() = device.clone();
                            attempts = 0;
                            emit(AtEvent::State {
                                state: "reconnecting".to_string(),
                                text: format!("等待 {} 接入 …", device),
                                device: Some(device.clone()),
                            });
                        }
                    }
                }
                if !sleep_want(&inner, 550) {
                    break;
                }
                continue;
            }
        };

        inner.connected.store(true, Ordering::SeqCst);
        attempts = 0;
        if !ever_connected {
            emit(AtEvent::State {
                state: "connected".to_string(),
                text: format!("已连接 {} @ {}", device, baud),
                device: Some(device.clone()),
            });
            let extra = if demo {
                "（演示模式 · 虚拟 8910 模块）"
            } else {
                ""
            };
            emit(AtEvent::Note {
                level: "ok".to_string(),
                text: format!("已连接 {} @ {}，8N1{}", device, baud, extra),
            });
        } else {
            emit(AtEvent::State {
                state: "connected".to_string(),
                text: format!("已重新连接 {} @ {}", device, baud),
                device: Some(device.clone()),
            });
            emit(AtEvent::Note {
                level: "ok".to_string(),
                text: format!("已重新连接 {} @ {}（自动重连）", device, baud),
            });
        }
        ever_connected = true;

        let mut dec = Utf8Stream::new();
        let mut norm = NlNorm::new();
        let mut read_err: Option<String> = None;
        while inner.want.load(Ordering::SeqCst) {
            // 1) 优先处理发送队列（由界面线程入队，串口写入只在本线程进行）
            let mut pending: Vec<u8> = Vec::new();
            {
                let mut q = inner.write_q.lock().unwrap();
                if !q.is_empty() {
                    pending.extend(q.drain(..));
                }
            }
            if !pending.is_empty() {
                if let Err(e) = stream.write_all(&pending) {
                    emit(AtEvent::Note {
                        level: "err".to_string(),
                        text: format!("发送失败：{}", short_error(&e)),
                    });
                }
            }
            // 2) 短超时读取，保证断开/释放串口足够快
            let mut buf = [0u8; 4096];
            let n = stream.bytes_to_read();
            let want = if n > 0 { n.min(4096) } else { 1 };
            match stream.read(&mut buf[..want]) {
                Ok(0) => {}
                Ok(n) => {
                    let text = norm.feed(&dec.feed(&buf[..n]));
                    if !text.is_empty() {
                        emit(AtEvent::Rx {
                            text,
                            nbytes: n,
                        });
                    }
                }
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock
                    {
                        continue;
                    }
                    if !inner.want.load(Ordering::SeqCst) {
                        break;
                    }
                    read_err = Some(short_error(&e.to_string()));
                    break;
                }
            }
        }
        stream.close();
        drop(stream);
        inner.connected.store(false, Ordering::SeqCst);
        inner.write_q.lock().unwrap().clear();
        if !inner.want.load(Ordering::SeqCst) {
            break;
        }
        emit(AtEvent::State {
            state: "reconnecting".to_string(),
            text: format!("{} 连接中断，等待重新接入 …", device),
            device: Some(device.clone()),
        });
        if reboot_window(&inner) {
            emit(AtEvent::Note {
                level: "info".to_string(),
                text: "模块重启中，串口已断开；等待设备重新接入 …".to_string(),
            });
        } else {
            emit(AtEvent::Note {
                level: "warn".to_string(),
                text: format!(
                    "连接中断：{}；等待设备重新接入 …",
                    read_err.unwrap_or_else(|| "串口已断开".to_string())
                ),
            });
        }
        if !sleep_want(&inner, 150) {
            break;
        }
    }
    inner.connected.store(false, Ordering::SeqCst);
    inner.write_q.lock().unwrap().clear();
}

// 供 UI 侧使用的端口列表转发（避免 UI 直接依赖 ports 细节）
pub fn ports_for_ui(include_demo: bool) -> Vec<AtPortInfo> {
    list_serial_ports(include_demo)
}

pub fn classify(p: &PortInfo) -> PortKind {
    classify_port(p)
}

/// 脚本日志读取线程：打开 LuatOS user_log 口（PID 0x4e00 接口 2，Windows 显示为
/// “LUAT USB Device 0 Modem”），拉高 DTR/RTS 后读取纯文本脚本日志行并发送到界面。
/// 与 AT 终端线程独立：AT 口重连/刷机释放不影响本线程的独立生命周期（同受 want 控制）。
fn run_script_log(inner: Arc<TermInner>, demo: bool) {
    let emit = |ev: AtEvent| {
        let _ = inner.tx.send(ev);
    };
    if demo {
        run_demo_script_log(&inner, &emit);
        return;
    }
    let mut announced: Option<String> = None;
    let mut warned_missing = false;
    while inner.want.load(Ordering::SeqCst) {
        let Some(dev) = find_user_log_port() else {
            announced = None;
            if !warned_missing {
                warned_missing = true;
                emit(AtEvent::Note {
                    level: "info".to_string(),
                    text: "未检测到脚本日志口（LUAT USB Device 0 Modem），当前仅显示 AT 数据流".to_string(),
                });
            }
            if !sleep_want(&inner, 500) {
                break;
            }
            continue;
        };
        warned_missing = false;
        let opened = serialport::new(&dev, 921600)
            .data_bits(serialport::DataBits::Eight)
            .parity(serialport::Parity::None)
            .stop_bits(serialport::StopBits::One)
            .timeout(Duration::from_millis(15))
            .open();
        let mut port = match opened {
            Ok(p) => p,
            Err(_) => {
                if !sleep_want(&inner, 500) {
                    break;
                }
                continue;
            }
        };
        // 关键：拉高 DTR/RTS 后模块才开始向 user_log 口输出脚本日志
        let _ = port.write_data_terminal_ready(true);
        let _ = port.write_request_to_send(true);
        if announced.as_deref() != Some(dev.as_str()) {
            announced = Some(dev.clone());
            emit(AtEvent::Note {
                level: "ok".to_string(),
                text: format!("脚本日志口 {} 已连接（LuatOS 用户日志，脚本打印实时显示）", dev),
            });
        }
        let mut dec = Utf8Stream::new();
        let mut norm = NlNorm::new();
        let mut buf = [0u8; 4096];
        while inner.want.load(Ordering::SeqCst) {
            match port.read(&mut buf) {
                Ok(0) => {}
                Ok(n) => {
                    let text = norm.feed(&dec.feed(&buf[..n]));
                    if !text.is_empty() {
                        emit(AtEvent::Script { text });
                    }
                }
                Err(e) => {
                    if e.kind() == std::io::ErrorKind::TimedOut
                        || e.kind() == std::io::ErrorKind::WouldBlock
                    {
                        continue;
                    }
                    if !inner.want.load(Ordering::SeqCst) {
                        break;
                    }
                    // 端口断开（模块重启 / USB 重新枚举）：稍后重新查找并打开
                    break;
                }
            }
        }
        drop(port);
        if !inner.want.load(Ordering::SeqCst) {
            break;
        }
        if !sleep_want(&inner, 300) {
            break;
        }
    }
}

/// 演示模式的虚拟脚本日志：周期输出与真实 forwarder 相同格式的 [I]-[tag] 行。
fn run_demo_script_log(inner: &Arc<TermInner>, emit: &dyn Fn(AtEvent)) {
    let batches: [&[&str]; 3] = [
        &[
            "[I]-[poweron reason:] 3 air724ug-forwarder 1.1.0 2.4.3 LuatOS-Air_V4029_RDA8910_RFTIPMSTSVT_0x70000",
            "[I]-[core build time] Apr 24 2024 13:51:24",
            "[I]-[ril.sendat] AT+CGMR",
            "[I]-[ril.proatc] LuatOS-Air_V4029_RDA8910_RFTIPMSTSVT_0x70000",
            "[I]-[ril.proatc] OK",
        ],
        &[
            "[I]-[ril.sendat] AT+CSQ",
            "[I]-[ril.proatc] +CSQ: 24,0",
            "[I]-[ril.proatc] OK",
            "[I]-[util_notify.poll] 轮询消息队列中, 当前队列长度: 0",
        ],
        &[
            "[I]-[ril.sendat] AT+RFTEMPERATURE?",
            "[I]-[ril.proatc] +RFTEMPERATURE: 17.85",
            "[I]-[ril.proatc] OK",
            "[W]-[audio.handlePlayInd] FILE priority error",
        ],
    ];
    let mut idx = 0usize;
    // 连接后稍等片刻再输出第一批，随后每 6 秒一批
    if !sleep_want(inner, 1200) {
        return;
    }
    while inner.want.load(Ordering::SeqCst) {
        for line in batches[idx % batches.len()] {
            emit(AtEvent::Script {
                text: format!("{}\n", line),
            });
        }
        idx += 1;
        if !sleep_want(inner, 6000) {
            break;
        }
    }
}


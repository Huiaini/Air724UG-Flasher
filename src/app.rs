//! 应用主体：顶栏 + 设备概览卡 + 左右两栏 + 设置弹窗 + 事件/定时器调度。
use crate::at_engine::{now_secs, AtEvent, AtTerminal};
use crate::at_panel::AtPanel;
use crate::dialogs::{
    backdrop, device_info_dialog, msg_box_dialog, quick_dialog, signing_dialog, support_dialog,
    wait_dialog, QuickState,
};
use crate::engine::{do_install_driver, query_device_info};
use crate::flash_panel::{FlashActions, FlashPanel};
use crate::meta::{self, APP_TITLE};
use crate::ports::{comports, is_at_port, start_port_watcher, PortKind};
use crate::settings::{load_settings, save_settings, Settings};
use crate::theme::*;
use crate::update::{self, UpdateInfo};
use eframe::egui::{
    self, Align, Align2, Color32, Context, Layout, Margin, Rounding, Sense, Stroke, Ui, Vec2,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::Arc;
use std::time::Duration;

const FONT_PRESETS: [(&str, &str); 4] = [
    ("0.85", "小 85%"),
    ("1.0", "标准 100%"),
    ("1.1", "大 110%"),
    ("1.2", "特大 120%"),
];

/// 更新 / 安装后台任务的回传消息。
enum UpdMsg {
    Check(Result<Option<UpdateInfo>, String>),
    Progress(u64, Option<u64>),
    Downloaded(Result<PathBuf, String>),
    Installed(Result<PathBuf, String>),
}

#[derive(Clone, Copy)]
struct Dims {
    flash_max: f32,
    flash_min: f32,
    win_min_w: i32,
    win_min_h: i32,
    full_w: f32,
    compact_h: f32,
    win_max_w: i32,
    win_max_h: i32,
}

/// 无边框窗口边缘拖拽调整大小的状态（物理像素）。
#[derive(Clone, Copy)]
struct ResizeDrag {
    dir: egui::ResizeDirection,
    start_x: i32,
    start_y: i32,
    rect: crate::borderless::WinRect,
}

pub struct App {
    pub at: AtPanel,
    at_rx: Receiver<AtEvent>,
    pub flash: FlashPanel,
    quick: QuickState,
    settings: Settings,
    settings_open: bool,
    set_w_text: String,
    set_h_text: String,
    signing_hint_until: f64,
    info_hint_until: f64,
    driver_rx: Option<Receiver<(Option<i32>, bool, bool, String)>>,
    info_rx: Option<Receiver<(String, HashMap<String, Option<String>>, bool)>>,
    /// 读开机信息期间是否暂停了刷机引擎（结果弹窗关闭 / 取消后才恢复）
    info_paused: bool,
    resume_at_at: Option<f64>,
    last_dev_poll: f64,
    last_at_refresh: f64,
    demo_autoconnect_at: Option<f64>,
    zoom_applied: f32,
    pub closing: bool,
    win_hwnd: isize,
    win_fix_stage: u8,
    win_fix_t: f64,
    win_rect0: crate::borderless::WinRect,
    win_boot_t: f64,
    resize_drag: Option<ResizeDrag>,
    last_lbtn_down: bool,
    /// 自绘“伪最大化”（窗口矩形铺满工作区，不走系统原生最大化，避免样式重写与 WGL 呈现错乱）
    pseudo_max: bool,
    saved_rect: Option<crate::borderless::WinRect>,
    // ---- 版本更新 / 安装 ----
    upd_rx: Option<Receiver<UpdMsg>>,
    upd_busy: bool,
    upd_downloading: bool,
    upd_info: Option<UpdateInfo>,
    upd_ready: Option<PathBuf>,
    upd_msg: String,
    upd_msg_kind: u8, // 0 无 / 1 进行中·提示 / 2 成功 / 3 错误
    upd_progress: (u64, Option<u64>),
    upd_auto_checked: bool,
    installed_ok: bool,
    installed_dir: Option<PathBuf>,
    set_update_src: String,
    // ---- 首次启动：选择运行方式（安装到磁盘 / 绿化便携） ----
    install_prompt_open: bool,
    install_launch_after: bool,
    install_prompt_msg: String,
    install_prompt_err: bool,
    /// 安装目标磁盘根路径（如 "D:\\"），可在首次启动/设置里选择
    install_drive: String,
    drives: Vec<update::DriveInfo>,
    drive_dialog_open: bool,
    // ---- 卸载确认 ----
    uninstall_open: bool,
    uninstall_dir: Option<PathBuf>,
    // ---- 模块支持说明弹窗 ----
    support_intro_open: bool,
    /// 收到重复启动通知（由单实例通知线程置位）
    dup_notice: Arc<AtomicBool>,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        demo: bool,
        init_w: f32,
        init_h: f32,
        force_portable: bool,
    ) -> Self {
        start_port_watcher();
        install_fonts(&cc.egui_ctx);
        let mut settings = load_settings();
        set_font_scale(settings.font_scale);
        setup_style(&cc.egui_ctx);
        settings.window_width = init_w.round() as i32;
        settings.window_height = init_h.round() as i32;
        let update_src_text = settings.update_source.clone();
        // 未安装版首次启动：让用户选择「安装到磁盘」还是「绿化便携运行」（选择过便携后不再询问）
        let show_prompt = !force_portable
            && !update::is_installed()
            && !settings.skip_install_prompt
            && !crate::settings::portable_chosen();
        let mut install_drive = update::default_install_drive();
        let mut drives: Vec<update::DriveInfo> = Vec::new();
        if show_prompt {
            drives = update::fixed_drives(true);
            if let Some(d) = drives
                .iter()
                .find(|d| d.writable && !d.letter.eq_ignore_ascii_case(&'C'))
                .or_else(|| drives.iter().find(|d| d.writable))
            {
                install_drive = d.root.clone();
            }
        }
        let (at_tx, at_rx) = channel::<AtEvent>();
        let term = AtTerminal::new(at_tx);
        let mut at = AtPanel::new(term, demo);
        at.refresh_ports(None);
        let mut flash = FlashPanel::new();
        flash.refresh_device_status();
        let mut app = App {
            at,
            at_rx,
            flash,
            quick: QuickState::new(),
            set_w_text: settings.window_width.to_string(),
            set_h_text: settings.window_height.to_string(),
            zoom_applied: settings.font_scale,
            settings,
            settings_open: false,
            signing_hint_until: 0.0,
            info_hint_until: 0.0,
            driver_rx: None,
            info_rx: None,
            info_paused: false,
            resume_at_at: None,
            last_dev_poll: 0.0,
            last_at_refresh: 0.0,
            demo_autoconnect_at: if demo { Some(now_secs() + 0.75) } else { None },
            closing: false,
            win_hwnd: 0,
            win_fix_stage: 0,
            win_fix_t: 0.0,
            win_rect0: Default::default(),
            win_boot_t: now_secs(),
            resize_drag: None,
            last_lbtn_down: false,
            pseudo_max: false,
            saved_rect: None,
            upd_rx: None,
            upd_busy: false,
            upd_downloading: false,
            upd_info: None,
            upd_ready: None,
            upd_msg: String::new(),
            upd_msg_kind: 0,
            upd_progress: (0, None),
            upd_auto_checked: false,
            installed_ok: false,
            installed_dir: None,
            set_update_src: update_src_text,
            install_prompt_open: show_prompt,
            install_launch_after: false,
            install_prompt_msg: String::new(),
            install_prompt_err: false,
            install_drive,
            drives,
            drive_dialog_open: false,
            uninstall_open: false,
            uninstall_dir: None,
            support_intro_open: false,
            dup_notice: Arc::new(AtomicBool::new(false)),
        };
        crate::single::spawn_notify_listener(cc.egui_ctx.clone(), app.dup_notice.clone());
        app.at.emit_note("info", "合宙 8910 模块 AT 实时终端已就绪");
        // 最小窗口尺寸按缩放后的尺寸设置（与原版一致：900×640 × 有效系数）
        let s = app.settings.font_scale;
        let sl = if s >= 1.0 { s } else { s.max(0.93) };
        cc.egui_ctx
            .send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(
                900.0 * sl,
                560.0 * sl,
            )));
        let _ = (init_w, init_h);
        app
    }

    fn dims(&self, ctx: &Context) -> Dims {
        let s = self.settings.font_scale;
        let sl = if s >= 1.0 { s } else { s.max(0.93) };
        let mut win_min_w = (900.0 * sl).round() as i32;
        let mut win_min_h = (560.0 * sl).round() as i32;
        let mut win_max_w = 4000;
        let mut win_max_h = 2400;
        let mon = ctx.input(|i| i.viewport().monitor_size);
        if let Some(ms) = mon {
            if ms.x > 0.0 && ms.y > 0.0 {
                let ww = ms.x;
                let wh = ms.y;
                win_min_w = win_min_w.min((ww - 40.0).max(560.0) as i32);
                win_min_h = win_min_h.min((wh - 70.0).max(480.0) as i32);
                win_max_w = (ww - 32.0).max(win_min_w as f32) as i32;
                win_max_h = (wh - 49.0).max(win_min_h as f32) as i32;
            }
        }
        Dims {
            flash_max: (408.0 * sl).round().max(300.0),
            flash_min: (372.0 * sl).round().max(280.0),
            win_min_w,
            win_min_h,
            full_w: (1120.0 * sl).round().max(800.0),
            compact_h: (670.0 * sl).round(),
            win_max_w,
            win_max_h,
        }
    }

    fn clamp_w(&self, ctx: &Context, w: i32) -> i32 {
        let d = self.dims(ctx);
        w.clamp(d.win_min_w, d.win_max_w)
    }

    fn clamp_h(&self, ctx: &Context, h: i32) -> i32 {
        let d = self.dims(ctx);
        h.clamp(d.win_min_h, d.win_max_h)
    }

    fn apply_zoom(&mut self, ctx: &Context, s: f32) {
        let s = s.clamp(0.8, 1.4);
        self.settings.font_scale = (s * 1000.0).round() / 1000.0;
        set_font_scale(self.settings.font_scale);
        setup_style(ctx);
        self.zoom_applied = self.settings.font_scale;
        let sl = if s >= 1.0 { s } else { s.max(0.93) };
        ctx.send_viewport_cmd(egui::ViewportCommand::MinInnerSize(Vec2::new(
            900.0 * sl,
            560.0 * sl,
        )));
        ctx.request_repaint();
        let _ = save_settings(&self.settings);
    }

    fn current_base_size(&self, ctx: &Context) -> (i32, i32) {
        let sr = ctx.screen_rect();
        (sr.width().round() as i32, sr.height().round() as i32)
    }

    // ------------------------------------------------------------------ 刷机相关动作
    fn change_firmware(&mut self) {
        if self.flash.running {
            self.flash.msg_box = Some((
                APP_TITLE.to_string(),
                "刷机进行中，无法选择固件。".to_string(),
                1,
            ));
            return;
        }
        let fw_dir = crate::firmware::ensure_dir();
        let mut dlg = rfd::FileDialog::new()
            .set_title("选择固件 (.pac)")
            .add_filter("合宙固件", &["pac"])
            .add_filter("所有文件", &["*"]);
        if fw_dir.is_dir() {
            dlg = dlg.set_directory(&fw_dir);
        }
        let picked = dlg.pick_file();
        let Some(p) = picked else { return };
        let is_pac = p
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase() == "pac")
            .unwrap_or(false);
        if !is_pac {
            self.flash.msg_box = Some((
                APP_TITLE.to_string(),
                "请选择 .pac 格式的固件文件。".to_string(),
                1,
            ));
            return;
        }
        self.flash.pac = p.clone();
        self.flash.refresh_firmware();
        let name = self.flash.pac_name.clone();
        // 记住手动选择的固件路径（固件本身不复制、不解包，始终从原位置读取）
        self.settings.firmware_path = p.display().to_string();
        let _ = save_settings(&self.settings);
        self.flash
            .append_log(&format!("已选择固件：{}", name), "accent");
    }

    fn install_driver(&mut self) {
        if self.flash.running || self.flash.driver_busy {
            return;
        }
        let os = crate::engine::os_info();
        self.flash.driver_busy = true;
        self.flash.append_log(
            &format!(
                "正在安装 {} 驱动包（{} {}，自动按系统版本选择，官方已签名无需关闭驱动签名）...",
                if os.driver_pkg.contains("Win10") { "Win10/11" } else { "Win7/8" },
                os.name,
                os.version_text()
            ),
            "accent",
        );
        let (tx, rx) = channel();
        self.driver_rx = Some(rx);
        std::thread::spawn(move || {
            let res = do_install_driver();
            let _ = tx.send(res);
        });
    }

    fn on_driver_done(&mut self, rc: Option<i32>, ok: bool, detected: bool, msg: String) {
        self.flash.driver_busy = false;
        if ok {
            let _ = rc;
            self.flash
                .append_log(&format!("驱动安装成功：{}", msg), "ok");
            if !detected {
                self.flash.append_log(
                    "驱动已写入系统驱动库；请插上模块 USB 或重新插拔，稍等几秒即可识别端口。",
                    "dim",
                );
            }
        } else {
            self.flash
                .append_log(&format!("驱动安装未成功：{}", msg), "err");
        }
        self.flash.refresh_device_status();
    }

    fn start_flash(&mut self) {
        if self.flash.running {
            return;
        }
        if !self.flash.pac.is_file() {
            self.flash.msg_box = Some((
                APP_TITLE.to_string(),
                format!(
                    "未加载固件文件。\n请点「选择固件…」手动加载 .pac 固件后再开始刷机。"
                ),
                2,
            ));
            return;
        }
        if self.at.release_for_flasher() {
            self.flash.resume_pending = true;
        }
        let _ = self.flash.start_flash();
    }

    /// 刷机运行期间（单次刷机全过程 / 连续刷机等待下一块设备的空档），若 AT 终端被连接
    /// 或自动重连（例如操作员手动点「连接」、模块重启后自动重连），立即让它让出串口并
    /// 暂停轮询，避免抢占 COM 口导致刷机工具无法发送 AT*DOWNLOAD=1 或烧录失败；
    /// 刷机停止后由 maybe_resume_at 自动重连。
    fn enforce_at_paused_for_flash(&mut self) {
        if self.flash.running && !self.at.is_idle() {
            if self.at.release_for_flasher() {
                self.flash.resume_pending = true;
            }
        }
    }

    /// 刷机未运行且之前让出了 AT 串口时，安排 AT 终端自动重连（刷机进行中不抢串口）。
    fn maybe_resume_at(&mut self) {
        if self.flash.resume_pending && !self.flash.running {
            self.flash.resume_pending = false;
            self.resume_at_at = Some(now_secs() + 0.3);
        }
    }

    /// 开机信息结果弹窗关闭后：恢复被暂停的刷机，并按需重连 AT 终端。
    fn on_info_closed(&mut self) {
        if self.info_paused {
            self.info_paused = false;
            if let Some(e) = &self.flash.engine {
                e.resume();
                self.flash.append_log("开机信息已读取，继续刷机", "ok");
            }
        }
        self.maybe_resume_at();
    }

    /// 用户取消读取开机信息：放弃本次结果，恢复刷机并重连 AT。
    fn cancel_read_info(&mut self) {
        if !self.flash.info_busy {
            return;
        }
        self.info_rx = None;
        self.flash.info_busy = false;
        self.flash.wait_msg = None;
        if self.info_paused {
            self.info_paused = false;
            if let Some(e) = &self.flash.engine {
                e.resume();
                self.flash.append_log("已取消读取开机信息，继续刷机", "warn");
            }
        }
        self.maybe_resume_at();
    }

    fn read_device_info(&mut self) {
        if self.flash.info_busy || self.flash.info_result.is_some() {
            return;
        }
        let mut was_paused = false;
        if self.flash.running {
            if let Some(e) = &self.flash.engine {
                e.pause();
                was_paused = true;
                self.flash.append_log("已暂停刷机，读取开机信息 …", "warn");
            }
        }
        if self.at.release_for_flasher() {
            self.flash.resume_pending = true;
        }
        let at_ports: Vec<String> = comports()
            .iter()
            .filter(|p| is_at_port(p))
            .map(|p| p.device.clone())
            .collect();
        if at_ports.is_empty() {
            if was_paused {
                if let Some(e) = &self.flash.engine {
                    e.resume();
                }
                self.flash.append_log("未检测到 AT 口，继续刷机", "warn");
            } else {
                self.flash.msg_box = Some((
                    APP_TITLE.to_string(),
                    "未检测到 AT 口。\n请插入模块并开机后再试。".to_string(),
                    0,
                ));
            }
            self.maybe_resume_at();
            return;
        }
        let port = at_ports[0].clone();
        self.info_paused = was_paused;
        self.flash.info_busy = true;
        self.flash.wait_msg = Some(format!("正在读取 {} 开机信息…", port));
        let (tx, rx) = channel();
        self.info_rx = Some(rx);
        let p2 = port.clone();
        std::thread::spawn(move || {
            let info = query_device_info(&p2, 115200);
            let _ = tx.send((p2, info, was_paused));
        });
    }

    fn on_device_info(
        &mut self,
        port: String,
        info: HashMap<String, Option<String>>,
        _was_paused: bool,
    ) {
        self.flash.wait_msg = None;
        self.flash.info_busy = false;
        // 结果弹窗打开期间刷机保持暂停；弹窗关闭（on_info_closed）后再恢复
        self.flash.info_result = Some((port, info));
    }

    fn save_at_log(&mut self) {
        if self.at.lines.is_empty() {
            self.at.emit_note("warn", "当前没有可保存的日志");
            return;
        }
        let name = format!("AT_log_{}.txt", chrono::Local::now().format("%Y%m%d_%H%M%S"));
        if let Some(p) = rfd::FileDialog::new()
            .set_title("保存日志")
            .set_file_name(&name)
            .add_filter("文本文件", &["txt"])
            .add_filter("所有文件", &["*"])
            .save_file()
        {
            self.at.save_log_to(&p.to_string_lossy());
        }
    }

    // ------------------------------------------------------------------ 定时器 / 事件
    fn pump_events(&mut self, now: f64) {
        for _ in 0..600 {
            match self.at_rx.try_recv() {
                Ok(ev) => self.at.handle_event(ev),
                Err(_) => break,
            }
        }
        if self.flash.poll_events() {
            self.maybe_resume_at();
        }
        if let Some(rx) = &self.driver_rx {
            if let Ok((rc, ok, det, msg)) = rx.try_recv() {
                self.driver_rx = None;
                self.on_driver_done(rc, ok, det, msg);
            }
        }
        if let Some(rx) = &self.info_rx {
            if let Ok((port, info, was_paused)) = rx.try_recv() {
                self.info_rx = None;
                self.on_device_info(port, info, was_paused);
            }
        }
        self.at.tick(now);
        if now - self.last_dev_poll > 0.9 {
            self.last_dev_poll = now;
            if !self.flash.running {
                self.flash.refresh_device_status();
            }
            if self.at.is_idle() && now - self.last_at_refresh > 2.0 {
                self.last_at_refresh = now;
                self.at.auto_refresh();
            }
        }
        if let Some(t) = self.demo_autoconnect_at {
            if now >= t {
                self.demo_autoconnect_at = None;
                if self.at.is_idle() {
                    if let Some(p) = self
                        .at
                        .ports
                        .iter()
                        .find(|p| p.kind == PortKind::Demo)
                        .cloned()
                    {
                        if let Some(i) = self.at.ports.iter().position(|x| x.device == p.device) {
                            self.at.sel = Some(i);
                        }
                        let baud = self.at.baud();
                        self.at.set_state_for_demo_connect(&p.device, baud);
                    }
                }
            }
        }
        if let Some(t) = self.resume_at_at {
            if now >= t {
                self.resume_at_at = None;
                self.at.resume_after_flasher();
            }
        }
        if self.settings.font_scale != self.zoom_applied {
            // 外部修改了缩放（例如设置弹窗里），这里不重复处理
            self.zoom_applied = self.settings.font_scale;
        }
    }

    // ------------------------------------------------------------------ 绘制
    fn header_ui(&mut self, ctx: &Context) {
        let maximized = self.pseudo_max;
        egui::TopBottomPanel::top("header_panel")
            .show_separator_line(false)
            .exact_height(56.0)
            .frame(egui::Frame::none().fill(NAVY))
            .show(ctx, |ui| {
                // 整条深蓝顶栏兼作窗口标题栏：空白处可拖动，双击最大化/还原
                // （四周留出 5px 给边缘拉伸热区，避免与拖动冲突）
                let full = ui.max_rect();
                let bar_rect = egui::Rect::from_min_max(
                    egui::pos2(full.min.x + 5.0, full.min.y + 5.0),
                    egui::pos2(full.max.x - 5.0, full.max.y),
                );
                let drag = ui.interact(
                    bar_rect,
                    egui::Id::new("header_drag_area"),
                    Sense::click_and_drag(),
                );
                if drag.drag_started() {
                    self.restore_from_pseudo_max_for_drag(ctx);
                    ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
                }
                if drag.double_clicked() {
                    self.toggle_max(ctx);
                }
                ui.horizontal_centered(|ui| {
                    ui.add_space(14.0);
                    crate::theme::logo_badge(ui, 34.0);
                    ui.add_space(8.0);
                    ui.vertical(|ui| {
                        ui.add_space(2.0);
                        ui.label(
                            egui::RichText::new(APP_TITLE)
                                .font(bold(16.5))
                                .color(Color32::WHITE),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "合宙展锐 8910 系列通用    |    作者 {}",
                                meta::APP_AUTHOR
                            ))
                            .font(font(FS9))
                            .color(Color32::from_rgb(0x9D, 0xB4, 0xCE)),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        // 自绘窗口控制按钮（关闭 / 最大化·还原 / 最小化）
                        if caption_button(ui, CapKind::Close).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        let max_kind = if maximized { CapKind::Restore } else { CapKind::Max };
                        if caption_button(ui, max_kind).clicked() {
                            self.toggle_max(ctx);
                        }
                        if caption_button(ui, CapKind::Min).clicked() {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                        }
                        ui.add_space(10.0);
                        let (ver_text, has_new) = match &self.upd_info {
                            Some(i) => (format!("v{} → v{}", meta::APP_VERSION, i.version), true),
                            None => (format!("v{}", meta::APP_VERSION), false),
                        };
                        if version_badge(ui, &ver_text, has_new).clicked() {
                            self.open_settings(ctx);
                        }
                        ui.add_space(6.0);
                        if button(
                            ui,
                            "支持模块",
                            BtnKind::Header,
                            true,
                            font(FS9),
                            12.0,
                            4.0,
                            0.0,
                            6.0,
                        )
                        .clicked()
                        {
                            self.support_intro_open = true;
                        }
                        ui.add_space(6.0);
                        if button(
                            ui,
                            "设置",
                            BtnKind::Header,
                            true,
                            font(FS9),
                            12.0,
                            4.0,
                            0.0,
                            6.0,
                        )
                        .clicked()
                        {
                            self.open_settings(ctx);
                        }
                        ui.add_space(10.0);
                    });
                });
            });
    }

    fn open_settings(&mut self, ctx: &Context) {
        self.settings_open = true;
        let (w, h) = self.current_base_size(ctx);
        self.set_w_text = self.clamp_w(ctx, w).to_string();
        self.set_h_text = self.clamp_h(ctx, h).to_string();
        self.set_update_src = self.settings.update_source.clone();
    }

    /// 无边框窗口修补：去掉 winit 残留的 WS_CAPTION/WS_THICKFRAME，并做一次 1px 尺寸微调
    /// 修正首帧内容偏移（见 borderless.rs）。最大化/还原后 winit 会重写样式，这里会自动重做。
    fn borderless_fix(&mut self, ctx: &Context) {
        let now = now_secs();
        if self.win_hwnd == 0 {
            if now - self.win_boot_t < 0.3 {
                ctx.request_repaint_after(Duration::from_millis(40));
                return;
            }
            self.win_hwnd = crate::borderless::find_window(APP_TITLE);
            if self.win_hwnd == 0 {
                ctx.request_repaint_after(Duration::from_millis(80));
                return;
            }
        }
        let h = self.win_hwnd;
        match self.win_fix_stage {
            0 => {
                if crate::borderless::style_dirty(h) {
                    self.win_rect0 = crate::borderless::strip(h);
                    // 最大化状态下窗口由系统管理，只去样式不做尺寸微调
                    self.win_fix_stage = if crate::borderless::is_zoomed(h) { 0 } else { 1 };
                    self.win_fix_t = now;
                    ctx.request_repaint_after(Duration::from_millis(40));
                }
            }
            1 => {
                if now - self.win_fix_t >= 0.07 {
                    let r = self.win_rect0;
                    crate::borderless::set_rect(h, r.left, r.top, r.right - r.left + 1, r.bottom - r.top + 1);
                    self.win_fix_stage = 2;
                    self.win_fix_t = now;
                }
                ctx.request_repaint_after(Duration::from_millis(30));
            }
            2 => {
                if now - self.win_fix_t >= 0.07 {
                    let r = self.win_rect0;
                    crate::borderless::set_rect(h, r.left, r.top, r.right - r.left, r.bottom - r.top);
                    self.win_fix_stage = 0;
                    self.win_fix_t = now;
                    ctx.request_repaint_after(Duration::from_millis(40));
                } else {
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
            }
            _ => self.win_fix_stage = 0,
        }
    }

    /// 设置窗口矩形并安排一次 1px 微调修复（强制 WGL 后台缓冲按新尺寸重建，避免画面错位）。
    fn set_rect_repair(&mut self, ctx: &Context, x: i32, y: i32, w: i32, h: i32) {
        let hwnd = self.win_hwnd;
        if hwnd == 0 {
            return;
        }
        crate::borderless::set_rect(hwnd, x, y, w, h);
        self.win_rect0 = crate::borderless::WinRect {
            left: x,
            top: y,
            right: x + w,
            bottom: y + h,
        };
        self.win_fix_stage = 1;
        self.win_fix_t = now_secs();
        ctx.request_repaint_after(Duration::from_millis(30));
    }

    /// 最大化 / 还原（自绘“伪最大化”：窗口铺满工作区，不使用系统原生最大化）。
    fn toggle_max(&mut self, ctx: &Context) {
        let hwnd = self.win_hwnd;
        if hwnd == 0 {
            return;
        }
        if self.pseudo_max {
            if let Some(r) = self.saved_rect.take() {
                self.pseudo_max = false;
                self.set_rect_repair(ctx, r.left, r.top, r.right - r.left, r.bottom - r.top);
            }
        } else if let Some(work) = crate::borderless::work_area() {
            let r = crate::borderless::window_rect(hwnd);
            self.saved_rect = Some(r);
            self.pseudo_max = true;
            self.resize_drag = None;
            self.set_rect_repair(
                ctx,
                work.left,
                work.top,
                work.right - work.left,
                work.bottom - work.top,
            );
        }
        ctx.request_repaint();
    }

    /// 最大化状态下开始拖动标题栏：先按光标位置还原为原大小，再交给系统拖动。
    fn restore_from_pseudo_max_for_drag(&mut self, ctx: &Context) {
        if !self.pseudo_max {
            return;
        }
        self.pseudo_max = false;
        let Some(r) = self.saved_rect.take() else {
            return;
        };
        let hwnd = self.win_hwnd;
        if hwnd == 0 {
            return;
        }
        let (cx, cy) = crate::borderless::cursor_pos();
        let w = r.right - r.left;
        let h = r.bottom - r.top;
        let (mut nl, mut nt) = (r.left, r.top);
        if let Some(work) = crate::borderless::work_area() {
            let ww = (work.right - work.left).max(1);
            let ratio = ((cx - work.left) as f32 / ww as f32).clamp(0.0, 1.0);
            nl = work.left + (ratio * (ww - w).max(0) as f32).round() as i32;
            nl = nl.clamp(work.left, (work.right - w).max(work.left));
            nt = (cy - 28).clamp(work.top, (work.bottom - h).max(work.top));
        }
        self.set_rect_repair(ctx, nl, nt, w, h);
    }

    /// 无边框窗口的边缘拉伸：指针贴近窗口边缘 5px 时切换光标，按下后自行跟踪光标
    /// 用 SetWindowPos 调整窗口（去掉 WS_THICKFRAME 后系统不再处理 WM_NCLBUTTONDOWN 拉伸）。
    /// 不创建任何 egui 图层，避免遮挡/拦截内部控件点击。
    fn resize_grips(&mut self, ctx: &Context) {
        let hwnd = self.win_hwnd;
        if hwnd == 0 {
            return;
        }
        let maximized = self.pseudo_max;
        let down = crate::borderless::primary_down();
        let pressed_now = down && !self.last_lbtn_down;
        self.last_lbtn_down = down;

        if let Some(d) = self.resize_drag {
            if maximized || !down {
                self.resize_drag = None;
                return;
            }
            let (cx, cy) = crate::borderless::cursor_pos();
            let r = d.rect;
            let dx = cx - d.start_x;
            let dy = cy - d.start_y;
            let ppp = ctx.pixels_per_point();
            let dims = self.dims(ctx);
            let min_w = (dims.win_min_w as f32 * ppp).round() as i32;
            let min_h = (dims.win_min_h as f32 * ppp).round() as i32;
            let max_w = (dims.win_max_w as f32 * ppp).round() as i32;
            let max_h = (dims.win_max_h as f32 * ppp).round() as i32;
            use egui::ResizeDirection as Dir;
            let (west, east, north, south) = match d.dir {
                Dir::West => (true, false, false, false),
                Dir::East => (false, true, false, false),
                Dir::North => (false, false, true, false),
                Dir::South => (false, false, false, true),
                Dir::NorthWest => (true, false, true, false),
                Dir::NorthEast => (false, true, true, false),
                Dir::SouthWest => (true, false, false, true),
                Dir::SouthEast => (false, true, false, true),
            };
            let (mut l, mut t, mut rt, mut bt) = (r.left, r.top, r.right, r.bottom);
            if west {
                l = (r.left + dx).min(rt - min_w).max(rt - max_w);
            }
            if east {
                rt = (r.right + dx).max(l + min_w).min(l + max_w);
            }
            if north {
                t = (r.top + dy).min(bt - min_h).max(bt - max_h);
            }
            if south {
                bt = (r.bottom + dy).max(t + min_h).min(t + max_h);
            }
            crate::borderless::set_rect(hwnd, l, t, rt - l, bt - t);
            ctx.set_cursor_icon(resize_cursor(d.dir));
            ctx.request_repaint_after(Duration::from_millis(16));
            return;
        }

        if maximized {
            return;
        }
        let (cx, cy) = crate::borderless::cursor_pos();
        if crate::borderless::window_at(cx, cy) != hwnd {
            return;
        }
        let r = crate::borderless::window_rect(hwnd);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        if w < 20 || h < 20 {
            return;
        }
        let (px, py) = (cx - r.left, cy - r.top);
        if px < 0 || py < 0 || px >= w || py >= h {
            return;
        }
        let t = 5;
        let (left, right, top, bottom) = (px < t, px >= w - t, py < t, py >= h - t);
        if !(left || right || top || bottom) {
            return;
        }
        use egui::ResizeDirection as Dir;
        let dir = match (left, right, top, bottom) {
            (true, _, true, _) => Dir::NorthWest,
            (_, true, true, _) => Dir::NorthEast,
            (true, _, _, true) => Dir::SouthWest,
            (_, true, _, true) => Dir::SouthEast,
            (true, _, _, _) => Dir::West,
            (_, true, _, _) => Dir::East,
            (_, _, true, _) => Dir::North,
            _ => Dir::South,
        };
        ctx.set_cursor_icon(resize_cursor(dir));
        let egui_pressed = ctx.input(|i| i.pointer.primary_pressed());
        if pressed_now || egui_pressed {
            self.resize_drag = Some(ResizeDrag {
                dir,
                start_x: cx,
                start_y: cy,
                rect: r,
            });
            ctx.request_repaint_after(Duration::from_millis(16));
        }
    }

    fn summary_ui(&mut self, ctx: &Context, compact: bool) {
        let top = if compact { 6.0 } else { 10.0 };
        let pad_y = if compact { 6.0 } else { 10.0 };
        egui::TopBottomPanel::top("summary_panel")
            .show_separator_line(false)
            .frame(
                egui::Frame::none()
                    .fill(PAGE_BG)
                    .inner_margin(Margin {
                        left: 14.0,
                        right: 14.0,
                        top,
                        bottom: 0.0,
                    }),
            )
            .show(ctx, |ui| {
                card_frame(16.0, pad_y).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    let avail = ui.available_width();
                    let compact_card = avail < 940.0;
                    let connected = self.at.state == "connected";
                    let dev = {
                        let d = self.at.term.device();
                        if d.is_empty() {
                            self.at.selected_device().unwrap_or_default()
                        } else {
                            d
                        }
                    };
                    let sub = if connected {
                        let mut parts = vec![dev.clone(), format!("{} 8N1", self.at.baud())];
                        if !self.at.fw.is_empty() {
                            parts.push(self.at.fw.clone());
                        }
                        parts.join(" · ")
                    } else {
                        "未连接 · 选择串口后点击「连接」".to_string()
                    };
                    let fw_raw = if self.flash.pac_name.is_empty() {
                        "—".to_string()
                    } else {
                        self.flash.pac_name.clone()
                    };
                    let (sim_t, sim_c) = self.at.stat("sim");
                    let (sig_t, sig_c) = self.at.stat("sig");
                    let (reg_t, reg_c) = self.at.stat("reg");
                    let (oper_t, oper_c) = self.at.stat("oper");
                    let cols: [(&str, String, Color32); 5] = [
                        ("SIM 卡", sim_t, sim_c),
                        ("信号 CSQ", sig_t, sig_c),
                        ("网络注册", reg_t, reg_c),
                        ("运营商", oper_t, oper_c),
                        ("固件", fw_raw, TEXT),
                    ];
                    // 前 4 列（SIM / 信号 / 网络注册 / 运营商）的悬浮详情
                    let tips = [
                        self.at.tooltip_sim(),
                        self.at.tooltip_sig(),
                        self.at.tooltip_reg(),
                        self.at.tooltip_oper(),
                    ];
                    // 原「刷机状态」列改为电压 / 温度显示（AT+CBC / AT+RFTEMPERATURE?）
                    let vt_tip = self.at.tooltip_vt();
                    let vbat_mv = self.at.det_vbat_mv.filter(|&mv| mv > 0);
                    let temp_c = self
                        .at
                        .det_temp
                        .filter(|t| t.is_finite() && *t > -50.0 && *t < 150.0);
                    let v_txt = match vbat_mv {
                        Some(mv) => format!("{:.2}V", mv as f32 / 1000.0),
                        None => "—".to_string(),
                    };
                    let t_txt = match temp_c {
                        Some(t) => format!("{:.1}℃", t),
                        None => "—".to_string(),
                    };
                    let v_col = match vbat_mv {
                        Some(mv) if mv < 3300 => RED,
                        Some(mv) if mv < 3500 => AMBER,
                        Some(_) => ACCENT,
                        None => MUTED,
                    };
                    let t_col = match temp_c {
                        Some(t) if t >= 60.0 => RED,
                        Some(t) if t >= 45.0 => AMBER,
                        Some(_) => GREEN,
                        None => MUTED,
                    };
                    // 品牌区：Logo + 居中三行（型号 / 连接状态 / 串口信息）；右侧 6 列等分
                    let gap = if compact_card { 6.0 } else { 10.0 };
                    let sep_w = 1.0;
                    let row_h = 54.0;
                    let pill_txt = if connected { "● 已连接" } else { "○ 未连接" };
                    // 连接后显示机型认证结果（AT+CGMM 识别，缺失时回退固件版本串；未识别显示通用名称）
                    let brand_txt: String = if connected {
                        self.at
                            .model_name()
                            .unwrap_or(meta::APP_BRAND)
                            .to_string()
                    } else {
                        meta::APP_BRAND.to_string()
                    };
                    let brand_hover = if connected {
                        if self.at.model_certified() {
                            format!(
                                "机型认证：{}\n点击查看模块支持说明",
                                self.at.cert_summary()
                            )
                        } else {
                            "正在机型认证（AT+CGMM / AT^HVER）…\n点击查看模块支持说明".to_string()
                        }
                    } else {
                        "点击查看模块支持说明".to_string()
                    };
                    let title_w = text_w(ui, &brand_txt, bold(FS13));
                    let pill_w = text_w(ui, pill_txt, bold(FS8)) + 16.0;
                    let sub_w = text_w(ui, &sub, mono(FS9)).min(150.0);
                    let brand_text_w = title_w.max(pill_w).max(sub_w);
                    let brand_w = (44.0 + 10.0 + brand_text_w + 6.0).max(150.0);
                    let stats_w = (avail - brand_w - 8.0).max(240.0);
                    let inner_w = (stats_w - gap - 5.0 * (gap * 2.0 + sep_w)).max(240.0);
                    // 电压/温度两段纯文字并排，按实际文字宽度分配，避免放大字号时被截断
                    let vt_font = bold(FS11);
                    let vt_gap = 6.0;
                    let vt_need = text_w(ui, &v_txt, vt_font.clone())
                        + text_w(ui, &t_txt, vt_font.clone())
                        + vt_gap
                        + 2.0;
                    let vt_w = vt_need.min(inner_w * 0.42).max(76.0);
                    let col_w = ((inner_w - vt_w) / 5.0).max(40.0);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::ZERO;
                        // 品牌区：Logo + 居中文字（型号在上、已连接胶囊在名字下方、串口信息在最下）
                        ui.allocate_ui_with_layout(
                            Vec2::new(brand_w, row_h),
                            Layout::left_to_right(Align::Center),
                            |ui| {
                                ui.set_min_width(brand_w);
                                ui.spacing_mut().item_spacing.x = 10.0;
                                crate::theme::logo_badge(ui, 44.0);
                                let text_col_w = (brand_w - 44.0 - 10.0).max(80.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(text_col_w, row_h),
                                    Layout::top_down(Align::Center),
                                    |ui| {
                                        ui.set_min_width(text_col_w);
                                        ui.spacing_mut().item_spacing.y = 0.0;
                                        let brand_resp = ui
                                            .add(
                                                egui::Label::new(
                                                    egui::RichText::new(&brand_txt)
                                                        .font(bold(FS13))
                                                        .color(TEXT),
                                                )
                                                .sense(Sense::click()),
                                            )
                                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                                            .on_hover_text(&brand_hover);
                                        if brand_resp.clicked() {
                                            self.support_intro_open = true;
                                        }
                                        if connected {
                                            pill(ui, "● 已连接", GREEN_SOFT, GREEN, bold(FS8), 8.0, 1.5);
                                        } else {
                                            pill(
                                                ui,
                                                "○ 未连接",
                                                Color32::from_rgb(0xF1, 0xF3, 0xF8),
                                                MUTED,
                                                bold(FS8),
                                                8.0,
                                                1.5,
                                            );
                                        }
                                        let sub_fit = fit_text(ui, &sub, mono(FS9), text_col_w);
                                        ui.label(
                                            egui::RichText::new(sub_fit)
                                                .font(mono(FS9))
                                                .color(SUB),
                                        );
                                    },
                                );
                            },
                        );
                        // 右侧 6 列：SIM / 信号 / 网络注册 / 运营商 / 电压·温度 / 固件
                        for i in 0..6usize {
                            if i == 0 {
                                ui.add_space(gap);
                            } else {
                                ui.add_space(gap);
                                let (rect, _) =
                                    ui.allocate_exact_size(Vec2::new(sep_w, 34.0), Sense::hover());
                                ui.painter().rect_filled(rect, 0.0, LINE);
                                ui.add_space(gap);
                            }
                            if i == 4 {
                                // 电压 / 温度：与其它列一致的纯文字（彩色粗体，无底色块），整列居中
                                let title_fit = fit_text(ui, "电压 · 温度", font(FS8), vt_w);
                                let vt_inner = ui.allocate_ui_with_layout(
                                    Vec2::new(vt_w, row_h),
                                    Layout::top_down(Align::Center),
                                    |ui| {
                                        ui.set_min_width(vt_w);
                                        ui.spacing_mut().item_spacing.y = 2.0;
                                        ui.add_space(8.0);
                                        ui.label(
                                            egui::RichText::new(title_fit)
                                                .font(font(FS8))
                                                .color(MUTED),
                                        );
                                        let vw = text_w(ui, &v_txt, vt_font.clone());
                                        let tw = text_w(ui, &t_txt, vt_font.clone());
                                        let group_w = (vw + vt_gap + tw).min(vt_w);
                                        ui.allocate_ui_with_layout(
                                            Vec2::new(group_w, 16.0),
                                            Layout::left_to_right(Align::Center),
                                            |ui| {
                                                ui.spacing_mut().item_spacing.x = vt_gap;
                                                ui.label(
                                                    egui::RichText::new(&v_txt)
                                                        .font(vt_font.clone())
                                                        .color(v_col),
                                                );
                                                ui.label(
                                                    egui::RichText::new(&t_txt)
                                                        .font(vt_font.clone())
                                                        .color(t_col),
                                                );
                                            },
                                        );
                                    },
                                );
                                let hover = ui.interact(
                                    vt_inner.response.rect,
                                    ui.id().with("summary_tip_vt"),
                                    Sense::hover(),
                                );
                                hover
                                    .on_hover_cursor(egui::CursorIcon::Help)
                                    .on_hover_ui(|ui| {
                                        kv_tooltip(ui, &vt_tip);
                                    });
                                continue;
                            }
                            let ci = if i < 4 { i } else { 4 };
                            let (title, val, color) = &cols[ci];
                            let cw = col_w;
                            let title_fit = fit_text(ui, title, font(FS8), cw);
                            let val_fit = fit_text(ui, val, bold(FS11), cw);
                            let inner = ui.allocate_ui_with_layout(
                                Vec2::new(cw, row_h),
                                Layout::top_down(Align::Center),
                                |ui| {
                                    ui.set_min_width(cw);
                                    ui.spacing_mut().item_spacing.y = 2.0;
                                    ui.add_space(8.0);
                                    ui.label(
                                        egui::RichText::new(title_fit)
                                            .font(font(FS8))
                                            .color(MUTED),
                                    );
                                    ui.label(
                                        egui::RichText::new(val_fit)
                                            .font(bold(FS11))
                                            .color(*color),
                                    );
                                },
                            );
                            if ci < 4 && i < 4 {
                                let hover = ui.interact(
                                    inner.response.rect,
                                    ui.id().with(("summary_tip", ci)),
                                    Sense::hover(),
                                );
                                hover
                                    .on_hover_cursor(egui::CursorIcon::Help)
                                    .on_hover_ui(|ui| {
                                        kv_tooltip(ui, &tips[ci]);
                                    });
                            }
                        }
                    });
                });
            });
    }

    // ------------------------------------------------------------------ 版本更新 / 安装到磁盘

    fn start_update_check(&mut self, ctx: &Context) {
        let source = update::resolve_source(&self.settings.update_source);
        let chan = self.settings.update_channel.clone();
        let (tx, rx) = channel::<UpdMsg>();
        self.upd_rx = Some(rx);
        self.upd_busy = true;
        self.upd_downloading = false;
        self.upd_ready = None;
        self.upd_msg = format!("正在检查{}更新…", update::channel_label(&chan));
        self.upd_msg_kind = 1;
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let r = update::check(&source, &chan);
            let _ = tx.send(UpdMsg::Check(r));
            ctx2.request_repaint();
        });
    }

    fn start_update_download(&mut self, ctx: &Context) {
        let Some(info) = self.upd_info.clone() else {
            return;
        };
        let (tx, rx) = channel::<UpdMsg>();
        self.upd_rx = Some(rx);
        self.upd_busy = true;
        self.upd_downloading = true;
        // 已知更新包大小时立即显示总大小与 0% 进度，避免连接/重定向阶段短暂显示「已下载 0.0 MB」
        self.upd_progress = (0, info.size);
        self.upd_msg = format!("正在下载 v{}…", info.version);
        self.upd_msg_kind = 1;
        let dir = update::stage_dir();
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let txp = tx.clone();
            let ctxp = ctx2.clone();
            let mut last = std::time::Instant::now();
            let mut progress = move |done: u64, total: Option<u64>| {
                if last.elapsed().as_millis() >= 80 || total == Some(done) {
                    last = std::time::Instant::now();
                    let _ = txp.send(UpdMsg::Progress(done, total));
                    ctxp.request_repaint();
                }
            };
            let r = update::download_to(&info, &dir, &mut progress);
            let _ = tx.send(UpdMsg::Downloaded(r));
            ctx2.request_repaint();
        });
    }

    fn apply_update_now(&mut self, ctx: &Context) {
        let Some(staging) = self.upd_ready.clone() else {
            return;
        };
        match update::apply_update_and_restart(&staging) {
            Ok(()) => {
                self.upd_msg = "正在替换主程序并重启…".to_string();
                self.upd_msg_kind = 2;
                self.closing = true;
                self.save_on_close(ctx);
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => {
                self.upd_msg = e;
                self.upd_msg_kind = 3;
            }
        }
    }

    fn start_install(&mut self, ctx: &Context, dir: PathBuf) {
        let (tx, rx) = channel::<UpdMsg>();
        self.upd_rx = Some(rx);
        self.upd_busy = true;
        self.upd_msg = format!("正在安装到 {} 并创建桌面快捷方式…", dir.display());
        self.upd_msg_kind = 1;
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let r = update::install_to(&dir);
            let _ = tx.send(UpdMsg::Installed(r));
            ctx2.request_repaint();
        });
    }

    fn poll_updates(&mut self, ctx: &Context) {
        let mut msgs = Vec::new();
        if let Some(rx) = &self.upd_rx {
            while let Ok(m) = rx.try_recv() {
                msgs.push(m);
            }
        }
        for m in msgs {
            match m {
                UpdMsg::Check(Ok(Some(info))) => {
                    self.upd_busy = false;
                    self.upd_msg = format!(
                        "发现新版本 v{}（当前 v{}），可下载更新",
                        info.version,
                        meta::APP_VERSION
                    );
                    self.upd_msg_kind = 1;
                    self.upd_info = Some(info);
                }
                UpdMsg::Check(Ok(None)) => {
                    self.upd_busy = false;
                    self.upd_info = None;
                    self.upd_msg = format!(
                        "已是最新版本 v{}（{}通道）",
                        meta::APP_VERSION,
                        update::channel_label(&self.settings.update_channel)
                    );
                    self.upd_msg_kind = 2;
                }
                UpdMsg::Check(Err(e)) => {
                    self.upd_busy = false;
                    self.upd_info = None;
                    self.upd_msg = e;
                    self.upd_msg_kind = 3;
                }
                UpdMsg::Progress(done, total) => {
                    self.upd_progress = (done, total);
                }
                UpdMsg::Downloaded(Ok(p)) => {
                    self.upd_busy = false;
                    self.upd_downloading = false;
                    self.upd_ready = Some(p);
                    self.upd_msg = format!(
                        "v{} 已下载并通过校验，点「立即更新并重启」替换主程序",
                        self.upd_info
                            .as_ref()
                            .map(|i| i.version.as_str())
                            .unwrap_or("")
                    );
                    self.upd_msg_kind = 2;
                }
                UpdMsg::Downloaded(Err(e)) => {
                    self.upd_busy = false;
                    self.upd_downloading = false;
                    self.upd_msg = e;
                    self.upd_msg_kind = 3;
                }
                UpdMsg::Installed(Ok(p)) => {
                    self.upd_busy = false;
                    self.installed_ok = true;
                    self.installed_dir = p.parent().map(|x| x.to_path_buf());
                    let dir = p
                        .parent()
                        .map(|x| x.display().to_string())
                        .unwrap_or_default();
                    if self.install_launch_after {
                        // 首次启动选择「安装到磁盘并使用」：记住选择 → 启动安装版 → 关闭当前便携实例（清理 tmp）
                        self.install_launch_after = false;
                        self.settings.skip_install_prompt = true;
                        let _ = save_settings(&self.settings);
                        if let Some(d) = p.parent() {
                            let dst_settings = d.join("settings.json");
                            if !dst_settings.exists() {
                                let mut s = self.settings.clone();
                                s.skip_install_prompt = true;
                                let _ = std::fs::write(
                                    &dst_settings,
                                    serde_json::to_string_pretty(&s).unwrap_or_default(),
                                );
                            }
                        }
                        let mut cmd = std::process::Command::new(&p);
                        if let Some(d) = p.parent() {
                            cmd.current_dir(d);
                        }
                        match cmd.spawn() {
                            Ok(_) => {
                                self.install_prompt_open = false;
                                self.closing = true;
                                // 看门狗：即使窗口关闭事件未能及时处理，也在 1 秒后清理 tmp 并结束旧实例
                                std::thread::spawn(|| {
                                    std::thread::sleep(std::time::Duration::from_millis(1000));
                                    crate::assets::cleanup();
                                    std::process::exit(0);
                                });
                                self.save_on_close(ctx);
                                crate::assets::cleanup();
                                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                            }
                            Err(e) => {
                                self.install_prompt_err = true;
                                self.install_prompt_msg = format!(
                                    "已安装到 {}，但启动安装版失败：{}",
                                    p.display(),
                                    e
                                );
                            }
                        }
                    } else {
                        self.upd_msg = format!("已安装到 {}，并创建桌面快捷方式", dir);
                        self.upd_msg_kind = 2;
                    }
                }
                UpdMsg::Installed(Err(e)) => {
                    self.upd_busy = false;
                    if self.install_launch_after {
                        self.install_launch_after = false;
                        self.install_prompt_err = true;
                        self.install_prompt_msg = e;
                    } else {
                        self.upd_msg = e;
                        self.upd_msg_kind = 3;
                    }
                }
            }
        }
    }

    // ------------------------------------------------------------------ 首次启动：选择运行方式

    fn install_prompt_dialog(&mut self, ctx: &Context) {
        let mut choose_portable = false;
        let mut do_install = false;
        let mut new_drive: Option<String> = None;
        let busy = self.upd_busy && self.install_launch_after;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !busy {
            choose_portable = true;
        }
        let target_dir = PathBuf::from(&self.install_drive).join(update::INSTALL_DIR_NAME);
        let target_text = target_dir.display().to_string();
        let install_lines = vec![
            format!(
                "主程序装到 {}，并自动创建桌面快捷方式「{}」",
                target_text, APP_TITLE
            ),
            "之后更新自动原地替换主程序，快捷方式始终有效".to_string(),
            "下载器、驱动都在 exe 内，不在安装目录留下源文件；程序不内置固件，需手动选择 .pac"
                .to_string(),
        ];
        let portable_lines = vec![
            "单文件即开即用：不安装、不写 exe 所在目录、不建快捷方式".to_string(),
            "settings.json / firmware / logs 及解压的下载器、驱动全部放在系统临时目录".to_string(),
            "关闭程序时自动清理临时目录，不在 exe 目录留下任何文件".to_string(),
        ];
        egui::Window::new("##install_prompt")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(crate::dialogs::dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(520.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    crate::theme::logo_badge(ui, 36.0);
                    ui.vertical(|ui| {
                        ui.add_space(1.0);
                        ui.label(
                            egui::RichText::new("选择启动方式")
                                .font(bold(FS12))
                                .color(TEXT),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{} v{} · 作者 {} · 首次启动请选择使用方式（之后可在「设置 → 关于与更新」里随时安装到磁盘）",
                                meta::APP_TITLE,
                                meta::APP_VERSION,
                                meta::APP_AUTHOR
                            ))
                            .font(font(FS8))
                            .color(MUTED),
                        );
                    });
                });
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let card_w = ((ui.available_width() - 10.0) / 2.0).floor();
                    install_card(
                        ui,
                        card_w,
                        true,
                        "安装到磁盘",
                        "推荐",
                        &install_lines,
                        "安装到所选磁盘并使用",
                        BtnKind::Primary,
                        !busy,
                        &mut do_install,
                    );
                    install_card(
                        ui,
                        card_w,
                        false,
                        "绿化便携运行",
                        "免安装",
                        &portable_lines,
                        "绿化便携运行",
                        BtnKind::Subtle,
                        !busy,
                        &mut choose_portable,
                    );
                });
                ui.add_space(10.0);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(egui::RichText::new("安装磁盘").font(font(FS8)).color(SUB));
                    if self.drives.is_empty() {
                        ui.label(
                            egui::RichText::new("未检测到固定磁盘")
                                .font(font(FS8))
                                .color(MUTED),
                        );
                    }
                    for d in &self.drives {
                        let selected = d.root.eq_ignore_ascii_case(&self.install_drive);
                        let free_gb = d.free as f64 / 1073741824.0;
                        let label = if d.writable {
                            if d.label.trim().is_empty() {
                                format!("{}:  {:.1} GB 可用", d.letter, free_gb)
                            } else {
                                format!("{}: ({}) {:.1} GB 可用", d.letter, d.label.trim(), free_gb)
                            }
                        } else {
                            format!("{}: 不可写（需管理员权限）", d.letter)
                        };
                        if d.writable {
                            if font_pill(ui, &label, selected).clicked() {
                                new_drive = Some(d.root.clone());
                            }
                        } else {
                            pill(ui, &label, FIELD_BG, MUTED, font(FS8), 8.0, 3.0);
                        }
                    }
                });
                if !self.drives.is_empty() && !self.drives.iter().any(|d| d.writable) {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("未检测到可写磁盘：请以管理员身份运行，或选择「绿化便携运行」。")
                            .font(font(FS8))
                            .color(AMBER),
                    );
                }
                ui.add_space(10.0);
                if busy {
                    ui.label(
                        egui::RichText::new(format!(
                            "正在安装到 {} 并创建桌面快捷方式，完成后将自动启动安装版…",
                            target_text
                        ))
                        .font(font(FS8))
                        .color(SUB),
                    );
                } else if !self.install_prompt_msg.is_empty() {
                    let col = if self.install_prompt_err { RED } else { SUB };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&self.install_prompt_msg)
                                .font(font(FS8))
                                .color(col),
                        )
                        .wrap(),
                    );
                } else {
                    ui.label(
                        egui::RichText::new(
                            "关闭本窗口默认按「绿化便携运行」处理，之后不再询问；也可随时在设置里安装到磁盘。",
                        )
                        .font(font(FS8))
                        .color(MUTED),
                    );
                }
            });
        if let Some(r) = new_drive {
            self.install_drive = r;
        }
        if do_install && !busy {
            let writable = self.drives.is_empty()
                || self
                    .drives
                    .iter()
                    .any(|d| d.root.eq_ignore_ascii_case(&self.install_drive) && d.writable);
            if writable {
                self.prompt_install(ctx);
            } else {
                self.install_prompt_err = true;
                self.install_prompt_msg =
                    "所选磁盘不可写，请选择其他磁盘或以管理员身份运行。".to_string();
            }
        }
        if choose_portable && !busy {
            self.choose_portable();
        }
    }

    fn choose_portable(&mut self) {
        self.install_prompt_open = false;
        self.install_launch_after = false;
        self.install_prompt_msg.clear();
        // 记住「绿化便携」选择（仅写一个标记文件到 %LOCALAPPDATA%\Luat8910，不在 exe 目录产生任何文件）
        crate::settings::mark_portable_chosen();
        if !self.settings.skip_install_prompt {
            self.settings.skip_install_prompt = true;
            let _ = save_settings(&self.settings);
        }
    }

    fn prompt_install(&mut self, ctx: &Context) {
        let dir = PathBuf::from(&self.install_drive).join(update::INSTALL_DIR_NAME);
        self.install_prompt_msg.clear();
        self.install_prompt_err = false;
        self.install_launch_after = true;
        let (tx, rx) = channel::<UpdMsg>();
        self.upd_rx = Some(rx);
        self.upd_busy = true;
        self.upd_downloading = false;
        let ctx2 = ctx.clone();
        std::thread::spawn(move || {
            let r = update::install_to(&dir);
            let _ = tx.send(UpdMsg::Installed(r));
            ctx2.request_repaint();
        });
    }

    fn settings_dialog(&mut self, ctx: &Context) {
        let d = self.dims(ctx);
        let s = self.settings.font_scale;
        let mut close = false;
        let mut new_scale: Option<f32> = None;
        let mut reset = false;
        let mut apply_size: Option<(i32, i32)> = None;
        let mut size_committed = false;
        let mut new_channel: Option<String> = None;
        let mut src_commit = false;
        let mut start_check = false;
        let mut start_dl = false;
        let mut apply_now = false;
        let mut open_drive_picker = false;
        let mut open_uninstall: Option<PathBuf> = None;
        let mut open_dir: Option<PathBuf> = None;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        egui::Window::new("##settings_dialog")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(crate::dialogs::dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(400.0);
                let max_h = (ctx.screen_rect().height() - 140.0).max(200.0);
                egui::ScrollArea::vertical()
                    .max_height(max_h)
                    .auto_shrink([false, true])
                    .show(ui, |ui| {
                ui.set_width(380.0);
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new("设置")
                            .font(bold(FS11))
                            .color(TEXT),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if crate::dialogs::close_x(ui) {
                            close = true;
                        }
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new("修改后立即生效并自动保存")
                                .font(font(FS8))
                                .color(MUTED),
                        );
                    });
                });
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new("窗口大小")
                        .font(bold(FS9))
                        .color(TEXT),
                );
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(egui::RichText::new("宽度").font(font(FS9)).color(SUB));
                    let r1 = text_input(ui, "set_w", &mut self.set_w_text, 66.0, font(FS10), "");
                    ui.label(egui::RichText::new("×").font(font(FS9)).color(MUTED));
                    let r2 = text_input(ui, "set_h", &mut self.set_h_text, 66.0, font(FS10), "");
                    ui.label(egui::RichText::new("像素").font(font(FS9)).color(SUB));
                    if r1.lost_focus() || r2.lost_focus() {
                        size_committed = true;
                    }
                });
                let committed = ui.input(|i| i.key_pressed(egui::Key::Enter));
                if committed {
                    size_committed = true;
                }
                if size_committed {
                    let w = self.set_w_text.trim().parse::<f32>().ok();
                    let h = self.set_h_text.trim().parse::<f32>().ok();
                    if let (Some(w), Some(h)) = (w, h) {
                        apply_size = Some((w as i32, h as i32));
                    }
                }
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(
                            "也可直接拖动窗口边框调整，关闭程序时自动记住当前大小；此处修改后立即应用。",
                        )
                        .font(font(FS8))
                        .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(10.0);
                ui.label(
                    egui::RichText::new("字体大小")
                        .font(bold(FS9))
                        .color(TEXT),
                );
                ui.add_space(4.0);
                let cur_preset = nearest_preset(s);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (value, label) in FONT_PRESETS {
                        let v: f32 = value.parse().unwrap_or(1.0);
                        let selected = (v - cur_preset).abs() < 0.001;
                        if font_pill(ui, label, selected).clicked() {
                            new_scale = Some(v);
                        }
                    }
                });
                ui.add_space(6.0);
                let pct = (s * 100.0).round() as i32;
                let new_pt = ((9.0 * s).round() as i32).max(6);
                let note = format!(
                    "当前 {}%：正文 9pt → {}pt · 最小窗口 {}×{}",
                    pct, new_pt, d.win_min_w, d.win_min_h
                );
                ui.label(egui::RichText::new(note).font(font(FS8)).color(MUTED));
                ui.add_space(10.0);
                hline(ui, LINE);
                ui.add_space(10.0);
                // ---- 关于与更新：版本 / 作者 / 更新通道 / 安装到磁盘 ----
                ui.label(egui::RichText::new("关于与更新").font(bold(FS9)).color(TEXT));
                ui.add_space(6.0);
                let installed = update::is_installed() || self.installed_ok;
                let inst_dir = if update::is_installed() {
                    update::install_dir()
                } else {
                    self.installed_dir
                        .clone()
                        .unwrap_or_else(update::default_install_dir)
                };
                let inst_dir_text = inst_dir.display().to_string();
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    pill(
                        ui,
                        &format!("v{}", meta::APP_VERSION),
                        ACCENT_SOFT,
                        ACCENT,
                        bold(FS8),
                        8.0,
                        3.0,
                    );
                    pill(
                        ui,
                        &format!("作者 {}", meta::APP_AUTHOR),
                        FIELD_BG,
                        SUB,
                        font(FS8),
                        8.0,
                        3.0,
                    );
                    if installed {
                        pill(
                            ui,
                            &format!("已安装 · {}", inst_dir_text),
                            GREEN_SOFT,
                            GREEN,
                            font(FS8),
                            8.0,
                            3.0,
                        );
                    } else {
                        pill(
                            ui,
                            "绿化便携 · 数据在临时目录 · 退出清理",
                            FIELD_BG,
                            SUB,
                            font(FS8),
                            8.0,
                            3.0,
                        );
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(egui::RichText::new("更新通道").font(font(FS9)).color(SUB));
                    ui.add_space(4.0);
                    for (ch, label) in [("stable", "稳定版"), ("beta", "测试版")] {
                        if font_pill(ui, label, self.settings.update_channel == ch).clicked() {
                            new_channel = Some(ch.to_string());
                        }
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(egui::RichText::new("更新源").font(font(FS9)).color(SUB));
                    let r = text_input(
                        ui,
                        "set_update_src",
                        &mut self.set_update_src,
                        292.0,
                        font(FS9),
                        "留空 = GitHub Releases（默认）",
                    );
                    if r.lost_focus() {
                        src_commit = true;
                    }
                });
                ui.add_space(4.0);
                let eff_src = update::resolve_source(&self.set_update_src);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "当前更新源：{}（留空默认从 GitHub 仓库检查更新，也可填自定义 manifest.json 地址或本地路径）",
                            update::source_label(&eff_src)
                        ))
                        .font(font(FS8))
                        .color(MUTED),
                    )
                    .wrap(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let can_act = !self.upd_busy;
                    let check_label = if self.upd_busy && !self.upd_downloading {
                        "检查中…"
                    } else {
                        "检查更新"
                    };
                    if button(
                        ui,
                        check_label,
                        BtnKind::Outline,
                        can_act,
                        font(FS9),
                        12.0,
                        4.0,
                        0.0,
                        6.0,
                    )
                    .clicked()
                    {
                        start_check = true;
                    }
                    if self.upd_ready.is_some() {
                        if button(
                            ui,
                            "立即更新并重启",
                            BtnKind::Primary,
                            can_act,
                            bold(FS9),
                            12.0,
                            4.0,
                            0.0,
                            6.0,
                        )
                        .clicked()
                        {
                            apply_now = true;
                        }
                    } else if self.upd_info.is_some() {
                        let dl_label = if self.upd_downloading {
                            "下载中…"
                        } else {
                            "下载更新"
                        };
                        if button(
                            ui,
                            dl_label,
                            BtnKind::Primary,
                            can_act,
                            bold(FS9),
                            12.0,
                            4.0,
                            0.0,
                            6.0,
                        )
                        .clicked()
                        {
                            start_dl = true;
                        }
                    }
                    if !installed {
                        if button(
                            ui,
                            "安装到磁盘…",
                            BtnKind::Subtle,
                            can_act,
                            font(FS9),
                            12.0,
                            4.0,
                            0.0,
                            6.0,
                        )
                        .clicked()
                        {
                            open_drive_picker = true;
                        }
                    } else {
                        if button(
                            ui,
                            "打开安装目录",
                            BtnKind::Subtle,
                            true,
                            font(FS9),
                            12.0,
                            4.0,
                            0.0,
                            6.0,
                        )
                        .clicked()
                        {
                            open_dir = Some(inst_dir.clone());
                        }
                        if button(
                            ui,
                            "卸载…",
                            BtnKind::Danger,
                            can_act,
                            font(FS9),
                            12.0,
                            4.0,
                            0.0,
                            6.0,
                        )
                        .clicked()
                        {
                            open_uninstall = Some(inst_dir.clone());
                        }
                    }
                });
                let upd_area_top = ui.cursor().min;
                if self.upd_downloading {
                    ui.add_space(6.0);
                    let (done, total) = self.upd_progress;
                    let mb = done as f64 / 1048576.0;
                    let txt = match total {
                        Some(t) if t > 0 => format!(
                            "已下载 {:.1} / {:.1} MB（{}%）",
                            mb,
                            t as f64 / 1048576.0,
                            (done * 100 / t).min(100)
                        ),
                        _ => format!("已下载 {:.1} MB", mb),
                    };
                    ui.label(egui::RichText::new(txt).font(font(FS8)).color(SUB));
                    let frac = match total {
                        Some(t) if t > 0 => (done as f32 / t as f32).clamp(0.0, 1.0),
                        _ => 0.0,
                    };
                    ui.add_space(3.0);
                    let bar_w = ui.available_width().clamp(120.0, 380.0);
                    let (rect, _) =
                        ui.allocate_exact_size(Vec2::new(bar_w, 6.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, Rounding::same(3.0), LINE);
                    if total.map_or(false, |t| t > 0) {
                        if frac > 0.0 {
                            let r2 = egui::Rect::from_min_size(
                                rect.min,
                                Vec2::new((rect.width() * frac).max(3.0), rect.height()),
                            );
                            p.rect_filled(r2, Rounding::same(3.0), ACCENT);
                        }
                    } else {
                        // 服务器未返回总大小时显示往返滑动的进度段，避免进度条看起来没动
                        let t = ui.input(|i| i.time) as f32;
                        let seg_w = rect.width() * 0.28;
                        let span = (rect.width() - seg_w).max(1.0);
                        let phase = ((t * 0.6) % 2.0 - 1.0).abs();
                        let x = rect.left() + span * phase;
                        let r2 = egui::Rect::from_min_size(
                            egui::pos2(x, rect.top()),
                            Vec2::new(seg_w, rect.height()),
                        );
                        p.rect_filled(r2, Rounding::same(3.0), ACCENT);
                        ui.ctx().request_repaint_after(Duration::from_millis(40));
                    }
                }
                if !self.upd_msg.is_empty() {
                    ui.add_space(6.0);
                    let col = match self.upd_msg_kind {
                        2 => GREEN,
                        3 => RED,
                        _ => SUB,
                    };
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(&self.upd_msg)
                                .font(font(FS8))
                                .color(col),
                        )
                        .wrap(),
                    );
                }
                let upd_area_bottom = ui.cursor().min;
                if let Some(info) = &self.upd_info {
                    if !info.notes.trim().is_empty() {
                        ui.add_space(4.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!(
                                    "v{} 更新说明：{}",
                                    info.version,
                                    info.notes.trim()
                                ))
                                .font(font(FS8))
                                .color(SUB),
                            )
                            .wrap(),
                        );
                    }
                }
                ui.add_space(6.0);
                let tip = if installed {
                    format!(
                        "主程序位于 {}，桌面快捷方式直接启动；更新会原地替换主程序。",
                        inst_dir.join(meta::EXE_NAME).display()
                    )
                } else {
                    "绿化版：单文件即开即用，运行数据（settings.json / firmware / logs）与解压的下载器/驱动全部放在系统临时目录，关闭程序自动清理，不在 exe 所在目录留下任何文件；固件需手动选择 .pac；点「安装到磁盘…」可选择任意磁盘安装并生成桌面快捷方式。"
                        .to_string()
                };
                ui.add(
                    egui::Label::new(egui::RichText::new(tip).font(font(FS8)).color(MUTED)).wrap(),
                );
                if let Some((ver, change)) = meta::CHANGELOG.first() {
                    ui.add_space(4.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(format!("v{} 更新内容：{}", ver, change))
                                .font(font(FS8))
                                .color(MUTED),
                        )
                        .wrap(),
                    );
                }
                // 检查/下载更新期间把「进度条 + 状态文字」精确滚动到可见区域（只滚到进度块本身，
                // 避免滚到整个设置内容底部后进度条反而被上方内容挤出视野）
                if self.upd_busy || self.upd_downloading {
                    let upd_area = egui::Rect::from_min_max(
                        upd_area_top,
                        upd_area_bottom.max(upd_area_top + Vec2::new(0.0, 1.0)),
                    );
                    ui.scroll_to_rect(upd_area.expand2(Vec2::new(0.0, 14.0)), Some(Align::BOTTOM));
                }
                    });
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if button(
                        ui,
                        "恢复默认",
                        BtnKind::Ghost,
                        true,
                        font(FS9),
                        14.0,
                        5.0,
                        0.0,
                        7.0,
                    )
                    .clicked()
                    {
                        reset = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(
                            ui,
                            "完成",
                            BtnKind::Primary,
                            true,
                            bold(FS9),
                            20.0,
                            5.0,
                            0.0,
                            7.0,
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });
                });
            });
        if let Some(ch) = new_channel {
            if self.settings.update_channel != ch {
                self.settings.update_channel = ch;
                self.upd_info = None;
                self.upd_ready = None;
                self.upd_msg.clear();
                self.upd_msg_kind = 0;
                let _ = save_settings(&self.settings);
            }
        }
        if src_commit {
            let v = self.set_update_src.trim().to_string();
            if v != self.settings.update_source {
                self.settings.update_source = v;
                self.upd_info = None;
                self.upd_ready = None;
                self.upd_msg.clear();
                self.upd_msg_kind = 0;
                let _ = save_settings(&self.settings);
            }
        }
        if start_check {
            self.start_update_check(ctx);
        }
        if start_dl {
            self.start_update_download(ctx);
        }
        if apply_now {
            self.apply_update_now(ctx);
        }
        if open_drive_picker {
            self.drives = update::fixed_drives(true);
            let cur_ok = self
                .drives
                .iter()
                .any(|d| d.root.eq_ignore_ascii_case(&self.install_drive) && d.writable);
            if !cur_ok {
                if let Some(d) = self.drives.iter().find(|d| d.writable) {
                    self.install_drive = d.root.clone();
                }
            }
            self.upd_msg.clear();
            self.upd_msg_kind = 0;
            self.drive_dialog_open = true;
        }
        if let Some(dir) = open_uninstall {
            self.uninstall_dir = Some(dir);
            self.uninstall_open = true;
            self.settings_open = false;
        }
        if let Some(dir) = open_dir {
            let _ = std::process::Command::new("explorer").arg(dir).spawn();
        }
        if let Some(s) = new_scale {
            self.pseudo_max = false;
            self.saved_rect = None;
            self.apply_zoom(ctx, s);
            let (cw, ch) = self.current_base_size(ctx);
            let d = self.dims(ctx);
            // 字体变大后最小窗口随之变大，窗口不够时自动扩到最小尺寸（不超过屏幕）
            let nw = cw.max(d.win_min_w).min(d.win_max_w);
            let nh = ch.max(d.win_min_h).min(d.win_max_h);
            self.settings.window_width = nw;
            self.settings.window_height = nh;
            self.set_w_text = nw.to_string();
            self.set_h_text = nh.to_string();
            if nw != cw || nh != ch {
                ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                    nw as f32, nh as f32,
                )));
            }
            let _ = save_settings(&self.settings);
        }
        if reset {
            self.pseudo_max = false;
            self.saved_rect = None;
            self.apply_zoom(ctx, 1.0);
            let d = self.dims(ctx);
            let nw = 1000.clamp(d.win_min_w, d.win_max_w);
            let nh = 600.clamp(d.win_min_h, d.win_max_h);
            self.settings.window_width = nw;
            self.settings.window_height = nh;
            self.set_w_text = nw.to_string();
            self.set_h_text = nh.to_string();
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                nw as f32, nh as f32,
            )));
            let _ = save_settings(&self.settings);
        }
        if let Some((w, h)) = apply_size {
            self.pseudo_max = false;
            self.saved_rect = None;
            let w = self.clamp_w(ctx, w);
            let h = self.clamp_h(ctx, h);
            self.settings.window_width = w;
            self.settings.window_height = h;
            self.set_w_text = w.to_string();
            self.set_h_text = h.to_string();
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(Vec2::new(
                w as f32, h as f32,
            )));
            let _ = save_settings(&self.settings);
        }
        if close {
            let _ = save_settings(&self.settings);
            self.settings_open = false;
        }
    }

    fn drive_dialog(&mut self, ctx: &Context) {
        let mut close = false;
        let mut confirm = false;
        let mut new_drive: Option<String> = None;
        let busy = self.upd_busy;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) && !busy {
            close = true;
        }
        let target = PathBuf::from(&self.install_drive).join(update::INSTALL_DIR_NAME);
        egui::Window::new("##drive_dialog")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(crate::dialogs::dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    crate::theme::logo_badge(ui, 36.0);
                    ui.vertical(|ui| {
                        ui.add_space(1.0);
                        ui.label(
                            egui::RichText::new("选择安装磁盘")
                                .font(bold(FS12))
                                .color(TEXT),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{} v{} · 选择要安装到的磁盘，安装位置为 <磁盘>:\\{}",
                                meta::APP_TITLE,
                                meta::APP_VERSION,
                                update::INSTALL_DIR_NAME
                            ))
                            .font(font(FS8))
                            .color(MUTED),
                        );
                    });
                });
                ui.add_space(12.0);
                if self.drives.is_empty() {
                    ui.label(
                        egui::RichText::new("未检测到固定磁盘").font(font(FS9)).color(MUTED),
                    );
                }
                for d in &self.drives {
                    let selected = d.root.eq_ignore_ascii_case(&self.install_drive);
                    let free_gb = d.free as f64 / 1073741824.0;
                    let total_gb = d.total as f64 / 1073741824.0;
                    let name = if d.label.trim().is_empty() {
                        format!("{} 盘", d.letter)
                    } else {
                        format!("{} 盘（{}）", d.letter, d.label.trim())
                    };
                    let detail = if d.writable {
                        format!(
                            "{} · 可用 {:.1} / {:.1} GB · 安装到 {}{}",
                            name, free_gb, total_gb, d.root, update::INSTALL_DIR_NAME
                        )
                    } else {
                        format!("{} · 不可写（系统盘根目录可能需要管理员权限）", name)
                    };
                    ui.horizontal(|ui| {
                        if d.writable {
                            if font_pill(ui, &detail, selected).clicked() {
                                new_drive = Some(d.root.clone());
                            }
                        } else {
                            pill(ui, &detail, FIELD_BG, MUTED, font(FS8), 8.0, 3.0);
                        }
                    });
                    ui.add_space(4.0);
                }
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(format!("安装位置：{}", target.display()))
                        .font(font(FS8))
                        .color(SUB),
                );
                if !self.drives.is_empty() && !self.drives.iter().any(|d| d.writable) {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("未检测到可写磁盘：请以管理员身份运行后再试。")
                            .font(font(FS8))
                            .color(AMBER),
                    );
                }
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if button(
                        ui,
                        "取消",
                        BtnKind::Ghost,
                        !busy,
                        font(FS9),
                        14.0,
                        5.0,
                        0.0,
                        7.0,
                    )
                    .clicked()
                    {
                        close = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(
                            ui,
                            "安装到该磁盘",
                            BtnKind::Primary,
                            !busy,
                            bold(FS9),
                            16.0,
                            5.0,
                            0.0,
                            7.0,
                        )
                        .clicked()
                        {
                            confirm = true;
                        }
                    });
                });
            });
        if let Some(r) = new_drive {
            self.install_drive = r;
        }
        if close && !busy {
            self.drive_dialog_open = false;
        }
        if confirm && !busy {
            let writable = self.drives.is_empty()
                || self
                    .drives
                    .iter()
                    .any(|d| d.root.eq_ignore_ascii_case(&self.install_drive) && d.writable);
            if writable {
                self.drive_dialog_open = false;
                let dir = PathBuf::from(&self.install_drive).join(update::INSTALL_DIR_NAME);
                self.start_install(ctx, dir);
            } else {
                self.upd_msg = "所选磁盘不可写，请选择其他磁盘或以管理员身份运行。".to_string();
                self.upd_msg_kind = 3;
            }
        }
    }

    fn uninstall_dialog(&mut self, ctx: &Context) {
        let mut close = false;
        let mut confirm = false;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        let dir = self
            .uninstall_dir
            .clone()
            .unwrap_or_else(update::install_dir);
        let dir_text = dir.display().to_string();
        egui::Window::new("##uninstall_dialog")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(crate::dialogs::dialog_frame())
            .show(ctx, |ui| {
                ui.set_width(460.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    crate::theme::logo_badge(ui, 36.0);
                    ui.vertical(|ui| {
                        ui.add_space(1.0);
                        ui.label(
                            egui::RichText::new("卸载程序")
                                .font(bold(FS12))
                                .color(TEXT),
                        );
                        ui.label(
                            egui::RichText::new(format!(
                                "{} v{} · 删除整个安装目录与桌面快捷方式",
                                meta::APP_TITLE,
                                meta::APP_VERSION
                            ))
                            .font(font(FS8))
                            .color(MUTED),
                        );
                    });
                });
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new(format!("安装目录：{}", dir_text))
                        .font(font(FS9))
                        .color(TEXT),
                );
                ui.add_space(4.0);
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(format!(
                            "将删除整个安装目录：主程序、更新目录 update、日志 logs、settings.json，以及 firmware 目录中的全部固件文件（.pac）；并删除桌面快捷方式「{}」。删除后不可恢复。",
                            meta::APP_TITLE
                        ))
                        .font(font(FS8))
                        .color(SUB),
                    )
                    .wrap(),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if button(
                        ui,
                        "取消",
                        BtnKind::Ghost,
                        true,
                        font(FS9),
                        14.0,
                        5.0,
                        0.0,
                        7.0,
                    )
                    .clicked()
                    {
                        close = true;
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(
                            ui,
                            "确认卸载",
                            BtnKind::Danger,
                            true,
                            bold(FS9),
                            16.0,
                            5.0,
                            0.0,
                            7.0,
                        )
                        .clicked()
                        {
                            confirm = true;
                        }
                    });
                });
            });
        if close {
            self.uninstall_open = false;
        }
        if confirm {
            self.uninstall_open = false;
            self.settings_open = false;
            self.start_uninstall(ctx, &dir);
        }
    }

    /// 启动卸载：派生隐藏的卸载助手（等当前进程退出后删除安装目录与快捷方式），随后关闭当前实例。
    fn start_uninstall(&mut self, ctx: &Context, dir: &std::path::Path) {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        let exe = update::current_exe();
        let pid = std::process::id();
        // 助手必须从 %TEMP% 的副本运行：正在运行的 exe 无法删除自身，装在安装目录里时会导致主程序删不掉
        let helper_copy = std::env::temp_dir().join(format!("Luat8910_uninstall_{}.exe", pid));
        let _ = std::fs::remove_file(&helper_copy);
        let (helper, self_copy_arg) = if std::fs::copy(&exe, &helper_copy).is_ok() {
            (helper_copy.clone(), helper_copy.to_string_lossy().into_owned())
        } else {
            (exe.clone(), String::new())
        };
        let spawned = std::process::Command::new(&helper)
            .arg("--uninstall-apply")
            .arg(dir)
            .arg(pid.to_string())
            .arg(&self_copy_arg)
            .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        if spawned.is_err() {
            self.upd_msg =
                "无法启动卸载助手：请关闭程序后手动删除安装目录与桌面快捷方式".to_string();
            self.upd_msg_kind = 3;
            self.settings_open = true;
            return;
        }
        // 关闭当前实例：清理临时目录并退出，卸载助手会在进程退出后完成删除
        self.closing = true;
        self.save_on_close(ctx);
        crate::assets::cleanup();
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(1500));
            crate::assets::cleanup();
            std::process::exit(0);
        });
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    fn dialogs_ui(&mut self, ctx: &Context) {
        let quick_open = self.quick.open;
        let signing_open = self.flash.signing_open;
        let info_open = self.flash.info_result.is_some();
        let wait_open = self.flash.wait_msg.is_some();
        let msg_open = self.flash.msg_box.is_some();
        let any = quick_open
            || signing_open
            || info_open
            || wait_open
            || msg_open
            || self.settings_open
            || self.drive_dialog_open
            || self.uninstall_open
            || self.install_prompt_open
            || self.support_intro_open;
        if !any {
            return;
        }
        let bd = backdrop(ctx);
        if self.install_prompt_open {
            self.install_prompt_dialog(ctx);
        }
        if self.support_intro_open {
            if support_dialog(ctx, self.at.model_name()) {
                self.support_intro_open = false;
                if self.settings.support_intro_seen != meta::APP_VERSION {
                    self.settings.support_intro_seen = meta::APP_VERSION.to_string();
                    let _ = save_settings(&self.settings);
                }
            }
        }
        if quick_open {
            if bd.clicked() {
                self.quick.open = false;
                self.quick.close_at = None;
            } else {
                quick_dialog(ctx, &mut self.at, &mut self.quick);
            }
        }
        if self.flash.signing_open {
            let mut until = self.signing_hint_until;
            if signing_dialog(ctx, &mut until) {
                self.flash.signing_open = false;
            }
            self.signing_hint_until = until;
        }
        if let Some((port, info)) = self.flash.info_result.take() {
            let mut until = self.info_hint_until;
            let closed = device_info_dialog(ctx, &port, &info, &mut until);
            self.info_hint_until = until;
            if !closed {
                self.flash.info_result = Some((port, info));
            } else {
                self.on_info_closed();
            }
        }
        if let Some(msg) = self.flash.wait_msg.clone() {
            if wait_dialog(ctx, &msg) {
                self.cancel_read_info();
            }
        }
        if self.settings_open {
            self.settings_dialog(ctx);
        }
        if self.drive_dialog_open {
            self.drive_dialog(ctx);
        }
        if self.uninstall_open {
            self.uninstall_dialog(ctx);
        }
        // 消息框最后绘制，确保显示在其它弹窗之上
        if let Some((title, text, kind)) = self.flash.msg_box.clone() {
            if msg_box_dialog(ctx, &title, &text, kind) {
                self.flash.msg_box = None;
            }
        }
    }

    fn save_on_close(&mut self, ctx: &Context) {
        // 首次启动选择弹窗还没选就直接关闭窗口：按弹窗提示默认「绿化便携运行」处理并记住选择
        if self.install_prompt_open && !self.upd_busy {
            self.choose_portable();
        }
        // 最大化状态下关闭时，保存还原后的窗口大小而不是最大化尺寸
        if self.pseudo_max {
            if let Some(r) = self.saved_rect {
                self.settings.window_width = (r.right - r.left).clamp(600, 4000);
                self.settings.window_height = (r.bottom - r.top).clamp(500, 2400);
            }
        } else {
            let (w, h) = self.current_base_size(ctx);
            if w > 100 && h > 100 {
                self.settings.window_width = w.clamp(600, 4000);
                self.settings.window_height = h.clamp(500, 2400);
            }
        }
        let _ = save_settings(&self.settings);
        self.at.shutdown();
        if let Some(e) = &self.flash.engine {
            e.request_stop();
        }
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &Context, _frame: &mut eframe::Frame) {
        let now = now_secs();
        // 收到重复启动通知：在主窗口内弹出主题提示（复用 msg_box_dialog，不新开系统窗口）
        if self.dup_notice.swap(false, Ordering::SeqCst) {
            self.flash.msg_box = Some((
                "程序已在运行".to_string(),
                "程序已经在运行中，不能重复打开（避免多个窗口抢占串口 / 下载口）。\n\n请使用已打开的窗口。".to_string(),
                1,
            ));
        }
        self.borderless_fix(ctx);
        self.pump_events(now);
        self.enforce_at_paused_for_flash();
        self.poll_updates(ctx);
        // 启动后自动按更新通道检查一次（后台线程，不阻塞界面；未配置更新源时跳过）
        if !self.upd_auto_checked {
            self.upd_auto_checked = true;
            if !update::resolve_source(&self.settings.update_source).is_empty() {
                self.start_update_check(ctx);
            }
        }
        // 每个版本首次启动自动展示一次「模块支持说明」（等其他弹窗 / 首次启动选择结束后再弹）
        if !self.support_intro_open
            && self.settings.support_intro_seen != meta::APP_VERSION
            && !self.install_prompt_open
            && !self.settings_open
            && !self.drive_dialog_open
            && !self.uninstall_open
            && !self.quick.open
            && !self.flash.signing_open
            && self.flash.wait_msg.is_none()
            && self.flash.msg_box.is_none()
            && self.flash.info_result.is_none()
        {
            self.support_intro_open = true;
        }

        let screen = ctx.screen_rect();
        let compact = screen.height() < 670.0;

        self.header_ui(ctx);
        self.summary_ui(ctx, compact);

        // 计算两栏宽度
        let d = self.dims(ctx);
        let screen_w = screen.width();
        let fw = ((d.flash_max * screen_w / d.full_w).round()).clamp(d.flash_min, d.flash_max);
        let left_w = (screen_w - 14.0 - fw - 10.0 - 14.0).max(200.0);
        let pad_top = if compact { 6.0 } else { 8.0 };
        let pad_bottom = if compact { 8.0 } else { 12.0 };

        let mut actions = FlashActions::default();
        egui::SidePanel::left("at_col")
            .show_separator_line(false)
            .resizable(false)
            .exact_width(left_w + 14.0)
            .frame(
                egui::Frame::none()
                    .fill(PAGE_BG)
                    .inner_margin(Margin {
                        left: 14.0,
                        right: 0.0,
                        top: pad_top,
                        bottom: pad_bottom,
                    }),
            )
            .show(ctx, |ui| {
                self.at.show(ui);
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(PAGE_BG)
                    .inner_margin(Margin {
                        left: 10.0,
                        right: 14.0,
                        top: pad_top,
                        bottom: pad_bottom,
                    }),
            )
            .show(ctx, |ui| {
                self.flash.show(ui, &mut actions);
            });

        if actions.change_fw {
            self.change_firmware();
        }
        if actions.install_driver {
            self.install_driver();
        }
        if actions.signing {
            self.flash.signing_open = true;
        }
        if actions.read_info {
            self.read_device_info();
        }
        if actions.start {
            self.start_flash();
        }
        if actions.stop {
            self.flash.stop_flash();
        }
        if actions.clear_log {
            self.flash.clear_log();
        }
        if self.at.open_quick {
            self.at.open_quick = false;
            self.quick.open = true;
            self.quick.toast = None;
            self.quick.close_at = None;
            self.quick.btn_rect = self.at.quick_btn_rect;
        }
        if self.at.want_save_log {
            self.at.want_save_log = false;
            self.save_at_log();
        }

        self.dialogs_ui(ctx);
        self.resize_grips(ctx);

        // 关闭时保存设置
        if ctx.input(|i| i.viewport().close_requested()) && !self.closing {
            self.closing = true;
            self.save_on_close(ctx);
        }

        // 读开机信息等待框 / 动画期间保持刷新；连接中/刷机中提高刷新频率让轮询更准
        if self.upd_busy {
            ctx.request_repaint_after(Duration::from_millis(120));
        } else if self.flash.wait_msg.is_some() || self.quick.close_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(40));
        } else if self.at.state == "connected"
            || self.at.state == "connecting"
            || self.at.state == "reconnecting"
            || self.flash.running
        {
            ctx.request_repaint_after(Duration::from_millis(60));
        } else {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CapKind {
    Min,
    Max,
    Restore,
    Close,
}

fn resize_cursor(dir: egui::ResizeDirection) -> egui::CursorIcon {
    use egui::{CursorIcon as Cur, ResizeDirection as Dir};
    match dir {
        Dir::North | Dir::South => Cur::ResizeVertical,
        Dir::East | Dir::West => Cur::ResizeHorizontal,
        Dir::NorthWest | Dir::SouthEast => Cur::ResizeNwSe,
        Dir::NorthEast | Dir::SouthWest => Cur::ResizeNeSw,
    }
}

/// 自绘窗口控制按钮（46×56，占满深蓝顶栏高度）。
fn caption_button(ui: &mut Ui, kind: CapKind) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(46.0, 56.0), Sense::click());
    let hovered = resp.hovered();
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        let bg_hover = if kind == CapKind::Close {
            Color32::from_rgb(0xE8, 0x11, 0x23)
        } else {
            Color32::from_rgb(0x20, 0x37, 0x50)
        };
        if hovered {
            p.rect_filled(rect, Rounding::ZERO, bg_hover);
        }
        let fg = if hovered {
            Color32::WHITE
        } else {
            Color32::from_rgb(0xD6, 0xE2, 0xF2)
        };
        let c = rect.center();
        let stroke = Stroke::new(1.3, fg);
        match kind {
            CapKind::Min => {
                p.line_segment(
                    [egui::pos2(c.x - 5.0, c.y), egui::pos2(c.x + 5.0, c.y)],
                    stroke,
                );
            }
            CapKind::Max => {
                p.rect_stroke(
                    egui::Rect::from_center_size(c, Vec2::new(10.0, 10.0)),
                    Rounding::same(1.0),
                    stroke,
                );
            }
            CapKind::Restore => {
                // 还原：两个错位小方框
                let back = egui::Rect::from_min_size(
                    egui::pos2(c.x - 2.5, c.y - 5.0),
                    Vec2::new(7.5, 7.5),
                );
                let front = egui::Rect::from_min_size(
                    egui::pos2(c.x - 5.0, c.y - 2.5),
                    Vec2::new(7.5, 7.5),
                );
                p.rect_stroke(back, Rounding::same(1.0), stroke);
                let fill = if hovered { bg_hover } else { NAVY };
                p.rect_filled(front, Rounding::same(1.0), fill);
                p.rect_stroke(front, Rounding::same(1.0), stroke);
            }
            CapKind::Close => {
                p.line_segment(
                    [egui::pos2(c.x - 5.0, c.y - 5.0), egui::pos2(c.x + 5.0, c.y + 5.0)],
                    stroke,
                );
                p.line_segment(
                    [egui::pos2(c.x - 5.0, c.y + 5.0), egui::pos2(c.x + 5.0, c.y - 5.0)],
                    stroke,
                );
            }
        }
    }
    resp
}

/// 首次启动选择卡：标题 + 徽标 + 说明行 + 底部按钮（两张卡等高）。
#[allow(clippy::too_many_arguments)]
fn install_card(
    ui: &mut Ui,
    w: f32,
    recommended: bool,
    title: &str,
    badge: &str,
    lines: &[String],
    btn_text: &str,
    kind: BtnKind,
    enabled: bool,
    clicked: &mut bool,
) {
    let pad = 14.0;
    let inner_w = (w - pad * 2.0).max(60.0);
    egui::Frame::none()
        .fill(if recommended {
            Color32::from_rgb(0xF7, 0xF8, 0xFF)
        } else {
            CARD
        })
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(pad, pad))
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.set_min_height(196.0);
            ui.with_layout(Layout::bottom_up(Align::LEFT), |ui| {
                if button_sized(
                    ui,
                    btn_text,
                    kind,
                    enabled,
                    bold(FS9),
                    inner_w,
                    32.0,
                    8.0,
                )
                .clicked()
                {
                    *clicked = true;
                }
                ui.add_space(8.0);
                ui.with_layout(Layout::top_down(Align::LEFT), |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.label(egui::RichText::new(title).font(bold(FS11)).color(TEXT));
                        pill(
                            ui,
                            badge,
                            if recommended { ACCENT_SOFT } else { FIELD_BG },
                            if recommended { ACCENT } else { SUB },
                            font(FS8),
                            6.0,
                            2.0,
                        );
                    });
                    ui.add_space(6.0);
                    for l in lines {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            ui.label(
                                egui::RichText::new("•")
                                    .font(font(FS8))
                                    .color(if recommended { ACCENT } else { MUTED }),
                            );
                            ui.allocate_ui_with_layout(
                                Vec2::new((inner_w - 14.0).max(40.0), 0.0),
                                Layout::top_down(Align::LEFT),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(l.as_str())
                                                .font(font(FS8))
                                                .color(SUB),
                                        )
                                        .wrap(),
                                    );
                                },
                            );
                        });
                        ui.add_space(3.0);
                    }
                });
            });
        });
}

/// 顶栏版本徽标（可点击，打开设置里的「关于与更新」）；有新版本时变为琥珀色提示。
fn version_badge(ui: &mut Ui, text: &str, alert: bool) -> egui::Response {
    let font_id = bold(FS9);
    let g = ui.painter().layout_no_wrap(text.to_string(), font_id.clone(), TEXT);
    let size = Vec2::new(g.size().x + 20.0, g.size().y + 8.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let (bg, fg, bd) = if alert {
        (
            if hovered {
                Color32::from_rgb(0xFD, 0xE6, 0x9A)
            } else {
                AMBER_SOFT
            },
            AMBER,
            Color32::from_rgb(0xF0, 0xD6, 0x8A),
        )
    } else {
        (
            if hovered {
                Color32::from_rgb(0x1E, 0x4C, 0x7E)
            } else {
                Color32::from_rgb(0x16, 0x3A, 0x61)
            },
            Color32::from_rgb(0xBF, 0xD3, 0xE8),
            Color32::from_rgb(0x16, 0x3A, 0x61),
        )
    };
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(6.0), bg);
        p.rect_stroke(rect, Rounding::same(6.0), Stroke::new(1.0, bd));
        let gg = p.layout_no_wrap(text.to_string(), font_id, fg);
        let pos = rect.center() - gg.size() / 2.0;
        p.galley(pos, gg, fg);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text("版本与更新（点击打开设置）")
}

/// 状态栏悬浮详情：标题 + 两列键值表 + 底部说明。
fn kv_tooltip(ui: &mut Ui, tip: &crate::at_panel::StatusTip) {
    ui.set_max_width(440.0);
    ui.label(
        egui::RichText::new(&tip.title)
            .font(bold(FS9))
            .color(TEXT),
    );
    ui.add_space(4.0);
    egui::Grid::new(ui.id().with("summary_tip_grid"))
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (k, v) in &tip.rows {
                ui.label(egui::RichText::new(k).font(font(FS9)).color(MUTED));
                ui.label(egui::RichText::new(v).font(mono(FS9)).color(TEXT));
                ui.end_row();
            }
        });
    if !tip.note.is_empty() {
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new(&tip.note)
                .font(font(FS8))
                .color(MUTED),
        );
    }
}

fn fit_text(ui: &Ui, text: &str, font_id: egui::FontId, max_w: f32) -> String {
    if max_w <= 20.0 || text_w(ui, text, font_id.clone()) <= max_w {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.len() > 4 {
        chars.pop();
        let s: String = chars.iter().collect();
        if text_w(ui, &format!("{}…", s), font_id.clone()) <= max_w {
            return format!("{}…", s.trim_end_matches(|c| c == ' ' || c == '·'));
        }
    }
    "…".to_string()
}

fn nearest_preset(s: f32) -> f32 {
    let mut best = 1.0f32;
    let mut best_d = f32::MAX;
    for (v, _) in FONT_PRESETS {
        let val: f32 = v.parse().unwrap_or(1.0);
        let dd = (val - s).abs();
        if dd < best_d {
            best_d = dd;
            best = val;
        }
    }
    best
}

fn font_pill(ui: &mut Ui, text: &str, selected: bool) -> egui::Response {
    let font_id = if selected { bold(FS9) } else { font(FS9) };
    let galley = ui.painter().layout_no_wrap(text.to_string(), font_id.clone(), TEXT);
    let size = Vec2::new(galley.size().x + 16.0, galley.size().y + 8.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let (bg, fg, bd) = if selected {
        (
            if hovered {
                Color32::from_rgb(0xDF, 0xE3, 0xFB)
            } else {
                ACCENT_SOFT
            },
            ACCENT,
            Color32::from_rgb(0xC9, 0xCE, 0xF2),
        )
    } else {
        (
            if hovered { FIELD_BG } else { CARD },
            SUB,
            LINE,
        )
    };
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(7.0), bg);
        p.rect_stroke(rect, Rounding::same(7.0), Stroke::new(1.0, bd));
        let g = p.layout_no_wrap(text.to_string(), font_id, fg);
        let pos = rect.center() - g.size() / 2.0;
        p.galley(pos, g, fg);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

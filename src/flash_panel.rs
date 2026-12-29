//! 右侧刷机面板：固件卡 / 刷机模式 / 停止·开始刷机 / 状态卡 / 运行日志。
use crate::engine::{sha256_file, EmitFn, EngineEvent, FlashEngine};
use crate::ports::{is_download_port, is_luat_port, PortKind};
use crate::theme::*;
use eframe::egui::{
    self, Align, Color32, Layout, Margin, Rounding, ScrollArea, Sense, Stroke, Ui, Vec2,
};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::sync::Arc;
use std::time::Instant;

pub const LOG_DIM: Color32 = Color32::from_rgb(0x94, 0xA3, 0xB8);

#[derive(Clone)]
pub struct RunLogLine {
    pub time: String,
    pub msg: String,
    pub color: Color32,
}

pub fn level_color(level: &str) -> Color32 {
    match level {
        "dim" => LOG_DIM,
        "ok" => GREEN,
        "warn" => AMBER,
        "err" => RED,
        "accent" => ACCENT,
        _ => TEXT,
    }
}

#[derive(Default)]
pub struct FlashActions {
    pub change_fw: bool,
    pub install_driver: bool,
    pub signing: bool,
    pub read_info: bool,
    pub start: bool,
    pub stop: bool,
    pub clear_log: bool,
}

pub struct FlashPanel {
    pub pac: PathBuf,
    pub pac_name: String,
    pub pac_info: String,
    pub pac_ok: bool,
    pub mode: usize, // 0 = 单次，1 = 连续
    pub running: bool,
    pub driver_busy: bool,
    pub info_busy: bool,
    pub success: usize,
    pub fail: usize,
    pub progress: u32,
    pub state_text: String,
    pub state_color: Color32,
    pub device_text: String,
    pub device_color: Color32,
    pub log: Vec<RunLogLine>,
    pub engine: Option<Arc<FlashEngine>>,
    pub flash_rx: Option<Receiver<EngineEvent>>,
    pub resume_pending: bool,
    pub wait_msg: Option<String>,
    pub info_result: Option<(String, HashMap<String, Option<String>>)>,
    pub signing_open: bool,
    pub signing_hint_until: f64,
    pub msg_box: Option<(String, String, u8)>,
    pub run_start: Instant,
}

impl FlashPanel {
    pub fn new() -> Self {
        // 固件：只使用外部固件（手动选择的路径或固件目录中的 .pac），程序不内置任何固件
        let pref = crate::settings::load_settings().firmware_path;
        let pac = crate::firmware::resolve(&pref).unwrap_or_else(|| {
            crate::firmware::firmware_dir().join(crate::engine::DEFAULT_PAC_NAME)
        });
        let mut p = FlashPanel {
            pac,
            pac_name: String::new(),
            pac_info: String::new(),
            pac_ok: false,
            mode: 0,
            running: false,
            driver_busy: false,
            info_busy: false,
            success: 0,
            fail: 0,
            progress: 0,
            state_text: "空闲".to_string(),
            state_color: SUB,
            device_text: "未检测到设备".to_string(),
            device_color: SUB,
            log: Vec::new(),
            engine: None,
            flash_rx: None,
            resume_pending: false,
            wait_msg: None,
            info_result: None,
            signing_open: false,
            signing_hint_until: 0.0,
            msg_box: None,
            run_start: Instant::now(),
        };
        p.refresh_firmware();
        p.append_log(
            "工具已就绪：面向合宙展锐 8910 系列模组（Air724UG / Air720UG / Air720UH / Air722UG / Air820UG / Air795UG 等）；下载器（sprdflash）和 USB 驱动内嵌于程序，运行时按需临时解包、退出即清理，不写入安装目录；固件不内置，需手动加载与模组匹配的 .pac。",
            "dim",
        );
        if p.pac_ok {
            p.append_log(
                &format!("当前固件（外部固件：{}）：{}", p.pac.display(), p.pac_name),
                "dim",
            );
        } else {
            p.append_log(
                &format!(
                    "未加载固件：请点「选择固件…」手动加载 .pac 固件（也可将 .pac 放入 {}）。",
                    crate::firmware::firmware_dir().display()
                ),
                "warn",
            );
        }
        {
            let os = crate::engine::os_info();
            p.append_log(
                &format!(
                    "系统环境：{} {} → 将使用 {}（自动识别，官方签名驱动无需关闭驱动签名）",
                    os.name,
                    os.version_text(),
                    os.driver_label
                ),
                "dim",
            );
        }
        p.append_log(
            "用法：① 需要时点「安装驱动」 → ② 选刷机模式 → ③ 点「开始刷机」 → ④ 插入模块 USB 自动刷写",
            "dim",
        );
        p
    }

    pub fn refresh_firmware(&mut self) {
        if self.pac.is_file() {
            self.pac_ok = true;
            self.pac_name = self
                .pac
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default();
            let size_mb = std::fs::metadata(&self.pac).map(|m| m.len()).unwrap_or(0) as f64
                / 1048576.0;
            let sha = sha256_file(&self.pac);
            if sha.len() >= 16 {
                self.pac_info = format!("{:.2} MB   SHA256 {}...", size_mb, &sha[..16]);
            } else {
                self.pac_info = format!("{:.2} MB", size_mb);
            }
        } else {
            self.pac_ok = false;
            self.pac_name = "未加载固件".to_string();
            self.pac_info = format!(
                "请点「选择固件…」手动加载 .pac（也可放入 {}）",
                crate::firmware::firmware_dir().display()
            );
        }
    }

    pub fn append_log(&mut self, msg: &str, level: &str) {
        let time = chrono::Local::now().format("%H:%M:%S").to_string();
        self.log.push(RunLogLine {
            time,
            msg: msg.to_string(),
            color: level_color(level),
        });
        if self.log.len() > 4000 {
            let cut = self.log.len() - 3000;
            self.log.drain(..cut);
        }
    }

    pub fn clear_log(&mut self) {
        self.log.clear();
    }

    pub fn refresh_device_status(&mut self) {
        let ports = crate::ports::cached_comports();
        let dl: Vec<_> = ports.iter().filter(|p| is_download_port(p)).collect();
        let luat: Vec<_> = ports
            .iter()
            .filter(|p| is_luat_port(p) && !is_download_port(p))
            .collect();
        if let Some(p) = dl.first() {
            self.device_text = format!("已检测到下载端口：{}", p.device);
            self.device_color = GREEN;
        } else if !luat.is_empty() {
            let names: Vec<String> = luat.iter().map(|p| p.device.clone()).collect();
            self.device_text = format!("已检测到设备：{}", names.join(", "));
            self.device_color = ACCENT;
        } else if !ports.is_empty() {
            self.device_text = format!("检测到 {} 个串口（非目标设备）", ports.len());
            self.device_color = AMBER;
        } else {
            self.device_text = "未检测到设备（请插入模块 USB）".to_string();
            self.device_color = SUB;
        }
    }

    pub fn start_flash(&mut self) -> Result<(), &'static str> {
        if self.running {
            return Ok(());
        }
        if !self.pac.is_file() {
            self.msg_box = Some((
                crate::meta::APP_TITLE.to_string(),
                format!(
                    "未加载固件文件。\n请点「选择固件…」手动加载 .pac 固件后再开始刷机。"
                ),
                2,
            ));
            return Ok(());
        }
        let count = if self.mode == 0 { 1 } else { 0 };
        self.success = 0;
        self.fail = 0;
        self.progress = 0;
        self.running = true;
        self.run_start = Instant::now();
        self.clear_log();
        self.append_log(
            &format!("开始刷机（{}模式）...", if count == 1 { "单次" } else { "连续" }),
            "accent",
        );
        let (tx, rx) = std::sync::mpsc::channel::<EngineEvent>();
        let emit: EmitFn = Box::new(move |ev| {
            let _ = tx.send(ev);
        });
        let engine = Arc::new(FlashEngine::new(
            &self.pac,
            count,
            emit,
            Some(crate::settings::logs_dir()),
        ));
        self.engine = Some(engine.clone());
        self.flash_rx = Some(rx);
        std::thread::spawn(move || {
            engine.run();
        });
        Ok(())
    }

    pub fn stop_flash(&mut self) {
        if !self.running {
            return;
        }
        self.append_log("正在停止 ...", "warn");
        if let Some(e) = &self.engine {
            e.request_stop();
        }
    }

    pub fn on_engine_event(&mut self, ev: EngineEvent) {
        match ev {
            EngineEvent::Log(msg, level) => self.append_log(&msg, &level),
            EngineEvent::State(text, kind) => {
                self.state_text = text;
                self.state_color = match kind.as_str() {
                    "accent" => ACCENT,
                    "ok" => GREEN,
                    "err" => RED,
                    "warn" => AMBER,
                    _ => SUB,
                };
            }
            EngineEvent::Progress(p) => self.progress = p,
            EngineEvent::Stats(s, f) => {
                self.success = s;
                self.fail = f;
            }
            EngineEvent::Finished {
                success,
                fail,
                elapsed,
                reason: _,
                log_path,
            } => {
                self.running = false;
                self.progress = 100;
                self.success = success;
                self.fail = fail;
                self.refresh_device_status();
                self.append_log(
                    &format!(
                        "刷机结束：成功 {} 台 / 失败 {} 台 / 用时 {:.1}s",
                        success, fail, elapsed
                    ),
                    "ok",
                );
                if !log_path.is_empty() {
                    self.append_log(&format!("日志已保存：{}", log_path), "dim");
                }
                self.engine = None;
                self.flash_rx = None;
            }
        }
    }

    pub fn poll_events(&mut self) -> bool {
        let mut finished = false;
        let mut events = Vec::new();
        if let Some(rx) = &self.flash_rx {
            while let Ok(ev) = rx.try_recv() {
                events.push(ev);
            }
        }
        for ev in events {
            if matches!(ev, EngineEvent::Finished { .. }) {
                finished = true;
            }
            self.on_engine_event(ev);
        }
        finished
    }

    // ------------------------------------------------------------------ 绘制
    pub fn show(&mut self, ui: &mut Ui, actions: &mut FlashActions) {
        egui::TopBottomPanel::top("flash_top_panel")
            .frame(egui::Frame::none().fill(PAGE_BG).inner_margin(Margin::ZERO))
            .show_inside(ui, |ui| self.top_ui(ui, actions));
        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(PAGE_BG).inner_margin(Margin::ZERO))
            .show_inside(ui, |ui| self.log_card_ui(ui, actions));
    }

    fn top_ui(&mut self, ui: &mut Ui, actions: &mut FlashActions) {
        // ---- 固件卡
        card_frame(12.0, 8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let avail = ui.available_width();
            let name_color = if self.pac_ok { TEXT } else { RED };
            let btn_text = "选择固件…";
            let btn_w = (text_w(ui, btn_text, font(FS9)) + 30.0).ceil();
            let btn_h = 26.0;
            let left_w = (avail - btn_w - 10.0).max(80.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 40.0),
                    Layout::top_down(Align::Min),
                    |ui| {
                        ui.set_min_size(Vec2::new(left_w, 40.0));
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add_space(1.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&self.pac_name)
                                    .font(bold(FS11))
                                    .color(name_color),
                            )
                            .truncate(),
                        );
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&self.pac_info)
                                    .font(font(FS9))
                                    .color(MUTED),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&self.pac_info);
                    },
                );
                if button_sized(
                    ui,
                    btn_text,
                    BtnKind::Outline,
                    !self.running,
                    font(FS9),
                    btn_w,
                    btn_h,
                    7.0,
                )
                .clicked()
                {
                    actions.change_fw = true;
                }
            });
            ui.add_space(5.0);
            // 三个等宽按钮：安装驱动 / 驱动帮助 / 读开机信息
            let total = ui.available_width();
            let gap = 8.0;
            let bw = ((total - gap * 2.0) / 3.0).floor();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                let drv_enabled = !self.running && !self.driver_busy;
                if button_sized(
                    ui,
                    "安装驱动",
                    BtnKind::Ghost,
                    drv_enabled,
                    font(FS9),
                    bw,
                    28.0,
                    8.0,
                )
                .clicked()
                {
                    actions.install_driver = true;
                }
                if button_sized(
                    ui,
                    "驱动帮助",
                    BtnKind::Ghost,
                    !self.running,
                    font(FS9),
                    bw,
                    28.0,
                    8.0,
                )
                .clicked()
                {
                    actions.signing = true;
                }
                let info_text = if self.info_busy { "读取中…" } else { "读开机信息" };
                if button_sized(
                    ui,
                    info_text,
                    BtnKind::Ghost,
                    !self.info_busy,
                    font(FS9),
                    bw,
                    28.0,
                    8.0,
                )
                .clicked()
                {
                    actions.read_info = true;
                }
            });
        });

        ui.add_space(6.0);
        // ---- 刷机操作卡：左侧竖排「刷机模式」标签作为整卡左栏，右侧上排模式胶囊、下排居中 停止 / 开始刷机
        card_frame(12.0, 10.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            const ROW_H: f32 = 30.0;
            const ROW_GAP: f32 = 8.0;
            let tag_h = ROW_H * 2.0 + ROW_GAP;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                vertical_tag(
                    ui,
                    "刷机模式",
                    font(FS8),
                    SUB,
                    Color32::from_rgb(0xEE, 0xF1, 0xF7),
                    9.0,
                    6.0,
                    tag_h,
                    8.0,
                );
                ui.add_space(10.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        let col = ui.available_width();
                        let w = ((col - 8.0) / 2.0).floor();
                        if mode_pill(ui, "单次刷机（1 台后结束）", self.mode == 0, w).clicked() {
                            self.mode = 0;
                        }
                        ui.add_space(8.0);
                        if mode_pill(ui, "连续刷机（等待新设备）", self.mode == 1, w).clicked() {
                            self.mode = 1;
                        }
                    });
                    ui.add_space(ROW_GAP);
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        let col = ui.available_width();
                        let gap = 10.0;
                        let total = (col - gap).max(120.0);
                        let stop_w = (total * 0.36).clamp(64.0, 92.0);
                        let start_w = (total - stop_w).clamp(96.0, 158.0);
                        let pad = ((col - stop_w - start_w - gap) / 2.0).max(0.0);
                        ui.add_space(pad);
                        if button_sized(
                            ui,
                            "停止",
                            BtnKind::Danger,
                            self.running,
                            bold(FS9),
                            stop_w,
                            ROW_H,
                            8.0,
                        )
                        .clicked()
                        {
                            actions.stop = true;
                        }
                        if button_sized(
                            ui,
                            "开始刷机",
                            BtnKind::Primary,
                            !self.running,
                            bold(FS9),
                            start_w,
                            ROW_H,
                            8.0,
                        )
                        .clicked()
                        {
                            actions.start = true;
                        }
                    });
                });
            });
        });
        ui.add_space(6.0);
        // ---- 状态卡：首行 设备状态 + 成功/失败 计数，次行 当前进度状态（刷机中追加进度条）
        card_frame(12.0, 8.0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let ok_text = format!("成功 {}", self.success);
            let fail_text = format!("失败 {}", self.fail);
            let ok_w = text_w(ui, &ok_text, bold(FS11));
            let fail_w = text_w(ui, &fail_text, bold(FS11));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                let avail = ui.available_width();
                let (drect, _) = ui.allocate_exact_size(Vec2::new(7.0, 18.0), Sense::hover());
                let dp = ui.painter();
                dp.circle_filled(
                    egui::pos2(drect.left() + 3.5, drect.top() + 9.0),
                    3.5,
                    self.device_color,
                );
                let dev_w = (avail - 7.0 - ok_w - fail_w - 24.0).max(80.0);
                ui.allocate_ui_with_layout(
                    Vec2::new(dev_w, 18.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&self.device_text)
                                    .font(bold(FS10))
                                    .color(self.device_color),
                            )
                            .truncate(),
                        )
                        .on_hover_text(&self.device_text);
                    },
                );
                ui.label(
                    egui::RichText::new(&ok_text)
                        .font(bold(FS11))
                        .color(GREEN),
                );
                ui.label(
                    egui::RichText::new(&fail_text)
                        .font(bold(FS11))
                        .color(RED),
                );
            });
            ui.add_space(2.0);
            ui.add(
                egui::Label::new(
                    egui::RichText::new(&self.state_text)
                        .font(font(FS9))
                        .color(self.state_color),
                )
                .wrap(),
            );
            if self.running {
                ui.add_space(2.0);
                let total = ui.available_width();
                let pct_text = format!("{}%", self.progress);
                let pct_w = text_w(ui, &pct_text, mono(FS9)) + 8.0;
                let bar_w = (total - pct_w).max(40.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 8.0), Sense::hover());
                    let p = ui.painter();
                    p.rect_filled(rect, Rounding::same(4.0), Color32::from_rgb(0xE9, 0xEC, 0xF5));
                    let frac = (self.progress.min(100) as f32) / 100.0;
                    if frac > 0.0 {
                        let mut fill = rect;
                        fill.set_width((rect.width() * frac).max(4.0));
                        p.rect_filled(fill, Rounding::same(4.0), ACCENT);
                    }
                    ui.label(
                        egui::RichText::new(&pct_text)
                            .font(mono(FS9))
                            .color(ACCENT),
                    );
                });
            }
        });
        ui.add_space(6.0);
    }

    fn log_card_ui(&mut self, ui: &mut Ui, actions: &mut FlashActions) {
        card_frame(12.0, 8.0).show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("运行日志").font(bold(FS10)).color(TEXT));
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "清空", BtnKind::Ghost, true, font(FS9), 8.0, 2.0, 0.0, 6.0)
                        .clicked()
                    {
                        actions.clear_log = true;
                    }
                });
            });
            ui.add_space(3.0);
            let area = ui.available_size();
            let rect = ui.allocate_space(area).1;
            let p = ui.painter();
            p.rect_filled(rect, Rounding::same(6.0), LOG_BG);
            p.rect_stroke(rect, Rounding::same(6.0), Stroke::new(1.0, BORDER));
            let mut child = ui.child_ui(rect.shrink(1.0), Layout::top_down(Align::Min), None);
            egui::Frame::none()
                .inner_margin(Margin::symmetric(10.0, 8.0))
                .show(&mut child, |ui| {
                    ui.spacing_mut().item_spacing.y = 2.0;
                    let total = self.log.len();
                    let skip = total.saturating_sub(800);
                    let log = &self.log;
                    ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for line in log.iter().skip(skip) {
                                let mut job = egui::text::LayoutJob::default();
                                job.wrap.max_width = (ui.available_width() - 4.0).max(60.0);
                                job.append(
                                    &format!("[{}] ", line.time),
                                    0.0,
                                    egui::TextFormat {
                                        font_id: mono(FS9),
                                        color: LOG_DIM,
                                        ..Default::default()
                                    },
                                );
                                job.append(
                                    &line.msg,
                                    0.0,
                                    egui::TextFormat {
                                        font_id: mono(FS9),
                                        color: line.color,
                                        ..Default::default()
                                    },
                                );
                                ui.add(egui::Label::new(job).selectable(true));
                            }
                        });
                });
        });
    }
}

/// 竖排文字标签胶囊：每个字一行、水平居中、在胶囊内上下留白后均匀分布（用于「刷机模式」这类窄列标题）。
fn vertical_tag(
    ui: &mut Ui,
    text: &str,
    font_id: egui::FontId,
    fg: Color32,
    bg: Color32,
    pad_x: f32,
    pad_y: f32,
    h: f32,
    radius: f32,
) -> f32 {
    let galleys: Vec<_> = text
        .chars()
        .map(|c| {
            ui.painter()
                .layout_no_wrap(c.to_string(), font_id.clone(), fg)
        })
        .collect();
    let text_w = galleys
        .iter()
        .map(|g| g.size().x)
        .fold(0.0f32, f32::max);
    let line_h = galleys
        .iter()
        .map(|g| g.size().y)
        .fold(0.0f32, f32::max);
    let n = galleys.len().max(1) as f32;
    let w = (text_w + pad_x * 2.0).ceil();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(radius), bg);
        let inner_h = (h - pad_y * 2.0).max(line_h);
        let step = if n > 1.0 {
            ((inner_h - line_h) / (n - 1.0)).clamp(1.0, line_h)
        } else {
            0.0
        };
        let block_h = step * (n - 1.0) + line_h;
        let mut y = rect.center().y - block_h / 2.0;
        for g in galleys {
            let pos = egui::pos2(rect.center().x - g.size().x / 2.0, y);
            p.galley(pos, g, fg);
            y += step;
        }
    }
    w
}

fn mode_pill(ui: &mut Ui, text: &str, selected: bool, w: f32) -> egui::Response {
    let h = 30.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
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
            if hovered { TEXT } else { SUB },
            LINE,
        )
    };
    let font_id = if selected { bold(FS9) } else { font(FS9) };
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(8.0), bg);
        p.rect_stroke(rect, Rounding::same(8.0), Stroke::new(1.0, bd));
        let g = p.layout_no_wrap(text.to_string(), font_id, fg);
        let pos = rect.center() - g.size() / 2.0;
        p.galley(pos, g, fg);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// 供 App 使用的设备端口类型判断转发。
pub fn _kind_is_at(k: PortKind) -> bool {
    matches!(k, PortKind::At | PortKind::Demo)
}

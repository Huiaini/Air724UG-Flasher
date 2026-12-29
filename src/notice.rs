//! 独立主题提示窗口（替代系统原生 MessageBox）：
//! 在还没有主窗口可用的场景（重复启动提示、卸载完成/失败提示、--install 结果提示）
//! 使用与主界面 `dialogs::msg_box_dialog` 相同的主题元素（Logo/配色/字体/主按钮），
//! 窗口本身即白色圆角卡片，无外围空白画布。
use crate::theme;
use crate::theme::{bold, font, BtnKind, ACCENT, AMBER, AMBER_SOFT, FS11, FS12, FS9, RED, RED_SOFT, TEXT};
use eframe::egui;
use eframe::egui::{Align, Layout, Margin, RichText};
use std::time::{Duration, Instant};

/// 弹窗窗口尺寸：404 宽 = 360 内容 + 左右各 22 内边距，与主界面弹窗宽度一致。
const WIN_W: f32 = 404.0;
const CONTENT_W: f32 = 360.0;

/// 查找当前进程内标题为 APP_TITLE 的顶层窗口句柄
/// （不能用 FindWindowW：重复启动提示时本进程与已运行实例的窗口标题相同）。
fn own_window_hwnd() -> isize {
    #[link(name = "user32")]
    extern "system" {
        fn EnumWindows(cb: extern "system" fn(isize, isize) -> i32, lparam: isize) -> i32;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn IsWindowVisible(hwnd: isize) -> i32;
        fn GetClassNameW(hwnd: isize, buf: *mut u16, n: i32) -> i32;
        fn GetWindowTextW(hwnd: isize, buf: *mut u16, n: i32) -> i32;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcessId() -> u32;
    }
    struct Ctx {
        pid: u32,
        found: isize,
    }
    extern "system" fn cb(hwnd: isize, lparam: isize) -> i32 {
        unsafe {
            let ctx = &mut *(lparam as *mut Ctx);
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            if pid != ctx.pid || IsWindowVisible(hwnd) == 0 {
                return 1;
            }
            let mut cls = [0u16; 128];
            GetClassNameW(hwnd, cls.as_mut_ptr(), 128);
            let n = cls.iter().position(|&c| c == 0).unwrap_or(128);
            if String::from_utf16_lossy(&cls[..n]) != "Window Class" {
                return 1;
            }
            let mut t = [0u16; 256];
            GetWindowTextW(hwnd, t.as_mut_ptr(), 256);
            let n = t.iter().position(|&c| c == 0).unwrap_or(256);
            if String::from_utf16_lossy(&t[..n]) == crate::meta::APP_TITLE {
                ctx.found = hwnd;
                return 0;
            }
            1
        }
    }
    let mut ctx = Ctx {
        pid: unsafe { GetCurrentProcessId() },
        found: 0,
    };
    unsafe {
        EnumWindows(cb, &mut ctx as *mut Ctx as isize);
    }
    ctx.found
}

struct NoticeApp {
    title: String,
    text: String,
    kind: u8,
    done: bool,
    win_hwnd: isize,
    fix_stage: u8,
    fix_t: Instant,
    rect0: crate::borderless::WinRect,
    rounded: bool,
}

impl NoticeApp {
    /// 与主窗口相同的无边框修补：win10 下 winit 无装饰窗口首帧内容会偏移非客户区，
    /// 去掉 WS_CAPTION/WS_THICKFRAME 并做一次 1px 尺寸微调，使内容铺满整个窗口。
    fn strip_borderless(&mut self, ctx: &egui::Context) {
        if self.win_hwnd == 0 {
            self.win_hwnd = own_window_hwnd();
            if self.win_hwnd == 0 {
                ctx.request_repaint_after(Duration::from_millis(30));
                return;
            }
        }
        let h = self.win_hwnd;
        match self.fix_stage {
            0 => {
                if crate::borderless::style_dirty(h) {
                    self.rect0 = crate::borderless::strip(h);
                    self.fix_stage = 1;
                    self.fix_t = Instant::now();
                    self.rounded = false;
                    ctx.request_repaint_after(Duration::from_millis(40));
                } else if !self.rounded && self.fix_t.elapsed() >= Duration::from_millis(120) {
                    // 尺寸微调完成后再套圆角窗口区域
                    let r = crate::borderless::window_rect(h);
                    crate::borderless::round_window(h, r.right - r.left, r.bottom - r.top, 12);
                    self.rounded = true;
                }
            }
            1 => {
                if self.fix_t.elapsed() >= Duration::from_millis(70) {
                    let r = self.rect0;
                    crate::borderless::set_rect(
                        h,
                        r.left,
                        r.top,
                        r.right - r.left + 1,
                        r.bottom - r.top + 1,
                    );
                    self.fix_stage = 2;
                    self.fix_t = Instant::now();
                }
                ctx.request_repaint_after(Duration::from_millis(30));
            }
            _ => {
                if self.fix_t.elapsed() >= Duration::from_millis(70) {
                    let r = self.rect0;
                    crate::borderless::set_rect(h, r.left, r.top, r.right - r.left, r.bottom - r.top);
                    self.fix_stage = 0;
                    self.fix_t = Instant::now();
                    ctx.request_repaint_after(Duration::from_millis(40));
                } else {
                    ctx.request_repaint_after(Duration::from_millis(30));
                }
            }
        }
    }
}

impl eframe::App for NoticeApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.done || ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)) {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        self.strip_borderless(ctx);
        egui::CentralPanel::default()
            .frame(
                egui::Frame::none()
                    .fill(theme::CARD)
                    .inner_margin(Margin {
                        left: 22.0,
                        right: 22.0,
                        top: 18.0,
                        bottom: 16.0,
                    }),
            )
            .show(ctx, |ui| {
                ui.set_width(CONTENT_W);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    if self.kind == 2 {
                        theme::icon_badge(
                            ui,
                            36.0,
                            10.0,
                            RED_SOFT,
                            Some(egui::Color32::from_rgb(0xF3, 0xC6, 0xC6)),
                            "!",
                            RED,
                            bold(FS12),
                        );
                    } else if self.kind == 1 {
                        theme::icon_badge(
                            ui,
                            36.0,
                            10.0,
                            AMBER_SOFT,
                            Some(egui::Color32::from_rgb(0xF3, 0xD0, 0x8A)),
                            "!",
                            AMBER,
                            bold(FS12),
                        );
                    } else {
                        theme::icon_badge(ui, 36.0, 10.0, ACCENT, None, "i", egui::Color32::WHITE, bold(FS12));
                    }
                    ui.vertical(|ui| {
                        ui.set_width(CONTENT_W - 46.0);
                        ui.label(RichText::new(&self.title).font(bold(FS11)).color(TEXT));
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(&self.text).font(font(FS9)).color(TEXT),
                            )
                            .wrap(),
                        );
                    });
                });
                ui.add_space(10.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if theme::button(
                        ui,
                        "确定",
                        BtnKind::Primary,
                        true,
                        bold(FS9),
                        20.0,
                        6.0,
                        0.0,
                        7.0,
                    )
                    .clicked()
                    {
                        self.done = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }
                });
            });
    }
}

/// 估算提示文字在 314px 文本宽度下折行后的行数。
fn wrapped_lines(text: &str) -> usize {
    text.split('\n')
        .map(|seg| {
            let n = seg.chars().count();
            if n == 0 {
                1
            } else {
                (n + 24) / 25
            }
        })
        .sum::<usize>()
        .max(1)
}

/// 以应用主题弹出一个模态提示框并等待用户关闭（阻塞）。
/// kind: 0 信息（蓝色 i）、1 警告（琥珀色 !）、2 错误（红色 !）。
pub fn show(title: &str, text: &str, kind: u8) {
    let lines = wrapped_lines(text);
    let body_h = (22.0 + lines as f32 * 19.0).max(36.0);
    let h = (18.0 + body_h + 10.0 + 28.0 + 16.0 + 2.0).ceil();
    let w = WIN_W;
    let pos = crate::borderless::work_area().map(|r| {
        let ww = (r.right - r.left) as f32;
        let wh = (r.bottom - r.top) as f32;
        [
            r.left as f32 + ((ww - w) / 2.0).max(0.0),
            r.top as f32 + ((wh - h) / 2.0).max(0.0),
        ]
    });
    let mut vb = egui::ViewportBuilder::default()
        .with_title(crate::meta::APP_TITLE)
        .with_decorations(false)
        .with_resizable(false)
        .with_inner_size([w, h])
        .with_min_inner_size([w, h])
        .with_max_inner_size([w, h])
        .with_window_level(egui::WindowLevel::AlwaysOnTop);
    if let Some(p) = pos {
        vb = vb.with_position(p);
    }
    if let Some(icon) = crate::app_icon() {
        vb = vb.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport: vb,
        ..Default::default()
    };
    let title_s = title.to_string();
    let text_s = text.to_string();
    let res = eframe::run_native(
        crate::meta::APP_TITLE,
        options,
        Box::new(move |cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::setup_style(&cc.egui_ctx);
            Ok(Box::new(NoticeApp {
                title: title_s,
                text: text_s,
                kind,
                done: false,
                win_hwnd: 0,
                fix_stage: 0,
                fix_t: Instant::now(),
                rect0: Default::default(),
                rounded: false,
            }) as Box<dyn eframe::App>)
        }),
    );
    if res.is_err() {
        // 无法创建窗口时退回系统消息框，至少保证用户能看到提示
        crate::message_box(title, text, kind == 2);
    }
}

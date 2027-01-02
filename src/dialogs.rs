//! 二级弹窗：快捷指令 / 驱动帮助 / 开机信息 / 等待框 / 消息框 / 遮罩。
use crate::at_panel::map_oper;
use crate::models::{ModelId, QuickCmd};
use crate::at_engine::now_secs;
use crate::theme::*;
use eframe::egui::{
    self, Align, Align2, Color32, Layout, Margin, Order, Pos2, Rect, Rounding, Sense, Stroke, Ui, Vec2,
};
use std::collections::HashMap;

pub struct QuickState {
    pub open: bool,
    pub toast: Option<(String, f64)>,
    pub close_at: Option<f64>,
    pub btn_rect: Option<Rect>,
    /// 快捷指令弹窗当前展示的机型（连接后随 AT+CGMM 认证结果自动切换，也可手动点选预览）
    pub view_model: Option<ModelId>,
    /// 上一次自动跟随的已认证机型（用于检测机型变化时自动切换）
    pub last_auto: Option<ModelId>,
}

impl QuickState {
    pub fn new() -> Self {
        QuickState {
            open: false,
            toast: None,
            close_at: None,
            btn_rect: None,
            view_model: None,
            last_auto: None,
        }
    }
}

pub fn dialog_frame() -> egui::Frame {
    egui::Frame::none()
        .fill(CARD)
        .rounding(Rounding::same(12.0))
        .inner_margin(Margin::symmetric(22.0, 18.0))
        .shadow(egui::epaint::Shadow {
            offset: Vec2::new(0.0, 6.0),
            blur: 28.0,
            spread: 0.0,
            color: Color32::from_black_alpha(46),
        })
}

/// 全屏半透明遮罩（阻断下层点击）。
pub fn backdrop(ctx: &egui::Context) -> egui::Response {
    egui::Area::new(egui::Id::new("modal_backdrop"))
        .order(Order::Middle)
        .fixed_pos(Pos2::ZERO)
        .show(ctx, |ui| {
            let screen = ctx.screen_rect();
            let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(42));
            resp
        })
        .inner
}

/// 弹窗右上角关闭 × 按钮。
pub fn close_x(ui: &mut Ui) -> bool {
    let resp = ui.add(
        egui::Label::new(
            egui::RichText::new("×")
                .font(font(FS11))
                .color(MUTED),
        )
        .sense(Sense::click()),
    );
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.clicked()
}

// --------------------------------------------------------------------------- //
// 快捷指令弹窗（按机型认证结果自动切换该型号专属 AT 命令）
// --------------------------------------------------------------------------- //
pub fn quick_dialog(ctx: &egui::Context, at: &mut crate::at_panel::AtPanel, qs: &mut QuickState) {
    let now = now_secs();
    if let Some(t) = qs.close_at {
        if now >= t {
            qs.open = false;
            qs.close_at = None;
            return;
        }
        ctx.request_repaint_after(std::time::Duration::from_millis(30));
    }
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        qs.open = false;
        qs.close_at = None;
        return;
    }
    // 机型自动切换：AT+CGMM / AT^HVER 认证出型号后，自动展示该型号专属命令；
    // 认证结果变化（换模组 / 重新连接）时再次自动跟随。
    let detected = at.model();
    if let Some(m) = detected {
        if qs.last_auto != Some(m) {
            qs.last_auto = Some(m);
            qs.view_model = Some(m);
        }
    } else if qs.last_auto.is_some() {
        qs.last_auto = None;
    }
    let view = qs
        .view_model
        .or(detected)
        .unwrap_or(ModelId::Air724UG);
    let cmds = view.quick_cmds();
    let width = 664.0;
    let cols = 3usize;
    let rows = (cmds.len() + cols - 1) / cols;
    let est_h = 196.0 + rows as f32 * 48.0;
    let screen = ctx.screen_rect();
    let (x, y) = if let Some(r) = qs.btn_rect {
        let mut x = r.right() - width - 22.0;
        let mut y = r.top() - est_h - 8.0;
        if y < 24.0 {
            y = r.bottom() + 8.0;
        }
        x = x.clamp(12.0, (screen.width() - width - 34.0).max(12.0));
        y = y.clamp(12.0, (screen.height() - est_h - 12.0).max(12.0));
        (x, y)
    } else {
        ((screen.width() - width) * 0.5, 60.0)
    };
    let mut close_now = false;
    let win = egui::Window::new("##quick_dialog")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(Order::Foreground)
        .fixed_pos(Pos2::new(x, y))
        .frame(dialog_frame())
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("快捷指令 · {} 专属", view.name()))
                        .font(bold(FS11))
                        .color(TEXT),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if close_x(ui) {
                        close_now = true;
                    }
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new("点击命令复制 · 悬停查看官方说明")
                            .font(font(FS8))
                            .color(MUTED),
                    );
                });
            });
            ui.add_space(6.0);
            // 支持型号切换（已连接时自动跟随认证结果，也可手动预览其它型号）
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                ui.label(egui::RichText::new("支持型号").font(font(FS8)).color(MUTED));
                for m in ModelId::ALL {
                    let selected = m == view;
                    let (bg, fg, bd) = if selected {
                        (ACCENT_SOFT, ACCENT, ACCENT)
                    } else {
                        (FIELD_BG, SUB, LINE)
                    };
                    let label = m.name();
                    let w = text_w(ui, label, bold(FS8)) + 18.0;
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::click());
                    let p = ui.painter();
                    p.rect_filled(rect, Rounding::same(11.0), bg);
                    p.rect_stroke(rect, Rounding::same(11.0), Stroke::new(1.0, bd));
                    let g = p.layout_no_wrap(label.to_string(), bold(FS8), fg);
                    let pos = Pos2::new(
                        rect.center().x - g.size().x * 0.5,
                        rect.center().y - g.size().y * 0.5,
                    );
                    p.galley(pos, g, fg);
                    if resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if resp.clicked() {
                        qs.view_model = Some(m);
                    }
                }
            });
            ui.add_space(5.0);
            // 机型认证状态行：已连接显示认证摘要；未连接显示提示
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                match detected {
                    Some(m) if m == view => {
                        pill(ui, "● 已认证", GREEN_SOFT, GREEN, bold(FS8), 7.0, 2.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "当前机型 {} · {} · 已自动切换专属命令（{} 条）",
                                m.name(),
                                m.features(),
                                cmds.len()
                            ))
                            .font(font(FS8))
                            .color(SUB),
                        );
                    }
                    Some(m) => {
                        pill(ui, "● 已连接", GREEN_SOFT, GREEN, bold(FS8), 7.0, 2.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "已连接 {}，当前为手动预览 {}（{} 条专属命令）",
                                m.name(),
                                view.name(),
                                cmds.len()
                            ))
                            .font(font(FS8))
                            .color(SUB),
                        );
                    }
                    None => {
                        pill(ui, "○ 未认证", Color32::from_rgb(0xF1, 0xF3, 0xF8), MUTED, bold(FS8), 7.0, 2.0);
                        ui.label(
                            egui::RichText::new(format!(
                                "连接后自动发送 AT+CGMM / AT^HVER 认证机型；当前预览 {} 专属命令（{} 条）",
                                view.name(),
                                cmds.len()
                            ))
                            .font(font(FS8))
                            .color(SUB),
                        );
                    }
                }
            });
            if detected.is_some() && detected == Some(view) {
                let summary = at.cert_summary();
                if !summary.is_empty() {
                    ui.add_space(2.0);
                    ui.label(
                        egui::RichText::new(format!("认证信息：{}", summary))
                            .font(font(FS8))
                            .color(MUTED),
                    );
                }
            }
            ui.add_space(7.0);
            let gap = 8.0;
            let cell_w = ((width - gap * (cols as f32 - 1.0)) / cols as f32).floor();
            for row in 0..rows {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(gap, 0.0);
                    for col in 0..cols {
                        let idx = row * cols + col;
                        if idx >= cmds.len() {
                            break;
                        }
                        let qc = &cmds[idx];
                        let resp = quick_cell(ui, qc, cell_w, 42.0).on_hover_ui(|ui| {
                            ui.set_max_width(370.0);
                            ui.label(
                                egui::RichText::new(format!("{}  ·  {}", qc.cmd, qc.brief))
                                    .font(bold(FS9))
                                    .color(TEXT),
                            );
                            ui.add_space(4.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(qc.detail)
                                        .font(font(FS9))
                                        .color(TEXT),
                                )
                                .wrap(),
                            );
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("返回示例")
                                    .font(bold(FS8))
                                    .color(ACCENT),
                            );
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(qc.sample)
                                        .font(mono(FS8))
                                        .color(SUB),
                                )
                                .wrap(),
                            );
                            if !qc.tip.is_empty() {
                                ui.add_space(6.0);
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(format!("提示：{}", qc.tip))
                                            .font(font(FS8))
                                            .color(SUB),
                                    )
                                    .wrap(),
                                );
                            }
                        });
                        if resp.clicked() {
                            ctx.copy_text(qc.cmd.to_string());
                            qs.toast = Some((
                                format!("√ 已复制：{}  —  {}", qc.cmd, qc.brief),
                                now + 1.15,
                            ));
                            qs.close_at = Some(now + 1.15);
                        }
                    }
                });
                ui.add_space(6.0);
            }
            ui.add_space(2.0);
            let (toast_text, toast_color) = match &qs.toast {
                Some((t, until)) if now < *until => (t.clone(), GREEN),
                _ => (
                    format!(
                        "{} 专属命令（{} 条）· 单击复制 · 悬停查看官方说明与返回示例 · Esc 或点击窗外关闭",
                        view.name(),
                        cmds.len()
                    ),
                    MUTED,
                ),
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(toast_text)
                        .font(font(FS8))
                        .color(toast_color),
                )
                .wrap(),
            );
        });
    if let Some(w) = win {
        if close_now {
            qs.open = false;
            qs.close_at = None;
            return;
        }
        if ctx.input(|i| i.pointer.any_click()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                if !w.response.rect.contains(pos) {
                    qs.open = false;
                    qs.close_at = None;
                    return;
                }
            }
        }
    }
}

/// 超宽文本按像素宽度截断并追加省略号（避免快捷指令卡片文字被硬裁切）。
fn fit_cell_text(ui: &Ui, text: &str, font_id: egui::FontId, max_w: f32) -> String {
    let full = ui
        .painter()
        .layout_no_wrap(text.to_string(), font_id.clone(), SUB);
    if full.size().x <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let cand: String = chars[..mid].iter().collect::<String>() + "…";
        let w = ui
            .painter()
            .layout_no_wrap(cand, font_id.clone(), SUB)
            .size()
            .x;
        if w <= max_w {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    chars[..lo].iter().collect::<String>() + "…"
}

fn quick_cell(ui: &mut Ui, qc: &QuickCmd, w: f32, h: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, h), Sense::click());
    let hovered = resp.hovered();
    let bg = if hovered { ACCENT_SOFT } else { FIELD_BG };
    let bd = if hovered { ACCENT } else { LINE };
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(6.0), bg);
        p.rect_stroke(rect, Rounding::same(6.0), Stroke::new(1.0, bd));
        let p = p.with_clip_rect(rect.shrink(4.0));
        let cmd_txt = fit_cell_text(ui, qc.cmd, mono_bold(FS10), w - 20.0);
        let g = p.layout_no_wrap(cmd_txt, mono_bold(FS10), ACCENT);
        let pos = Pos2::new(rect.left() + 10.0, rect.top() + 6.0);
        p.galley(pos, g, ACCENT);
        let brief_txt = fit_cell_text(ui, qc.brief, font(FS8), w - 20.0);
        let gd = p.layout_no_wrap(brief_txt, font(FS8), SUB);
        let posd = Pos2::new(rect.left() + 10.0, rect.top() + 24.0);
        p.galley(posd, gd, SUB);
    }
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

// --------------------------------------------------------------------------- //
// 驱动帮助弹窗（安装步骤 / 失败排查 / 旧系统临时禁用签名兜底）
// --------------------------------------------------------------------------- //
/// 安装驱动步骤（序号, 主文案, 补充说明）。
pub const HELP_STEPS: [(&str, &str); 4] = [
    ("右键程序 exe → 选择「以管理员身份运行」", "安装驱动需要管理员权限"),
    ("插好模块 USB 线，点界面上的「安装驱动」", "软件自动识别系统版本并选择对应驱动包"),
    ("等待日志出现「驱动安装成功」", "驱动会写入系统驱动库，无需关闭驱动签名"),
    ("重新插拔模块 USB，稍等几秒", "主界面即可识别到 AT 端口 / 下载端口"),
];

/// 安装失败排查提示。
pub const HELP_TIPS: [&str; 4] = [
    "Win10/11 使用微软 WHQL 签名驱动，Win7/8/8.1 使用官方签名驱动，均无需关闭驱动签名。",
    "Windows 7 如提示签名问题，请先安装系统更新 KB4474419（SHA-2 签名支持）后重试。",
    "仍失败可查看 C:\\Windows\\DPInst.log 末尾的 RETURN 行；杀毒软件拦截时请先退出再试。",
    "极少数旧系统仍被拦截时，可重启按 F7 临时「禁用驱动程序强制签名」作为兜底。",
];

pub fn help_plain_text() -> String {
    let mut s = String::from("【安装步骤】\n");
    for (i, (main_t, sub_t)) in HELP_STEPS.iter().enumerate() {
        s.push_str(&format!("{}. {}\n   {}\n", i + 1, main_t, sub_t));
    }
    s.push_str("\n【排查提示】\n");
    for (i, t) in HELP_TIPS.iter().enumerate() {
        s.push_str(&format!("{}. {}\n", i + 1, t));
    }
    s
}

/// 返回 true 表示关闭弹窗。
pub fn signing_dialog(ctx: &egui::Context, hint_until: &mut f64) -> bool {
    let now = now_secs();
    let mut close = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    let hint_text = "复制后可直接发给技术支持";
    let width = 486.0;
    let mut copy_clicked = false;
    let win = egui::Window::new("##signing_dialog")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(dialog_frame())
        .show(ctx, |ui| {
            ui.set_width(width);
            // 头部
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    icon_badge(ui, 40.0, 11.0, ACCENT, None, "i", Color32::WHITE, bold(FS12));
                });
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("驱动安装帮助")
                            .font(bold(FS13))
                            .color(TEXT),
                    );
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                "内置驱动均已官方签名：Win10/11 为微软 WHQL 签名，无需关闭驱动签名。",
                            )
                            .font(font(FS8))
                            .color(MUTED),
                        )
                        .wrap(),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if close_x(ui) {
                        close = true;
                    }
                });
            });
            ui.add_space(10.0);
            // 提示条
            egui::Frame::none()
                .fill(GREEN_SOFT)
                .rounding(Rounding::same(8.0))
                .inner_margin(Margin::symmetric(12.0, 8.0))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                "软件启动时会自动识别系统版本：Windows 10/11 选 Win10 驱动包，Windows 7/8/8.1 选 Win7 驱动包，全程无需关闭驱动签名。",
                            )
                            .font(font(FS8))
                            .color(GREEN),
                        )
                        .wrap(),
                    );
                });
            ui.add_space(10.0);
            ui.label(
                egui::RichText::new("安装步骤")
                    .font(bold(FS9))
                    .color(TEXT),
            );
            ui.add_space(4.0);
            for (i, (main_t, sub_t)) in HELP_STEPS.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    // 序号圆标
                    let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
                    let p = ui.painter();
                    p.circle_filled(rect.center(), 11.0, ACCENT_SOFT);
                    let g = p.layout_no_wrap(format!("{}", i + 1), bold(FS9), ACCENT);
                    let pos = rect.center() - g.size() / 2.0;
                    p.galley(pos, g, ACCENT);
                    ui.vertical(|ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(*main_t).font(font(FS9)).color(TEXT),
                            )
                            .wrap(),
                        );
                        if !sub_t.is_empty() {
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(*sub_t).font(font(FS8)).color(SUB),
                                )
                                .wrap(),
                            );
                        }
                    });
                });
                ui.add_space(5.0);
            }
            ui.add_space(4.0);
            hline(ui, LINE);
            ui.add_space(8.0);
            ui.label(
                egui::RichText::new("安装失败排查")
                    .font(bold(FS9))
                    .color(TEXT),
            );
            ui.add_space(4.0);
            for t in HELP_TIPS.iter() {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(24.0, 18.0), Sense::hover());
                    let p = ui.painter();
                    let g = p.layout_no_wrap("•".to_string(), bold(FS9), ACCENT);
                    let pos = Pos2::new(rect.center().x - g.size().x / 2.0, rect.center().y - g.size().y / 2.0);
                    p.galley(pos, g, ACCENT);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(*t).font(font(FS8)).color(SUB),
                        )
                        .wrap(),
                    );
                });
                ui.add_space(3.0);
            }
            ui.add_space(4.0);
            hline(ui, LINE);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let hint_color = if now < *hint_until { GREEN } else { MUTED };
                let hint_now = if now < *hint_until {
                    "√ 已复制步骤"
                } else {
                    hint_text
                };
                let btn_w = 88.0 + 82.0 + 8.0;
                ui.allocate_ui_with_layout(
                    Vec2::new((ui.available_width() - btn_w).max(80.0), 28.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(hint_now).font(font(FS8)).color(hint_color),
                            )
                            .wrap(),
                        );
                    },
                );
                if button(
                    ui,
                    "复制步骤",
                    BtnKind::Ghost,
                    true,
                    font(FS9),
                    14.0,
                    6.0,
                    0.0,
                    7.0,
                )
                .clicked()
                {
                    copy_clicked = true;
                }
                if button(
                    ui,
                    "我知道了",
                    BtnKind::Primary,
                    true,
                    bold(FS9),
                    18.0,
                    6.0,
                    0.0,
                    7.0,
                )
                .clicked()
                {
                    close = true;
                }
            });
        });
    if copy_clicked {
        ctx.copy_text(help_plain_text());
        *hint_until = now + 1.8;
        ctx.request_repaint_after(std::time::Duration::from_millis(1800));
    }
    let _ = win;
    close
}

// --------------------------------------------------------------------------- //
// 开机信息弹窗
// --------------------------------------------------------------------------- //
pub fn info_copy_text(port: &str, info: &HashMap<String, Option<String>>) -> String {
    let err = info
        .get("error")
        .and_then(|v| v.clone())
        .filter(|s| !s.is_empty());
    if let Some(err) = err {
        return format!("设备开机信息（AT 端口 {}）\n{}", port, err);
    }
    let mut lines = vec![format!("设备开机信息（AT 端口 {}）", port)];
    for (k, key) in [
        ("IMEI", "imei"),
        ("SN", "sn"),
        ("ICCID", "iccid"),
        ("IMSI", "imsi"),
        ("SIM 状态", "sim_state"),
        ("运营商", "oper"),
        ("模块型号", "model"),
        ("固件版本", "fw"),
    ] {
        let Some(v) = info.get(key).and_then(|v| v.clone()) else {
            continue;
        };
        let v = clean_value(key, &v);
        if !v.is_empty() {
            lines.push(format!("{}: {}", k, v));
        }
    }
    if let Some(csq) = info.get("csq").and_then(|v| v.clone()).and_then(|s| s.parse::<i32>().ok()) {
        let dbm = info
            .get("csq_dbm")
            .and_then(|v| v.clone())
            .unwrap_or_default();
        if csq == 99 {
            lines.push("信号强度: 无信号".to_string());
        } else {
            lines.push(format!("信号强度: {} / 31  {}", csq, dbm));
        }
    }
    lines.join("\n")
}

fn clean_value(key: &str, v: &str) -> String {
    let mut v = v.trim().to_string();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        v = v[1..v.len() - 1].trim().to_string();
    }
    if key == "oper" && !v.is_empty() {
        let m = map_oper(&v);
        if m != v {
            v = format!("{}（{}）", m, v);
        }
    }
    v
}

/// 返回 true 表示关闭弹窗。
pub fn device_info_dialog(
    ctx: &egui::Context,
    port: &str,
    info: &HashMap<String, Option<String>>,
    hint_until: &mut f64,
) -> bool {
    let now = now_secs();
    let mut close = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
        close = true;
    }
    let err = info
        .get("error")
        .and_then(|v| v.clone())
        .filter(|s| !s.is_empty());
    let width = 448.0;
    let hint_text = if err.is_some() {
        "请检查模块连接后重试"
    } else {
        "可复制信息发给技术支持"
    };
    let copy_text = info_copy_text(port, info);
    let mut copy_clicked = false;
    egui::Window::new("##info_dialog")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(dialog_frame())
        .show(ctx, |ui| {
            ui.set_width(width);
            // 头部
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    if err.is_some() {
                        icon_badge(
                            ui,
                            40.0,
                            11.0,
                            RED_SOFT,
                            Some(Color32::from_rgb(0xF3, 0xC6, 0xC6)),
                            "!",
                            RED,
                            bold(FS12),
                        );
                    } else {
                        icon_badge(ui, 40.0, 11.0, ACCENT, None, "i", Color32::WHITE, bold(FS12));
                    }
                });
                ui.add_space(8.0);
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new("设备开机信息")
                            .font(bold(FS13))
                            .color(TEXT),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "AT 端口 {} · {}",
                            port,
                            if err.is_some() {
                                "读取失败"
                            } else {
                                "信息来自 AT 口实时查询"
                            }
                        ))
                        .font(font(FS8))
                        .color(MUTED),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
                    if close_x(ui) {
                        close = true;
                    }
                    ui.add_space(4.0);
                    if err.is_some() {
                        pill(ui, "× 读取失败", RED_SOFT, RED, bold(FS8), 10.0, 4.0);
                    } else {
                        pill(ui, "√ 读取成功", GREEN_SOFT, GREEN, bold(FS8), 10.0, 4.0);
                    }
                });
            });
            ui.add_space(10.0);
            hline(ui, LINE);
            ui.add_space(10.0);
            if let Some(err) = &err {
                egui::Frame::none()
                    .fill(RED_SOFT)
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin::symmetric(14.0, 12.0))
                    .show(ui, |ui| {
                        ui.set_width(width - 28.0);
                        ui.label(
                            egui::RichText::new("未能读取开机信息")
                                .font(bold(FS10))
                                .color(RED),
                        );
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(err).font(font(FS9)).color(TEXT),
                            )
                            .wrap(),
                        );
                    });
            } else {
                let cbg = Color32::from_rgb(0xFA, 0xFB, 0xFD);
                egui::Frame::none()
                    .fill(cbg)
                    .rounding(Rounding::same(10.0))
                    .inner_margin(Margin {
                        left: 16.0,
                        right: 16.0,
                        top: 4.0,
                        bottom: 4.0,
                    })
                    .show(ui, |ui| {
                        ui.set_width(width - 32.0);
                        let mut first = true;
                        let mut draw_row = |ui: &mut Ui, k: &str, v: &str, mono_font: bool, green: bool| {
                            if !first {
                                hline(ui, LINE);
                            }
                            first = false;
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.allocate_ui_with_layout(
                                    Vec2::new(62.0, 20.0),
                                    Layout::left_to_right(Align::Min),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(k).font(font(FS9)).color(SUB),
                                        );
                                    },
                                );
                                let fid = if mono_font { mono(FS10) } else { font(FS10) };
                                let color = if green { GREEN } else { TEXT };
                                ui.add(
                                    egui::Label::new(egui::RichText::new(v).font(fid).color(color))
                                        .wrap(),
                                );
                            });
                            ui.add_space(6.0);
                        };
                        for (k, key, mono_font) in [
                            ("IMEI", "imei", true),
                            ("SN", "sn", true),
                            ("ICCID", "iccid", true),
                            ("IMSI", "imsi", true),
                            ("SIM 状态", "sim_state", false),
                            ("运营商", "oper", false),
                            ("模块型号", "model", false),
                            ("固件版本", "fw", false),
                        ] {
                            let Some(raw) = info.get(key).and_then(|v| v.clone()) else {
                                continue;
                            };
                            let v = clean_value(key, &raw);
                            if v.is_empty() {
                                continue;
                            }
                            let green = k == "SIM 状态"
                                && (v == "就绪" || v == "READY" || v == "已就绪");
                            draw_row(ui, k, &v, mono_font, green);
                        }
                        // 信号强度行
                        let csq = info
                            .get("csq")
                            .and_then(|v| v.clone())
                            .and_then(|s| s.parse::<i32>().ok());
                        if let Some(csq) = csq {
                            if !first {
                                hline(ui, LINE);
                            }
                            ui.add_space(6.0);
                            let dbm = info
                                .get("csq_dbm")
                                .and_then(|v| v.clone())
                                .unwrap_or_default();
                            ui.horizontal(|ui| {
                                ui.spacing_mut().item_spacing.x = 6.0;
                                ui.allocate_ui_with_layout(
                                    Vec2::new(62.0, 20.0),
                                    Layout::left_to_right(Align::Min),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new("信号强度").font(font(FS9)).color(SUB),
                                        );
                                    },
                                );
                                if csq == 99 {
                                    ui.label(
                                        egui::RichText::new("无信号").font(bold(FS10)).color(RED),
                                    );
                                } else {
                                    let bars = (((csq + 1) * 5) / 32).clamp(1, 5);
                                    let (rect, _) =
                                        ui.allocate_exact_size(Vec2::new(90.0, 16.0), Sense::hover());
                                    let p = ui.painter();
                                    for b in 0..5 {
                                        let x0 = rect.left() + (b as f32) * 18.0;
                                        let h = 4.0 + (b as f32) * 2.0;
                                        let br = Rect::from_min_size(
                                            Pos2::new(x0, rect.bottom() - h),
                                            Vec2::new(12.0, h),
                                        );
                                        let fill = if b < bars { GREEN } else { BORDER };
                                        p.rect_filled(br, 1.0, fill);
                                    }
                                    ui.label(
                                        egui::RichText::new(format!("  {} / 31   {}", csq, dbm))
                                            .font(mono(FS10))
                                            .color(TEXT),
                                    );
                                }
                            });
                            ui.add_space(6.0);
                        }
                    });
            }
            ui.add_space(10.0);
            hline(ui, LINE);
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                let hint_color = if now < *hint_until { GREEN } else { MUTED };
                let hint_now = if now < *hint_until {
                    "√ 已复制到剪贴板"
                } else {
                    hint_text
                };
                let btn_w = 76.0 + 92.0 + 8.0;
                ui.allocate_ui_with_layout(
                    Vec2::new((ui.available_width() - btn_w).max(80.0), 28.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(hint_now).font(font(FS8)).color(hint_color),
                            )
                            .wrap(),
                        );
                    },
                );
                if !copy_text.is_empty()
                    && button(
                        ui,
                        "复制信息",
                        BtnKind::Ghost,
                        true,
                        font(FS9),
                        14.0,
                        6.0,
                        0.0,
                        7.0,
                    )
                    .clicked()
                {
                    copy_clicked = true;
                }
                if button(
                    ui,
                    "关闭",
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
                    close = true;
                }
            });
        });
    if copy_clicked {
        ctx.copy_text(copy_text);
        *hint_until = now + 1.8;
        ctx.request_repaint_after(std::time::Duration::from_millis(1800));
    }
    close
}

// --------------------------------------------------------------------------- //
// 等待框（读开机信息时）
// --------------------------------------------------------------------------- //
/// 等待框（读开机信息时）。返回 true 表示用户点击「取消」或按 Esc 取消本次读取。
pub fn wait_dialog(ctx: &egui::Context, msg: &str) -> bool {
    let t = now_secs() as f32;
    let mut cancel = ctx.input(|i| i.key_pressed(egui::Key::Escape));
    ctx.request_repaint_after(std::time::Duration::from_millis(40));
    egui::Window::new("##wait_dialog")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(dialog_frame())
        .show(ctx, |ui| {
            ui.set_width(280.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                // 旋转圆环
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                let p = ui.painter();
                let center = rect.center();
                p.circle_stroke(center, 14.0, Stroke::new(3.0, LINE));
                let start = (t * 600.0) % 360.0;
                let mut pts = Vec::new();
                for k in 0..=12 {
                    let a = (start + 110.0 * (k as f32) / 12.0).to_radians();
                    pts.push(center + Vec2::new(a.cos(), a.sin()) * 14.0);
                }
                p.add(egui::Shape::line(pts, Stroke::new(3.0, ACCENT)));
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new("请稍候").font(bold(FS11)).color(TEXT));
                    ui.add_space(2.0);
                    ui.label(egui::RichText::new(msg).font(font(FS9)).color(SUB));
                });
            });
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("读取期间刷机保持暂停，可随时取消")
                        .font(font(FS8))
                        .color(MUTED),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(ui, "取消", BtnKind::Ghost, true, font(FS9), 12.0, 4.0, 0.0, 8.0)
                        .clicked()
                    {
                        cancel = true;
                    }
                });
            });
        });
    cancel
}

// --------------------------------------------------------------------------- //
// 消息框（替代 messagebox）
// --------------------------------------------------------------------------- //
/// 返回 true 表示关闭。
pub fn msg_box_dialog(ctx: &egui::Context, title: &str, text: &str, kind: u8) -> bool {
    let mut close = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)) {
        close = true;
    }
    egui::Window::new("##msg_box")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(dialog_frame())
        .show(ctx, |ui| {
            ui.set_width(360.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                if kind == 2 {
                    icon_badge(
                        ui,
                        36.0,
                        10.0,
                        RED_SOFT,
                        Some(Color32::from_rgb(0xF3, 0xC6, 0xC6)),
                        "!",
                        RED,
                        bold(FS12),
                    );
                } else if kind == 1 {
                    icon_badge(
                        ui,
                        36.0,
                        10.0,
                        AMBER_SOFT,
                        Some(Color32::from_rgb(0xF3, 0xD0, 0x8A)),
                        "!",
                        AMBER,
                        bold(FS12),
                    );
                } else {
                    icon_badge(ui, 36.0, 10.0, ACCENT, None, "i", Color32::WHITE, bold(FS12));
                }
                ui.vertical(|ui| {
                    ui.label(egui::RichText::new(title).font(bold(FS11)).color(TEXT));
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(egui::RichText::new(text).font(font(FS9)).color(TEXT))
                            .wrap(),
                    );
                });
            });
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(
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
                        close = true;
                    }
                });
            });
        });
    close
}

// --------------------------------------------------------------------------- //
// 模块支持说明弹窗（合宙展锐 8910 系列通用版）
// --------------------------------------------------------------------------- //
fn support_section(ui: &mut Ui, title: &str) {
    ui.label(egui::RichText::new(title).font(bold(FS9)).color(TEXT));
    ui.add_space(4.0);
}

fn support_bullet(ui: &mut Ui, text: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.label(egui::RichText::new("·").font(bold(FS9)).color(ACCENT));
        ui.add(
            egui::Label::new(egui::RichText::new(text).font(font(FS9)).color(SUB)).wrap(),
        );
    });
    ui.add_space(3.0);
}

/// 「模块支持说明」弹窗：介绍支持的合宙展锐 8910 系列模组、支持条件与暂不支持的平台。
/// 返回 true 表示用户关闭（点 × / 知道了 / Esc / Enter）。
pub fn support_dialog(ctx: &egui::Context, current_model: Option<&'static str>) -> bool {
    let mut close = false;
    if ctx.input(|i| i.key_pressed(egui::Key::Escape) || i.key_pressed(egui::Key::Enter)) {
        close = true;
    }
    egui::Window::new("##support_dialog")
        .title_bar(false)
        .collapsible(false)
        .resizable(false)
        .order(Order::Foreground)
        .anchor(Align2::CENTER_CENTER, [0.0, 0.0])
        .frame(dialog_frame())
        .show(ctx, |ui| {
            ui.set_width(520.0);
            let screen_h = ctx.screen_rect().height();
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 10.0;
                crate::theme::logo_badge(ui, 34.0);
                ui.vertical(|ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(
                            egui::RichText::new("模块支持说明")
                                .font(bold(FS11))
                                .color(TEXT),
                        );
                        pill(
                            ui,
                            "展锐 8910 系列通用",
                            ACCENT_SOFT,
                            ACCENT,
                            bold(FS8),
                            8.0,
                            2.0,
                        );
                        if let Some(m) = current_model {
                            pill(
                                ui,
                                &format!("已认证：{}", m),
                                GREEN_SOFT,
                                GREEN,
                                bold(FS8),
                                8.0,
                                2.0,
                            );
                        }
                    });
                    ui.label(
                        egui::RichText::new(format!(
                            "{} v{} · 作者 {}",
                            crate::meta::APP_TITLE,
                            crate::meta::APP_VERSION,
                            crate::meta::APP_AUTHOR
                        ))
                        .font(font(FS8))
                        .color(MUTED),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if close_x(ui) {
                        close = true;
                    }
                });
            });
            ui.add_space(8.0);
            let footer_h = 86.0;
            let max_h = (screen_h - 190.0 - footer_h + 100.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(max_h)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    ui.set_width(504.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                "面向合宙（Luat）展锐 8910 平台模组，不限定单一型号：使用与型号匹配的 .pac 固件即可自动识别 AT 口与下载口完成刷机。",
                            )
                            .font(font(FS9))
                            .color(TEXT),
                        )
                        .wrap(),
                    );
                    ui.add_space(7.0);
                    support_section(ui, "支持的模组型号（展锐 8910 平台）");
                    for (model, desc) in crate::meta::SUPPORTED_MODELS {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            pill(ui, model, ACCENT_SOFT, ACCENT, bold(FS8), 8.0, 2.0);
                            ui.label(egui::RichText::new(*desc).font(font(FS9)).color(SUB));
                        });
                        ui.add_space(2.0);
                    }
                    ui.add_space(4.0);
                    support_section(ui, "支持条件");
                    for line in [
                        "模组为展锐 8910 平台，运行 LuatOS / 合宙 AT 固件",
                        "AT 口发送 AT*DOWNLOAD=1 后能进入下载模式（设备管理器出现 SPRD U2S Diag 下载口）",
                        "使用与模组型号匹配的 .pac 固件（本工具不内置固件，需自行准备并手动加载）",
                    ] {
                        support_bullet(ui, line);
                    }
                    ui.add_space(4.0);
                    support_section(ui, "暂不支持的平台");
                    for (platform, models) in crate::meta::UNSUPPORTED_PLATFORMS {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            pill(ui, platform, FIELD_BG, SUB, bold(FS8), 8.0, 2.0);
                            ui.label(egui::RichText::new(*models).font(font(FS9)).color(MUTED));
                        });
                        ui.add_space(2.0);
                    }
                });
            ui.add_space(6.0);
            hline(ui, LINE);
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(
                                "刷机有风险：请确认固件与模组型号匹配、供电稳定，损失由使用者自行承担。",
                            )
                            .font(font(FS8))
                            .color(MUTED),
                        )
                        .wrap(),
                    );
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if button(
                        ui,
                        "知道了",
                        BtnKind::Primary,
                        true,
                        bold(FS9),
                        18.0,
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
    close
}

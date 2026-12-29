//! LT-Next 视觉主题：配色、字体加载、圆角卡片/按钮/胶囊等自绘控件。
use eframe::egui::{
    self, Align2, Color32, CursorIcon, FontFamily, FontId, Margin, Pos2, Rect, Response, Rounding,
    Sense, Stroke, Ui, Vec2,
};

pub const PAGE_BG: Color32 = Color32::from_rgb(0xEF, 0xF1, 0xF6);
pub const CARD: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
pub const BORDER: Color32 = Color32::from_rgb(0xE2, 0xE6, 0xEF);
pub const FIELD_BG: Color32 = Color32::from_rgb(0xF6, 0xF7, 0xFA);
pub const TEXT: Color32 = Color32::from_rgb(0x1F, 0x24, 0x30);
pub const SUB: Color32 = Color32::from_rgb(0x60, 0x6B, 0x82);
pub const MUTED: Color32 = Color32::from_rgb(0x8A, 0x93, 0xA6);
pub const ACCENT: Color32 = Color32::from_rgb(0x51, 0x5D, 0xD9);
pub const ACCENT_DARK: Color32 = Color32::from_rgb(0x41, 0x4D, 0xC4);
pub const ACCENT_SOFT: Color32 = Color32::from_rgb(0xEB, 0xED, 0xFF);
pub const GREEN: Color32 = Color32::from_rgb(0x08, 0x77, 0x50);
pub const GREEN_SOFT: Color32 = Color32::from_rgb(0xE2, 0xF7, 0xED);
pub const AMBER: Color32 = Color32::from_rgb(0xB4, 0x53, 0x09);
pub const AMBER_SOFT: Color32 = Color32::from_rgb(0xFE, 0xF3, 0xC7);
pub const RED: Color32 = Color32::from_rgb(0xD6, 0x45, 0x45);
pub const RED_SOFT: Color32 = Color32::from_rgb(0xFD, 0xEC, 0xEC);
pub const NAVY: Color32 = Color32::from_rgb(0x0B, 0x24, 0x40);
pub const DIM: Color32 = Color32::from_rgb(0x94, 0xA3, 0xB8);
pub const LINE: Color32 = Color32::from_rgb(0xE8, 0xEB, 0xF2);
pub const LOG_BG: Color32 = Color32::from_rgb(0xFC, 0xFD, 0xFF);

pub const FS8: f32 = 10.7;
pub const FS9: f32 = 12.0;
pub const FS10: f32 = 13.3;
pub const FS11: f32 = 14.7;
pub const FS12: f32 = 16.0;
pub const FS13: f32 = 17.3;

/// 全局字体缩放系数（只缩放字号，布局像素尺寸保持不变，与原版行为一致）。
static FONT_SCALE_BITS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x3F80_0000);

pub fn set_font_scale(s: f32) {
    FONT_SCALE_BITS.store(s.to_bits(), std::sync::atomic::Ordering::Relaxed);
}
pub fn font_scale() -> f32 {
    f32::from_bits(FONT_SCALE_BITS.load(std::sync::atomic::Ordering::Relaxed))
}
fn scaled(size: f32) -> f32 {
    size * font_scale()
}

pub fn font(size: f32) -> FontId {
    FontId::new(scaled(size), FontFamily::Proportional)
}
pub fn bold(size: f32) -> FontId {
    FontId::new(scaled(size), FontFamily::Name("bold".into()))
}
pub fn mono(size: f32) -> FontId {
    FontId::new(scaled(size), FontFamily::Monospace)
}
pub fn mono_bold(size: f32) -> FontId {
    FontId::new(scaled(size), FontFamily::Name("mono_bold".into()))
}

/// 加载系统字体：微软雅黑（常规/粗体）+ Consolas（常规/粗体），不内嵌字体减小体积。
pub fn install_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let dir = std::path::Path::new("C:\\Windows\\Fonts");
    let mut add = |key: &str, file: &str| -> bool {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts
                .font_data
                .insert(key.to_string(), egui::FontData::from_owned(bytes));
            true
        } else {
            false
        }
    };
    let has_yh = add("yahei", "msyh.ttc");
    let has_yhb = add("yahei_bold", "msyhbd.ttc");
    let has_cs = add("consolas", "consola.ttf");
    let has_csb = add("consolas_bold", "consolab.ttf");

    // 比例字体：雅黑优先，其余用 egui 自带兜底（emoji 等）
    let prop = fonts
        .families
        .entry(FontFamily::Proportional)
        .or_default()
        .clone();
    let mut new_prop = Vec::new();
    if has_yh {
        new_prop.push("yahei".to_string());
    }
    new_prop.extend(prop.iter().cloned());
    fonts.families.insert(FontFamily::Proportional, new_prop);

    let mono_list = fonts
        .families
        .entry(FontFamily::Monospace)
        .or_default()
        .clone();
    let mut new_mono = Vec::new();
    if has_cs {
        new_mono.push("consolas".to_string());
    }
    // 等宽字体缺少中文字形时回退到雅黑，避免中文显示成方块
    if has_yh {
        new_mono.push("yahei".to_string());
    }
    new_mono.extend(mono_list.iter().cloned());
    fonts.families.insert(FontFamily::Monospace, new_mono);

    let mut b_list = Vec::new();
    if has_yhb {
        b_list.push("yahei_bold".to_string());
    }
    if has_yh {
        b_list.push("yahei".to_string());
    }
    b_list.extend(prop.iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name("bold".into()), b_list);

    let mut mb_list = Vec::new();
    if has_csb {
        mb_list.push("consolas_bold".to_string());
    }
    if has_cs {
        mb_list.push("consolas".to_string());
    }
    if has_yh {
        mb_list.push("yahei".to_string());
    }
    mb_list.extend(mono_list.iter().cloned());
    fonts
        .families
        .insert(FontFamily::Name("mono_bold".into()), mb_list);

    ctx.set_fonts(fonts);
}

pub fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::light();
    style.visuals.panel_fill = PAGE_BG;
    style.visuals.window_fill = CARD;
    style.visuals.window_stroke = Stroke::new(1.0, BORDER);
    style.visuals.window_rounding = Rounding::same(10.0);
    style.visuals.menu_rounding = Rounding::same(8.0);
    style.visuals.extreme_bg_color = FIELD_BG;
    style.visuals.faint_bg_color = FIELD_BG;
    style.visuals.selection.bg_fill = ACCENT_SOFT;
    style.visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    style.visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    style.visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, BORDER);
    style.visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    style.visuals.widgets.inactive.bg_fill = CARD;
    style.visuals.widgets.inactive.weak_bg_fill = CARD;
    style.visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, BORDER);
    style.visuals.widgets.hovered.bg_fill = FIELD_BG;
    style.visuals.widgets.hovered.weak_bg_fill = FIELD_BG;
    style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, ACCENT);
    style.visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, TEXT);
    style.visuals.widgets.active.bg_fill = ACCENT_SOFT;
    style.visuals.widgets.active.weak_bg_fill = ACCENT_SOFT;
    style.visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT);
    style.visuals.widgets.active.fg_stroke = Stroke::new(1.0, TEXT);
    style.visuals.widgets.open.bg_fill = CARD;
    style.visuals.widgets.open.weak_bg_fill = CARD;
    style.visuals.widgets.open.bg_stroke = Stroke::new(1.0, BORDER);
    style.spacing.item_spacing = Vec2::new(6.0, 6.0);
    style.spacing.button_padding = Vec2::new(8.0, 4.0);
    style.spacing.window_margin = Margin::symmetric(16.0, 14.0);
    style.spacing.menu_margin = Margin::symmetric(4.0, 4.0);
    style.spacing.combo_width = 80.0;
    style.spacing.interact_size.y = 24.0;
    style.spacing.scroll.bar_width = 8.0;
    style.spacing.scroll.floating = false;
    style.text_styles.insert(egui::TextStyle::Body, font(FS9));
    style.text_styles.insert(egui::TextStyle::Button, font(FS9));
    style.text_styles.insert(egui::TextStyle::Small, font(FS8));
    style.text_styles.insert(egui::TextStyle::Heading, bold(FS13));
    style.text_styles.insert(egui::TextStyle::Monospace, mono(FS10));
    ctx.set_style(style);
}

pub fn card_frame(pad_x: f32, pad_y: f32) -> egui::Frame {
    egui::Frame::none()
        .fill(CARD)
        .rounding(Rounding::same(10.0))
        .inner_margin(Margin::symmetric(pad_x, pad_y))
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum BtnKind {
    Primary,
    Danger,
    Ghost,
    Subtle,
    Outline,
    Header,
    HeaderBadge,
}

fn btn_colors(kind: BtnKind, enabled: bool, hovered: bool) -> (Color32, Color32, Color32) {
    if !enabled {
        return match kind {
            BtnKind::Primary => (
                Color32::from_rgb(0xC9, 0xCE, 0xF2),
                Color32::WHITE,
                Color32::from_rgb(0xC9, 0xCE, 0xF2),
            ),
            BtnKind::Danger => (FIELD_BG, MUTED, BORDER),
            _ => (CARD, Color32::from_rgb(0xA9, 0xB0, 0xC0), BORDER),
        };
    }
    match kind {
        BtnKind::Primary => (
            if hovered {
                Color32::from_rgb(0x61, 0x6D, 0xE0)
            } else {
                ACCENT
            },
            Color32::WHITE,
            ACCENT,
        ),
        BtnKind::Danger => (
            if hovered {
                Color32::from_rgb(0xFA, 0xDD, 0xDD)
            } else {
                RED_SOFT
            },
            RED,
            Color32::from_rgb(0xF6, 0xD6, 0xD6),
        ),
        BtnKind::Ghost => (
            if hovered { FIELD_BG } else { CARD },
            if hovered { TEXT } else { Color32::from_rgb(0x3A, 0x43, 0x56) },
            Color32::from_rgb(0xDE, 0xE2, 0xEA),
        ),
        BtnKind::Subtle => (
            if hovered {
                Color32::from_rgb(0xEB, 0xEE, 0xF5)
            } else {
                FIELD_BG
            },
            Color32::from_rgb(0x3A, 0x43, 0x56),
            Color32::from_rgb(0xE6, 0xE9, 0xF0),
        ),
        BtnKind::Outline => (
            if hovered { ACCENT_SOFT } else { Color32::from_rgb(0xF4, 0xF6, 0xFF) },
            ACCENT,
            Color32::from_rgb(0xB4, 0xBC, 0xF0),
        ),
        BtnKind::Header => (
            if hovered {
                Color32::from_rgb(0x1E, 0x4C, 0x7E)
            } else {
                Color32::from_rgb(0x16, 0x3A, 0x61)
            },
            Color32::from_rgb(0xDC, 0xE6, 0xF5),
            Color32::from_rgb(0x16, 0x3A, 0x61),
        ),
        BtnKind::HeaderBadge => (
            Color32::from_rgb(0x16, 0x3A, 0x61),
            Color32::from_rgb(0xBF, 0xD3, 0xE8),
            Color32::from_rgb(0x16, 0x3A, 0x61),
        ),
    }
}

/// 自绘圆角按钮（LT-Next 风格）。返回 Response（clicked 表示点击）。
#[allow(clippy::too_many_arguments)]
pub fn button(
    ui: &mut Ui,
    text: &str,
    kind: BtnKind,
    enabled: bool,
    font_id: FontId,
    padx: f32,
    pady: f32,
    min_w: f32,
    radius: f32,
) -> Response {
    let measure = ui
        .painter()
        .layout_no_wrap(text.to_string(), font_id.clone(), Color32::WHITE);
    let size = Vec2::new(
        (measure.size().x + padx * 2.0).max(min_w),
        measure.size().y + pady * 2.0,
    );
    let (rect, resp) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && resp.hovered();
    let (bg, fg, bd) = btn_colors(kind, enabled, hovered);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(radius), bg);
        if kind != BtnKind::Header && kind != BtnKind::HeaderBadge {
            p.rect_stroke(rect, Rounding::same(radius), Stroke::new(1.0, bd));
        }
        let galley = p.layout_no_wrap(text.to_string(), font_id, fg);
        let pos = rect.center() - galley.size() / 2.0;
        p.galley(pos, galley, fg);
    }
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 等宽铺满按钮（给定总宽，画一个宽度为 w 的按钮）。
#[allow(clippy::too_many_arguments)]
pub fn button_sized(
    ui: &mut Ui,
    text: &str,
    kind: BtnKind,
    enabled: bool,
    font_id: FontId,
    w: f32,
    h: f32,
    radius: f32,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(w, h),
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let hovered = enabled && resp.hovered();
    let (bg, fg, bd) = btn_colors(kind, enabled, hovered);
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(radius), bg);
        p.rect_stroke(rect, Rounding::same(radius), Stroke::new(1.0, bd));
        let galley = p.layout_no_wrap(text.to_string(), font_id, fg);
        let pos = rect.center() - galley.size() / 2.0;
        p.galley(pos, galley, fg);
    }
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 开关标签：√ 靛蓝为开，○ 灰色为关。
pub fn chip(ui: &mut Ui, text: &str, value: bool) -> Response {
    let label = format!("{} {}", if value { "√" } else { "○" }, text);
    let font_id = font(FS9);
    let galley = ui
        .painter()
        .layout_no_wrap(label.clone(), font_id.clone(), TEXT);
    let size = Vec2::new(galley.size().x + 18.0, galley.size().y + 8.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let hovered = resp.hovered();
    let (bg, fg, bd) = if value {
        (
            if hovered {
                Color32::from_rgb(0xDF, 0xE3, 0xFF)
            } else {
                ACCENT_SOFT
            },
            ACCENT,
            Color32::from_rgb(0xD6, 0xDA, 0xFB),
        )
    } else {
        (
            if hovered {
                Color32::from_rgb(0xEC, 0xEF, 0xF5)
            } else {
                Color32::from_rgb(0xF4, 0xF6, 0xFA)
            },
            SUB,
            Color32::from_rgb(0xE6, 0xE9, 0xF0),
        )
    };
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(6.0), bg);
        p.rect_stroke(rect, Rounding::same(6.0), Stroke::new(1.0, bd));
        let g = p.layout_no_wrap(label.clone(), font_id, fg);
        let pos = rect.center() - g.size() / 2.0;
        p.galley(pos, g, fg);
    }
    if hovered {
        ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
    }
    resp
}

/// 非交互胶囊标签（状态徽标）。
pub fn pill(ui: &mut Ui, text: &str, bg: Color32, fg: Color32, font_id: FontId, pad_x: f32, pad_y: f32) {
    let galley = ui.painter().layout_no_wrap(text.to_string(), font_id.clone(), fg);
    let size = Vec2::new(galley.size().x + pad_x * 2.0, galley.size().y + pad_y * 2.0);
    let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(6.0), bg);
        let g = p.layout_no_wrap(text.to_string(), font_id, fg);
        let pos = rect.center() - g.size() / 2.0;
        p.galley(pos, g, fg);
    }
}

/// 内嵌应用图标（icon.ico 中尺寸最大的 PNG 帧）字节，用作界面品牌 Logo。
fn logo_png_bytes() -> Option<Vec<u8>> {
    let ico = crate::assets::asset_bytes("icon.ico")?;
    if ico.len() < 6 {
        return None;
    }
    let n = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut best: Option<(u32, usize, usize)> = None;
    for i in 0..n {
        let o = 6 + i * 16;
        if o + 16 > ico.len() {
            break;
        }
        let w = if ico[o] == 0 { 256u32 } else { ico[o] as u32 };
        let h = if ico[o + 1] == 0 { 256u32 } else { ico[o + 1] as u32 };
        let size = u32::from_le_bytes([ico[o + 8], ico[o + 9], ico[o + 10], ico[o + 11]]) as usize;
        let off = u32::from_le_bytes([ico[o + 12], ico[o + 13], ico[o + 14], ico[o + 15]]) as usize;
        if off + size <= ico.len() && &ico[off..off + 4] == b"\x89PNG" {
            let side = w.min(h);
            if best.map_or(true, |(b, _, _)| side > b) {
                best = Some((side, off, size));
            }
        }
    }
    let (_, off, size) = best?;
    Some(ico[off..off + size].to_vec())
}

/// 应用 Logo 纹理：首次调用时从内嵌 icon.ico 解码并缓存到 egui 临时数据中。
pub fn app_logo(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let id = egui::Id::new("luat8910_app_logo_tex");
    if let Some(t) = ctx.data(|d| d.get_temp::<egui::TextureHandle>(id)) {
        return Some(t);
    }
    let png = logo_png_bytes()?;
    let icon = eframe::icon_data::from_png_bytes(&png).ok()?;
    let img = egui::ColorImage::from_rgba_unmultiplied(
        [icon.width as usize, icon.height as usize],
        &icon.rgba,
    );
    let tex = ctx.load_texture("app_logo", img, egui::TextureOptions::LINEAR);
    ctx.data_mut(|d| d.insert_temp(id, tex.clone()));
    Some(tex)
}

/// 绘制品牌 Logo（内嵌 icon.ico 的圆形标识）；加载失败时退回「8910」文字徽标。
pub fn logo_badge(ui: &mut Ui, size: f32) {
    if let Some(tex) = app_logo(ui.ctx()) {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
        if ui.is_rect_visible(rect) {
            let uv = egui::Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));
            ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
        }
    } else {
        icon_badge(ui, size, size * 0.28, ACCENT, None, "8910", Color32::WHITE, bold(size * 0.42));
    }
}

/// 画一个圆角方形图标块（"8910" / "i" / "!" 等）；多字符徽标过宽时自动缩小字号以适配方块。
pub fn icon_badge(ui: &mut Ui, size: f32, radius: f32, bg: Color32, bd: Option<Color32>, glyph: &str, fg: Color32, font_id: FontId) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    if ui.is_rect_visible(rect) {
        let p = ui.painter();
        p.rect_filled(rect, Rounding::same(radius), bg);
        if let Some(bd) = bd {
            p.rect_stroke(rect, Rounding::same(radius), Stroke::new(1.0, bd));
        }
        let mut g = p.layout_no_wrap(glyph.to_string(), font_id.clone(), fg);
        let max_w = size * 0.78;
        if g.size().x > max_w && g.size().x > 0.0 {
            let new_sz = (font_id.size * max_w / g.size().x).max(7.0);
            let font = FontId::new(new_sz, font_id.family.clone());
            g = p.layout_no_wrap(glyph.to_string(), font, fg);
        }
        let pos = rect.center() - g.size() / 2.0;
        p.galley(pos, g, fg);
    }
}

/// 1px 分隔线（横向）。
pub fn hline(ui: &mut Ui, color: Color32) {
    let w = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, color);
}

/// 文字宽度测量。
pub fn text_w(ui: &Ui, text: &str, font_id: FontId) -> f32 {
    ui.painter()
        .layout_no_wrap(text.to_string(), font_id, TEXT)
        .size()
        .x
}

/// 画文本（左对齐，在给定矩形内垂直居中），返回实际宽度。
pub fn draw_text(ui: &Ui, pos: Pos2, text: &str, font_id: FontId, color: Color32, align: Align2) -> Rect {
    let galley = ui.painter().layout_no_wrap(text.to_string(), font_id, color);
    let size = galley.size();
    let offset = match align {
        Align2::LEFT_CENTER => Vec2::new(0.0, -size.y / 2.0),
        Align2::RIGHT_CENTER => Vec2::new(-size.x, -size.y / 2.0),
        Align2::CENTER_CENTER => Vec2::new(-size.x / 2.0, -size.y / 2.0),
        _ => Vec2::ZERO,
    };
    let rect = Rect::from_min_size(pos + offset, size);
    ui.painter().galley(rect.min, galley, color);
    rect
}

/// 自定义样式的下拉框。
pub fn combo(ui: &mut Ui, id: &str, width: f32, selected: &str, items: &[String], enabled: bool) -> Option<usize> {
    let mut chosen = None;
    ui.scope(|ui| {
        ui.set_enabled(enabled);
        ui.spacing_mut().combo_width = width;
        ui.spacing_mut().interact_size.y = 26.0;
        egui::ComboBox::from_id_salt(id)
            .width(width)
            .selected_text(egui::RichText::new(selected).font(font(FS10)).color(if enabled { TEXT } else { MUTED }))
            .show_ui(ui, |ui| {
                ui.set_min_width(width);
                for (i, it) in items.iter().enumerate() {
                    let selected_now = it == selected;
                    let resp = ui.selectable_label(
                        selected_now,
                        egui::RichText::new(it).font(font(FS9)).color(TEXT),
                    );
                    if resp.clicked() {
                        chosen = Some(i);
                    }
                }
            });
    });
    chosen
}

/// 单行输入框（浅灰底 + 细边框，聚焦时靛蓝边框）。
pub fn text_input(ui: &mut Ui, id: &str, value: &mut String, width: f32, font_id: FontId, hint: &str) -> Response {
    let _ = id;
    let resp = ui.add(
        egui::TextEdit::singleline(value)
            .font(font_id)
            .text_color(TEXT)
            .desired_width(width)
            .margin(Margin::symmetric(6.0, 4.0))
            .hint_text(egui::RichText::new(hint).color(MUTED)),
    );
    resp
}

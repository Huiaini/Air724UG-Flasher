//! 无边框窗口（decorations=false）在 Win10 上的 Win32 修补：
//! winit 创建无装饰窗口时仍保留 WS_CAPTION / WS_THICKFRAME，导致首帧渲染内容整体
//! 向右下偏移一个非客户区（约 8×31 像素），左/上露出黑边、右/下被裁切。
//! 这里在窗口稳定后去掉这两个样式位并做一次 1px 尺寸微调，使内容铺满整个窗口。
//! 之后 winit 在最大化/还原等操作时会按 to_window_styles() 重写样式，需要再次修补。
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct WinRect {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct WinPoint {
    pub x: i32,
    pub y: i32,
}

#[link(name = "user32")]
extern "system" {
    fn FindWindowW(class: *const u16, title: *const u16) -> isize;
    fn GetWindowLongW(hwnd: isize, idx: i32) -> i32;
    fn SetWindowLongW(hwnd: isize, idx: i32, val: i32) -> i32;
    fn SetWindowPos(
        hwnd: isize,
        after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn GetWindowRect(hwnd: isize, r: *mut WinRect) -> i32;
    fn IsZoomed(hwnd: isize) -> i32;
    fn GetCursorPos(p: *mut WinPoint) -> i32;
    fn GetAsyncKeyState(vk: i32) -> i16;
    fn WindowFromPoint(p: WinPoint) -> isize;
    fn SystemParametersInfoW(action: u32, param: u32, pv: *mut WinRect, winini: u32) -> i32;
}

const GWL_STYLE: i32 = -16;
const WS_CAPTION: u32 = 0x00C0_0000;
const WS_THICKFRAME: u32 = 0x0004_0000;
const WS_MAXIMIZEBOX: u32 = 0x0001_0000;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SWP_FRAMECHANGED: u32 = 0x0020;

/// 把窗口裁剪为圆角矩形（独立提示窗用；SetWindowRgn 成功后区域归系统所有）。
pub fn round_window(hwnd: isize, w: i32, h: i32, radius: i32) {
    #[link(name = "gdi32")]
    extern "system" {
        fn CreateRoundRectRgn(x1: i32, y1: i32, x2: i32, y2: i32, w: i32, h: i32) -> isize;
    }
    #[link(name = "user32")]
    extern "system" {
        fn SetWindowRgn(hwnd: isize, hrgn: isize, redraw: i32) -> i32;
    }
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, w + 1, h + 1, radius * 2, radius * 2);
        if rgn != 0 {
            SetWindowRgn(hwnd, rgn, 1);
        }
    }
}

/// 按窗口标题查找顶层窗口句柄（本程序只有一个主窗口，标题唯一）。
pub fn find_window(title: &str) -> isize {
    let w: Vec<u16> = OsStr::new(title).encode_wide().chain(Some(0)).collect();
    unsafe { FindWindowW(std::ptr::null(), w.as_ptr()) }
}

/// 当前样式是否还带着标题栏 / 可调边框 / 最大化按钮（需要修补）。
/// 去掉 WS_MAXIMIZEBOX 是为了阻止系统原生最大化（由程序自绘的“伪最大化”接管）。
pub fn style_dirty(hwnd: isize) -> bool {
    let style = unsafe { GetWindowLongW(hwnd, GWL_STYLE) } as u32;
    (style & (WS_CAPTION | WS_THICKFRAME | WS_MAXIMIZEBOX)) != 0
}

/// 去掉 WS_CAPTION / WS_THICKFRAME / WS_MAXIMIZEBOX 并刷新窗口框架，返回当前窗口矩形。
pub fn strip(hwnd: isize) -> WinRect {
    unsafe {
        let style = GetWindowLongW(hwnd, GWL_STYLE) as u32;
        SetWindowLongW(
            hwnd,
            GWL_STYLE,
            (style & !WS_CAPTION & !WS_THICKFRAME & !WS_MAXIMIZEBOX) as i32,
        );
        SetWindowPos(
            hwnd,
            0,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
        let mut r = WinRect::default();
        GetWindowRect(hwnd, &mut r);
        r
    }
}

/// 把窗口移动到 (x, y) 并调整为 w×h（不改 Z 序、不抢焦点）。
pub fn set_rect(hwnd: isize, x: i32, y: i32, w: i32, h: i32) {
    unsafe {
        SetWindowPos(
            hwnd,
            0,
            x,
            y,
            w,
            h,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub fn is_zoomed(hwnd: isize) -> bool {
    unsafe { IsZoomed(hwnd) != 0 }
}

pub fn window_rect(hwnd: isize) -> WinRect {
    let mut r = WinRect::default();
    unsafe {
        GetWindowRect(hwnd, &mut r);
    }
    r
}

/// 当前鼠标光标的屏幕物理像素坐标。
pub fn cursor_pos() -> (i32, i32) {
    let mut p = WinPoint::default();
    unsafe {
        GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

/// 鼠标左键当前是否按下（不依赖窗口内的鼠标事件，拖拽移出窗口也能感知）。
pub fn primary_down() -> bool {
    unsafe { (GetAsyncKeyState(0x01) as u16 & 0x8000) != 0 }
}

/// 屏幕坐标点处最上层的窗口句柄（用于判断光标是否真的落在本窗口上）。
pub fn window_at(x: i32, y: i32) -> isize {
    unsafe { WindowFromPoint(WinPoint { x, y }) }
}

/// 当前主显示器的工作区（不含任务栏）。
pub fn work_area() -> Option<WinRect> {
    let mut r = WinRect::default();
    let ok = unsafe { SystemParametersInfoW(0x0030, 0, &mut r, 0) };
    if ok != 0 && r.right > r.left && r.bottom > r.top {
        Some(r)
    } else {
        None
    }
}

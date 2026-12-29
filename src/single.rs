//! 单实例运行支持：会话级命名互斥体 + 重复启动通知事件。
//! 重复启动时新进程不创建任何窗口，只把已运行窗口置前并通过命名事件通知它弹出主题提示，
//! 避免多次点击快捷方式时连续创建多个提示窗口造成闪动。
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// 单实例互斥体名称（会话默认命名空间：同一用户桌面下任何目录启动的本程序都互斥）。
pub const MUTEX_NAME: &str = "Luat8910Flasher_SingleInstance";
/// 重复启动通知事件名称（主实例监听，新实例置位）。
pub const NOTIFY_EVENT: &str = "Luat8910Flasher_DupNotify";

#[link(name = "kernel32")]
extern "system" {
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> isize;
    fn SetEvent(handle: isize) -> i32;
    fn CloseHandle(handle: isize) -> i32;
    fn CreateEventW(
        attrs: *mut core::ffi::c_void,
        manual_reset: i32,
        initial_state: i32,
        name: *const u16,
    ) -> isize;
    fn WaitForSingleObject(handle: isize, ms: u32) -> u32;
}

/// 通知已运行的主实例：用户又打开了一次程序（由主实例弹出主题提示，不新开窗口）。
pub fn notify_existing() -> bool {
    let name: Vec<u16> = NOTIFY_EVENT
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    // 主实例刚启动时事件可能尚未创建，稍作重试
    for _ in 0..12 {
        let ok = unsafe {
            let h = OpenEventW(0x0002, 0, name.as_ptr()); // EVENT_MODIFY_STATE
            if h != 0 {
                let ok = SetEvent(h) != 0;
                CloseHandle(h);
                ok
            } else {
                false
            }
        };
        if ok {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(40));
    }
    false
}

/// 主实例启动时调用：创建通知事件并启动监听线程，收到通知后置位 `flag` 并唤醒界面重绘。
pub fn spawn_notify_listener(ctx: eframe::egui::Context, flag: Arc<AtomicBool>) {
    let name: Vec<u16> = NOTIFY_EVENT
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let h = unsafe { CreateEventW(std::ptr::null_mut(), 0, 0, name.as_ptr()) };
    if h == 0 {
        return;
    }
    std::thread::spawn(move || loop {
        let r = unsafe { WaitForSingleObject(h, u32::MAX) };
        if r == 0 {
            flag.store(true, Ordering::SeqCst);
            ctx.request_repaint();
        } else {
            break;
        }
    });
}

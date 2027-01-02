#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod assets;
mod at_engine;
mod at_panel;
mod borderless;
mod dialogs;
mod engine;
mod firmware;
mod flash_panel;
mod meta;
mod models;
mod notice;
mod ports;
mod settings;
mod single;
mod theme;
mod update;

use meta::APP_TITLE;
use std::path::PathBuf;
use std::sync::Arc;

pub(crate) fn message_box(title: &str, text: &str, is_err: bool) {
    #[link(name = "user32")]
    extern "system" {
        fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, utype: u32) -> i32;
    }
    let w: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let c: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        MessageBoxW(0, w.as_ptr(), c.as_ptr(), if is_err { 0x10 } else { 0x40 });
    }
}

fn run_headless(args: &[String]) {
    let mut count: usize = 1;
    let mut pac: Option<PathBuf> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--count" => {
                if i + 1 < args.len() {
                    count = args[i + 1].parse().unwrap_or(1);
                    i += 1;
                }
            }
            "--pac" => {
                if i + 1 < args.len() {
                    pac = Some(PathBuf::from(&args[i + 1]));
                    i += 1;
                }
            }
            _ => {}
        }
        i += 1;
    }
    let pac = pac.unwrap_or_else(|| {
        firmware::resolve(&settings::load_settings().firmware_path).unwrap_or_else(|| {
            firmware::firmware_dir().join(engine::DEFAULT_PAC_NAME)
        })
    });
    if !pac.is_file() {
        println!(
            "固件不存在: {}（请使用 --pac 手动指定 .pac 固件，或将 .pac 放入固件目录 {}）",
            pac.display(),
            firmware::firmware_dir().display()
        );
        std::process::exit(2);
    }
    let emit: engine::EmitFn = Box::new(|ev| match ev {
        engine::EngineEvent::Log(msg, _) => println!("[log] {}", msg),
        engine::EngineEvent::State(text, _) => println!("[state] {}", text),
        _ => {}
    });
    let eng = Arc::new(engine::FlashEngine::new(&pac, count, emit, None));
    eng.run();
    println!(
        "完成：成功 {} / 失败 {}",
        eng.success.load(std::sync::atomic::Ordering::SeqCst),
        eng.fail_cnt.load(std::sync::atomic::Ordering::SeqCst)
    );
    assets::cleanup();
    engine::cleanup_workdir_tools();
}

/// 从内嵌 icon.ico 中取最大尺寸的 PNG 条目作为窗口图标。
fn app_icon() -> Option<eframe::egui::IconData> {
    let ico = assets::asset_bytes("icon.ico")?;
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
        let h = if ico[o + 1] == 0 {
            256u32
        } else {
            ico[o + 1] as u32
        };
        let size = u32::from_le_bytes([ico[o + 8], ico[o + 9], ico[o + 10], ico[o + 11]]) as usize;
        let off =
            u32::from_le_bytes([ico[o + 12], ico[o + 13], ico[o + 14], ico[o + 15]]) as usize;
        if off + size <= ico.len() && &ico[off..off + 4] == b"\x89PNG" {
            let side = w.min(h);
            if best.map_or(true, |(b, _, _)| side > b) {
                best = Some((side, off, size));
            }
        }
    }
    let (_, off, size) = best?;
    eframe::icon_data::from_png_bytes(&ico[off..off + size]).ok()
}

#[repr(C)]
struct WorkRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

/// 屏幕可用工作区（不含任务栏）。
fn work_area() -> Option<(i32, i32, i32, i32)> {
    #[link(name = "user32")]
    extern "system" {
        fn SystemParametersInfoW(action: u32, param: u32, pv: *mut WorkRect, winini: u32) -> i32;
    }
    let mut r = WorkRect {
        left: 0,
        top: 0,
        right: 0,
        bottom: 0,
    };
    let ok = unsafe { SystemParametersInfoW(0x0030, 0, &mut r, 0) };
    if ok != 0 && r.right > r.left && r.bottom > r.top {
        Some((r.left, r.top, r.right, r.bottom))
    } else {
        None
    }
}

/// 后台清理助手（隐藏窗口运行）：等待占用临时目录的进程（如驱动安装程序）退出后删除该目录。
/// 用法：`--cleanup-dir <目录> [最长等待毫秒]`，删除成功返回 0。
fn run_cleanup_dir(args: &[String]) -> i32 {
    let dir = match args.first() {
        Some(s) if !s.is_empty() => s.clone(),
        _ => return 0,
    };
    let wait_ms: u64 = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(30_000);
    let p = PathBuf::from(&dir);
    let t0 = std::time::Instant::now();
    loop {
        if !p.exists() {
            return 0;
        }
        let _ = std::fs::remove_dir_all(&p);
        if !p.exists() {
            return 0;
        }
        if t0.elapsed().as_millis() as u64 >= wait_ms {
            return 1;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    }
}

/// 卸载助手（隐藏窗口运行）：等待旧进程退出后删除整个安装目录与桌面快捷方式（不做保留）。
/// 用法：`--uninstall-apply <安装目录> <等待退出的进程号> [助手自身的临时副本路径]`
/// 助手从 %TEMP% 的副本运行，才能删除安装目录里正在被占用的主程序；结束后弹窗告知结果并删掉自身副本。
fn run_uninstall_apply(args: &[String]) -> i32 {
    let dir = match args.first() {
        Some(s) if !s.is_empty() => PathBuf::from(s),
        _ => return 2,
    };
    let wait_pid: u32 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(0);
    let self_copy = args.get(2).cloned().unwrap_or_default();
    if wait_pid != 0 && wait_pid != std::process::id() {
        let t0 = std::time::Instant::now();
        while update::pid_alive(wait_pid) && t0.elapsed().as_millis() < 20_000 {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    // 给主程序一点时间彻底退出并释放文件句柄
    std::thread::sleep(std::time::Duration::from_millis(250));
    let title = format!("{} v{}", APP_TITLE, meta::APP_VERSION);
    let code = match update::uninstall_cleanup(&dir) {
        Ok(()) => {
            notice::show(
                "卸载完成",
                &format!(
                    "已卸载 {}。\n\n已删除安装目录 {}（含固件、日志、设置）与桌面快捷方式。",
                    APP_TITLE,
                    dir.display()
                ),
                0,
            );
            0
        }
        Err(e) => {
            notice::show("卸载未完成", &e, 2);
            1
        }
    };
    // 删除助手自身的临时副本（正在运行的 exe 无法直接删除，交给 cmd 在进程退出后删）
    if !self_copy.is_empty() && PathBuf::from(&self_copy).is_file() {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // 用 raw_arg 原样传递命令行：cmd /c 不识别 Rust 默认转义的 \" 引号
        let mut c = std::process::Command::new("cmd");
        c.raw_arg(format!(
            "/c ping -n 2 127.0.0.1 >nul & del /f /q \"{}\"",
            self_copy
        ));
        let _ = c
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
    }
    code
}

/// 单实例互斥体名称（会话内全局：同一用户桌面下无论从哪个目录启动的本程序都互斥，避免抢占串口 / 下载口）。
const SINGLE_INSTANCE_MUTEX: &str = "Luat8910Flasher_SingleInstance";

/// 单实例保护：返回 true 表示本进程是唯一实例（已持有互斥体，进程退出时由系统自动释放）。
/// 若已有实例在运行：把已运行窗口切到前台、弹提示后返回 false（调用方应直接退出）。
fn single_instance_guard() -> bool {
    // 测试/自动化场景可用环境变量 LUAT8910_ALLOW_MULTI=1 临时放行多开
    if std::env::var("LUAT8910_ALLOW_MULTI").ok().as_deref() == Some("1") {
        return true;
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn CreateMutexW(attrs: *mut core::ffi::c_void, initial_owner: i32, name: *const u16) -> *mut core::ffi::c_void;
        fn GetLastError() -> u32;
    }
    #[link(name = "user32")]
    extern "system" {
        fn FindWindowW(class: *const u16, title: *const u16) -> isize;
        fn ShowWindow(hwnd: isize, cmd: i32) -> i32;
        fn SetForegroundWindow(hwnd: isize) -> i32;
        fn IsWindowVisible(hwnd: isize) -> i32;
    }
    let name: Vec<u16> = SINGLE_INSTANCE_MUTEX
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let handle = unsafe { CreateMutexW(std::ptr::null_mut(), 0, name.as_ptr()) };
    let last_err = unsafe { GetLastError() };
    // 句柄故意不关闭：进程退出时系统自动释放；句柄为 0 视为创建失败，不阻止启动
    if handle.is_null() {
        return true;
    }
    let already = last_err == 183; // ERROR_ALREADY_EXISTS
    if !already {
        return true;
    }
    // 找到已运行的窗口并切到前台（兼容旧版标题「Air724UG 一键刷机」）
    let mut existing: isize = 0;
    for _ in 0..10 {
        for title in [APP_TITLE, update::LEGACY_APP_TITLE] {
            let t: Vec<u16> = title.encode_utf16().chain(std::iter::once(0)).collect();
            let h = unsafe { FindWindowW(std::ptr::null(), t.as_ptr()) };
            if h != 0 && unsafe { IsWindowVisible(h) } != 0 {
                existing = h;
                break;
            }
        }
        if existing != 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    if existing != 0 {
        unsafe {
            ShowWindow(existing, 9); // SW_RESTORE
            SetForegroundWindow(existing);
        }
    }
    // 通过命名事件通知主实例在自己的窗口里弹出主题提示（新实例不创建任何窗口，立即退出，
    // 连续点击时不会出现多个提示窗口叠加/闪烁）
    crate::single::notify_existing();
    if existing != 0 {
        unsafe {
            ShowWindow(existing, 9);
            SetForegroundWindow(existing);
        }
    }
    false
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // 更新替换器模式：新版本自身等待旧进程退出后替换主程序并重启
    if let Some(i) = args.iter().position(|a| a == "--apply-update") {
        std::process::exit(update::run_apply_update(&args[i + 1..]));
    }
    // 主程序改名助手：等待旧进程退出后把主程序改为当前名称并刷新快捷方式
    if let Some(i) = args.iter().position(|a| a == "--rename-exe") {
        std::process::exit(update::run_rename_exe(&args[i + 1..]));
    }
    // 旧安装目录迁移助手：等待旧进程退出后把 X:\Air724UG 改名为 X://Luat8910 并刷新快捷方式、重新启动
    if let Some(i) = args.iter().position(|a| a == "--migrate-install") {
        std::process::exit(update::run_migrate_install(&args[i + 1..]));
    }
    // 后台清理助手：延迟删除退出时仍被占用的临时数据目录
    if let Some(i) = args.iter().position(|a| a == "--cleanup-dir") {
        std::process::exit(run_cleanup_dir(&args[i + 1..]));
    }
    // 卸载助手：等待旧进程退出后删除安装目录与桌面快捷方式
    if let Some(i) = args.iter().position(|a| a == "--uninstall-apply") {
        std::process::exit(run_uninstall_apply(&args[i + 1..]));
    }
    if args.iter().any(|a| a == "--version") {
        println!(
            "{} v{} - 作者 {}",
            APP_TITLE,
            meta::APP_VERSION,
            meta::APP_AUTHOR
        );
        return;
    }
    // 命令行检查更新（与界面「检查更新」同一套逻辑，默认对接 GitHub Releases）
    if args.iter().any(|a| a == "--check-update") {
        let st = settings::load_settings();
        let channel = args
            .iter()
            .position(|a| a == "--channel")
            .and_then(|i| args.get(i + 1))
            .cloned()
            .unwrap_or_else(|| st.update_channel.clone());
        let source = args
            .iter()
            .position(|a| a == "--source")
            .and_then(|i| args.get(i + 1))
            .cloned()
            .unwrap_or_else(|| update::resolve_source(&st.update_source));
        let code = match update::check(&source, &channel) {
            Ok(Some(info)) => {
                println!(
                    "发现新版本 v{}（当前 v{}，{}通道）",
                    info.version,
                    meta::APP_VERSION,
                    update::channel_label(&channel)
                );
                println!("更新源：{}", update::source_label(&source));
                println!("下载地址：{}", info.url);
                if !info.sha256.is_empty() {
                    println!("SHA256：{}", info.sha256);
                }
                if !info.notes.trim().is_empty() {
                    println!("更新说明：\n{}", info.notes);
                }
                0
            }
            Ok(None) => {
                println!(
                    "已是最新版本 v{}（{}通道）",
                    meta::APP_VERSION,
                    update::channel_label(&channel)
                );
                println!("更新源：{}", update::source_label(&source));
                0
            }
            Err(e) => {
                eprintln!("检查更新失败：{}", e);
                2
            }
        };
        assets::cleanup();
        std::process::exit(code);
    }
    if let Some(i) = args.iter().position(|a| a == "--install") {
        let dir = args
            .get(i + 1)
            .filter(|a| !a.starts_with("--"))
            .map(PathBuf::from)
            .unwrap_or_else(update::default_install_dir);
        let title = format!("{} v{}", APP_TITLE, meta::APP_VERSION);
        let _ = &title;
        match update::install_to(&dir) {
            Ok(p) => notice::show(
                "安装完成",
                &format!(
                    "已安装到：\n{}\n\n已在桌面创建快捷方式「{}」。\n之后可直接用桌面快捷方式启动，更新会自动替换该主程序。",
                    p.display(),
                    APP_TITLE
                ),
                0,
            ),
            Err(e) => notice::show("安装失败", &e, 2),
        }
        return;
    }
    if args.iter().any(|a| a == "--headless") {
        run_headless(&args);
        return;
    }
    // 单实例保护：禁止多开，避免多个窗口同时占用串口 / 下载口（已在运行时切到已有窗口并退出）
    if !single_instance_guard() {
        return;
    }
    // 旧版安装目录迁移：若当前运行在 X:\Air724UG（旧安装目录），派生迁移助手并在退出后
    // 把目录整体改名为 X://Luat8910、统一主程序名、刷新快捷方式并从新目录重新启动。
    // 迁移失败回退启动时会带 --skip-migrate 参数，避免反复重启。
    if !args.iter().any(|a| a == "--skip-migrate") && update::schedule_install_migration() {
        return;
    }
    // 已安装模式下若仍以旧文件名运行（例如旧版更新器替换主程序后文件名未变），
    // 派生改名助手在本次进程退出后把主程序名统一为当前 EXE_NAME 并刷新快捷方式。
    update::schedule_self_rename_if_needed();
    // 异常崩溃（panic）时也尽量清掉本次运行的临时数据目录，避免 %TEMP% 残留 Luat8910-<版本>-<pid>
    let prev_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        assets::cleanup_on_panic();
        prev_hook(info);
    }));
    let demo = args.iter().any(|a| a == "--demo");
    // --portable：跳过首次启动的「安装到磁盘 / 绿化便携」选择，直接按绿化便携运行（数据写入临时目录）
    let force_portable = args.iter().any(|a| a == "--portable");
    // 绿化便携模式：启动时清理历史残留的临时资源目录
    if !update::is_installed() {
        assets::sweep_stale_temp();
    }
    let st = settings::load_settings();
    // 固件目录（外部固件存放位置）：确保目录存在并放一份说明；程序不内置固件，需手动加载 .pac
    let fw_dir = firmware::ensure_dir();
    firmware::ensure_readme(&fw_dir);
    // 启动清理：历史残留的临时解包目录 + 旧版本留在安装目录/LOCALAPPDATA 的持久解包缓存（含工具与固件源文件）
    assets::sweep_stale_temp();
    assets::cleanup_legacy();
    let sl = if st.font_scale >= 1.0 {
        st.font_scale
    } else {
        st.font_scale.max(0.93)
    };
    let mut w = st.window_width as f32;
    let mut h = st.window_height as f32;
    let mut pos: Option<[f32; 2]> = None;
    if let Some((l, t, r, b)) = work_area() {
        let ww = (r - l) as f32;
        let wh = (b - t) as f32;
        w = w.min((ww - 16.0).max(600.0));
        h = h.min((wh - 16.0).max(500.0));
        // 无边框窗口：外框尺寸即客户区尺寸，直接在工作区内居中
        pos = Some([
            l as f32 + ((ww - w) / 2.0).max(0.0),
            t as f32 + ((wh - h) / 2.0).max(0.0),
        ]);
    }
    let min_w = (900.0 * sl).min(w);
    let min_h = (560.0 * sl).min(h);
    let mut vb = eframe::egui::ViewportBuilder::default()
        .with_title(APP_TITLE)
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size([w, h])
        .with_min_inner_size([min_w, min_h]);
    if let Some(p) = pos {
        vb = vb.with_position(p);
    }
    if let Some(icon) = app_icon() {
        vb = vb.with_icon(icon);
    }
    let options = eframe::NativeOptions {
        viewport: vb,
        ..Default::default()
    };
    let res = eframe::run_native(
        APP_TITLE,
        options,
        Box::new(move |cc| {
            Ok(Box::new(app::App::new(cc, demo, w, h, force_portable)) as Box<dyn eframe::App>)
        }),
    );
    // 关闭程序：删除本次运行临时解包的内置资源（下载器/驱动），并清理刷机工作目录里的工具与固件快照
    assets::cleanup();
    engine::cleanup_workdir_tools();
    if let Err(e) = res {
        // 无法创建窗口（如缺少 OpenGL）时给出可见提示
        let msg = format!("无法启动图形界面：{}", e);
        #[cfg(not(debug_assertions))]
        {
            message_box(APP_TITLE, &msg, true);
        }
        #[cfg(debug_assertions)]
        eprintln!("{}", msg);
        std::process::exit(1);
    }
}

//! FileSift GPUI 前端入口：窗口、顶栏（导航 + 管线状态）与视图切换。
#![windows_subsystem = "windows"]

mod state;
mod autostart;
mod theme;
mod text_input;
mod views;

use std::cell::Cell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FontWeight, Pixels, Subscription, Window,
    WindowBounds, WindowOptions, div, prelude::*, px, size,
};

/// 当前视图内容总高度（px，f32 位模式）：由各视图根节点的 children 探针写入，
/// 供手动滚动钳制（gpui 0.3.0 的 div overflow 自动测量在本布局链下失效）。
pub static CONTENT_BOTTOM: AtomicU32 = AtomicU32::new(0.0f32.to_bits());

/// 把根节点 children 的并集底边（含底部内边距）写入 CONTENT_BOTTOM。
pub fn store_content_bottom(bs: Vec<Bounds<Pixels>>, _: &mut Window, _: &mut App) {
    let b = bs
        .iter()
        .map(|x| f32::from(x.origin.y) + f32::from(x.size.height))
        .fold(0.0f32, f32::max)
        + 20.0;
    CONTENT_BOTTOM.store(b.to_bits(), Ordering::Relaxed);
}
use gpui_platform::application;
use state::{AppState, View, start_status_polling};

/// 主壳：顶栏 + 当前视图（子视图惰性创建后缓存）。
struct Shell {
    state: Entity<AppState>,
    library: Option<Entity<views::library::LibraryView>>,
    review: Option<Entity<views::review::ReviewView>>,
    log: Option<Entity<views::log::LogView>>,
    settings: Option<Entity<views::settings::SettingsView>>,
    scroll_off: Rc<Cell<f32>>,
    /// AppState 观察订阅（保持存活）：顶栏统计/模型在线/库根状态随轮询实时刷新，
    /// 否则 Shell 只在自身 notify（如切视图）时重渲染，顶栏计数长时间陈旧。
    _state_sub: Subscription,
}

impl Shell {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let st = state.clone();
        state.update(cx, |_, cx| start_status_polling(st, cx));
        // 顶栏读取 AppState（counts/model_online/config），须订阅其变化触发重渲染。
        let state_sub = cx.observe(&state, |_, _, cx| cx.notify());
        let library = Some(cx.new(|cx| {
            views::library::LibraryView::new(state.clone(), cx)
        }));
        Self {
            state,
            library,
            review: None,
            log: None,
            settings: None,
            scroll_off: Rc::new(Cell::new(0.0)),
            _state_sub: state_sub,
        }
    }

    /// 切换视图（子视图首次进入时创建）。
    fn set_view(&mut self, v: View, cx: &mut Context<Self>) {
        self.state.update(cx, |s, _| s.view = v);
        self.scroll_off.set(0.0);
        CONTENT_BOTTOM.store(0.0f32.to_bits(), Ordering::Relaxed);
        let st = self.state.clone();
        match v {
            View::Library => {
                if self.library.is_none() {
                    self.library = Some(cx.new(|cx| views::library::LibraryView::new(st, cx)));
                }
            }
            View::Review => {
                if self.review.is_none() {
                    self.review = Some(cx.new(|cx| views::review::ReviewView::new(st, cx)));
                }
            }
            View::Log => {
                if self.log.is_none() {
                    self.log = Some(cx.new(|cx| views::log::LogView::new(st, cx)));
                }
            }
            View::Settings => {
                if self.settings.is_none() {
                    self.settings =
                        Some(cx.new(|cx| views::settings::SettingsView::new(st, cx)));
                }
            }
        }
        cx.notify();
    }

    /// 顶栏导航按钮。
    fn nav(&self, v: View, label: &str, cx: &Context<Self>) -> impl IntoElement {
        let active = self.state.read(cx).view == v;
        div()
            .id(format!("nav-{label}"))
            .px_3()
            .py_1()
            .rounded_full()
            .cursor_pointer()
            .text_size(px(13.0))
            .when(active, |d| {
                d.bg(theme::ACCENT())
                    .text_color(theme::PANEL())
                    .font_weight(FontWeight::SEMIBOLD)
            })
            .when(!active, |d| {
                d.text_color(theme::MUTED())
                    .hover(|s| s.text_color(theme::TEXT()))
            })
            .child(label.to_string())
            .on_click(cx.listener(move |this, _, _, cx| this.set_view(v, cx)))
    }

    /// 顶栏：品牌 + 导航 + 管线状态（对应 TopBar.svelte）。
    fn topbar(&self, cx: &Context<Self>) -> impl IntoElement {
        let st = self.state.read(cx);
        let enabled = st.config.inbox_folders.iter().filter(|i| i.enabled).count();
        let root_ok = !st.config.library_root.trim().is_empty();

        // 右对齐：flex_1 撑开spacer（ml_auto 在 0.3.0 未验证，不用）。
        let mut status = div()
            .flex_1()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(12.5))
            .text_color(theme::MUTED2());
        status = status.child(div().flex_1());
        status = status.child(
            div()
                .id("theme-toggle")
                .px_3()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(theme::BORDER())
                .cursor_pointer()
                .text_size(px(13.0))
                .text_color(theme::MUTED())
                .hover(|s| s.bg(theme::SURFACE2()).text_color(theme::TEXT()))
                .child(if theme::is_dark() {
                    "☀ 浅色".to_string()
                } else {
                    "🌙 暗色".to_string()
                })
                .on_click(cx.listener(|this, _, _, cx| {
                    theme::set_dark(!theme::is_dark());
                    let dark = theme::is_dark();
                    this.state.update(cx, |s, cx| {
                        s.config.dark_mode = dark;
                        cx.notify();
                    });
                    let pipeline = this.state.read(cx).pipeline.clone();
                    let cfg = this.state.read(cx).config.clone();
                    cx.spawn(async move |_weak, cx| {
                        cx.background_executor()
                            .spawn(async move { let _ = filesift_core::commands::save_config(&pipeline, cfg); })
                            .await;
                    })
                    .detach();
                })),
        );
        status = status.child(format!("监视 {enabled} 个"));
        match st.counts.as_ref() {
            Some(c) => {
                status = status
                    .child(format!("· 待处理 {} · 已归档 {}", c.queued, c.archived));
                if c.review > 0 {
                    status = status.child(
                        div()
                            .id("topbar-review")
                            .cursor_pointer()
                            .px_2()
                            .py(px(2.))
                            .rounded_full()
                            .bg(theme::ACCENT_WEAK())
                            .text_color(theme::ACCENT())
                            .child(format!("待审核 {}", c.review))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_view(View::Review, cx)
                            })),
                    );
                }
                if c.waiting_model > 0 {
                    status = status
                        .child(div().text_color(theme::WARN()).child(format!("· 等模型 {}", c.waiting_model)));
                }
                if c.error > 0 {
                    status = status
                        .child(div().text_color(theme::DANGER()).child(format!("· 错误 {}", c.error)));
                }
            }
            None => status = status.child("· 管线状态…"),
        }
        let (dot, dot_text) = match st.model_online {
            Some(true) => (theme::OK(), "模型在线"),
            Some(false) => (theme::DANGER(), "模型离线"),
            None => (theme::MUTED(), "模型…"),
        };
        status = status
            .child(format!("·"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(7.)).h(px(7.)).rounded_full().bg(dot))
                    .child(dot_text),
            )
            .child(if root_ok {
                "· 库根已配置".to_string()
            } else {
                "· ⚠ 库根未配置".to_string()
            });

        div()
            .flex()
            .items_center()
            .gap_4()
            .px_5()
            .py_3()
            .bg(theme::TOPBAR())
            .border_b_1()
            .border_color(theme::BORDER())
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(10.)).h(px(10.)).rounded_full().bg(theme::accent_gradient()))
                    .child(
                        div()
                            .font_weight(FontWeight::BOLD)
                            .text_size(px(16.0))
                            .child("FileSift"),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .rounded_full()
                    .bg(theme::SURFACE2())
                    .child(self.nav(View::Library, "文件库", cx))
                    .child(self.nav(View::Review, "审核队列", cx))
                    .child(self.nav(View::Log, "活动日志", cx))
                    .child(self.nav(View::Settings, "设置", cx)),
            )
            .child(status)
            // 沉浸式窗口控制：原生标题栏隐藏后自绘最小化/最大化/关闭。
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(
                        div()
                            .id("win-min")
                                                        .px_2()
                            .py(px(2.))
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(theme::MUTED())
                            .hover(|s| s.bg(theme::SURFACE2()).text_color(theme::TEXT()))
                            .child("─")
                            .on_click(cx.listener(|_, _, window, _| {
                                log::info!("winbtn: min (client)");
                                window.minimize_window();
                            }))
                    )
                    .child(
                        div()
                            .id("win-max")
                                                        .px_2()
                            .py(px(2.))
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(theme::MUTED())
                            .hover(|s| s.bg(theme::SURFACE2()).text_color(theme::TEXT()))
                            .child("☐")
                            .on_click(cx.listener(|_, _, window, _| {
                                winpatch::zoom_toggle(winpatch::hwnd());
                            }))
                    )
                    .child(
                        div()
                            .id("win-close")
                                                        .px_2()
                            .py(px(2.))
                            .rounded_full()
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .text_color(theme::MUTED())
                            .hover(|s| s.bg(theme::DANGER_SOFT()).text_color(theme::DANGER()))
                            .child("×")
                            .on_click(cx.listener(|_, _, window, _| {
                                log::info!("winbtn: close (client)");
                                window.remove_window();
                            }))
                    ),
            )    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.state.read(cx).view;
        // 惰性创建子视图（render 内单一路径：状态被外部改动时也能正确建视图）。
        match view {
            View::Library => {
                if self.library.is_none() {
                    self.library = Some(cx.new(|cx| views::library::LibraryView::new(self.state.clone(), cx)));
                }
            }
            View::Review => {
                if self.review.is_none() {
                    self.review = Some(cx.new(|cx| views::review::ReviewView::new(self.state.clone(), cx)));
                }
            }
            View::Log => {
                if self.log.is_none() {
                    self.log = Some(cx.new(|cx| views::log::LogView::new(self.state.clone(), cx)));
                }
            }
            View::Settings => {
                if self.settings.is_none() {
                    self.settings = Some(cx.new(|cx| views::settings::SettingsView::new(self.state.clone(), cx)));
                }
            }
        }
        let content: AnyElement = match view {
            View::Library => self
                .library
                .as_ref()
                .map(|v| div().w_full().child(v.clone()).into_any())
                .unwrap_or_else(|| gpui::Empty.into_any()),
            View::Review => self
                .review
                .as_ref()
                .map(|v| div().w_full().child(v.clone()).into_any())
                .unwrap_or_else(|| gpui::Empty.into_any()),
            View::Log => self
                .log
                .as_ref()
                .map(|v| div().w_full().child(v.clone()).into_any())
                .unwrap_or_else(|| gpui::Empty.into_any()),
            View::Settings => self
                .settings
                .as_ref()
                .map(|v| div().w_full().child(v.clone()).into_any())
                .unwrap_or_else(|| gpui::Empty.into_any()),
        };
        let off = self.scroll_off.get();
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::BG())
            .text_color(theme::TEXT())
            .child(self.topbar(cx))
            .child(
                div()
                    .id("main-scroll")
                    .flex_1()
                    .min_h(px(0.))
                    .overflow_y_hidden()
                    .on_scroll({
                        let off_cell = self.scroll_off.clone();
                        move |ev: &gpui::ScrollEvent, w: &mut gpui::Window, _| {
                            let delta: f32 = ev.delta.pixel_delta(w.line_height()).y.into();
                            let cur = off_cell.get();
                            // CONTENT_BOTTOM 由各视图根节点在 prepaint 时写入，坐标含当前偏移 cur
                            // 与底部内边距 20：真实可滚上限 = bottom - cur - 窗口高。
                            let bottom = f32::from_bits(CONTENT_BOTTOM.load(Ordering::Relaxed));
                            let window_h: f32 = w.bounds().size.height.into();
                            let max = (bottom - cur - window_h).max(0.0);
                            let next = (cur + delta).clamp(-max, 0.0);
                            if next != cur {
                                off_cell.set(next);
                                w.refresh();
                            }
                        }
                    })
                    .child(div().w_full().mt(px(off)).child(content)),
            )
    }
}

/// 沉浸式窗口控制补丁（gpui 0.3 Windows 后端的 window_control 命中测试不可用、
/// 未激活首击被激活吞噬）：子类化本窗口——
/// - 顶栏按钮区返回 HTCLIENT（阻止 gpui 错误 NC 命中），未激活首击吞掉原消息并重放一对（单次点击生效）；
/// - 顶栏空白区返回 HTCAPTION，交给系统原生拖拽/激活。
#[cfg(windows)]
mod winpatch {
    use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};

    static ACT_FIRST: AtomicBool = AtomicBool::new(false);
    static SWALLOW: AtomicBool = AtomicBool::new(false);
    static HWND: AtomicIsize = AtomicIsize::new(0);

    const WM_MOUSEACTIVATE: u32 = 0x21;
    const WM_NCHITTEST: u32 = 0x84;
    const WM_LBUTTONDOWN: u32 = 0x201;
    const WM_LBUTTONUP: u32 = 0x202;
    const HTCLIENT: isize = 1;
    const HTCAPTION: isize = 2;
    const TOPBAR_H: isize = 56;

    #[repr(C)]
    #[derive(Default)]
    pub struct Rect {
        l: i32,
        t: i32,
        r: i32,
        b: i32,
    }
    #[repr(C)]
    #[derive(Default)]
    pub struct Point {
        x: isize,
        y: isize,
    }
    type SubProc = unsafe extern "system" fn(isize, u32, isize, isize, isize, usize) -> isize;
    type EnumProc = unsafe extern "system" fn(isize, isize) -> bool;

    #[link(name = "comctl32")]
    unsafe extern "system" {
        fn SetWindowSubclass(hwnd: isize, proc: SubProc, id: usize, ref_data: isize) -> bool;
    }
    #[link(name = "user32")]
    unsafe extern "system" {
        fn DefSubclassProc(hwnd: isize, msg: u32, wp: isize, lp: isize, ref_data: isize) -> isize;
        fn PostMessageW(hwnd: isize, msg: u32, wp: isize, lp: isize) -> isize;
        fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> bool;
        fn ScreenToClient(hwnd: isize, pt: *mut Point) -> bool;
        fn GetClientRect(hwnd: isize, rect: *mut Rect) -> bool;
        fn EnumWindows(cb: EnumProc, lparam: isize) -> bool;
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
        fn GetClassNameW(hwnd: isize, buf: *mut u16, max: isize) -> isize;
        fn GetCurrentProcessId() -> u32;
        fn IsZoomed(hwnd: isize) -> i32;
        fn ShowWindowAsync(hwnd: isize, cmd: isize) -> i32;
    }

    unsafe extern "system" fn enum_cb(hwnd: isize, lparam: isize) -> bool {
        let mut cls = [0u16; 64];
        GetClassNameW(hwnd, cls.as_mut_ptr(), 64);
        let name = String::from_utf16_lossy(
            &cls[..cls.iter().position(|c| *c == 0).unwrap_or(64)],
        );
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        if name == "Zed::Window" && pid == GetCurrentProcessId() {
            *(lparam as *mut isize) = hwnd;
            return false;
        }
        true
    }

    pub fn find() -> isize {
        let mut out: isize = 0;
        unsafe { EnumWindows(enum_cb, &mut out as *mut isize as isize) };
        out
    }

    unsafe extern "system" fn proc(hwnd: isize, msg: u32, wp: isize, lp: isize, _ref: isize, _sup: usize) -> isize {
        unsafe fn chain(hwnd: isize, msg: u32, wp: isize, lp: isize, _ref: isize) -> isize {
            DefSubclassProc(hwnd, msg, wp, lp, _ref)
        }
        match msg {
            WM_MOUSEACTIVATE => {
                let hi = (lp as u32 >> 16) as u32;
                if hi == WM_LBUTTONDOWN {
                    ACT_FIRST.store(true, Ordering::Relaxed);
                }
                chain(hwnd, msg, wp, lp, _ref)
            }
            WM_NCHITTEST => {
                let mut pt = Point {
                    x: (lp as u32 as i16) as isize,
                    y: (lp as u32 >> 16) as u16 as i16 as isize,
                };
                unsafe { ScreenToClient(hwnd, &mut pt) };
                let y = pt.y;
                if y >= 0 && y < TOPBAR_H {
                    let mut r = Rect::default();
                    unsafe { GetClientRect(hwnd, &mut r) };
                    let x = pt.x;
                    let w = (r.r - r.l) as isize;
                    let in_btn = (x >= w - 159 && x <= w - 129)
                        || (x >= w - 117 && x <= w - 87)
                        || (x >= w - 68 && x <= w - 38);
                    return if in_btn { HTCLIENT } else { HTCAPTION };
                }
                chain(hwnd, msg, wp, lp, _ref)
            }
            0xA1 => {
                ACT_FIRST.store(false, Ordering::Relaxed);
                chain(hwnd, msg, wp, lp, _ref)
            }
            WM_LBUTTONDOWN => {
                if ACT_FIRST.swap(false, Ordering::Relaxed) {
                    SWALLOW.store(true, Ordering::Relaxed);
                    PostMessageW(hwnd, WM_LBUTTONDOWN, wp, lp);
                    PostMessageW(hwnd, WM_LBUTTONUP, wp, lp);
                    return 0;
                }
                chain(hwnd, msg, wp, lp, _ref)
            }
            WM_LBUTTONUP => {
                if SWALLOW.swap(false, Ordering::Relaxed) {
                    return 0;
                }
                chain(hwnd, msg, wp, lp, _ref)
            }
            _ => chain(hwnd, msg, wp, lp, _ref),
        }
    }


    /// 自测：强制走一次"未激活首击"重放路径（PostMessage 一对 down/up 到最小化按钮）。
    pub fn selftest_click(hwnd: isize) {
        unsafe {
            ACT_FIRST.store(true, Ordering::Relaxed);
            // 最小化按钮中心（客户端坐标）：右缘 144、顶栏中部 28
            let mut r = Rect::default();
            GetClientRect(hwnd, &mut r);
            let x = (r.r - r.l) as isize - 144;
            let lp = (x as u32 as u64) | ((28u32 as u64) << 16);
            PostMessageW(hwnd, WM_LBUTTONDOWN, 0, lp as isize);
            PostMessageW(hwnd, WM_LBUTTONUP, 0, lp as isize);
            log::info!("winpatch: selftest click posted at ({x},28)");
        }
    }

    /// 最大化/还原切换（gpui zoom_window 只最大化不还原）。
    pub fn zoom_toggle(hwnd: isize) {
        unsafe {
            if IsZoomed(hwnd) != 0 {
                ShowWindowAsync(hwnd, 9); // SW_RESTORE
            } else {
                ShowWindowAsync(hwnd, 3); // SW_MAXIMIZE
            }
        }
    }

    pub fn hwnd() -> isize {
        HWND.load(Ordering::Relaxed)
    }

    pub fn install(hwnd: isize) {
        HWND.store(hwnd, Ordering::Relaxed);
        unsafe { SetWindowSubclass(hwnd, proc, 0x5151, 0) };
    }
}

fn main() {
    init_logging();
    let (pipeline, config) = filesift_core::init();
    // 开机自启登记（HKCU Run 键）：保证监视收件箱常驻。
    autostart::apply(config.autostart);
    let pipeline = std::sync::Arc::new(pipeline);
    theme::set_dark(config.dark_mode);
    application().run(|cx: &mut App| {
        let state = cx.new(|_| AppState::new(pipeline, config));
        let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
        let state_for_selftest = state.clone();
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("FileSift".into()),
                    appears_transparent: true,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| Shell::new(state.clone(), cx)),
        )
        .detach_and_log_err(cx);
        cx.spawn(async move |cx| {
            let hwnd = cx
                .background_executor()
                .spawn(async move { winpatch::find() })
                .await;
            if hwnd != 0 {
                winpatch::install(hwnd);
                log::info!("winpatch: subclass installed hwnd={hwnd}");
                let args: Vec<String> = std::env::args().collect();
                if args.iter().any(|a| a == "--selftest") {
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    winpatch::selftest_click(hwnd);
                }
                if args.iter().any(|a| a == "--selftest-settings") {
                    cx.update(|cx| state_for_selftest.update(cx, |s, cx| {
                        s.view = View::Settings;
                        cx.notify();
                    }));
                    log::info!("selftest: view switched to Settings");
                }
            }
        })
        .detach();
        cx.activate(true);
    });
}

/// 简易文件日志：GUI 进程无控制台，写数据目录 filesift.log（沿用 Tauri 时期习惯）。
fn init_logging() {
    let dir = filesift_core::config::data_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let _ = std::fs::create_dir_all(&dir);
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("filesift.log"));
    if let Ok(file) = file {
        use log::{Level, LevelFilter, Log, Metadata, Record};
        struct FileLog(std::sync::Mutex<std::fs::File>);
        impl Log for FileLog {
            fn enabled(&self, _m: &Metadata) -> bool {
                true
            }
            fn log(&self, record: &Record) {
                use std::io::Write;
                let line = format!(
                    "[{}] {}:{} {}\n",
                    level_str(record.level()),
                    record.file().unwrap_or("?"),
                    record.line().unwrap_or(0),
                    record.args()
                );
                if let Ok(mut f) = self.0.lock() {
                    let _ = f.write_all(line.as_bytes());
                }
            }
            fn flush(&self) {}
        }
        fn level_str(l: Level) -> &'static str {
            match l {
                Level::Error => "ERROR",
                Level::Warn => "WARN",
                Level::Info => "INFO",
                Level::Debug => "DEBUG",
                Level::Trace => "TRACE",
            }
        }
        log::set_boxed_logger(Box::new(FileLog(std::sync::Mutex::new(file)))).ok();
        log::set_max_level(LevelFilter::Info);
    }
}

// （视图各自按需引入 SharedString。）

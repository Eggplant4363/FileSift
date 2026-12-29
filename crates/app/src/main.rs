//! FileSift GPUI 前端入口：窗口、顶栏（导航 + 管线状态）与视图切换。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod state;
mod theme;
mod text_input;
mod views;

use gpui::{
    AnyElement, App, Bounds, Context, Entity, FontWeight, Window, WindowBounds, WindowOptions,
    div, prelude::*, px, size,
};
use gpui_platform::application;
use state::{AppState, View, start_status_polling};

/// 主壳：顶栏 + 当前视图（子视图惰性创建后缓存）。
struct Shell {
    state: Entity<AppState>,
    library: Option<Entity<views::library::LibraryView>>,
    review: Option<Entity<views::review::ReviewView>>,
    log: Option<Entity<views::log::LogView>>,
    settings: Option<Entity<views::settings::SettingsView>>,
}

impl Shell {
    fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let st = state.clone();
        state.update(cx, |_, cx| start_status_polling(st, cx));
        let library = Some(cx.new(|cx| {
            views::library::LibraryView::new(state.clone(), cx)
        }));
        Self {
            state,
            library,
            review: None,
            log: None,
            settings: None,
        }
    }

    /// 切换视图（子视图首次进入时创建）。
    fn set_view(&mut self, v: View, cx: &mut Context<Self>) {
        self.state.update(cx, |s, _| s.view = v);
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
            .rounded_md()
            .cursor_pointer()
            .text_size(px(14.0))
            .when(active, |d| {
                d.bg(theme::ACCENT_WEAK)
                    .text_color(theme::ACCENT)
                    .font_weight(FontWeight::BOLD)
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
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(13.0))
            .text_color(theme::MUTED);
        status = status.child(div().flex_1());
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
                            .text_color(theme::ACCENT)
                            .child(format!("· 待审核 {}", c.review))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.set_view(View::Review, cx)
                            })),
                    );
                }
                if c.waiting_model > 0 {
                    status = status
                        .child(div().text_color(theme::WARN).child(format!("· 等模型 {}", c.waiting_model)));
                }
                if c.error > 0 {
                    status = status
                        .child(div().text_color(theme::DANGER).child(format!("· 错误 {}", c.error)));
                }
            }
            None => status = status.child("· 管线状态…"),
        }
        let (dot, dot_text) = match st.model_online {
            Some(true) => (theme::OK, "模型在线"),
            Some(false) => (theme::DANGER, "模型离线"),
            None => (theme::MUTED, "模型…"),
        };
        status = status
            .child(format!("·"))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(8.)).h(px(8.)).rounded_md().bg(dot))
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
            .px_4()
            .py_2()
            .bg(theme::PANEL)
            .border_b_1()
            .border_color(theme::BORDER)
            .child(
                div()
                    .font_weight(FontWeight::BOLD)
                    .text_size(px(17.0))
                    .child("🗂️ FileSift"),
            )
            .child(self.nav(View::Library, "文件库", cx))
            .child(self.nav(View::Review, "审核队列", cx))
            .child(self.nav(View::Log, "活动日志", cx))
            .child(self.nav(View::Settings, "设置", cx))
            .child(status)
    }
}

impl Render for Shell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let view = self.state.read(cx).view;
        let content: AnyElement = match view {
            View::Library => self
                .library
                .as_ref()
                .map(|v| div().size_full().child(v.clone()).into_any())
                .unwrap_or_else(|| gpui::Empty.into_any()),
            View::Review => self
                .review
                .as_ref()
                .map(|v| div().size_full().child(v.clone()).into_any())
                .unwrap_or_else(|| gpui::Empty.into_any()),
            View::Log => self
                .log
                .as_ref()
                .map(|v| div().size_full().child(v.clone()).into_any())
                .unwrap_or_else(|| gpui::Empty.into_any()),
            View::Settings => self
                .settings
                .as_ref()
                .map(|v| div().size_full().child(v.clone()).into_any())
                .unwrap_or_else(|| gpui::Empty.into_any()),
        };
        div()
            .flex()
            .flex_col()
            .size_full()
            .bg(theme::BG)
            .child(self.topbar(cx))
            .child(
                div()
                    .id("main-scroll")
                    .flex_1()
                    .overflow_y_scroll()
                    .child(content),
            )
    }
}

fn main() {
    init_logging();
    let (pipeline, config) = filesift_core::init();
    let pipeline = std::sync::Arc::new(pipeline);
    application().run(|cx: &mut App| {
        let state = cx.new(|_| AppState::new(pipeline, config));
        let bounds = Bounds::centered(None, size(px(1180.), px(760.)), cx);
        cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                titlebar: Some(gpui::TitlebarOptions {
                    title: Some("FileSift".into()),
                    appears_transparent: false,
                    traffic_light_position: None,
                }),
                ..Default::default()
            },
            move |_, cx| cx.new(|cx| Shell::new(state.clone(), cx)),
        )
        .detach_and_log_err(cx);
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

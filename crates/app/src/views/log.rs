//! 活动日志视图：移植旧前端 ActivityLog.svelte。
//!
//! 每 5 秒后台拉取一次内存活动日志（最近 200 条）；gpui 没有下拉框，
//! 级别过滤用一排小按钮实现（任务规格允许的行为差异）。

use std::time::Duration;

use filesift_core::activity::ActivityEvent;
use gpui::{Context, Entity, FontWeight, Render, Window, div, prelude::*, px};

use crate::state::AppState;
use crate::theme;

/// 级别过滤（对应旧前端 select 的 all/info/ok/warn/error）。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum LevelFilter {
    All,
    Info,
    Ok,
    Warn,
    Error,
}

/// 过滤按钮（文案与 Svelte 原版 option 一致）。
const FILTERS: [(LevelFilter, &str); 5] = [
    (LevelFilter::All, "全部级别"),
    (LevelFilter::Info, "信息"),
    (LevelFilter::Ok, "完成"),
    (LevelFilter::Warn, "注意"),
    (LevelFilter::Error, "错误"),
];

pub struct LogView {
    events: Vec<ActivityEvent>,
    error: String,
    loading: bool,
    filter: LevelFilter,
}

impl LogView {
    pub fn new(_state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let this = Self {
            events: Vec::new(),
            error: String::new(),
            loading: true,
            filter: LevelFilter::All,
        };
        this.start_polling(cx);
        this
    }

    /// 轮询：立即一次，之后每 5 秒后台拉取 list_activity(200)
    /// （对应 onMount 的 load + setInterval）。
    fn start_polling(&self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            loop {
                this.update(cx, |this, cx| {
                    this.loading = true;
                    this.error = String::new();
                    cx.notify();
                })
                .ok();
                let events = cx
                    .background_executor()
                    .spawn(async { filesift_core::commands::list_activity(Some(200)) })
                    .await;
                let alive = this.update(cx, |this, cx| {
                    this.events = events;
                    this.loading = false;
                    cx.notify();
                });
                if alive.is_err() {
                    break;
                }
                cx.background_executor().timer(Duration::from_secs(5)).await;
            }
        })
        .detach();
    }

    /// 刷新按钮：立即拉取一次（加载中按钮显示「加载中…」，对应 Svelte 的 disabled）。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.loading {
            return;
        }
        self.loading = true;
        self.error = String::new();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let events = cx
                .background_executor()
                .spawn(async { filesift_core::commands::list_activity(Some(200)) })
                .await;
            this.update(cx, |this, cx| {
                this.events = events;
                this.loading = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn set_filter(&mut self, filter: LevelFilter, cx: &mut Context<Self>) {
        self.filter = filter;
        cx.notify();
    }
}

impl Render for LogView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 级别过滤（对应 Svelte 的 shown derived：渲染时现滤）。
        let shown: Vec<&ActivityEvent> = self
            .events
            .iter()
            .filter(|e| match self.filter {
                LevelFilter::All => true,
                LevelFilter::Info => e.level == "info",
                LevelFilter::Ok => e.level == "ok",
                LevelFilter::Warn => e.level == "warn",
                LevelFilter::Error => e.level == "error",
            })
            .collect();

        // 容器：对应 .activity（max-width 960px、margin 24px auto、padding 0 16px）。
        let mut root = div()
            .flex()
            .flex_col()
            .max_w(px(960.))
            .mx_auto()
            .my_6()
            .px_4()
            .on_children_prepainted(crate::store_content_bottom);

        // 头部：标题 + 说明 + 级别过滤 + 刷新。
        let refresh_listener = cx.listener(|this, _, _, cx| this.refresh(cx));
        let mut head = div()
            .flex()
            .items_center()
            .gap_3()
            .mb_3()
            .child(
                div()
                    .text_size(px(17.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("活动日志"),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.5))
                    .text_color(theme::MUTED())
                    .child(
                        "内存日志（最近 500 条），重启清空；持久审计见「审核队列」页的管线台账。",
                    ),
            );

        // 级别过滤按钮（gpui 无下拉框，改为一排小按钮；active 高亮）。
        let mut filter_row = div().flex().gap_1();
        for (level, label) in FILTERS {
            let active = self.filter == level;
            let listener = cx.listener(move |this, _, _, cx| this.set_filter(level, cx));
            filter_row = filter_row.child(
                div()
                    .id(format!("log-filter-{:?}", level))
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .text_size(px(12.5))
                    .cursor_pointer()
                    .when(active, |d| {
                        d.bg(theme::ACCENT())
                            .text_color(theme::PANEL())
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .when(!active, |d| {
                        d.bg(theme::PANEL())
                            .border_1()
                            .border_color(theme::BORDER())
                            .text_color(theme::MUTED())
                            .hover(|s| s.text_color(theme::TEXT()))
                    })
                    .child(label)
                    .on_click(listener),
            );
        }
        head = head.child(filter_row).child(
            div()
                .id("log-refresh")
                .px_3p5()
                .py_1p5()
                .rounded_full()
                .border_1()
                .border_color(theme::BORDER())
                .bg(theme::PANEL())
                .text_size(px(14.))
                .cursor_pointer()
                .hover(|s| s.border_color(theme::ACCENT()).text_color(theme::ACCENT()))
                .child(if self.loading {
                    "加载中…"
                } else {
                    "刷新"
                })
                .on_click(refresh_listener),
        );
        root = root.child(head);

        // 错误横幅（对应 .error-banner.small；list_activity 不会失败，保留以对齐原版）。
        if !self.error.is_empty() {
            root = root.child(
                div()
                    .my_2()
                    .bg(theme::DANGER_SOFT())
                    .rounded(px(theme::RADIUS_SM))
                    .px_3()
                    .py_2()
                    .text_size(px(13.))
                    .text_color(theme::DANGER())
                    .child(self.error.clone()),
            );
        }

        // 日志列表：PANEL 底卡片，逐行 时间 + 级别徽章 + 来源 + 消息。
        let mut log = div()
            .bg(theme::PANEL())
            .border_1()
            .border_color(theme::BORDER())
            .rounded(px(theme::RADIUS))
            .overflow_hidden()
            .text_size(px(13.));
        if shown.is_empty() {
            log = log.child(
                div()
                    .py_7()
                    .px_3()
                    .text_center()
                    .text_color(theme::MUTED())
                    .child(if self.loading {
                        "加载中…"
                    } else {
                        "暂无活动——往收件箱放个文件试试。"
                    }),
            );
        } else {
            let last = shown.len() - 1;
            for (i, e) in shown.iter().enumerate() {
                let time = theme::format_time_seconds(e.ms);
                let label = theme::level_label(&e.level);
                let color = theme::level_color(&e.level);
                let source = e.source.clone();
                let message = e.message.clone();
                let mut row = div()
                    .flex()
                    .items_baseline()
                    .gap_2p5()
                    .px_3()
                    .py_1p5()
                    .hover(|s| s.bg(theme::ACCENT_WEAK()))
                    // 时间（MUTED 等宽感；gpui 无 tabular-nums，用 Consolas 近似）。
                    .child(
                        div()
                            .whitespace_nowrap()
                            .font_family("Consolas")
                            .text_color(theme::MUTED())
                            .child(time),
                    )
                    // 级别徽章：透明底 + 级别色 1px 边框的药丸。
                    .child(
                        div()
                            .px_2()
                            .rounded(px(10.))
                            .border_1()
                            .border_color(color)
                            .text_color(color)
                            .text_size(px(12.))
                            .whitespace_nowrap()
                            .child(label),
                    )
                    .child(
                        div()
                            .min_w(px(32.))
                            .whitespace_nowrap()
                            .text_color(theme::MUTED())
                            .child(source),
                    )
                    // 消息：弹性、可换行。
                    .child(div().flex_1().min_w_0().child(message));
                if i < last {
                    row = row.border_b_1().border_color(theme::BORDER());
                }
                log = log.child(row);
            }
        }
        root = root.child(log);
        root
    }
}

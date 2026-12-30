//! 共享应用状态：管线句柄、配置、视图切换、顶栏轮询数据。
//!
//! 各视图以 [`Entity<AppState>`] 共享读取；编辑类状态（设置草稿、审核编辑）
//! 留在各自视图内部，避免轮询刷新冲掉用户输入。

use std::sync::Arc;
use std::time::Duration;

use filesift_core::{Pipeline, config::AppConfig, store::LedgerCounts};
use gpui::Entity;

/// 主界面视图（对应旧前端 app.view）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum View {
    Library,
    Review,
    Log,
    Settings,
}

pub struct AppState {
    pub pipeline: Arc<Pipeline>,
    pub config: AppConfig,
    pub config_error: Option<String>,
    pub view: View,
    /// 顶栏管线统计（5 秒轮询）。
    pub counts: Option<LedgerCounts>,
    /// 本地模型在线状态：None = 尚未探测。
    pub model_online: Option<bool>,
}

impl AppState {
    pub fn new(pipeline: Arc<Pipeline>, config: AppConfig) -> Self {
        Self {
            pipeline,
            config,
            config_error: None,
            view: View::Library,
            counts: None,
            model_online: None,
        }
    }

    /// 顶栏轮询：管线统计 + 模型在线探测（均为阻塞调用，由调用方放到后台执行）。
    ///
    /// 失败时保留旧值（状态栏不打断操作），与旧前端 loadStatus 一致。
    pub fn poll_status(
        &mut self,
        counts: Result<LedgerCounts, String>,
        model_online: bool,
    ) {
        if let Ok(c) = counts {
            self.counts = Some(c);
        }
        self.model_online = Some(model_online);
    }
}

/// 启动顶栏轮询任务：立即一次，之后每 5 秒取一次管线统计与模型在线状态。
///
/// 阻塞调用（SQLite / HTTP 探测）全部放到后台执行器；失败保留旧值。
pub fn start_status_polling(state: Entity<AppState>, cx: &mut gpui::Context<AppState>) {
    cx.spawn(async move |_weak, cx| {
        loop {
            let (pipeline, endpoint, api_key) = cx.update(|cx| {
                state.update(cx, |s, _| {
                    (
                        s.pipeline.clone(),
                        s.config.model.endpoint.clone(),
                        s.config.model.api_key.clone(),
                    )
                })
            });
            let counts = cx
                .background_executor()
                .spawn(async move { filesift_core::commands::pipeline_status(&pipeline) })
                .await;
            let online = cx
                .background_executor()
                .spawn(async move {
                    filesift_core::classifier::check_online(&endpoint, &api_key)
                })
                .await;
            // 必须显式 notify：否则 AppState 不发出通知，顶栏（Shell 观察此实体）
            // 与任何订阅者都不会刷新（计数/模型在线长期陈旧）。
            cx.update(|cx| {
                state.update(cx, |s, cx| {
                    s.poll_status(counts, online);
                    cx.notify();
                })
            });
            cx.background_executor()
                .timer(Duration::from_secs(5))
                .await;
        }
    })
    .detach();
}

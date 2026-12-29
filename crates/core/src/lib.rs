//! FileSift 核心：台账、分类管线、配置、内容提取与 OpenViking 集成。
//!
//! 前端（GPUI 应用）调用 [`init`] 启动管线，用返回的 [`Pipeline`] 驱动界面；
//! 命令面在 [`commands`]，全部为普通同步函数（阻塞操作由前端放入后台任务）。

pub mod activity;
pub mod classifier;
pub mod commands;
pub mod config;
pub mod extractor;
pub mod filer;
pub mod folderguide;
pub mod libindex;
pub mod openviking;
pub mod queue;
pub mod rules;
pub mod store;
pub mod watcher;

use std::sync::mpsc::Sender;
use std::sync::Arc;

/// 管线运行态：台账 + 工作线程控制通道 + 运行配置。
pub struct Pipeline {
    pub store: Arc<store::Store>,
    pub tx_cmd: Sender<watcher::PipelineCmd>,
    /// 运行配置（保存配置时同步；check_model 等命令读取）。
    pub cfg: std::sync::Mutex<config::AppConfig>,
    /// 全库索引任务状态（设置页命令与索引线程共享）。
    pub index: Arc<libindex::Shared>,
}

/// 启动管线：打开台账、加载配置、拉起工作线程与收件箱监视。
///
/// 返回（管线句柄、生效配置）。台账打开失败降级为内存台账、配置加载失败
/// 降级为默认配置（均记录日志，不中断启动）。
pub fn init() -> (Pipeline, config::AppConfig) {
    let db_path = config::data_dir()
        .map(|d| d.join("filesift.db"))
        .unwrap_or_else(|_| std::path::PathBuf::from("filesift.db"));
    let store = match store::Store::open(&db_path) {
        Ok(s) => Arc::new(s),
        Err(e) => {
            log::error!("台账数据库打开失败，降级为内存台账: {e}");
            Arc::new(
                store::Store::open_in_memory().expect("内存台账初始化失败"),
            )
        }
    };
    let cfg = config::load().unwrap_or_else(|e| {
        log::error!("配置加载失败，管线以默认配置启动: {e}");
        config::AppConfig::default()
    });
    let handle = watcher::spawn_worker(Arc::clone(&store), cfg.clone());
    let enabled_inboxes = cfg.inbox_folders.iter().filter(|i| i.enabled).count();
    activity::record(
        "info",
        "启动",
        &format!("FileSift 启动：监视 {enabled_inboxes} 个收件箱"),
    );
    (
        Pipeline {
            store,
            tx_cmd: handle.tx_cmd,
            cfg: std::sync::Mutex::new(cfg.clone()),
            index: Arc::new(libindex::Shared::new()),
        },
        cfg,
    )
}
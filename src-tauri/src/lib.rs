mod activity;
mod classifier;
mod commands;
mod config;
mod extractor;
mod filer;
mod libindex;
mod openviking;
mod queue;
mod rules;
mod store;
mod watcher;

use std::sync::mpsc::Sender;
use std::sync::Arc;

use tauri::Manager;

/// 管线运行态（Tauri managed）：台账 + 工作线程控制通道 + 运行配置。
pub struct Pipeline {
    pub store: Arc<store::Store>,
    pub tx_cmd: Sender<watcher::PipelineCmd>,
    /// 运行配置（保存配置时同步；check_model 等命令读取）。
    pub cfg: std::sync::Mutex<config::AppConfig>,
    /// 全库索引任务状态（设置页命令与索引线程共享）。
    pub index: Arc<libindex::Shared>,
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_log::Builder::new()
                // INFO 起步：notify 等依赖的 TRACE 噪音太大，业务日志均为 INFO。
                .level(log::LevelFilter::Info)
                .target(tauri_plugin_log::Target::new(
                    tauri_plugin_log::TargetKind::LogDir {
                        file_name: Some("filesift.log".to_string()),
                    },
                ))
                .target(tauri_plugin_log::Target::new(tauri_plugin_log::TargetKind::Stderr))
                .build(),
        )
        .setup(|app| {
            // 台账：优先应用数据目录；失败降级为内存台账（记录日志，不中断启动）。
            let db_path = app
                .path()
                .app_data_dir()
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

            // 管线工作线程 + 收件箱监视（配置加载失败降级为默认配置）。
            let cfg = config::load(app.handle()).unwrap_or_else(|e| {
                log::error!("配置加载失败，管线以默认配置启动: {e}");
                config::AppConfig::default()
            });
            let handle = watcher::spawn_worker(
                Arc::clone(&store),
                cfg.clone(),
                config::config_file_path(app.handle()).ok(),
            );
            let enabled_inboxes = cfg.inbox_folders.iter().filter(|i| i.enabled).count();
            app.manage(Pipeline {
                store,
                tx_cmd: handle.tx_cmd,
                cfg: std::sync::Mutex::new(cfg),
                index: Arc::new(libindex::Shared::new()),
            });
            activity::record(
                "info",
                "启动",
                &format!("FileSift 启动：监视 {enabled_inboxes} 个收件箱"),
            );
            // 工作线程句柄随 setup 结束丢弃（detached，进程退出时回收）。
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::save_config,
            commands::list_folder,
            commands::read_text_preview,
            commands::pipeline_status,
            commands::recent_records,
            commands::list_review_queue,
            commands::approve_review,
            commands::reject_review,
            commands::undo_archive,
            commands::check_model,
            commands::get_api_key,
            commands::test_model,
            commands::get_openviking_api_key,
            commands::test_openviking,
            commands::list_activity,
            commands::libindex_start,
            commands::libindex_cancel,
            commands::libindex_status
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}

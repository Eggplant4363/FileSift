//! 收件箱监视：notify 事件 → 收件箱过滤 → 送入串行队列。
//!
//! 过滤规则（设计文档 ①）：非递归收件箱只看根目录直接子项；跳过隐藏/临时
//! 文件（Office 锁文件、未完成下载等）；扩展名白名单为空表示不限制。
//! 大小过滤在队列处理时做（事件触发时文件可能还没写完）。

use std::path::{Path, PathBuf};
use std::sync::mpsc::{Sender, channel};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use notify::{Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use crate::config::{AppConfig, InboxFolder};
use crate::queue::process_item;
use crate::store::Store;

/// 一个待处理的新发现文件。
#[derive(Debug, Clone)]
pub struct Detected {
    pub path: String,
    pub inbox: String,
}

/// 管线工作线程的控制命令。
#[derive(Debug)]
pub enum PipelineCmd {
    /// 热更新完整配置（重建 watcher + 更新模型/类目等运行参数）。
    Reconfigure(AppConfig),
    /// 退出工作线程。
    Shutdown,
}

/// 管线句柄：控制通道 + 工作线程句柄（当前 detached，随进程退出回收；
/// 句柄保留用于将来的优雅退出）。
pub struct PipelineHandle {
    pub tx_cmd: Sender<PipelineCmd>,
    #[allow(dead_code)]
    pub join: JoinHandle<()>,
}

/// 跳过的文件名前缀（Office 临时锁文件、隐藏文件）。
const SKIP_PREFIXES: &[&str] = &["~$", "."];
/// 跳过的文件名后缀（未完成下载）。
const SKIP_SUFFIXES: &[&str] = &[
    ".tmp",
    ".temp",
    ".crdownload",
    ".part",
    ".!ut",
    ".downloading",
];

/// 单个文件是否应被检测（纯函数，便于测试）。
pub fn should_detect(path: &Path, inbox_root: &Path, inbox: &InboxFolder) -> bool {
    let Ok(rel) = path.strip_prefix(inbox_root) else {
        return false;
    };
    if !inbox.recursive && rel.components().count() != 1 {
        return false; // 非递归：只看根目录直接子项
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    if SKIP_PREFIXES.iter().any(|p| name.starts_with(p)) {
        return false;
    }
    let lower = name.to_ascii_lowercase();
    if SKIP_SUFFIXES.iter().any(|s| lower.ends_with(s)) {
        return false;
    }
    if !inbox.extensions.is_empty() {
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().into_owned())
            .unwrap_or_default();
        if !inbox
            .extensions
            .iter()
            .any(|e| e.eq_ignore_ascii_case(&ext))
        {
            return false;
        }
    }
    true
}

/// 核心过滤（不依赖 notify 类型，便于测试）：从事件路径产出待检测项。
pub fn filter_paths(
    paths: &[PathBuf],
    is_create_or_modify: bool,
    inboxes: &[InboxFolder],
) -> Vec<Detected> {
    let mut out = Vec::new();
    if !is_create_or_modify {
        return out;
    }
    for path in paths {
        for inbox in inboxes.iter().filter(|i| i.enabled && !i.path.trim().is_empty()) {
            if should_detect(path, Path::new(&inbox.path), inbox) {
                out.push(Detected {
                    path: path.to_string_lossy().into_owned(),
                    inbox: inbox.path.clone(),
                });
                break; // 一个文件只归属一个收件箱（先匹配者胜）
            }
        }
    }
    out
}

/// 扫描单个 notify 事件，产出待检测文件。
///
/// v0.1 只处理创建/修改事件；重命名移入等场景后续版本再补。
pub fn scan_event(event: &Event, inboxes: &[InboxFolder]) -> Vec<Detected> {
    let is_cm = matches!(event.kind, EventKind::Create(_) | EventKind::Modify(_));
    filter_paths(&event.paths, is_cm, inboxes)
}

/// 递归枚举 root 下的文件（每层排序保证入队顺序稳定；不可读目录跳过）。
fn walk_files(root: &Path, recursive: bool) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut files: Vec<PathBuf> = Vec::new();
        let mut dirs: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let Ok(ft) = entry.file_type() else { continue };
            let path = entry.path();
            if ft.is_dir() {
                dirs.push(path);
            } else if ft.is_file() {
                files.push(path);
            }
        }
        files.sort();
        out.extend(files);
        if recursive {
            stack.extend(dirs);
        }
    }
    out
}

/// 扫描收件箱已有文件（scan_existing 开关）：按规则过滤 + 跳过台账已有路径，
/// 送入检测队列。返回入队数量。监视启动与配置保存后的监视重建时调用。
pub fn scan_existing(store: &Store, cfg: &AppConfig, tx: &Sender<Detected>) -> usize {
    let mut count = 0;
    for inbox in cfg.inbox_folders.iter().filter(|i| i.enabled && !i.path.trim().is_empty()) {
        let root = Path::new(&inbox.path);
        if !root.is_dir() {
            continue;
        }
        for path in walk_files(root, inbox.recursive) {
            if !should_detect(&path, root, inbox) {
                continue;
            }
            let path_str = path.to_string_lossy().into_owned();
            if store.path_exists(&path_str).unwrap_or(false) {
                continue; // 台账已有记录（已归档/审核中/等待模型），不再入队。
            }
            if tx
                .send(Detected {
                    path: path_str,
                    inbox: inbox.path.clone(),
                })
                .is_err()
            {
                return count;
            }
            count += 1;
        }
    }
    count
}

/// 创建 notify watcher 并登记所有启用且存在的收件箱目录。
fn spawn_watcher(inboxes: &[InboxFolder], tx: Sender<Detected>) -> Result<RecommendedWatcher, String> {
    let snapshot = inboxes.to_vec();
    let mut watcher = notify::recommended_watcher(move |res: notify::Result<Event>| {
        match res {
            Ok(event) => {
                for det in scan_event(&event, &snapshot) {
                    // 目录事件也会进来，只送真实文件。
                    if Path::new(&det.path).is_file() {
                        if let Err(e) = tx.send(det) {
                            log::warn!("发送检测事件失败: {e}");
                        }
                    }
                }
            }
            Err(e) => log::warn!("notify 事件错误: {e}"),
        }
    })
    .map_err(|e| format!("创建 watcher 失败: {e}"))?;

    for inbox in inboxes
        .iter()
        .filter(|i| i.enabled && !i.path.trim().is_empty())
    {
        let root = Path::new(&inbox.path);
        if !root.is_dir() {
            log::warn!("收件箱目录不存在，跳过监视: {}", inbox.path);
            continue;
        }
        let mode = if inbox.recursive {
            RecursiveMode::Recursive
        } else {
            RecursiveMode::NonRecursive
        };
        match watcher.watch(root, mode) {
            Ok(()) => log::info!(
                "监视收件箱: {} (recursive={})",
                inbox.path,
                inbox.recursive
            ),
            Err(e) => log::warn!("监视收件箱失败 {}: {e}", inbox.path),
        }
    }
    Ok(watcher)
}

/// 启动管线工作线程：串行处理检测到的文件，支持配置热更新与模型空闲重试。
pub fn spawn_worker(store: Arc<Store>, cfg: AppConfig, config_path: Option<PathBuf>) -> PipelineHandle {
    let (tx_detected, rx_detected) = channel::<Detected>();
    let (tx_cmd, rx_cmd) = channel::<PipelineCmd>();

    let join = std::thread::Builder::new()
        .name("filesift-pipeline".to_string())
        .spawn(move || {
            let mut cfg = cfg;
            // watcher 回调持有发送端克隆；重建 watcher 时再克隆一份。
            let mut watcher = match spawn_watcher(&cfg.inbox_folders, tx_detected.clone()) {
                Ok(w) => Some(w),
                Err(e) => {
                    log::error!("{e}");
                    None
                }
            };
            // 扫描收件箱已有文件（开关开启时）：启动即把存量文件入队。
            if cfg.scan_existing {
                let n = scan_existing(&store, &cfg, &tx_detected);
                if n > 0 {
                    crate::activity::record("info", "监视", &format!("扫描已有文件: {n} 个入队"));
                }
            }
            // 上次模型重试时间（启动后先等一个周期，避免抢占首屏处理）。
            let mut last_model_retry = Instant::now();
            loop {
                // 优先排空检测队列（200ms 时间片），再处理控制命令。
                let mut idle = false;
                while !idle {
                    match rx_detected.recv_timeout(Duration::from_millis(200)) {
                        Ok(item) => process_item(&item, &mut cfg, &store, config_path.as_deref()),
                        Err(std::sync::mpsc::RecvTimeoutError::Timeout) => idle = true,
                        Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => return,
                    }
                }
                match rx_cmd.try_recv() {
                    Ok(PipelineCmd::Reconfigure(new)) => {
                        crate::activity::record(
                            "info",
                            "设置",
                            &format!(
                                "管线重配置: 收件箱 {} 个, 库根 '{}'",
                                new.inbox_folders.len(),
                                new.library_root
                            ),
                        );
                        cfg = new;
                        // 先显式停止旧监视，再重建。
                        drop(watcher.take());
                        watcher = match spawn_watcher(&cfg.inbox_folders, tx_detected.clone()) {
                            Ok(w) => Some(w),
                            Err(e) => {
                                log::error!("{e}");
                                None
                            }
                        };
                        log::info!("watcher 重建完成: active={}", watcher.is_some());
                        // 配置保存后重扫已有文件（台账去重；开关开启时）。
                        if cfg.scan_existing {
                            let n = scan_existing(&store, &cfg, &tx_detected);
                            if n > 0 {
                                crate::activity::record(
                                    "info",
                                    "监视",
                                    &format!("重配置后扫描已有文件: {n} 个入队"),
                                );
                            }
                        }
                    }
                    Ok(PipelineCmd::Shutdown) => {
                        log::info!("管线工作线程退出");
                        return;
                    }
                    Err(_) => {}
                }
                // 空闲时的模型重试：模型恢复后自动补分类 waiting_model 的文件。
                if last_model_retry.elapsed() >= crate::queue::MODEL_RETRY_INTERVAL {
                    last_model_retry = Instant::now();
                    crate::queue::retry_waiting_model(&store, &mut cfg, config_path.as_deref());
                }
            }
        })
        .expect("管线工作线程启动失败");

    PipelineHandle { tx_cmd, join }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Store;
    use tempfile::TempDir;

    fn inbox(path: &str) -> InboxFolder {
        InboxFolder {
            path: path.to_string(),
            enabled: true,
            recursive: false,
            extensions: Vec::new(),
            min_size: 0,
            max_size: 0,
        }
    }

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    #[test]
    fn detects_direct_child_of_enabled_inbox() {
        let inboxes = vec![inbox(r"D:\Inbox")];
        let out = filter_paths(&[p(r"D:\Inbox\report.pdf")], true, &inboxes);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].path, r"D:\Inbox\report.pdf");
        assert_eq!(out[0].inbox, r"D:\Inbox");
    }

    #[test]
    fn ignores_disabled_inbox() {
        let mut ib = inbox(r"D:\Inbox");
        ib.enabled = false;
        let out = filter_paths(&[p(r"D:\Inbox\a.txt")], true, &[ib]);
        assert!(out.is_empty());
    }

    #[test]
    fn non_recursive_skips_subdirectory_files() {
        let inboxes = vec![inbox(r"D:\Inbox")];
        let out = filter_paths(&[p(r"D:\Inbox\sub\a.txt")], true, &inboxes);
        assert!(out.is_empty());
    }

    #[test]
    fn recursive_includes_subdirectory_files() {
        let mut ib = inbox(r"D:\Inbox");
        ib.recursive = true;
        let out = filter_paths(&[p(r"D:\Inbox\sub\a.txt")], true, &[ib]);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn skips_temp_and_hidden_files() {
        let inboxes = vec![inbox(r"D:\Inbox")];
        let names = [
            r"D:\Inbox\~$lock.docx",
            r"D:\Inbox\notes.tmp",
            r"D:\Inbox\movie.crdownload",
            r"D:\Inbox\file.part",
            r"D:\Inbox\.hidden",
            r"D:\Inbox\x.!ut",
        ];
        let paths: Vec<PathBuf> = names.iter().map(|s| p(s)).collect();
        assert!(filter_paths(&paths, true, &inboxes).is_empty());
    }

    #[test]
    fn extension_whitelist_filters_case_insensitively() {
        let mut ib = inbox(r"D:\Inbox");
        ib.extensions = vec!["txt".to_string(), "md".to_string()];
        let paths = vec![
            p(r"D:\Inbox\a.txt"),
            p(r"D:\Inbox\B.MD"),
            p(r"D:\Inbox\c.exe"),
            p(r"D:\Inbox\noext"),
        ];
        let out = filter_paths(&paths, true, &[ib]);
        let names: Vec<&str> = out.iter().map(|d| d.path.as_str()).collect();
        assert_eq!(names, vec![r"D:\Inbox\a.txt", r"D:\Inbox\B.MD"]);
    }

    #[test]
    fn first_matching_inbox_wins() {
        let inboxes = vec![inbox(r"D:\Inbox"), inbox(r"D:\Inbox")];
        let out = filter_paths(&[p(r"D:\Inbox\a.txt")], true, &inboxes);
        assert_eq!(out.len(), 1);
    }

    #[test]
    fn files_outside_inbox_are_ignored() {
        let inboxes = vec![inbox(r"D:\Inbox")];
        let out = filter_paths(&[p(r"D:\Other\a.txt")], true, &inboxes);
        assert!(out.is_empty());
    }

    #[test]
    fn non_create_modify_events_are_ignored() {
        let inboxes = vec![inbox(r"D:\Inbox")];
        let out = filter_paths(&[p(r"D:\Inbox\a.txt")], false, &inboxes);
        assert!(out.is_empty());
    }

    #[test]
    fn empty_inbox_paths_are_skipped() {
        let inboxes = vec![inbox("")];
        let out = filter_paths(&[p(r"D:\Inbox\a.txt")], true, &inboxes);
        assert!(out.is_empty());
    }

    #[test]
    fn scan_existing_enqueues_filtered_files() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        std::fs::write(root.join("b.md"), "b").unwrap();
        std::fs::write(root.join("~$lock.docx"), "x").unwrap(); // 跳过：锁文件
        std::fs::write(root.join("c.tmp"), "x").unwrap(); // 跳过：临时文件
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("d.txt"), "d").unwrap(); // 非递归：跳过
        let store = Store::open_in_memory().unwrap();
        let (tx, rx) = channel::<Detected>();
        let mut cfg = AppConfig::default();
        cfg.inbox_folders = vec![inbox(&root.to_string_lossy())];
        let n = scan_existing(&store, &cfg, &tx);
        assert_eq!(n, 2); // 只有 a.txt 和 b.md
        let mut got: Vec<String> = rx.try_iter().map(|d| d.path).collect();
        got.sort();
        assert_eq!(
            got,
            vec![
                root.join("a.txt").to_string_lossy().into_owned(),
                root.join("b.md").to_string_lossy().into_owned(),
            ]
        );
    }

    #[test]
    fn scan_existing_recursive_and_dedup() {
        let dir = TempDir::new().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::fs::write(root.join("sub").join("d.txt"), "d").unwrap();
        std::fs::write(root.join("a.txt"), "a").unwrap();
        let store = Store::open_in_memory().unwrap();
        // a.txt 已在台账 → 去重跳过。
        store
            .insert_new(&root.join("a.txt").to_string_lossy(), "", "h", "txt", 1)
            .unwrap();
        let (tx, rx) = channel::<Detected>();
        let mut ib = inbox(&root.to_string_lossy());
        ib.recursive = true;
        let mut cfg = AppConfig::default();
        cfg.inbox_folders = vec![ib];
        let n = scan_existing(&store, &cfg, &tx);
        assert_eq!(n, 1); // 只剩 sub/d.txt
        let got: Vec<String> = rx.try_iter().map(|d| d.path).collect();
        assert_eq!(
            got,
            vec![root.join("sub").join("d.txt").to_string_lossy().into_owned()]
        );
    }
}

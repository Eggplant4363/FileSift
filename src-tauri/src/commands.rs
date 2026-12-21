//! 暴露给前端的 Tauri 命令（M1：配置 + 浏览 + 预览；M3：审核/撤销/模型探测）。

use std::fs;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::activity;
use crate::classifier;
use crate::config::{self, AppConfig};
use crate::filer;
use crate::libindex;
use crate::queue;
use crate::store::{ClassifyFields, LedgerRecord, STATUS_ARCHIVED, STATUS_REVIEW, Store};
use crate::watcher::PipelineCmd;
use crate::Pipeline;

#[tauri::command]
pub fn get_config(app: tauri::AppHandle) -> Result<AppConfig, String> {
    let cfg = config::load(&app)?;
    log::info!(
        "加载配置: 收件箱 {} 个, 库根 '{}'",
        cfg.inbox_folders.len(),
        cfg.library_root
    );
    Ok(cfg)
}

#[tauri::command]
pub fn save_config(
    app: tauri::AppHandle,
    pipeline: tauri::State<'_, Pipeline>,
    config: AppConfig,
) -> Result<(), String> {
    config::validate(&config)?;
    config::save(&app, &config)?;
    activity::record(
        "info",
        "设置",
        &format!(
            "保存配置: 库根 '{}', 收件箱 {} 个, 自动归档阈值 {:.2}, API key {}",
            config.library_root,
            config.inbox_folders.len(),
            config.model.auto_threshold,
            if config.model.api_key.trim().is_empty() {
                "未设置"
            } else {
                "已设置（凭据管理器）"
            }
        ),
    );
    // 更新管线运行配置并热更新 watcher（失败不阻塞保存，仅记录）。
    if let Ok(mut guard) = pipeline.cfg.lock() {
        *guard = config.clone();
    }
    if let Err(e) = pipeline.tx_cmd.send(PipelineCmd::Reconfigure(config.clone())) {
        log::warn!("管线重配置命令发送失败: {e}");
    }
    Ok(())
}

/// 管线处理统计（前端状态栏轮询）。
#[tauri::command]
pub fn pipeline_status(
    pipeline: tauri::State<'_, Pipeline>,
) -> Result<crate::store::LedgerCounts, String> {
    pipeline.store.counts()
}

/// 最近的台账记录（前端台账视图）。
#[tauri::command]
pub fn recent_records(
    pipeline: tauri::State<'_, Pipeline>,
    limit: Option<usize>,
) -> Result<Vec<LedgerRecord>, String> {
    pipeline.store.recent(limit.unwrap_or(50))
}

/// 审核队列：待审核记录（低置信度，文件留在收件箱）。
#[tauri::command]
pub fn list_review_queue(
    pipeline: tauri::State<'_, Pipeline>,
    limit: Option<usize>,
) -> Result<Vec<LedgerRecord>, String> {
    pipeline.store.list_by_status(STATUS_REVIEW, limit.unwrap_or(50))
}

/// 审核采纳时的目录决策（纯函数，便于测试）。
///
/// 返回（目的目录、是否新建、是否写类目配置）：目录已在类目树中原样使用；
/// 否则 sanitize 校验后新建。自由目录模式（类目树为空）新建目录不写配置，
/// 由归档在库根下直接创建。
fn resolve_review_folder(
    categories: &[config::Category],
    wanted: &str,
) -> Result<(String, bool, bool), String> {
    if config::category_exists(categories, wanted) {
        return Ok((wanted.to_string(), false, false));
    }
    let sanitized = config::sanitize_category_path(wanted).ok_or_else(|| {
        format!("类目路径不合法（最多两级，不含 \\ / : * ? \" < > |）: {wanted}")
    })?;
    Ok((sanitized, true, !categories.is_empty()))
}

/// 采纳审核建议：按台账中的建议归档，可覆写类目与文件名。
///
/// 类目不存在时视为模型的新类目建议：sanitize 校验后创建；类目树模式
/// 持久化并热更新工作线程，自由目录模式（树为空）只建磁盘目录。
#[tauri::command]
pub fn approve_review(
    app: tauri::AppHandle,
    pipeline: tauri::State<'_, Pipeline>,
    id: i64,
    category: Option<String>,
    new_name: Option<String>,
    tags: Option<Vec<String>>,
) -> Result<String, String> {
    let rec = pipeline
        .store
        .get(id)?
        .ok_or_else(|| format!("台账记录不存在: id={id}"))?;
    if rec.status != STATUS_REVIEW {
        return Err(format!("记录不在审核队列（当前状态: {}）", rec.status));
    }
    let wanted = category
        .filter(|c| !c.trim().is_empty())
        .unwrap_or(rec.category.clone());
    let (cfg, folder) = {
        let mut guard = pipeline
            .cfg
            .lock()
            .map_err(|e| format!("配置锁竞争: {e}"))?;
        let (folder, created, persist) = resolve_review_folder(&guard.categories, &wanted)?;
        if created && persist {
            config::ensure_category_path(&mut guard.categories, &folder);
        }
        let snapshot = guard.clone();
        if created {
            if persist {
                // 锁外持久化 + 热更新工作线程（新类目进入后续分类的提示词）。
                config::save_cfg(&config::config_file_path(&app)?, &snapshot)?;
                activity::record(
                    "info",
                    "审核",
                    &format!("新建类目: {folder}（审核采纳 {}）", rec.source_name),
                );
                let _ = pipeline
                    .tx_cmd
                    .send(PipelineCmd::Reconfigure(snapshot.clone()));
            } else {
                // 自由目录模式：不写类目配置，目录由归档在库根下直接创建。
                activity::record(
                    "info",
                    "审核",
                    &format!("新建目录: {folder}（审核采纳 {}）", rec.source_name),
                );
            }
        }
        (snapshot, folder)
    };
    let category = folder;
    let dest_dir = queue::category_dir(&cfg.library_root, &category)?;
    let target = filer::resolve_target_name(
        new_name.as_deref().or(rec.new_name.as_deref()),
        &rec.source_name,
        &rec.ext,
    );
    let dest = filer::archive_file(
        Path::new(&rec.source_path),
        Path::new(&dest_dir),
        &target,
    )?;
    let tags = normalize_tags(tags.as_ref(), &rec.tags);
    let fields = ClassifyFields {
        category: &category,
        tags: &tags,
        new_name: Some(&target),
        summary: &rec.summary,
        confidence: rec.confidence,
        reason: &rec.reason,
    };
    pipeline.store.mark_archived(id, &fields, &dest.to_string_lossy())?;
    activity::record(
        "ok",
        "审核",
        &format!("审核采纳: {} → {}", rec.source_name, dest.display()),
    );
    Ok(dest.to_string_lossy().into_owned())
}

/// 标签覆写规则：None = 沿用台账建议标签；Some(空) = 用户清空；
/// Some(列表) = 去空白、去重、截断到 8 个（与分类器输出规则一致）。
fn normalize_tags(override_tags: Option<&Vec<String>>, fallback: &[String]) -> Vec<String> {
    match override_tags {
        None => fallback.to_vec(),
        Some(list) => {
            let mut out: Vec<String> = Vec::new();
            for t in list {
                let t = t.trim();
                if t.is_empty() || out.iter().any(|e| e == t) {
                    continue;
                }
                out.push(t.to_string());
                if out.len() >= 8 {
                    break;
                }
            }
            out
        }
    }
}

/// 留在收件箱：不移动文件，标记为 kept。
#[tauri::command]
pub fn reject_review(pipeline: tauri::State<'_, Pipeline>, id: i64) -> Result<(), String> {
    let rec = pipeline
        .store
        .get(id)?
        .ok_or_else(|| format!("台账记录不存在: id={id}"))?;
    if rec.status != STATUS_REVIEW {
        return Err(format!("记录不在审核队列（当前状态: {}）", rec.status));
    }
    pipeline.store.mark_kept(id)?;
    activity::record("info", "审核", &format!("留在收件箱: {}", rec.source_name));
    Ok(())
}

/// 审核删除文件（纯逻辑，便于测试）：收件箱文件移入回收站，台账标记已删除。
/// 返回文件名（活动日志归属用）。文件已不存在（用户手动删过）时仅更新台账。
fn delete_review_record(store: &Store, id: i64) -> Result<String, String> {
    let rec = store
        .get(id)?
        .ok_or_else(|| format!("台账记录不存在: id={id}"))?;
    if rec.status != STATUS_REVIEW {
        return Err(format!("记录不在审核队列（当前状态: {}）", rec.status));
    }
    let path = Path::new(&rec.source_path);
    if path.exists() {
        trash::delete(path).map_err(|e| format!("移入回收站失败: {e}"))?;
    }
    store.mark_deleted(id)?;
    Ok(rec.source_name)
}

/// 审核删除文件：移入回收站（可恢复），台账标记已删除。
#[tauri::command]
pub fn delete_review(pipeline: tauri::State<'_, Pipeline>, id: i64) -> Result<(), String> {
    let name = delete_review_record(&pipeline.store, id)?;
    activity::record("info", "审核", &format!("删除文件（回收站）: {name}"));
    Ok(())
}

/// 撤销归档：把文件从库移回原路径。
#[tauri::command]
pub fn undo_archive(pipeline: tauri::State<'_, Pipeline>, id: i64) -> Result<String, String> {
    let rec = pipeline
        .store
        .get(id)?
        .ok_or_else(|| format!("台账记录不存在: id={id}"))?;
    if rec.status != STATUS_ARCHIVED {
        return Err(format!(
            "只有已归档记录可撤销（当前状态: {}）",
            rec.status
        ));
    }
    let dest = rec.dest_path.as_deref().ok_or("记录缺少归档路径")?;
    let restored = filer::undo_move(Path::new(dest), Path::new(&rec.source_path))?;
    pipeline.store.mark_undone(id)?;
    activity::record(
        "info",
        "审核",
        &format!("撤销归档: {} → {}", dest, restored.display()),
    );
    Ok(restored.to_string_lossy().into_owned())
}

/// 活动日志（前端轮询）：最新在前。
#[tauri::command]
pub fn list_activity(limit: Option<usize>) -> Vec<activity::ActivityEvent> {
    activity::list(limit.unwrap_or(200))
}

/// 探测本地模型是否在线（GET /v1/models，短超时）。
#[tauri::command]
pub fn check_model(pipeline: tauri::State<'_, Pipeline>) -> bool {
    let (endpoint, api_key) = pipeline
        .cfg
        .lock()
        .map(|g| (g.model.endpoint.clone(), g.model.api_key.clone()))
        .unwrap_or_default();
    classifier::check_online(&endpoint, &api_key)
}

/// 读取 API 密钥（Windows 凭据管理器）；配置文件从不包含密钥。
#[tauri::command]
pub fn get_api_key() -> String {
    config::load_api_key()
}

/// 测试模型连接（设置页「测试连接」：用草稿值发一个小补全请求验证连通/鉴权/生成）。
#[tauri::command]
pub fn test_model(
    endpoint: String,
    model: String,
    api_key: String,
) -> Result<classifier::TestResult, String> {
    if endpoint.trim().is_empty() {
        return Err("接口地址不能为空".to_string());
    }
    if model.trim().is_empty() {
        return Err("模型名称不能为空".to_string());
    }
    classifier::test_model(&endpoint, &model, &api_key)
}

/// 读取 OpenViking API 密钥（Windows 凭据管理器）；配置文件从不包含密钥。
#[tauri::command]
pub fn get_openviking_api_key() -> String {
    config::load_ov_api_key()
}

/// 测试 OpenViking 服务连通性（设置页「测试连接」：健康检查 + 可选密钥校验）。
#[tauri::command]
pub fn test_openviking(
    base_url: String,
    api_key: String,
) -> Result<classifier::TestResult, String> {
    if base_url.trim().is_empty() {
        return Err("服务地址不能为空".to_string());
    }
    crate::openviking::test_openviking(&base_url, &api_key)
}

// ---- 全库索引（v0.2.2 经验直投：把库内已有文件索引进 OpenViking 作经验来源）----

/// 启动全库索引（后台线程执行；前端轮 [`libindex_status`] 看进度）。
#[tauri::command]
pub fn libindex_start(
    pipeline: tauri::State<'_, Pipeline>,
) -> Result<libindex::IndexStatus, String> {
    let cfg = pipeline
        .cfg
        .lock()
        .map_err(|_| "配置锁竞争，请稍后重试".to_string())?;
    if cfg.library_root.trim().is_empty() {
        return Err("库根目录未配置，无法索引（请到设置页设置）".to_string());
    }
    if cfg.openviking.base_url.trim().is_empty() {
        return Err("OpenViking 服务地址未配置，无法索引".to_string());
    }
    libindex::start(
        Arc::clone(&pipeline.store),
        cfg.library_root.clone(),
        cfg.openviking.clone(),
        Arc::clone(&pipeline.index),
    );
    drop(cfg);
    Ok(libindex::status(&pipeline.index))
}

/// 请求取消全库索引（文件之间检查；已索引文件不受影响，重跑断点续传）。
#[tauri::command]
pub fn libindex_cancel(pipeline: tauri::State<'_, Pipeline>) -> libindex::IndexStatus {
    libindex::cancel(&pipeline.index);
    libindex::status(&pipeline.index)
}

/// 轮询全库索引状态。
#[tauri::command]
pub fn libindex_status(pipeline: tauri::State<'_, Pipeline>) -> libindex::IndexStatus {
    libindex::status(&pipeline.index)
}

#[derive(Debug, Serialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified_ms: u64,
}

const LIST_LIMIT: usize = 5000;

/// 列出目录内容：文件夹在前，按名称（不区分大小写）排序，上限 5000 项。
#[tauri::command]
pub fn list_folder(path: String) -> Result<Vec<FileEntry>, String> {
    let dir = Path::new(&path);
    if !dir.is_dir() {
        return Err(format!("目录不存在: {path}"));
    }
    let reader =
        fs::read_dir(dir).map_err(|e| format!("无法打开目录 {path}: {e}"))?;
    let mut entries: Vec<FileEntry> = Vec::new();
    for entry in reader.flatten() {
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(e) => {
                log::warn!("跳过无法读取的项 {:?}: {e}", entry.path());
                continue;
            }
        };
        entries.push(FileEntry {
            name: entry.file_name().to_string_lossy().into_owned(),
            path: entry.path().to_string_lossy().into_owned(),
            is_dir: meta.is_dir(),
            size: meta.len(),
            modified_ms: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
                .unwrap_or(0),
        });
        if entries.len() >= LIST_LIMIT {
            log::warn!("目录 {path} 条目超过 {LIST_LIMIT}，列表已截断");
            break;
        }
    }
    entries.sort_by(|a, b| {
        b.is_dir
            .cmp(&a.is_dir)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(entries)
}

/// 读取文本文件开头片段用于预览；超过 10 MB 或含二进制内容的文件拒绝预览。
#[tauri::command]
pub fn read_text_preview(path: String, max_chars: Option<usize>) -> Result<String, String> {
    let p = Path::new(&path);
    if !p.is_file() {
        return Err(format!("文件不存在: {path}"));
    }
    let meta = fs::metadata(p).map_err(|e| format!("无法读取文件信息 {path}: {e}"))?;
    if meta.len() > 10 * 1024 * 1024 {
        return Err("文件超过 10 MB，暂不支持预览".to_string());
    }
    let mut buf = Vec::new();
    fs::File::open(p)
        .map_err(|e| format!("无法打开文件 {path}: {e}"))?
        .take(64 * 1024)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取文件失败 {path}: {e}"))?;
    if buf.contains(&0) {
        return Err("二进制文件，无法文本预览".to_string());
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    let limit = max_chars.unwrap_or(2000);
    Ok(text.chars().take(limit).collect())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use crate::config::AppConfig;

    use super::{list_folder, normalize_tags, read_text_preview, resolve_review_folder};

    use super::delete_review_record;
    use crate::store::{ClassifyFields, STATUS_DELETED};

    #[test]
    fn delete_review_record_moves_file_to_recycle_bin() {
        let dir = TempDir::new().unwrap();
        let file = dir.path().join("junk.txt");
        std::fs::write(&file, b"x").unwrap();
        let store = crate::store::Store::open_in_memory().unwrap();
        let id = store
            .insert_new(&file.to_string_lossy(), &dir.path().to_string_lossy(), "h", "txt", 1)
            .unwrap()
            .unwrap();
        store
            .mark_review(
                id,
                &ClassifyFields {
                    category: "c",
                    tags: &[],
                    new_name: None,
                    summary: "",
                    confidence: 0.5,
                    reason: "",
                },
            )
            .unwrap();
        assert_eq!(delete_review_record(&store, id).unwrap(), "junk.txt");
        assert!(!file.exists());
        assert_eq!(store.get(id).unwrap().unwrap().status, STATUS_DELETED);
    }

    #[test]
    fn delete_review_record_rejects_non_review() {
        let store = crate::store::Store::open_in_memory().unwrap();
        let id = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h", "txt", 1)
            .unwrap()
            .unwrap();
        // queued 状态不在审核队列，不可删除。
        assert!(delete_review_record(&store, id).is_err());
    }

    #[test]
    fn resolve_review_folder_tree_mode_new_persists() {
        let tree = AppConfig::default().categories;
        let (folder, created, persist) =
            resolve_review_folder(&tree, "20-知识/量子计算").unwrap();
        assert_eq!(folder, "20-知识/量子计算");
        assert!(created && persist);
    }

    #[test]
    fn resolve_review_folder_existing_path_no_write() {
        let tree = AppConfig::default().categories;
        let (folder, created, persist) = resolve_review_folder(&tree, "20-知识").unwrap();
        assert_eq!(folder, "20-知识");
        assert!(!created && !persist);
    }

    #[test]
    fn resolve_review_folder_free_mode_no_persist() {
        let (folder, created, persist) = resolve_review_folder(&[], "量子计算笔记").unwrap();
        assert_eq!(folder, "量子计算笔记");
        assert!(created && !persist);
    }

    #[test]
    fn resolve_review_folder_invalid_path_errors() {
        assert!(resolve_review_folder(&[], "一级/二级/三级").is_err());
    }

    fn dir_str(dir: &TempDir) -> String {
        dir.path().to_string_lossy().into_owned()
    }

    #[test]
    fn list_folder_orders_dirs_first_case_insensitive() {
        let dir = TempDir::new().unwrap();
        fs::create_dir(dir.path().join("beta")).unwrap();
        fs::create_dir(dir.path().join("Alpha")).unwrap();
        fs::write(dir.path().join("zebra.txt"), "z").unwrap();
        fs::write(dir.path().join("apple.txt"), "a").unwrap();

        let entries = list_folder(dir_str(&dir)).unwrap();
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, vec!["Alpha", "beta", "apple.txt", "zebra.txt"]);
        assert!(entries[0].is_dir && entries[1].is_dir);
        assert!(!entries[2].is_dir && !entries[3].is_dir);
    }

    #[test]
    fn list_folder_missing_dir_errors() {
        let err = list_folder("Z:\\filesift-no-such-dir-12345".to_string()).unwrap_err();
        assert!(err.contains("目录不存在"), "unexpected error: {err}");
    }

    #[test]
    fn list_folder_reports_entry_metadata() {
        let dir = TempDir::new().unwrap();
        fs::write(dir.path().join("f.txt"), "hello").unwrap();

        let entries = list_folder(dir_str(&dir)).unwrap();
        assert_eq!(entries.len(), 1);
        let e = &entries[0];
        assert_eq!(e.name, "f.txt");
        assert_eq!(e.size, 5);
        assert!(!e.is_dir);
        assert!(e.modified_ms > 0);
        assert_eq!(e.path, dir.path().join("f.txt").to_string_lossy());
    }

    #[test]
    fn preview_truncates_to_max_chars() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("t.txt");
        fs::write(&path, "甲".repeat(500)).unwrap();
        let p = path.to_string_lossy().into_owned();

        let out = read_text_preview(p.clone(), Some(100)).unwrap();
        assert_eq!(out.chars().count(), 100);

        let out_default = read_text_preview(p, None).unwrap();
        assert_eq!(out_default.chars().count(), 500);
    }

    #[test]
    fn preview_rejects_binary_content() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("b.bin");
        fs::write(&path, b"abc\0def").unwrap();
        let err = read_text_preview(path.to_string_lossy().into_owned(), None).unwrap_err();
        assert!(err.contains("二进制"), "unexpected error: {err}");
    }

    #[test]
    fn preview_rejects_oversized_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("big.txt");
        fs::write(&path, vec![b'a'; 10 * 1024 * 1024 + 1]).unwrap();
        let err = read_text_preview(path.to_string_lossy().into_owned(), None).unwrap_err();
        assert!(err.contains("10 MB"), "unexpected error: {err}");
    }

    #[test]
    fn preview_missing_file_errors() {
        let err = read_text_preview(
            "Z:\\filesift-no-such-file-12345.txt".to_string(),
            None,
        )
        .unwrap_err();
        assert!(err.contains("文件不存在"), "unexpected error: {err}");
    }

    #[test]
    fn preview_directory_errors() {
        let dir = TempDir::new().unwrap();
        let err = read_text_preview(dir_str(&dir), None).unwrap_err();
        assert!(err.contains("文件不存在"), "unexpected error: {err}");
    }

    #[test]
    fn preview_invalid_utf8_is_lossy() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("enc.txt");
        // 0xFF 不是合法 UTF-8 起始字节：应被替换而非报错。
        fs::write(&path, [0xC3, 0xA9, 0xFF, 0x41]).unwrap();
        let out = read_text_preview(path.to_string_lossy().into_owned(), None).unwrap();
        assert!(out.contains('A'));
    }

    #[test]
    fn normalize_tags_none_keeps_fallback() {
        let fallback = vec!["甲".to_string(), "乙".to_string()];
        assert_eq!(normalize_tags(None, &fallback), fallback);
    }

    #[test]
    fn normalize_tags_some_empty_clears() {
        let fallback = vec!["甲".to_string()];
        assert!(normalize_tags(Some(&vec![]), &fallback).is_empty());
    }

    #[test]
    fn normalize_tags_trims_dedups_and_caps() {
        let fallback = vec!["旧".to_string()];
        let input = vec![
            " 甲 ".to_string(),
            "甲".to_string(), // 去重
            String::new(),    // 丢弃空白
            "乙".to_string(),
        ];
        assert_eq!(normalize_tags(Some(&input), &fallback), vec!["甲", "乙"]);

        let many: Vec<String> = (0..12).map(|i| format!("t{i}")).collect();
        let capped = normalize_tags(Some(&many), &fallback);
        assert_eq!(capped.len(), 8);
        assert_eq!(capped[7], "t7");
    }
}

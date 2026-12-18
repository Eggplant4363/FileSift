//! 暴露给前端的 Tauri 命令（M1：配置读写 + 目录浏览 + 文本预览）。

use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::config::{self, AppConfig};
use crate::store::LedgerRecord;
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
    log::info!(
        "保存配置: 库根 '{}', 收件箱 {} 个, 自动归档阈值 {:.2}",
        config.library_root,
        config.inbox_folders.len(),
        config.model.auto_threshold
    );
    // 热更新管线 watcher（失败不阻塞保存，仅记录）。
    if let Err(e) = pipeline
        .tx_cmd
        .send(PipelineCmd::Reconfigure(config.inbox_folders.clone()))
    {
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

    use super::{list_folder, read_text_preview};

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
}

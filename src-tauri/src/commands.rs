//! 暴露给前端的 Tauri 命令（M1：配置读写 + 目录浏览 + 文本预览）。

use std::fs;
use std::io::Read;
use std::path::Path;
use std::time::UNIX_EPOCH;

use serde::Serialize;

use crate::config::{self, AppConfig};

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
pub fn save_config(app: tauri::AppHandle, config: AppConfig) -> Result<(), String> {
    if config.library_root.trim().is_empty() {
        return Err("库根目录不能为空，请先设置文件库的存放位置".to_string());
    }
    config::save(&app, &config)?;
    log::info!(
        "保存配置: 库根 '{}', 收件箱 {} 个, 自动归档阈值 {:.2}",
        config.library_root,
        config.inbox_folders.len(),
        config.model.auto_threshold
    );
    Ok(())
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
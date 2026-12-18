//! 串行处理队列：稳定检测 → SHA256 → 文本提取 → 台账入库。
//!
//! 本地模型 max-running=1，M3 起所有 LLM 调用都经本队列串行执行；
//! 规则命中的文件（M3+）不经过模型，快慢分流。

use std::path::Path;
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::config::InboxFolder;
use crate::extractor;
use crate::store::Store;
use crate::watcher::Detected;

/// 大小稳定检测的采样间隔与采样次数。
const STABLE_INTERVAL: Duration = Duration::from_millis(400);
const STABLE_SAMPLES: usize = 5;
/// 哈希分块大小。
const HASH_CHUNK: usize = 64 * 1024;

/// 文件大小是否已稳定（不在写入中）。文件消失返回 false。
pub fn wait_stable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    let mut last = meta.len();
    for _ in 0..STABLE_SAMPLES {
        std::thread::sleep(STABLE_INTERVAL);
        let Ok(cur) = std::fs::metadata(path) else {
            return false;
        };
        if cur.len() == last {
            return true;
        }
        last = cur.len();
    }
    false
}

/// 计算文件 SHA256（分块读取，避免大文件整体进内存）。
pub fn sha256_file(path: &Path) -> Result<String, String> {
    use std::io::Read;
    let mut hasher = Sha256::new();
    let mut file = std::fs::File::open(path)
        .map_err(|e| format!("打开文件失败 {}: {e}", path.display()))?;
    let mut buf = vec![0u8; HASH_CHUNK];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

/// 处理单个检测到的文件：大小过滤 → 稳定检测 → 哈希 → 提取 → 入库。
pub fn process_item(item: &Detected, inboxes: &[InboxFolder], store: &Store) {
    let path = Path::new(&item.path);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| item.path.clone());

    // 收件箱大小过滤（0 = 不限制）。事件触发时文件可能还没写完，
    // 所以大小过滤放在处理时做。
    if let Some(inbox) = inboxes.iter().find(|i| i.path == item.inbox) {
        let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
        if inbox.min_size > 0 && size < inbox.min_size {
            log::info!("跳过（小于最小大小）: {name} ({size} B)");
            return;
        }
        if inbox.max_size > 0 && size > inbox.max_size {
            log::info!("跳过（超过最大大小）: {name} ({size} B)");
            return;
        }
    }

    // 大小稳定检测：写入中的文件延迟处理，避免读到半个文件。
    if !wait_stable(path) {
        log::info!("文件不存在或大小未稳定，跳过: {name}");
        return;
    }

    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) => {
            log::warn!("读取文件信息失败 {name}: {e}");
            return;
        }
    };

    // 哈希 + 台账入库（幂等：同路径重复事件不再记录）。
    let hash = match sha256_file(path) {
        Ok(h) => h,
        Err(e) => {
            log::warn!("哈希失败 {name}: {e}");
            return;
        }
    };
    let ext = path
        .extension()
        .map(|e| e.to_string_lossy().into_owned())
        .unwrap_or_default();
    let id = match store.insert_new(&item.path, &item.inbox, &hash, &ext, meta.len() as i64) {
        Ok(Some(id)) => id,
        Ok(None) => {
            log::debug!("台账已有记录，跳过: {name}");
            return;
        }
        Err(e) => {
            log::error!("台账插入失败 {name}: {e}");
            return;
        }
    };

    // 内容提取。
    match extractor::extract(path) {
        Ok(result) => {
            let excerpt_len = result.excerpt.as_ref().map(|s| s.chars().count()).unwrap_or(0);
            if let Err(e) = store.mark_extracted(id, &result.kind, result.excerpt.as_deref()) {
                log::error!("台账更新失败 {name}: {e}");
            } else {
                log::info!(
                    "已处理: {name} → {}（摘要 {excerpt_len} 字符，读取 {} 字节{}）",
                    result.kind,
                    result.bytes_read,
                    if result.truncated { "，已截断" } else { "" }
                );
            }
        }
        Err(e) => {
            log::warn!("提取失败 {name}: {e}");
            if let Err(e2) = store.mark_error(id, &e) {
                log::error!("台账更新失败 {name}: {e2}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::STATUS_EXTRACTED;
    use tempfile::TempDir;

    fn inbox(root: &str) -> InboxFolder {
        InboxFolder {
            path: root.to_string(),
            enabled: true,
            recursive: false,
            extensions: Vec::new(),
            min_size: 0,
            max_size: 0,
        }
    }

    #[test]
    fn wait_stable_true_for_existing_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("f.txt");
        std::fs::write(&path, "stable").unwrap();
        assert!(wait_stable(&path));
    }

    #[test]
    fn wait_stable_false_for_missing_file() {
        assert!(!wait_stable(Path::new(r"Z:\filesift-no-such-12345.txt")));
    }

    #[test]
    fn sha256_of_known_content() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("f.txt");
        std::fs::write(&path, b"abc").unwrap();
        // sha256("abc") 的标准值。
        assert_eq!(
            sha256_file(&path).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn process_text_file_records_extraction() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let path = dir.path().join("report.txt");
        std::fs::write(&path, "季度报告内容").unwrap();
        let store = Store::open_in_memory().unwrap();
        let item = Detected {
            path: path.to_string_lossy().into_owned(),
            inbox: root.clone(),
        };

        process_item(&item, &[inbox(&root)], &store);

        let recent = store.recent(1).unwrap();
        assert_eq!(recent.len(), 1);
        assert_eq!(recent[0].status, STATUS_EXTRACTED);
        assert_eq!(recent[0].kind, "text");
        assert_eq!(recent[0].excerpt.as_deref(), Some("季度报告内容"));
        assert_eq!(recent[0].source_name, "report.txt");
        assert_eq!(recent[0].sha256.len(), 64);
    }

    #[test]
    fn process_binary_file_records_metadata_only() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let path = dir.path().join("setup.exe");
        std::fs::write(&path, b"MZ\x90\x00fake").unwrap();
        let store = Store::open_in_memory().unwrap();
        let item = Detected {
            path: path.to_string_lossy().into_owned(),
            inbox: root.clone(),
        };

        process_item(&item, &[inbox(&root)], &store);

        let recent = store.recent(1).unwrap();
        assert_eq!(recent[0].status, STATUS_EXTRACTED);
        assert_eq!(recent[0].kind, "metadata");
        assert_eq!(recent[0].excerpt, None);
    }

    #[test]
    fn process_skips_files_outside_size_bounds() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let path = dir.path().join("big.txt");
        std::fs::write(&path, "x".repeat(100)).unwrap();
        let store = Store::open_in_memory().unwrap();
        let item = Detected {
            path: path.to_string_lossy().into_owned(),
            inbox: root.clone(),
        };
        let mut ib = inbox(&root);
        ib.max_size = 10;

        process_item(&item, &[ib], &store);
        assert_eq!(store.counts().unwrap().total, 0);
    }

    #[test]
    fn process_missing_file_leaves_no_record() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let store = Store::open_in_memory().unwrap();
        let item = Detected {
            path: dir.path().join("gone.txt").to_string_lossy().into_owned(),
            inbox: root.clone(),
        };

        process_item(&item, &[inbox(&root)], &store);
        assert_eq!(store.counts().unwrap().total, 0);
    }

    #[test]
    fn process_duplicate_event_not_double_recorded() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "内容").unwrap();
        let store = Store::open_in_memory().unwrap();
        let item = Detected {
            path: path.to_string_lossy().into_owned(),
            inbox: root.clone(),
        };

        process_item(&item, &[inbox(&root)], &store);
        process_item(&item, &[inbox(&root)], &store);
        let counts = store.counts().unwrap();
        assert_eq!(counts.total, 1);
        assert_eq!(counts.extracted, 1);
        // 首次插入时的状态流转：queued → extracted。
        assert_eq!(store.recent(1).unwrap()[0].status, STATUS_EXTRACTED);
    }
}
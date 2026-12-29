//! 全库索引（v0.2.2）：把库根目录下已有文件批量索引进 OpenViking，
//! 作为「经验直投」分类的经验来源——相似文件所在库目录即当前文件的
//! 目的目录。设置页手动触发，后台线程执行。
//!
//! - 增量：SQLite 台账（ov_library_index）记录 mtime/size，重跑时跳过未变化文件；
//! - best-effort：单文件失败只计数记日志，不中断整批；
//! - 可取消：文件之间检查取消标志；已索引文件不受影响，重跑即断点续传。

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::activity;
use crate::config::OpenVikingConfig;
use crate::openviking::{self, OvClient};
use crate::store::Store;

/// 索引任务共享状态（命令线程与索引线程经 Arc 共享）。
pub struct Shared {
    pub status: Mutex<IndexStatus>,
    pub cancel: AtomicBool,
}

impl Shared {
    pub fn new() -> Self {
        Self {
            status: Mutex::new(IndexStatus::default()),
            cancel: AtomicBool::new(false),
        }
    }
}

/// 索引任务状态（前端轮询展示）。
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexStatus {
    pub running: bool,
    pub total: usize,
    pub indexed: usize,
    pub skipped: usize,
    pub failed: usize,
    /// 当前正在处理的文件名。
    pub current: String,
    /// 台账累计条数（含历史运行）。
    pub ledger_total: i64,
}

fn lock_status(shared: &Shared) -> std::sync::MutexGuard<'_, IndexStatus> {
    shared.status.lock().unwrap_or_else(|e| e.into_inner())
}

/// 启动全库索引任务（已在运行则忽略；索引线程 detached）。
pub fn start(store: Arc<Store>, library_root: String, ov: OpenVikingConfig, shared: Arc<Shared>) {
    {
        let mut st = lock_status(&shared);
        if st.running {
            return;
        }
        let ledger_total = st.ledger_total;
        *st = IndexStatus::default();
        st.running = true;
        st.ledger_total = ledger_total;
    }
    shared.cancel.store(false, Ordering::SeqCst);
    std::thread::spawn(move || run(store, library_root, ov, Arc::clone(&shared)));
}

/// 请求取消（文件之间检查；已索引文件不受影响，重跑断点续传）。
pub fn cancel(shared: &Shared) {
    shared.cancel.store(true, Ordering::SeqCst);
}

/// 当前索引状态快照。
pub fn status(shared: &Shared) -> IndexStatus {
    lock_status(shared).clone()
}

/// 索引任务主体（detached 线程同步调用；测试可直接调用）。
pub fn run(store: Arc<Store>, library_root: String, ov: OpenVikingConfig, shared: Arc<Shared>) {
    let client = match OvClient::new(&ov.base_url, &ov.api_key) {
        Ok(c) => c,
        Err(e) => {
            lock_status(&shared).running = false;
            activity::record(
                "error",
                "库索引",
                &format!("OpenViking 客户端创建失败: {e}"),
            );
            return;
        }
    };

    let root = PathBuf::from(&library_root);
    let mut candidates: Vec<(PathBuf, i64, i64)> = Vec::new();
    walk(&root, &mut candidates);
    let total = candidates.len();
    {
        let mut st = lock_status(&shared);
        st.total = total;
    }
    if total == 0 {
        lock_status(&shared).running = false;
        activity::record(
            "warn",
            "库索引",
            &format!("库根下没有可索引的文件: {library_root}"),
        );
        return;
    }
    activity::record(
        "info",
        "库索引",
        &format!("开始全库索引: {total} 个候选文件"),
    );

    let mut indexed = 0usize;
    let mut skipped = 0usize;
    let mut failed = 0usize;
    let mut cancelled = false;

    for (i, (path, mtime, size)) in candidates.iter().enumerate() {
        if shared.cancel.load(Ordering::SeqCst) {
            cancelled = true;
            break;
        }
        let path_str = path.to_string_lossy().into_owned();
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();

        // 增量：mtime+size 与台账一致 → 跳过。
        let unchanged = matches!(
            store.libindex_lookup(&path_str),
            Ok(Some((lm, ls, _))) if lm == *mtime && ls == *size
        );
        if unchanged {
            skipped += 1;
        } else {
            let folder = relative_folder(&root, path);
            match openviking::index_file(&client, &path_str, &folder, &[], "库索引") {
                Ok(()) => {
                    if let Err(e) = store.libindex_upsert(&path_str, *mtime, *size, &folder) {
                        log::warn!("全库索引台账写入失败 {path_str}: {e}");
                    }
                    indexed += 1;
                }
                Err(e) => {
                    failed += 1;
                    log::warn!("全库索引失败 {path_str}: {e}");
                }
            }
        }

        // 进度：每文件更新状态，每 25 个文件记一条活动日志。
        {
            let mut st = lock_status(&shared);
            st.current = file_name;
            st.indexed = indexed;
            st.skipped = skipped;
            st.failed = failed;
        }
        if (i + 1) % 25 == 0 {
            activity::record(
                "info",
                "库索引",
                &format!(
                    "进度 {}/{total}: 索引 {indexed} · 跳过 {skipped} · 失败 {failed}",
                    i + 1
                ),
            );
        }
    }

    {
        let mut st = lock_status(&shared);
        st.running = false;
        st.current = String::new();
        st.ledger_total = store.libindex_count().unwrap_or(0);
    }
    if cancelled {
        activity::record(
            "warn",
            "库索引",
            &format!(
                "全库索引已取消: 索引 {indexed} · 跳过 {skipped} · 失败 {failed}（重跑断点续传）"
            ),
        );
    } else if failed > 0 {
        activity::record(
            "warn",
            "库索引",
            &format!("全库索引完成（有失败）: 索引 {indexed} · 跳过 {skipped} · 失败 {failed}"),
        );
    } else {
        activity::record(
            "ok",
            "库索引",
            &format!("全库索引完成: 索引 {indexed} · 跳过 {skipped} · 失败 {failed}"),
        );
    }
}

/// 递归收集可索引候选文件（跳过隐藏文件/目录与超大文件），按路径排序保证顺序稳定。
fn walk(dir: &Path, out: &mut Vec<(PathBuf, i64, i64)>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entries: Vec<_> = rd.filter_map(|e| e.ok()).collect();
    entries.sort_by_key(|e| e.path());
    for entry in entries {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if meta.is_dir() {
            walk(&path, out);
        } else if meta.is_file() {
            let size = meta.len();
            if size > openviking::MAX_INDEX_BYTES {
                continue;
            }
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as i64)
                .unwrap_or(0);
            out.push((path, mtime, size as i64));
        }
    }
}

/// 文件相对库根的目录（"/" 连接；根下直接文件为空串）。
fn relative_folder(root: &Path, file: &Path) -> String {
    let rel = file.strip_prefix(root).unwrap_or(file);
    match rel.parent() {
        Some(p) => p.to_string_lossy().replace('\\', "/"),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use tempfile::TempDir;

    fn test_cfg(base: &str) -> OpenVikingConfig {
        OpenVikingConfig {
            base_url: base.to_string(),
            api_key: "test-key".to_string(),
            assist_classification: true,
        }
    }

    /// 极简 mock OpenViking：add_resource 返回上传指令，/api/v1/resources/ 接受上传。
    /// `fail_mcp` 时 add_resource 返回 isError（验证失败计数）。
    fn mock_ov_server(
        expected_connections: usize,
        fail_mcp: bool,
    ) -> (String, std::thread::JoinHandle<usize>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            use std::io::Read;
            let mut uploads = 0usize;
            for _ in 0..expected_connections {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                // 读完整请求（头 + body）。
                let mut buf: Vec<u8> = Vec::new();
                let mut tmp = [0u8; 4096];
                let mut header_end: Option<usize> = None;
                let mut content_length = 0usize;
                loop {
                    match stream.read(&mut tmp) {
                        Ok(0) => break,
                        Ok(n) => {
                            buf.extend_from_slice(&tmp[..n]);
                            if header_end.is_none() {
                                if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                                    header_end = Some(pos + 4);
                                    let headers =
                                        String::from_utf8_lossy(&buf[..pos]).into_owned();
                                    for line in headers.lines() {
                                        let lower = line.to_ascii_lowercase();
                                        if let Some(v) = lower.strip_prefix("content-length:") {
                                            content_length =
                                                v.trim().parse().unwrap_or(0);
                                        }
                                    }
                                }
                            }
                            if let Some(he) = header_end {
                                if buf.len() >= he + content_length {
                                    break;
                                }
                            }
                        }
                        Err(_) => break,
                    }
                }
                let path = String::from_utf8_lossy(&buf)
                    .lines()
                    .next()
                    .unwrap_or("")
                    .split(' ')
                    .nth(1)
                    .unwrap_or("")
                    .to_string();
                if path.starts_with("/api/v1/resources/") {
                    uploads += 1;
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    );
                } else {
                    let text = if fail_mcp {
                        "Error executing tool add_resource".to_string()
                    } else {
                        format!(
                            "HTTP POST the file bytes to:\n\n  http://{addr}/api/v1/resources/temp_upload?token=abc\n\nexpires"
                        )
                    };
                    let resp_body = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "content": [{"type": "text", "text": text}],
                            "isError": fail_mcp,
                        }
                    })
                    .to_string();
                    let sse = format!("event: message\ndata: {resp_body}\n\n");
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        sse.len(),
                        sse
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
            }
            uploads
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn run_indexes_all_files_and_skips_on_rerun() {
        let lib = TempDir::new().unwrap();
        std::fs::create_dir_all(lib.path().join("20-知识")).unwrap();
        std::fs::write(lib.path().join("a.txt"), "alpha").unwrap();
        std::fs::write(lib.path().join("20-知识").join("b.md"), "# beta").unwrap();
        std::fs::write(lib.path().join(".hidden.txt"), "skip me").unwrap();
        let store = Arc::new(Store::open_in_memory().unwrap());
        let shared = Arc::new(Shared::new());
        let root = lib.path().to_string_lossy().into_owned();

        // 首轮：2 个候选（隐藏文件跳过）× (mcp + 上传) = 4 连接。
        let (ov_base, ov_h) = mock_ov_server(4, false);
        run(
            Arc::clone(&store),
            root.clone(),
            test_cfg(&ov_base),
            Arc::clone(&shared),
        );
        assert_eq!(ov_h.join().unwrap(), 2, "应上传 2 个文件");
        let st = status(&shared);
        assert!(!st.running);
        assert_eq!(st.total, 2);
        assert_eq!(st.indexed, 2);
        assert_eq!(st.skipped, 0);
        assert_eq!(st.failed, 0);
        assert_eq!(st.ledger_total, 2);

        // 重跑：全部未变化 → 全跳过，零网络请求。
        let (ov_base2, ov_h2) = mock_ov_server(0, false);
        run(store, root, test_cfg(&ov_base2), Arc::clone(&shared));
        assert_eq!(ov_h2.join().unwrap(), 0);
        let st2 = status(&shared);
        assert_eq!(st2.indexed, 0);
        assert_eq!(st2.skipped, 2);
    }

    #[test]
    fn run_reindexes_modified_file_only() {
        let lib = TempDir::new().unwrap();
        std::fs::write(lib.path().join("a.txt"), "alpha").unwrap();
        std::fs::write(lib.path().join("b.txt"), "beta").unwrap();
        let store = Arc::new(Store::open_in_memory().unwrap());
        let shared = Arc::new(Shared::new());
        let root = lib.path().to_string_lossy().into_owned();

        let (ov_base, ov_h) = mock_ov_server(4, false);
        run(
            Arc::clone(&store),
            root.clone(),
            test_cfg(&ov_base),
            Arc::clone(&shared),
        );
        assert_eq!(ov_h.join().unwrap(), 2);

        // 改 b.txt（长度变化确保 mtime/size 判定生效）→ 重跑只索引 1 个。
        std::fs::write(lib.path().join("b.txt"), "beta-longer-content").unwrap();
        let (ov_base2, ov_h2) = mock_ov_server(2, false);
        run(store, root, test_cfg(&ov_base2), Arc::clone(&shared));
        assert_eq!(ov_h2.join().unwrap(), 1, "只应上传修改过的文件");
        let st = status(&shared);
        assert_eq!(st.indexed, 1);
        assert_eq!(st.skipped, 1);
    }

    #[test]
    fn run_counts_failed_without_blocking_others() {
        let lib = TempDir::new().unwrap();
        std::fs::write(lib.path().join("a.txt"), "alpha").unwrap();
        std::fs::write(lib.path().join("b.txt"), "beta").unwrap();
        let store = Arc::new(Store::open_in_memory().unwrap());
        let shared = Arc::new(Shared::new());
        let root = lib.path().to_string_lossy().into_owned();

        // add_resource 全部报错 → 2 个失败、0 索引、台账为空。
        let (ov_base, ov_h) = mock_ov_server(2, true);
        run(
            Arc::clone(&store),
            root.clone(),
            test_cfg(&ov_base),
            Arc::clone(&shared),
        );
        assert_eq!(ov_h.join().unwrap(), 0);
        let st = status(&shared);
        assert_eq!(st.indexed, 0);
        assert_eq!(st.failed, 2);
        assert_eq!(st.ledger_total, 0);

        // 服务恢复后重跑：失败的文件会重试（台账没记 → 不跳过）。
        let (ov_base2, ov_h2) = mock_ov_server(4, false);
        run(store, root, test_cfg(&ov_base2), Arc::clone(&shared));
        assert_eq!(ov_h2.join().unwrap(), 2);
        let st2 = status(&shared);
        assert_eq!(st2.indexed, 2);
        assert_eq!(st2.failed, 0);
    }

    #[test]
    fn run_cancelled_before_start_indexes_nothing() {
        let lib = TempDir::new().unwrap();
        std::fs::write(lib.path().join("a.txt"), "alpha").unwrap();
        let store = Arc::new(Store::open_in_memory().unwrap());
        let shared = Arc::new(Shared::new());
        shared.cancel.store(true, Ordering::SeqCst);
        let (ov_base, ov_h) = mock_ov_server(0, false);
        run(
            store,
            lib.path().to_string_lossy().into_owned(),
            test_cfg(&ov_base),
            Arc::clone(&shared),
        );
        assert_eq!(ov_h.join().unwrap(), 0);
        let st = status(&shared);
        assert!(!st.running);
        assert_eq!(st.indexed, 0);
        assert_eq!(st.skipped, 0);
        assert_eq!(st.failed, 0);
    }

    #[test]
    fn walk_skips_hidden_and_collects_nested() {
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("sub")).unwrap();
        std::fs::write(dir.path().join("a.txt"), "a").unwrap();
        std::fs::write(dir.path().join("sub").join("b.txt"), "bb").unwrap();
        std::fs::write(dir.path().join(".gitignore"), "x").unwrap();
        std::fs::create_dir_all(dir.path().join(".git")).unwrap();
        std::fs::write(dir.path().join(".git").join("config"), "x").unwrap();
        let mut out = Vec::new();
        walk(dir.path(), &mut out);
        let names: Vec<String> = out
            .iter()
            .map(|(p, _, _)| p.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names, vec!["a.txt".to_string(), "b.txt".to_string()]);
    }

    #[test]
    fn relative_folder_normalizes_separators() {
        let root = Path::new("D:/库");
        assert_eq!(
            relative_folder(root, Path::new("D:/库/20-知识/a.txt")),
            "20-知识"
        );
        assert_eq!(relative_folder(root, Path::new("D:/库/a/b/c.txt")), "a/b");
        assert_eq!(relative_folder(root, Path::new("D:/库/a.txt")), "");
    }
}

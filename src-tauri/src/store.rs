//! SQLite 台账：流水线处理历史的全量记录。
//!
//! M2 记录「发现 → 提取」阶段的状态；M3+ 扩展分类/归档/撤销字段。
//! 连接由 [`Mutex`] 保护：串行队列线程写、Tauri 命令线程读。

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};
use serde::Serialize;

/// 流水线状态：已入队（等待处理）。
pub const STATUS_QUEUED: &str = "queued";
/// 流水线状态：已提取内容。
pub const STATUS_EXTRACTED: &str = "extracted";
/// 流水线状态：处理出错。
pub const STATUS_ERROR: &str = "error";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 单条台账记录（前端展示与 M3 撤销都依赖此结构）。
#[derive(Debug, Clone, Serialize)]
pub struct LedgerRecord {
    pub id: i64,
    pub source_path: String,
    pub source_name: String,
    pub inbox_path: String,
    pub sha256: String,
    pub ext: String,
    pub size: i64,
    /// text = 已提取文本；metadata = 仅元数据。
    pub kind: String,
    pub excerpt: Option<String>,
    pub status: String,
    pub error: Option<String>,
    pub created_ms: i64,
    pub updated_ms: i64,
}

/// 台账统计。
#[derive(Debug, Clone, Serialize)]
pub struct LedgerCounts {
    pub queued: i64,
    pub extracted: i64,
    pub error: i64,
    pub total: i64,
}

pub struct Store {
    conn: Mutex<Connection>,
}

impl Store {
    /// 打开（或创建）台账数据库并确保表结构存在。
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("创建台账目录失败 {}: {e}", parent.display()))?;
        }
        let conn = Connection::open(path)
            .map_err(|e| format!("打开台账数据库失败 {}: {e}", path.display()))?;
        let store = Self::from_conn(conn);
        store.migrate()?;
        log::info!("台账数据库: {}", path.display());
        Ok(store)
    }

    /// 内存台账（测试用；亦作数据库不可用时的降级）。
    pub fn open_in_memory() -> Result<Self, String> {
        let conn = Connection::open_in_memory()
            .map_err(|e| format!("创建内存台账失败: {e}"))?;
        let store = Self::from_conn(conn);
        store.migrate()?;
        Ok(store)
    }

    fn from_conn(conn: Connection) -> Self {
        Self {
            conn: Mutex::new(conn),
        }
    }

    fn migrate(&self) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS files (
                id          INTEGER PRIMARY KEY AUTOINCREMENT,
                source_path TEXT NOT NULL,
                source_name TEXT NOT NULL,
                inbox_path  TEXT NOT NULL,
                sha256      TEXT NOT NULL,
                ext         TEXT NOT NULL,
                size        INTEGER NOT NULL,
                kind        TEXT NOT NULL,
                excerpt     TEXT,
                status      TEXT NOT NULL,
                error       TEXT,
                created_ms  INTEGER NOT NULL,
                updated_ms  INTEGER NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_files_status ON files(status);
            CREATE INDEX IF NOT EXISTS idx_files_source ON files(source_path);",
        )
        .map_err(|e| format!("台账表结构初始化失败: {e}"))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
        self.conn.lock().map_err(|e| format!("台账锁竞争: {e}"))
    }

    /// 插入一条新记录并返回 id；同路径已有记录时不插入、返回 None（事件去重）。
    pub fn insert_new(
        &self,
        source_path: &str,
        inbox_path: &str,
        sha256: &str,
        ext: &str,
        size: i64,
    ) -> Result<Option<i64>, String> {
        let conn = self.lock()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT id FROM files WHERE source_path = ?1",
                params![source_path],
                |row| row.get(0),
            )
            .ok();
        if exists.is_some() {
            return Ok(None);
        }
        let now = now_ms();
        let source_name = Path::new(source_path)
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| source_path.to_string());
        conn.execute(
            "INSERT INTO files
                (source_path, source_name, inbox_path, sha256, ext, size,
                 kind, excerpt, status, error, created_ms, updated_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, 'metadata', NULL, ?7, NULL, ?8, ?8)",
            params![source_path, source_name, inbox_path, sha256, ext, size, STATUS_QUEUED, now],
        )
        .map_err(|e| format!("台账插入失败: {e}"))?;
        Ok(Some(conn.last_insert_rowid()))
    }

    /// 标记已提取，写入类型与摘要。
    pub fn mark_extracted(&self, id: i64, kind: &str, excerpt: Option<&str>) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE files SET kind = ?2, excerpt = ?3, status = ?4, error = NULL, updated_ms = ?5
             WHERE id = ?1",
            params![id, kind, excerpt, STATUS_EXTRACTED, now_ms()],
        )
        .map_err(|e| format!("台账更新失败: {e}"))?;
        Ok(())
    }

    /// 标记出错并记录原因。
    pub fn mark_error(&self, id: i64, error: &str) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE files SET status = ?2, error = ?3, updated_ms = ?4 WHERE id = ?1",
            params![id, STATUS_ERROR, error, now_ms()],
        )
        .map_err(|e| format!("台账更新失败: {e}"))?;
        Ok(())
    }

    /// 最近的记录（id 倒序）。
    pub fn recent(&self, limit: usize) -> Result<Vec<LedgerRecord>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id, source_path, source_name, inbox_path, sha256, ext, size,
                        kind, excerpt, status, error, created_ms, updated_ms
                 FROM files ORDER BY id DESC LIMIT ?1",
            )
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], |row| {
                Ok(LedgerRecord {
                    id: row.get(0)?,
                    source_path: row.get(1)?,
                    source_name: row.get(2)?,
                    inbox_path: row.get(3)?,
                    sha256: row.get(4)?,
                    ext: row.get(5)?,
                    size: row.get(6)?,
                    kind: row.get(7)?,
                    excerpt: row.get(8)?,
                    status: row.get(9)?,
                    error: row.get(10)?,
                    created_ms: row.get(11)?,
                    updated_ms: row.get(12)?,
                })
            })
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("台账行读取失败: {e}"))?);
        }
        Ok(out)
    }

    /// 按状态计数。
    pub fn counts(&self) -> Result<LedgerCounts, String> {
        let conn = self.lock()?;
        let count_by = |status: &str| -> Result<i64, String> {
            conn.query_row(
                "SELECT COUNT(*) FROM files WHERE status = ?1",
                params![status],
                |row| row.get(0),
            )
            .map_err(|e| format!("台账统计失败: {e}"))
        };
        Ok(LedgerCounts {
            queued: count_by(STATUS_QUEUED)?,
            extracted: count_by(STATUS_EXTRACTED)?,
            error: count_by(STATUS_ERROR)?,
            total: conn
                .query_row("SELECT COUNT(*) FROM files", [], |row| row.get(0))
                .map_err(|e| format!("台账统计失败: {e}"))?,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_store() -> Store {
        Store::open_in_memory().unwrap()
    }

    #[test]
    fn insert_and_status_transitions() {
        let store = sample_store();
        let id = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "abc123", "txt", 100)
            .unwrap()
            .unwrap();
        let counts = store.counts().unwrap();
        assert_eq!(counts.queued, 1);
        assert_eq!(counts.total, 1);

        store.mark_extracted(id, "text", Some("内容摘要")).unwrap();
        let counts = store.counts().unwrap();
        assert_eq!(counts.queued, 0);
        assert_eq!(counts.extracted, 1);

        store.mark_error(id, "出错了").unwrap();
        let counts = store.counts().unwrap();
        assert_eq!(counts.extracted, 0);
        assert_eq!(counts.error, 1);
    }

    #[test]
    fn insert_duplicate_path_returns_none() {
        let store = sample_store();
        store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h1", "txt", 1)
            .unwrap();
        let second = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h2", "txt", 2)
            .unwrap();
        assert_eq!(second, None);
        assert_eq!(store.counts().unwrap().total, 1);
    }

    #[test]
    fn recent_returns_latest_first_with_fields() {
        let store = sample_store();
        let id1 = store
            .insert_new(r"D:\inbox\one.txt", r"D:\inbox", "h1", "txt", 10)
            .unwrap()
            .unwrap();
        let id2 = store
            .insert_new(r"D:\inbox\two.txt", r"D:\inbox", "h2", "md", 20)
            .unwrap()
            .unwrap();
        store.mark_extracted(id2, "text", Some("摘要文本")).unwrap();

        let recent = store.recent(10).unwrap();
        assert_eq!(recent.len(), 2);
        assert_eq!(recent[0].id, id2);
        assert_eq!(recent[0].source_name, "two.txt");
        assert_eq!(recent[0].kind, "text");
        assert_eq!(recent[0].excerpt.as_deref(), Some("摘要文本"));
        assert_eq!(recent[0].status, STATUS_EXTRACTED);
        assert_eq!(recent[0].error, None);
        assert_eq!(recent[1].id, id1);
        assert_eq!(recent[1].source_name, "one.txt");
        // 未提取过的记录保持初始 kind。
        assert_eq!(recent[1].kind, "metadata");
    }

    #[test]
    fn recent_respects_limit() {
        let store = sample_store();
        for i in 0..5 {
            store
                .insert_new(&format!(r"D:\inbox\f{i}.txt"), r"D:\inbox", "h", "txt", i)
                .unwrap();
        }
        assert_eq!(store.recent(3).unwrap().len(), 3);
    }

    #[test]
    fn error_message_is_stored() {
        let store = sample_store();
        let id = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h", "txt", 1)
            .unwrap()
            .unwrap();
        store.mark_error(id, "提取失败：编码错误").unwrap();
        let recent = store.recent(1).unwrap();
        assert_eq!(
            recent[0].error.as_deref(),
            Some("提取失败：编码错误")
        );
    }
}
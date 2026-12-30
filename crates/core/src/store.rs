//! SQLite 台账：流水线处理历史的全量记录。
//!
//! M2 记录「发现 → 提取」；M3 扩展分类/审核/归档/撤销字段与状态。
//! 连接由 [`Mutex`] 保护：串行队列线程写、Tauri 命令线程读。

use std::path::Path;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use rusqlite::{Connection, params};
use serde::Serialize;

// ---- 流水线状态 ----

/// 已入队（等待处理）。
pub const STATUS_QUEUED: &str = "queued";
/// 已提取内容（M3 起的中间态：等待分类）。
pub const STATUS_EXTRACTED: &str = "extracted";
/// 分类暂缓：模型不可用或输出不合法，空闲时自动重试。
pub const STATUS_WAITING_MODEL: &str = "waiting_model";
/// 低置信度，等待人工审核（文件留在收件箱）。
pub const STATUS_REVIEW: &str = "review";
/// 已归档（自动归档或审核采纳）。
pub const STATUS_ARCHIVED: &str = "archived";
/// 归档已撤销（文件回到原路径）。
pub const STATUS_UNDONE: &str = "undone";
/// 用户选择留在收件箱（不移动）。
pub const STATUS_KEPT: &str = "kept";
/// 用户在审核中删除文件（已移入回收站）。
pub const STATUS_DELETED: &str = "deleted";
/// 处理出错。
pub const STATUS_ERROR: &str = "error";

/// 记录查询的完整列清单（recent / list_by_status / get 共用）。
const RECORD_COLS: &str = "id, source_path, source_name, inbox_path, sha256, ext, size,
    kind, excerpt, status, error, created_ms, updated_ms,
    category, tags, new_name, summary, confidence, reason, dest_path, archived_ms";

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 分类/归档的写入字段（mark_review / mark_archived 共用）。
pub struct ClassifyFields<'a> {
    pub category: &'a str,
    pub tags: &'a [String],
    pub new_name: Option<&'a str>,
    pub summary: &'a str,
    pub confidence: f64,
    pub reason: &'a str,
}

impl ClassifyFields<'_> {
    fn tags_json(&self) -> Result<String, String> {
        serde_json::to_string(self.tags).map_err(|e| format!("标签序列化失败: {e}"))
    }
}

/// 单条台账记录（前端展示与撤销都依赖此结构）。
///
/// M3 新增列在旧库中为 NULL，读取时统一映射为安全默认值
/// （字符串 → 空、tags → 空数组、confidence → 0）。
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
    // ---- M3：分类与归档 ----
    pub category: String,
    pub tags: Vec<String>,
    pub new_name: Option<String>,
    pub summary: String,
    pub confidence: f64,
    pub reason: String,
    pub dest_path: Option<String>,
    pub archived_ms: Option<i64>,
}

fn row_to_record(row: &rusqlite::Row) -> rusqlite::Result<LedgerRecord> {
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
        category: row.get::<_, Option<String>>(13)?.unwrap_or_default(),
        tags: row
            .get::<_, Option<String>>(14)?
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default(),
        new_name: row.get(15)?,
        summary: row.get::<_, Option<String>>(16)?.unwrap_or_default(),
        confidence: row.get::<_, Option<f64>>(17)?.unwrap_or(0.0),
        reason: row.get::<_, Option<String>>(18)?.unwrap_or_default(),
        dest_path: row.get(19)?,
        archived_ms: row.get(20)?,
    })
}

/// 台账统计。
#[derive(Debug, Clone, Serialize)]
pub struct LedgerCounts {
    pub queued: i64,
    pub extracted: i64,
    pub waiting_model: i64,
    pub review: i64,
    pub archived: i64,
    pub undone: i64,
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
                updated_ms  INTEGER NOT NULL,
                category    TEXT,
                tags        TEXT,
                new_name    TEXT,
                summary     TEXT,
                confidence  REAL,
                reason      TEXT,
                dest_path   TEXT,
                archived_ms INTEGER
            );
            CREATE INDEX IF NOT EXISTS idx_files_status ON files(status);
            CREATE INDEX IF NOT EXISTS idx_files_source ON files(source_path);
            CREATE TABLE IF NOT EXISTS ov_library_index (
                path       TEXT PRIMARY KEY,
                mtime      INTEGER NOT NULL,
                size       INTEGER NOT NULL,
                folder     TEXT NOT NULL,
                indexed_ms INTEGER NOT NULL
            );",
        )
        .map_err(|e| format!("台账表结构初始化失败: {e}"))?;
        self.ensure_columns(&conn)
    }

    /// 旧库（M2 schema）升级：补齐 M3 新增列。
    fn ensure_columns(&self, conn: &Connection) -> Result<(), String> {
        let mut stmt = conn
            .prepare("PRAGMA table_info(files)")
            .map_err(|e| format!("台账结构检查失败: {e}"))?;
        let existing: Vec<String> = stmt
            .query_map([], |row| row.get(1))
            .map_err(|e| format!("台账结构检查失败: {e}"))?
            .filter_map(|r| r.ok())
            .collect();
        for (col, decl) in [
            ("category", "TEXT"),
            ("tags", "TEXT"),
            ("new_name", "TEXT"),
            ("summary", "TEXT"),
            ("confidence", "REAL"),
            ("reason", "TEXT"),
            ("dest_path", "TEXT"),
            ("archived_ms", "INTEGER"),
        ] {
            if !existing.iter().any(|c| c == col) {
                conn.execute_batch(&format!("ALTER TABLE files ADD COLUMN {col} {decl}"))
                    .map_err(|e| format!("台账列升级失败 {col}: {e}"))?;
                log::info!("台账升级: 新增列 {col}");
            }
        }
        Ok(())
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Connection>, String> {
        self.conn.lock().map_err(|e| format!("台账锁竞争: {e}"))
    }

    // ---- 全库索引台账（v0.2.2 经验直投：增量跳过未变化文件）----

    /// 查全库索引记录：返回 (mtime, size, 目录)。
    pub fn libindex_lookup(&self, path: &str) -> Result<Option<(i64, i64, String)>, String> {
        let conn = self.lock()?;
        let row: Option<(i64, i64, String)> = conn
            .query_row(
                "SELECT mtime, size, folder FROM ov_library_index WHERE path = ?1",
                params![path],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .ok();
        Ok(row)
    }

    /// 写入/更新全库索引记录。
    pub fn libindex_upsert(
        &self,
        path: &str,
        mtime: i64,
        size: i64,
        folder: &str,
    ) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "INSERT INTO ov_library_index (path, mtime, size, folder, indexed_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(path) DO UPDATE SET mtime = ?2, size = ?3, folder = ?4, indexed_ms = ?5",
            params![path, mtime, size, folder, now_ms()],
        )
        .map_err(|e| format!("全库索引台账写入失败: {e}"))?;
        Ok(())
    }

    /// 全库索引台账累计条数。
    pub fn libindex_count(&self) -> Result<i64, String> {
        let conn = self.lock()?;
        conn.query_row("SELECT COUNT(*) FROM ov_library_index", [], |r| r.get(0))
            .map_err(|e| format!("全库索引台账查询失败: {e}"))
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

    /// 台账是否已有该路径的记录（扫描已有文件时去重用）。
    pub fn path_exists(&self, source_path: &str) -> Result<bool, String> {
        let conn = self.lock()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT id FROM files WHERE source_path = ?1",
                params![source_path],
                |row| row.get(0),
            )
            .ok();
        Ok(exists.is_some())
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

    /// 分类暂缓（模型不可用/输出不合法），错误原因存入 error 列。
    pub fn mark_waiting_model(&self, id: i64, error: &str) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE files SET status = ?2, error = ?3, updated_ms = ?4 WHERE id = ?1",
            params![id, STATUS_WAITING_MODEL, error, now_ms()],
        )
        .map_err(|e| format!("台账更新失败: {e}"))?;
        Ok(())
    }

    /// 低置信度：写入分类建议，状态转审核（文件留在收件箱）。
    pub fn mark_review(&self, id: i64, f: &ClassifyFields) -> Result<(), String> {
        let tags_json = f.tags_json()?;
        let conn = self.lock()?;
        conn.execute(
            "UPDATE files SET category = ?2, tags = ?3, new_name = ?4, summary = ?5,
                confidence = ?6, reason = ?7, status = ?8, error = NULL, updated_ms = ?9
             WHERE id = ?1",
            params![
                id,
                f.category,
                tags_json,
                f.new_name,
                f.summary,
                f.confidence,
                f.reason,
                STATUS_REVIEW,
                now_ms()
            ],
        )
        .map_err(|e| format!("台账更新失败: {e}"))?;
        Ok(())
    }

    /// 已归档：写入分类字段与归档路径。
    pub fn mark_archived(&self, id: i64, f: &ClassifyFields, dest_path: &str) -> Result<(), String> {
        let tags_json = f.tags_json()?;
        let now = now_ms();
        let conn = self.lock()?;
        conn.execute(
            "UPDATE files SET category = ?2, tags = ?3, new_name = ?4, summary = ?5,
                confidence = ?6, reason = ?7, status = ?8, dest_path = ?9,
                archived_ms = ?10, error = NULL, updated_ms = ?11
             WHERE id = ?1",
            params![
                id,
                f.category,
                tags_json,
                f.new_name,
                f.summary,
                f.confidence,
                f.reason,
                STATUS_ARCHIVED,
                dest_path,
                now,
                now
            ],
        )
        .map_err(|e| format!("台账更新失败: {e}"))?;
        Ok(())
    }

    /// 撤销归档完成（文件已移回原路径）。
    pub fn mark_undone(&self, id: i64) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE files SET status = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, STATUS_UNDONE, now_ms()],
        )
        .map_err(|e| format!("台账更新失败: {e}"))?;
        Ok(())
    }

    /// 用户选择留在收件箱。
    pub fn mark_kept(&self, id: i64) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE files SET status = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, STATUS_KEPT, now_ms()],
        )
        .map_err(|e| format!("台账更新失败: {e}"))?;
        Ok(())
    }

    /// 用户在审核中删除文件（回收站操作由调用方完成），台账标记已删除。
    pub fn mark_deleted(&self, id: i64) -> Result<(), String> {
        let conn = self.lock()?;
        conn.execute(
            "UPDATE files SET status = ?2, updated_ms = ?3 WHERE id = ?1",
            params![id, STATUS_DELETED, now_ms()],
        )
        .map_err(|e| format!("台账更新失败: {e}"))?;
        Ok(())
    }

    /// 按 id 读取单条记录。
    pub fn get(&self, id: i64) -> Result<Option<LedgerRecord>, String> {
        let conn = self.lock()?;
        let sql = format!("SELECT {RECORD_COLS} FROM files WHERE id = ?1");
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let mut rows = stmt
            .query_map(params![id], row_to_record)
            .map_err(|e| format!("台账查询失败: {e}"))?;
        match rows.next() {
            Some(Ok(record)) => Ok(Some(record)),
            Some(Err(e)) => Err(format!("台账行读取失败: {e}")),
            None => Ok(None),
        }
    }

    /// 最近的记录（id 倒序）。
    pub fn recent(&self, limit: usize) -> Result<Vec<LedgerRecord>, String> {
        let conn = self.lock()?;
        let sql = format!("SELECT {RECORD_COLS} FROM files ORDER BY id DESC LIMIT ?1");
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let rows = stmt
            .query_map(params![limit as i64], row_to_record)
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("台账行读取失败: {e}"))?);
        }
        Ok(out)
    }

    /// 按状态查询记录（id 倒序），审核队列用。
    pub fn list_by_status(&self, status: &str, limit: usize) -> Result<Vec<LedgerRecord>, String> {
        let conn = self.lock()?;
        let sql = format!(
            "SELECT {RECORD_COLS} FROM files WHERE status = ?1 ORDER BY id DESC LIMIT ?2"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let rows = stmt
            .query_map(params![status, limit as i64], row_to_record)
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("台账行读取失败: {e}"))?);
        }
        Ok(out)
    }

    /// 跨文件记忆（v0.3.8）：近 `days` 天已出决策（归档/审核）的记录，
    /// 按创建时间倒序取 `limit` 条，供同名关联文件的提示词注入。
    pub fn memory_records(&self, days: i64, limit: usize) -> Result<Vec<LedgerRecord>, String> {
        let conn = self.lock()?;
        let since = now_ms() - days * 86_400_000;
        let sql = format!(
            "SELECT {RECORD_COLS} FROM files WHERE status IN (?1, ?2) AND created_ms >= ?3 ORDER BY created_ms DESC LIMIT ?4"
        );
        let mut stmt = conn
            .prepare(&sql)
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let rows = stmt
            .query_map(params![STATUS_ARCHIVED, STATUS_REVIEW, since, limit as i64], row_to_record)
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("台账行读取失败: {e}"))?);
        }
        Ok(out)
    }

    /// 等待模型的记录 id（升序），空闲重试用。
    pub fn list_waiting_model(&self, limit: usize) -> Result<Vec<i64>, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare(
                "SELECT id FROM files WHERE status = ?1 ORDER BY id ASC LIMIT ?2",
            )
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let rows = stmt
            .query_map(params![STATUS_WAITING_MODEL, limit as i64], |row| row.get(0))
            .map_err(|e| format!("台账查询失败: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("台账行读取失败: {e}"))?);
        }
        Ok(out)
    }

    /// 按状态计数（单条 GROUP BY 查询）。
    pub fn counts(&self) -> Result<LedgerCounts, String> {
        let conn = self.lock()?;
        let mut stmt = conn
            .prepare("SELECT status, COUNT(*) FROM files GROUP BY status")
            .map_err(|e| format!("台账统计失败: {e}"))?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))
            .map_err(|e| format!("台账统计失败: {e}"))?;
        let mut map = std::collections::HashMap::new();
        let mut total = 0i64;
        for row in rows {
            let (status, count) = row.map_err(|e| format!("台账统计失败: {e}"))?;
            total += count;
            map.insert(status, count);
        }
        let g = |status: &str| map.get(status).copied().unwrap_or(0);
        Ok(LedgerCounts {
            queued: g(STATUS_QUEUED),
            extracted: g(STATUS_EXTRACTED),
            waiting_model: g(STATUS_WAITING_MODEL),
            error: g(STATUS_ERROR),
            review: g(STATUS_REVIEW),
            archived: g(STATUS_ARCHIVED),
            undone: g(STATUS_UNDONE),
            total,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_store() -> Store {
        Store::open_in_memory().unwrap()
    }

    fn fields() -> ClassifyFields<'static> {
        // 测试内泄漏 tags，让返回值可以带 'static 生命周期。
        let tags: &'static [String] =
            Box::leak(vec!["量子".to_string(), "综述".to_string()].into_boxed_slice());
        ClassifyFields {
            category: "20-知识/技术文章",
            tags,
            new_name: Some("2026-12-18_微信_量子计算综述_v1.txt"),
            summary: "一篇综述",
            confidence: 0.62,
            reason: "内容相近但把握不足",
        }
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
    fn recent_returns_latest_first_with_defaults() {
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
        // M3 新列未写入时取安全默认值。
        assert_eq!(recent[0].category, "");
        assert!(recent[0].tags.is_empty());
        assert_eq!(recent[0].confidence, 0.0);
        assert_eq!(recent[0].new_name, None);
        assert_eq!(recent[1].id, id1);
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
        assert_eq!(recent[0].error.as_deref(), Some("提取失败：编码错误"));
    }

    #[test]
    fn legacy_schema_migrates_with_safe_defaults() {
        // 模拟 M2 旧库：无 M3 列，且已有记录。
        let dir = tempfile::TempDir::new().unwrap();
        let db_path = dir.path().join("legacy.db");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE files (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    source_path TEXT NOT NULL, source_name TEXT NOT NULL,
                    inbox_path TEXT NOT NULL, sha256 TEXT NOT NULL,
                    ext TEXT NOT NULL, size INTEGER NOT NULL,
                    kind TEXT NOT NULL, excerpt TEXT,
                    status TEXT NOT NULL, error TEXT,
                    created_ms INTEGER NOT NULL, updated_ms INTEGER NOT NULL
                );
                INSERT INTO files (source_path, source_name, inbox_path, sha256, ext, size,
                    kind, excerpt, status, error, created_ms, updated_ms)
                VALUES ('D:\\inbox\\old.txt', 'old.txt', 'D:\\inbox', 'h', 'txt', 5,
                    'text', '旧记录', 'extracted', NULL, 1, 1);",
            )
            .unwrap();
        }

        let store = Store::open(&db_path).unwrap();
        let rec = store.get(1).unwrap().unwrap();
        assert_eq!(rec.source_name, "old.txt");
        assert_eq!(rec.status, STATUS_EXTRACTED);
        // 旧行 NULL 列 → 安全默认值。
        assert_eq!(rec.category, "");
        assert!(rec.tags.is_empty());
        assert_eq!(rec.confidence, 0.0);
        assert_eq!(rec.summary, "");
        assert_eq!(rec.new_name, None);
        assert_eq!(rec.dest_path, None);
        assert_eq!(rec.archived_ms, None);

        // 迁移后仍可正常写入新字段。
        store.mark_review(1, &fields()).unwrap();
        let rec = store.get(1).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_REVIEW);
        assert_eq!(rec.category, "20-知识/技术文章");
    }

    #[test]
    fn mark_review_stores_suggestion() {
        let store = sample_store();
        let id = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h", "txt", 1)
            .unwrap()
            .unwrap();
        store.mark_review(id, &fields()).unwrap();

        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_REVIEW);
        assert_eq!(rec.category, "20-知识/技术文章");
        assert_eq!(rec.tags, vec!["量子".to_string(), "综述".to_string()]);
        assert_eq!(
            rec.new_name.as_deref(),
            Some("2026-12-18_微信_量子计算综述_v1.txt")
        );
        assert_eq!(rec.summary, "一篇综述");
        assert_eq!(rec.confidence, 0.62);
        assert_eq!(rec.reason, "内容相近但把握不足");
        assert_eq!(rec.error, None);
        assert_eq!(rec.dest_path, None);
    }

    #[test]
    fn mark_archived_stores_dest_and_timestamp() {
        let store = sample_store();
        let id = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h", "txt", 1)
            .unwrap()
            .unwrap();
        store
            .mark_archived(id, &fields(), r"D:\lib\20-知识\技术文章\a.txt")
            .unwrap();

        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_ARCHIVED);
        assert_eq!(
            rec.dest_path.as_deref(),
            Some(r"D:\lib\20-知识\技术文章\a.txt")
        );
        assert!(rec.archived_ms.unwrap() > 0);
    }

    #[test]
    fn undo_and_kept_transitions() {
        let store = sample_store();
        let id1 = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h1", "txt", 1)
            .unwrap()
            .unwrap();
        let id2 = store
            .insert_new(r"D:\inbox\b.txt", r"D:\inbox", "h2", "txt", 2)
            .unwrap()
            .unwrap();
        store
            .mark_archived(id1, &fields(), r"D:\lib\a.txt")
            .unwrap();
        store.mark_review(id2, &fields()).unwrap();

        store.mark_undone(id1).unwrap();
        store.mark_kept(id2).unwrap();

        let counts = store.counts().unwrap();
        assert_eq!(counts.archived, 0);
        assert_eq!(counts.undone, 1);
        assert_eq!(counts.review, 0);
        assert_eq!(store.get(id1).unwrap().unwrap().status, STATUS_UNDONE);
        assert_eq!(store.get(id2).unwrap().unwrap().status, STATUS_KEPT);
    }

    #[test]
    fn deleted_transition() {
        let store = sample_store();
        let id = store
            .insert_new(r"D:\inbox\c.txt", r"D:\inbox", "h3", "txt", 3)
            .unwrap()
            .unwrap();
        store.mark_review(id, &fields()).unwrap();
        store.mark_deleted(id).unwrap();
        assert_eq!(store.get(id).unwrap().unwrap().status, STATUS_DELETED);
    }

    #[test]
    fn list_by_status_filters_and_orders() {
        let store = sample_store();
        let id1 = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h1", "txt", 1)
            .unwrap()
            .unwrap();
        let id2 = store
            .insert_new(r"D:\inbox\b.txt", r"D:\inbox", "h2", "txt", 2)
            .unwrap()
            .unwrap();
        let id3 = store
            .insert_new(r"D:\inbox\c.txt", r"D:\inbox", "h3", "txt", 3)
            .unwrap()
            .unwrap();
        store.mark_review(id1, &fields()).unwrap();
        store.mark_review(id2, &fields()).unwrap();
        store.mark_archived(id3, &fields(), r"D:\lib\c.txt").unwrap();

        let review = store.list_by_status(STATUS_REVIEW, 10).unwrap();
        assert_eq!(review.len(), 2);
        // id 倒序。
        assert_eq!(review[0].id, id2);
        assert_eq!(review[1].id, id1);

        let limited = store.list_by_status(STATUS_REVIEW, 1).unwrap();
        assert_eq!(limited.len(), 1);

        assert!(store.list_by_status(STATUS_ARCHIVED, 10).unwrap().len() == 1);
    }

    #[test]
    fn list_waiting_model_returns_ids() {
        let store = sample_store();
        let id1 = store
            .insert_new(r"D:\inbox\a.txt", r"D:\inbox", "h1", "txt", 1)
            .unwrap()
            .unwrap();
        let id2 = store
            .insert_new(r"D:\inbox\b.txt", r"D:\inbox", "h2", "txt", 2)
            .unwrap()
            .unwrap();
        store.mark_waiting_model(id1, "模型请求失败").unwrap();
        store.mark_waiting_model(id2, "模型请求失败").unwrap();

        let ids = store.list_waiting_model(10).unwrap();
        assert_eq!(ids, vec![id1, id2]); // 升序
        assert!(store.list_waiting_model(1).unwrap().len() == 1);
    }

    #[test]
    fn counts_groups_by_status() {
        let store = sample_store();
        for i in 0..4 {
            store
                .insert_new(&format!(r"D:\inbox\f{i}.txt"), r"D:\inbox", "h", "txt", i)
                .unwrap();
        }
        // id 1,2 → review；id 3 → archived；id 4 → 保持 queued。
        store.mark_review(1, &fields()).unwrap();
        store.mark_review(2, &fields()).unwrap();
        store.mark_archived(3, &fields(), r"D:\lib\f3.txt").unwrap();

        let counts = store.counts().unwrap();
        assert_eq!(counts.queued, 1);
        assert_eq!(counts.review, 2);
        assert_eq!(counts.archived, 1);
        assert_eq!(counts.total, 4);
        assert_eq!(counts.error, 0);
        assert_eq!(counts.waiting_model, 0);
    }
    #[test]
    fn path_exists_reflects_insert() {
        let store = Store::open_in_memory().unwrap();
        assert!(!store.path_exists(r"D:\Inbox\a.txt").unwrap());
        store
            .insert_new(r"D:\Inbox\a.txt", r"D:\Inbox", "h", "txt", 1)
            .unwrap();
        assert!(store.path_exists(r"D:\Inbox\a.txt").unwrap());
        assert!(!store.path_exists(r"D:\Inbox\b.txt").unwrap());
    }
}

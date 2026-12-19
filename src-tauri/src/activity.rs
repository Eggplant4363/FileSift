//! 活动日志：内存环形缓冲 + 日志输出。
//!
//! 前端轮询 `list_activity` 展示管线动态（归档/审核/设置等关键事件）；
//! 环形缓冲保留最近 500 条，超出容量丢弃最旧条目。
//! 持久审计以 SQLite 台账为准，本日志面向运行时可见性（重启即清空）。

use std::collections::VecDeque;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::Serialize;

/// 环形缓冲容量：超出时丢弃最旧条目。
pub const CAPACITY: usize = 500;

/// 一条活动日志。
#[derive(Clone, Serialize)]
pub struct ActivityEvent {
    pub ms: i64,
    /// 级别：info / ok / warn / error。
    pub level: String,
    /// 来源（管线 / 审核 / 设置 / 启动）。
    pub source: String,
    pub message: String,
}

static RING: OnceLock<Mutex<VecDeque<ActivityEvent>>> = OnceLock::new();

fn ring() -> &'static Mutex<VecDeque<ActivityEvent>> {
    RING.get_or_init(|| Mutex::new(VecDeque::with_capacity(CAPACITY)))
}

/// 取锁并恢复中毒状态：日志模块不应因偶发竞争而panic。
fn lock_ring() -> std::sync::MutexGuard<'static, VecDeque<ActivityEvent>> {
    ring().lock().unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 级别归一化：非 ok/warn/error 一律视为 info。
fn normalize_level(level: &str) -> String {
    match level {
        "ok" | "warn" | "error" => level.to_string(),
        _ => "info".to_string(),
    }
}

/// 记录一条活动：写入环形缓冲，并按级别输出日志。
pub fn record(level: &str, source: &str, message: &str) {
    let event = ActivityEvent {
        ms: now_ms(),
        level: normalize_level(level),
        source: source.to_string(),
        message: message.to_string(),
    };
    {
        let mut ring = lock_ring();
        ring.push_back(event.clone());
        trim(&mut ring);
    }
    match event.level.as_str() {
        "ok" => log::info!("[{source}] {message}"),
        "warn" => log::warn!("[{source}] {message}"),
        "error" => log::error!("[{source}] {message}"),
        _ => log::info!("[{source}] {message}"),
    }
}

/// 超出容量时丢弃最旧条目（纯函数，便于测试）。
fn trim(ring: &mut VecDeque<ActivityEvent>) {
    while ring.len() > CAPACITY {
        ring.pop_front();
    }
}

/// 最新在前，最多 `limit` 条。
pub fn list(limit: usize) -> Vec<ActivityEvent> {
    lock_ring().iter().rev().take(limit).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(msg: &str) -> ActivityEvent {
        ActivityEvent {
            ms: 1,
            level: "info".to_string(),
            source: "test".to_string(),
            message: msg.to_string(),
        }
    }

    #[test]
    fn trim_drops_oldest_beyond_capacity() {
        let mut ring: VecDeque<ActivityEvent> =
            (0..CAPACITY + 5).map(|i| event(&i.to_string())).collect();
        trim(&mut ring);
        assert_eq!(ring.len(), CAPACITY);
        // 最旧 5 条（0..4）被丢弃，头部是第 5 条。
        assert_eq!(ring.front().unwrap().message, "5");
        assert_eq!(ring.back().unwrap().message, (CAPACITY + 4).to_string());
    }

    #[test]
    fn trim_keeps_ring_within_capacity() {
        let mut ring: VecDeque<ActivityEvent> = (0..CAPACITY).map(|i| event(&i.to_string())).collect();
        trim(&mut ring);
        assert_eq!(ring.len(), CAPACITY);
        assert_eq!(ring.front().unwrap().message, "0");
    }

    #[test]
    fn record_and_list_newest_first() {
        // 并行测试共享环形缓冲：用唯一前缀定位本测试事件，只断言它们的相对顺序。
        let prefix = format!("act-order-{}-", std::process::id());
        record("info", "test", &format!("{prefix}a"));
        record("warn", "test", &format!("{prefix}b"));
        record("error", "test", &format!("{prefix}c"));
        let mine: Vec<String> = list(CAPACITY)
            .into_iter()
            .filter(|e| e.message.starts_with(&prefix))
            .map(|e| e.message)
            .collect();
        assert_eq!(
            mine,
            vec![
                format!("{prefix}c"),
                format!("{prefix}b"),
                format!("{prefix}a")
            ]
        );
    }

    #[test]
    fn list_respects_limit() {
        // 并行测试共享环形缓冲：只断言 limit 语义（返回条数不超过 limit）。
        for i in 0..5 {
            record("info", "test", &format!("act-limit-{i}"));
        }
        assert_eq!(list(3).len(), 3);
        assert!(list(0).is_empty());
    }

    #[test]
    fn record_normalizes_levels() {
        let prefix = format!("act-level-{}-", std::process::id());
        record("bogus", "test", &format!("{prefix}x"));
        record("ok", "test", &format!("{prefix}y"));
        record("warn", "test", &format!("{prefix}z"));
        let events: Vec<ActivityEvent> = list(CAPACITY)
            .into_iter()
            .filter(|e| e.message.starts_with(&prefix))
            .collect();
        let level_of = |suffix: char| {
            events
                .iter()
                .find(|e| e.message.chars().last() == Some(suffix))
                .unwrap()
                .level
                .clone()
        };
        assert_eq!(level_of('x'), "info");
        assert_eq!(level_of('y'), "ok");
        assert_eq!(level_of('z'), "warn");
    }
}
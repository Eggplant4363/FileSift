//! OpenViking 服务客户端（设置页「测试连接」）。
//!
//! v0.2 才接入语义检索辅助分类；本版只提供连通性 + 密钥校验：
//! `GET /health` 存活检查（无需鉴权）→ 配置了密钥时 `GET /mcp`
//! 校验密钥有效性（服务对无效密钥返回 401）。

use std::time::Duration;
use std::time::Instant;

use crate::classifier::TestResult;

/// 测试 OpenViking 服务连通性（可选校验 API 密钥）。
pub fn test_openviking(base_url: &str, api_key: &str) -> Result<TestResult, String> {
    let base = base_url.trim_end_matches('/');
    if base.is_empty() {
        return Err("服务地址不能为空".to_string());
    }
    let client = reqwest::blocking::Client::builder()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;

    // 1) 存活检查（无需鉴权）。
    let start = Instant::now();
    let resp = match client
        .get(format!("{base}/health"))
        .timeout(Duration::from_secs(10))
        .send()
    {
        Ok(r) => r,
        Err(e) => {
            if e.is_connect() {
                return Err(format!("无法连接 OpenViking 服务 {base}: {e}"));
            }
            return Err(format!("OpenViking 请求失败: {e}"));
        }
    };
    if !resp.status().is_success() {
        return Err(format!("OpenViking 服务返回 {}", resp.status()));
    }
    let latency_ms = start.elapsed().as_millis() as u64;

    // 2) 密钥校验（仅当配置了密钥）：GET /mcp，401 = 密钥无效。
    let key = api_key.trim();
    if key.is_empty() {
        return Ok(TestResult {
            latency_ms,
            preview: "服务在线（未配置 API 密钥）".to_string(),
        });
    }
    match client
        .get(format!("{base}/mcp"))
        .bearer_auth(key)
        .timeout(Duration::from_secs(10))
        .send()
    {
        Ok(r) if r.status().is_success() => Ok(TestResult {
            latency_ms,
            preview: "服务在线，API 密钥有效".to_string(),
        }),
        Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => {
            Err("API 密钥无效（服务返回 401）".to_string())
        }
        Ok(r) => Err(format!("密钥校验失败：服务返回 {}", r.status())),
        Err(e) => Err(format!("密钥校验请求失败: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_openviking_empty_url_errors() {
        assert!(test_openviking("  ", "").is_err());
    }

    #[test]
    fn test_openviking_unreachable_errors() {
        let err = test_openviking("http://127.0.0.1:9", "").unwrap_err();
        assert!(
            err.contains("无法连接 OpenViking 服务"),
            "unexpected: {err}"
        );
    }
}
//! OpenViking 服务客户端（设置页「测试连接」）。
//!
//! v0.2 才接入语义检索辅助分类；本版提供连通性 + 密钥校验：
//! `GET /health` 存活检查（无需鉴权，响应含 version/auth_mode）→
//! 配置了密钥时走 MCP 规范端点 `POST /mcp`（initialize 握手）校验：
//! 2xx = 密钥有效，401 = 无效。
//!
//! 为什么用 POST 而不是 GET：MCP 规范方法是 POST；部分 OpenViking 版本
//! 只接受 POST（GET /mcp 返回 405 Method Not Allowed），POST 握手跨版本稳定。

use std::time::Duration;
use std::time::Instant;

use crate::classifier::TestResult;

/// MCP initialize 握手请求体（仅用于鉴权校验，不关心响应内容）。
const MCP_INIT_BODY: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"filesift","version":"0.1.0"}}}"#;

/// /health 响应中的服务信息（宽容解析：字段缺失或非 JSON 不影响测试）。
struct ServerInfo {
    version: String,
    auth_mode: String,
}

fn parse_health(body: &str) -> ServerInfo {
    let empty = ServerInfo {
        version: String::new(),
        auth_mode: String::new(),
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(body) else {
        return empty;
    };
    ServerInfo {
        version: value
            .get("version")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
        auth_mode: value
            .get("auth_mode")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .to_string(),
    }
}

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
    let body = resp.text().unwrap_or_default();
    let info = parse_health(&body);
    let latency_ms = start.elapsed().as_millis() as u64;
    let version_note = if info.version.is_empty() {
        String::new()
    } else {
        format!(" · {}", info.version)
    };

    // 2) 密钥校验（仅当配置了密钥）：MCP initialize 握手（POST 为规范方法）。
    let key = api_key.trim();
    if key.is_empty() {
        let note = if info.auth_mode == "api_key" {
            "（该服务已启用鉴权，建议配置密钥）"
        } else {
            ""
        };
        return Ok(TestResult {
            latency_ms,
            preview: format!("服务在线{version_note} · 未配置 API 密钥{note}"),
        });
    }
    match client
        .post(format!("{base}/mcp"))
        .bearer_auth(key)
        .header("Accept", "application/json, text/event-stream")
        .header("Content-Type", "application/json")
        .body(MCP_INIT_BODY)
        .timeout(Duration::from_secs(10))
        .send()
    {
        Ok(r) if r.status().is_success() => Ok(TestResult {
            latency_ms,
            preview: format!("服务在线{version_note} · API 密钥有效"),
        }),
        Ok(r) if r.status() == reqwest::StatusCode::UNAUTHORIZED => {
            Err("API 密钥无效（服务返回 401）".to_string())
        }
        Ok(r)
            if r.status() == reqwest::StatusCode::METHOD_NOT_ALLOWED
                || r.status() == reqwest::StatusCode::NOT_FOUND =>
        {
            Err(format!(
                "服务不支持 MCP 端点 /mcp（返回 {}），请确认 OpenViking 版本与服务地址",
                r.status()
            ))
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
        assert!(err.contains("无法连接 OpenViking 服务"), "unexpected: {err}");
    }

    #[test]
    fn parse_health_tolerates_shapes() {
        let info = parse_health(r#"{"status":"ok","healthy":true,"version":"v0.5.9","auth_mode":"api_key"}"#);
        assert_eq!(info.version, "v0.5.9");
        assert_eq!(info.auth_mode, "api_key");

        // 字段缺失。
        let info = parse_health(r#"{"status":"ok"}"#);
        assert_eq!(info.version, "");
        assert_eq!(info.auth_mode, "");

        // 非 JSON。
        let info = parse_health("not json");
        assert_eq!(info.version, "");
    }
}
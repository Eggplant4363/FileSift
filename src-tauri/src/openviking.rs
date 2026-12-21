//! OpenViking 客户端：连通性测试 + MCP 语义检索（分类注入）+ 归档索引。
//!
//! 协议要点（实测 v0.5.9）：
//! - MCP 端点 `POST /mcp`，JSON-RPC 2.0，响应为 SSE（取 `data:` 行解析）；
//!   服务端不要求会话头，每次调用独立 POST 即可。
//! - 鉴权：`Authorization: Bearer <api_key>`；上传 URL 自带 token 无需鉴权。
//! - 语义检索用 `find` 工具（context_type=resource + tags 过滤 FileSift 索引）；
//!   文件索引用 `add_resource`（归档/库索引 → 返回上传指令 → multipart 上传）。
//!
//! 管线集成原则：检索/索引全部 best-effort——OpenViking 故障时降级为
//! 无注入分类/不索引，绝不阻塞归档。

use std::time::Duration;
use std::time::Instant;

use serde_json::{Value, json};

use crate::classifier::TestResult;

/// FileSift 索引的资源目录（调用者账号私有空间）。
pub const FILESIFT_PARENT: &str = "viking://~/resources/filesift";
/// 索引标签：find 过滤用（只搜 FileSift 索引的文件）。
pub const FILESIFT_TAG: &str = "filesift=1";
/// 目录标签前缀（v0.2.2）：文件所在库目录（经验直投 + 检索还原）。
pub const FOLDER_TAG_PREFIX: &str = "folder=";
/// 旧类目标签前缀（兼容解析旧索引；folder= 优先）。
pub const CATEGORY_TAG_PREFIX: &str = "category=";
/// 索引文件大小上限（超过则跳过，只记日志）。
pub const MAX_INDEX_BYTES: u64 = 20 * 1024 * 1024;
/// 检索查询文本截断长度（字符）。
const QUERY_MAX_CHARS: usize = 600;
/// 检索命中摘要最大字符数（注入提示词前截断）。
const SUMMARY_MAX_CHARS: usize = 80;

// ---------------------------------------------------------------------------
// 连通性测试（设置页「测试连接」）
// ---------------------------------------------------------------------------

/// MCP initialize 握手请求体（仅用于鉴权校验，不关心响应内容）。
const MCP_INIT_BODY: &str = r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"filesift","version":"0.2.4"}}}"#;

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
    let base = base_url.trim().trim_end_matches('/');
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

// ---------------------------------------------------------------------------
// MCP 客户端（语义检索 + 归档索引）
// ---------------------------------------------------------------------------

/// OpenViking MCP 客户端（阻塞式，管线线程内使用）。
pub struct OvClient {
    base: String,
    key: String,
    client: reqwest::blocking::Client,
}

impl OvClient {
    pub fn new(base_url: &str, api_key: &str) -> Result<Self, String> {
        let base = base_url.trim().trim_end_matches('/').to_string();
        if base.is_empty() {
            return Err("OpenViking 服务地址为空".to_string());
        }
        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(30))
            .build()
            .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;
        Ok(Self {
            base,
            key: api_key.trim().to_string(),
            client,
        })
    }

    /// JSON-RPC 2.0 调用；SSE 响应取第一条可解析的 `data:` 行。
    fn rpc(&self, method: &str, params: Value) -> Result<Value, String> {
        let body = json!({"jsonrpc": "2.0", "id": 1, "method": method, "params": params});
        let resp = self
            .client
            .post(format!("{}/mcp", self.base))
            .bearer_auth(&self.key)
            .header("Accept", "application/json, text/event-stream")
            .header("Content-Type", "application/json")
            .body(body.to_string())
            .send()
            .map_err(|e| format!("OpenViking 请求失败: {e}"))?;
        let status = resp.status();
        let text = resp
            .text()
            .map_err(|e| format!("读取 OpenViking 响应失败: {e}"))?;
        if !status.is_success() {
            return Err(format!("OpenViking 返回 {status}"));
        }
        for line in text.lines() {
            let Some(data) = line.strip_prefix("data: ") else {
                continue;
            };
            let Ok(v) = serde_json::from_str::<Value>(data) else {
                continue;
            };
            if let Some(err) = v.get("error") {
                let msg = err
                    .get("message")
                    .and_then(|m| m.as_str())
                    .unwrap_or("未知错误");
                return Err(format!("OpenViking RPC 错误: {msg}"));
            }
            if let Some(result) = v.get("result") {
                return Ok(result.clone());
            }
        }
        Err("无法解析 OpenViking 响应".to_string())
    }

    /// tools/call：返回工具输出文本（content[0].text）；isError → Err。
    pub fn tool_call(&self, name: &str, args: Value) -> Result<String, String> {
        let result = self.rpc("tools/call", json!({"name": name, "arguments": args}))?;
        if result.get("isError").and_then(|v| v.as_bool()) == Some(true) {
            let msg = result
                .pointer("/content/0/text")
                .and_then(|v| v.as_str())
                .unwrap_or("未知错误");
            return Err(format!("OpenViking 工具 {name} 失败: {msg}"));
        }
        result
            .pointer("/content/0/text")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .ok_or_else(|| format!("OpenViking 工具 {name} 未返回文本内容"))
    }
}

// ---------------------------------------------------------------------------
// 语义检索（分类前注入相似文件类目）
// ---------------------------------------------------------------------------

/// 相似文件命中（目录与摘要从 find 结果提取）。
#[derive(Debug, Clone, PartialEq)]
pub struct SimilarHit {
    /// 文件所在库目录（"/" 连接相对路径，空 = 未知）。
    pub folder: String,
    pub summary: String,
    pub score: f64,
}

/// 语义检索：与查询最相似的库内文件（只搜 FileSift 索引，filesift=1 标签）。
pub fn search_similar(client: &OvClient, query: &str, limit: u32) -> Result<Vec<SimilarHit>, String> {
    let q: String = query.trim().chars().take(QUERY_MAX_CHARS).collect();
    if q.is_empty() {
        return Ok(Vec::new());
    }
    let args = json!({
        "query": q,
        "limit": limit.clamp(1, 20),
        "context_type": ["resource"],
        "tags": [FILESIFT_TAG],
    });
    let text = client.tool_call("find", args)?;
    Ok(parse_find_text(&text))
}

/// 解析 find 输出文本为命中列表。容忍三种形态：
/// 1. JSON 数组或含 results/items/hits/resources 数组的对象；
/// 2. JSON {"result": "<内嵌 JSON 或格式化文本>"}（可双层）；
/// 3. 格式化文本：v0.5.9 实测格式（条目行 `- [resource 91%] <uri> tags=[..., "folder=xx"]`
///    加缩进摘要行）与旧格式（行内含 folder=/category= 标记与 score= 词元）。
fn parse_find_text(text: &str) -> Vec<SimilarHit> {
    let t = text.trim();
    if t.is_empty() {
        return Vec::new();
    }
    let mut current = t.to_string();
    for _ in 0..3 {
        let Ok(v) = serde_json::from_str::<Value>(&current) else {
            break;
        };
        if let Some(hits) = hits_from_value(&v) {
            return hits;
        }
        match v.get("result").and_then(|r| r.as_str()) {
            Some(inner) => current = inner.trim().to_string(),
            None => break,
        }
    }
    parse_find_lines(t)
}

/// 从 JSON 值提取命中数组；无数组形态返回 None。
fn hits_from_value(v: &Value) -> Option<Vec<SimilarHit>> {
    let arr = v
        .as_array()
        .cloned()
        .or_else(|| {
            ["results", "items", "hits", "resources"]
                .iter()
                .find_map(|k| v.get(*k).and_then(|x| x.as_array()))
                .cloned()
        })?;
    let mut hits = Vec::new();
    for item in arr {
        let folder = extract_folder(&item);
        if folder.is_empty() {
            continue; // 无目录的条目无法参考，跳过。
        }
        let summary = item
            .get("summary")
            .or_else(|| item.get("abstract"))
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .chars()
            .take(SUMMARY_MAX_CHARS)
            .collect();
        let score = item.get("score").and_then(|x| x.as_f64()).unwrap_or(0.0);
        hits.push(SimilarHit {
            folder,
            summary,
            score,
        });
    }
    Some(hits)
}

/// 条目的目录：folder= 标签优先，其次旧 category= 标签（旧索引），再 URI 路径兜底。
fn extract_folder(item: &Value) -> String {
    if let Some(tags) = item.get("tags").and_then(|t| t.as_array()) {
        for prefix in [FOLDER_TAG_PREFIX, CATEGORY_TAG_PREFIX] {
            for tag in tags.iter().filter_map(|t| t.as_str()) {
                if let Some(folder) = tag.strip_prefix(prefix) {
                    if !folder.is_empty() {
                        return folder.to_string();
                    }
                }
            }
        }
    }
    if let Some(uri) = item.get("uri").and_then(|u| u.as_str()) {
        return folder_from_uri(uri);
    }
    String::new()
}

/// 从资源 URI 还原库目录：取 `resources/filesift/` 之后的目录段
/// （兼容 `~` 与 `user/<id>` 两种主目录形态；不足两级目录返回空）。
fn folder_from_uri(uri: &str) -> String {
    const MARK: &str = "resources/filesift/";
    let Some(idx) = uri.find(MARK) else {
        return String::new();
    };
    let segs: Vec<&str> = uri[idx + MARK.len()..].split('/').collect();
    if segs.len() >= 2 {
        segs[..segs.len() - 1].join("/")
    } else {
        String::new()
    }
}

/// 格式化文本解析：v0.5.9 实测格式为条目行 `- [resource 91%] <uri> tags=[..., "folder=xx"]`
/// 加缩进摘要行（多行拼接、截断）；兼容旧格式（行内含 folder=/category= 标记与
/// score= 词元）。
fn parse_find_lines(text: &str) -> Vec<SimilarHit> {
    let mut hits: Vec<SimilarHit> = Vec::new();
    let mut current: Option<usize> = None; // 最近解析出的条目下标；None = 不接受摘要续行。
    for line in text.lines() {
        let trimmed = line.trim();
        // v0.5.9 条目行："- [" 开头且含百分比得分。
        if line.starts_with("- [") {
            if let Some(score) = extract_percent_score(line) {
                current = line_folder(line).map(|folder| {
                    hits.push(SimilarHit {
                        folder,
                        summary: String::new(),
                        score,
                    });
                    hits.len() - 1
                });
                continue;
            }
        }
        // folder= 优先，旧 category= 兼容：取行内先出现者。
        let Some((idx, prefix_len)) = [FOLDER_TAG_PREFIX, CATEGORY_TAG_PREFIX]
            .iter()
            .filter_map(|p| line.find(*p).map(|i| (i, p.len())))
            .min_by_key(|&(i, _)| i)
        else {
            // 缩进续行：拼到当前条目摘要。
            if current.is_some()
                && (line.starts_with(' ') || line.starts_with('\t'))
                && !trimmed.is_empty()
            {
                if let Some(last) = current.and_then(|i| hits.get_mut(i)) {
                    if !last.summary.is_empty() {
                        last.summary.push(' ');
                    }
                    last.summary.push_str(trimmed);
                    last.summary = last.summary.chars().take(SUMMARY_MAX_CHARS).collect();
                }
            }
            continue;
        };
        let rest = &line[idx + prefix_len..];
        let folder: String = rest
            .chars()
            .take_while(|c| {
                !c.is_whitespace() && *c != '|' && *c != ',' && *c != '"' && *c != ']'
            })
            .collect();
        if folder.is_empty() {
            current = None;
            continue;
        }
        let score = line
            .split_whitespace()
            .find_map(|w| w.strip_prefix("score=").and_then(|s| s.parse::<f64>().ok()))
            .unwrap_or(0.0);
        hits.push(SimilarHit {
            folder,
            summary: String::new(),
            score,
        });
        current = Some(hits.len() - 1);
    }
    hits
}

/// 从 v0.5.9 条目行提取百分比得分（`[resource 91%]` → 0.91）。
fn extract_percent_score(line: &str) -> Option<f64> {
    let pct = line.find('%')?;
    let head = &line[..pct];
    let bracket = head.rfind('[')?;
    let digits: String = head[bracket + 1..]
        .chars()
        .rev()
        .take_while(|c| c.is_ascii_digit())
        .collect::<Vec<char>>()
        .into_iter()
        .rev()
        .collect();
    if digits.is_empty() {
        return None;
    }
    digits
        .parse::<f64>()
        .ok()
        .map(|v| (v / 100.0).clamp(0.0, 1.0))
}

/// 条目行内的目录：folder=/category= 标签优先，再 URI 路径兜底。
fn line_folder(line: &str) -> Option<String> {
    for prefix in [FOLDER_TAG_PREFIX, CATEGORY_TAG_PREFIX] {
        if let Some(idx) = line.find(prefix) {
            let folder: String = line[idx + prefix.len()..]
                .chars()
                .take_while(|c| {
                    !c.is_whitespace() && *c != '"' && *c != ']' && *c != ',' && *c != '|'
                })
                .collect();
            if !folder.is_empty() {
                return Some(folder);
            }
        }
    }
    // URI 兜底：从行内资源路径还原目录。
    if let Some(idx) = line.find("resources/filesift/") {
        let candidate: String = line[idx..].chars().take_while(|c| !c.is_whitespace()).collect();
        let folder = folder_from_uri(&candidate);
        if !folder.is_empty() {
            return Some(folder);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// 归档索引（add_resource 上传指令 + multipart 上传）
// ---------------------------------------------------------------------------

/// 从 add_resource 响应文本提取带 token 的上传 URL。
fn extract_upload_url(text: &str) -> Option<String> {
    let start = text.find("http")?;
    let rest = &text[start..];
    let end = rest.chars().take_while(|c| !c.is_whitespace()).count();
    let url = &rest[..end];
    if url.contains("/api/v1/resources/") && url.contains("token=") {
        Some(url.to_string())
    } else {
        None
    }
}

/// 把文件索引进 OpenViking：add_resource 取上传指令 → multipart 上传。
///
/// best-effort：调用方失败只记日志，不阻塞主流程。目录以 folder= 标签写入（v0.2.2），
/// 分类时经验直投与相似文件目录还原据此。`label` 为描述中的来源标识（归档/库索引）。
pub fn index_file(
    client: &OvClient,
    local_path: &str,
    folder: &str,
    extra_tags: &[String],
    label: &str,
) -> Result<(), String> {
    let path = std::path::Path::new(local_path);
    let meta = std::fs::metadata(path).map_err(|e| format!("读取文件信息失败: {e}"))?;
    if meta.len() > MAX_INDEX_BYTES {
        return Err(format!(
            "文件超过 {} MB，跳过索引",
            MAX_INDEX_BYTES / 1024 / 1024
        ));
    }
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| local_path.to_string());

    let mut tags = vec![FILESIFT_TAG.to_string()];
    if !folder.is_empty() {
        tags.push(format!("{FOLDER_TAG_PREFIX}{folder}"));
    }
    tags.extend(extra_tags.iter().cloned());
    tags.sort();
    tags.dedup();

    let description = if folder.is_empty() {
        format!("FileSift {label}: {file_name}")
    } else {
        format!("FileSift {label}: {file_name} → {folder}")
    };
    let args = json!({
        "path": local_path,
        "parent": FILESIFT_PARENT,
        "tags": tags,
        "description": description,
    });
    let text = client.tool_call("add_resource", args)?;
    let url = extract_upload_url(&text)
        .ok_or_else(|| "add_resource 响应中未解析到上传地址".to_string())?;

    // multipart/form-data 上传（字段名 file，服务端自动摄取）。
    let bytes = std::fs::read(path).map_err(|e| format!("读取文件字节失败: {e}"))?;
    let boundary = "----filesiftboundary9f3c1e7a";
    let mut body: Vec<u8> = Vec::new();
    body.extend_from_slice(
        format!(
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{file_name}\"\r\nContent-Type: application/octet-stream\r\n\r\n"
        )
        .as_bytes(),
    );
    body.extend_from_slice(&bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

    let resp = client
        .client
        .post(&url)
        .header("Content-Type", format!("multipart/form-data; boundary={boundary}"))
        .body(body)
        .send()
        .map_err(|e| format!("上传失败: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("上传返回 {}", resp.status()));
    }
    Ok(())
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
        let info = parse_health(
            r#"{"status":"ok","healthy":true,"version":"v0.5.9","auth_mode":"api_key"}"#,
        );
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

    #[test]
    fn parse_find_text_json_array_legacy_category_tag() {
        // 旧索引（category= 标签）仍可解析。
        let text = r#"[{"uri": "viking://~/resources/filesift/a.txt", "tags": ["filesift=1", "category=20-知识/技术文章"], "summary": "综述", "score": 0.87}]"#;
        let hits = parse_find_text(text);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].folder, "20-知识/技术文章");
        assert_eq!(hits[0].summary, "综述");
        assert!((hits[0].score - 0.87).abs() < 1e-9);
    }

    #[test]
    fn parse_find_text_double_encoded_result() {
        // {"result": "<内嵌 JSON 字符串>"}（outputSchema 形态）。
        let inner = r#"[{"tags": ["category=30-资料/安装包"], "score": 0.6}]"#;
        let text = json!({"result": inner}).to_string();
        let hits = parse_find_text(&text);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].folder, "30-资料/安装包");
    }

    #[test]
    fn parse_find_text_folder_tag_preferred() {
        // folder= 优先于旧 category=。
        let text = r#"[{"tags": ["filesift=1", "category=旧/类目", "folder=新/目录"], "score": 0.7}]"#;
        let hits = parse_find_text(text);
        assert_eq!(hits[0].folder, "新/目录");
    }

    #[test]
    fn parse_find_text_uri_fallback_folder() {
        // 无目录标签 → 从 URI 路径还原目录。
        let text = r#"[{"uri": "viking://~/resources/filesift/10-项目/FileSift/notes.md", "score": 0.5}]"#;
        let hits = parse_find_text(text);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].folder, "10-项目/FileSift");
    }

    #[test]
    fn parse_find_text_formatted_lines() {
        let text = "- uri: viking://...\n  tags: filesift=1 category=20-知识/教程指南 score=0.42\n";
        let hits = parse_find_text(text);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].folder, "20-知识/教程指南");
        assert!((hits[0].score - 0.42).abs() < 1e-9);
    }

    #[test]
    fn parse_find_lines_folder_prefix() {
        let text = "  tags: filesift=1 folder=20-知识/教程指南 score=0.42\n";
        let hits = parse_find_text(text);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].folder, "20-知识/教程指南");
    }

    #[test]
    fn parse_find_text_v059_real_format() {
        // v0.5.9 实测 find 输出：条目行 `- [resource NN%] <uri> tags=[...]` + 缩进摘要行，
        // 条目间无空行。得分取百分比、目录取 folder= 标签、摘要取缩进行。
        let text = "Found 2 item(s):\n\n- [resource 91%] viking://user/u/resources/filesift/90-归档/量子实验记录/笔记.md tags=[\"filesift=1\", \"folder=90-归档/量子实验记录\"]\n    这是一份学习笔记，涵盖量子纠缠与贝尔不等式。\n- [resource 40%] viking://user/u/resources/filesift/20-知识/技术文章/其他.md tags=[\"filesift=1\", \"folder=20-知识/技术文章\"]\n    另一篇文档摘要。\n";
        let hits = parse_find_text(text);
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].folder, "90-归档/量子实验记录");
        assert!((hits[0].score - 0.91).abs() < 1e-9);
        assert_eq!(hits[0].summary, "这是一份学习笔记，涵盖量子纠缠与贝尔不等式。");
        assert_eq!(hits[1].folder, "20-知识/技术文章");
        assert!((hits[1].score - 0.40).abs() < 1e-9);
        assert_eq!(hits[1].summary, "另一篇文档摘要。");
    }

    #[test]
    fn parse_find_text_v059_summary_multiline_capped() {
        // 多条缩进摘要行拼接后截断到 SUMMARY_MAX_CHARS。
        let long = "折".repeat(100);
        let text = format!(
            "- [resource 80%] viking://user/u/resources/filesift/a/b.md tags=[\"folder=x/y\"]\n    {long}\n    第二行摘要\n"
        );
        let hits = parse_find_text(&text);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].summary.chars().count() <= SUMMARY_MAX_CHARS);
        assert!(hits[0].summary.starts_with('折'));
    }

    #[test]
    fn parse_find_text_v059_uri_fallback_folder() {
        // 无 folder 标签的条目 → URI 路径还原目录（user 主目录形态）。
        let text = "- [resource 70%] viking://user/u/resources/filesift/10-项目/FileSift/notes.md tags=[\"filesift=1\"]\n    摘要。\n";
        let hits = parse_find_text(text);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].folder, "10-项目/FileSift");
        assert!((hits[0].score - 0.70).abs() < 1e-9);
    }

    #[test]
    fn parse_find_text_v059_entry_without_folder_skipped() {
        // 无目录信息的条目被跳过，其摘要行不污染前一条目。
        let text = "- [resource 90%] viking://user/u/resources/filesift/a/b.md tags=[\"folder=x/y\"]\n    第一条摘要。\n- [resource 60%] some://other/place.md tags=[\"filesift=1\"]\n    游离摘要。\n";
        let hits = parse_find_text(text);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].summary, "第一条摘要。");
    }

    #[test]
    fn parse_find_text_garbage_is_empty() {
        assert!(parse_find_text("").is_empty());
        assert!(parse_find_text("no hits here").is_empty());
        // 无目录条目被跳过。
        assert!(parse_find_text(r#"[{"score": 0.9}]"#).is_empty());
    }

    #[test]
    fn extract_upload_url_from_instruction() {
        let text = "Local file detected — upload it.\n\nHTTP POST the file bytes to:\n\n  http://10.10.1.8:1933/api/v1/resources/temp_upload?token=dIG2JGWmRb\n\nexpires.";
        let url = extract_upload_url(text).unwrap();
        assert_eq!(url, "http://10.10.1.8:1933/api/v1/resources/temp_upload?token=dIG2JGWmRb");
        assert!(extract_upload_url("no url here").is_none());
        assert!(extract_upload_url("http://x/other?token=1").is_none()); // 非资源上传路径
    }

    #[test]
    fn ov_client_empty_base_errors() {
        assert!(OvClient::new("  ", "k").is_err());
    }

    #[test]
    fn search_similar_empty_query_is_ok() {
        let client = OvClient::new("http://127.0.0.1:9", "k").unwrap();
        let hits = search_similar(&client, "   ", 5).unwrap();
        assert!(hits.is_empty()); // 空查询不发请求。
    }
}

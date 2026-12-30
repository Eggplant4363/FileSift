//! LLM 分类器（DESIGN.md ⑤）：OpenAI 兼容客户端 + 提示词构建 + JSON 结果校验。
//!
//! 分类上下文 = 文件元数据 + 内容摘要 + （可选）OpenViking
//! 相似文件检索注入（v0.2 语义检索，调用方传入已格式化的块）
//! + （可选）经验直投目录（v0.2.2，强制 category 输出库内经验目录）。
//! 模型输出必须通过校验（置信度合法等），校验失败最多重试 2 次。
//! 归档目录由模型自主决策（v0.3.5 起类目树移除）：库内经验优先，
//! 无经验时模型自拟目录名；路径经 sanitize 校验（config::sanitize_category_path），
//! 目录不存在时由归档流程自动创建。

use std::time::Instant;
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{ModelConfig, sanitize_category_path};

/// 分类请求上下文（文件元数据 + 内容摘要）。
pub struct ClassifyInput<'a> {
    pub file_name: &'a str,
    pub ext: &'a str,
    pub size: u64,
    pub source_inbox: &'a str,
    pub excerpt: Option<&'a str>,
    /// 跨文件记忆块（v0.3.8）：同名关联文件的近期决策摘要，None 表示不注入。
    pub memory: Option<&'a str>,
}

/// 分类结果（对应 DESIGN.md ⑤ 的 JSON 契约）。
#[derive(Debug, Clone, PartialEq)]
pub struct ClassifyResult {
    pub category: String,
    pub tags: Vec<String>,
    pub new_name: Option<String>,
    pub summary: String,
    pub confidence: f64,
    pub reason: String,
}

/// 单次请求超时（本地模型生成较慢，给足余量）。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(120);
/// 输出校验失败时的最大尝试次数（含首次）。
const MAX_ATTEMPTS: usize = 3;

/// 构建分类提示词（纯函数，便于测试）。
///
/// `similar` 为 OpenViking 相似文件检索结果的格式化块（v0.2 语义检索
/// 注入）；None 表示不注入。
/// `experience_folder` 为经验直投目录（v0.2.2）：Some 时提示词以归档目录
/// 指令替代自主决策段，category 必须输出该目录（管线解析后硬覆盖）。
/// 无经验直投时归档目录由模型自主决策：库内现有目录与相似文件经验优先，
/// 确需新建时才自拟目录（可含子目录），目录不存在时自动创建。
/// `library_dirs` 为库根下现有目录的格式化参考块（v0.3.6 目录结构感知），
/// 仅在自主决策分支注入（经验直投分支目录已定，无需参考）。
///
/// `input.memory` 为跨文件记忆块（v0.3.8）：近期同名关联文件的分类决策，
/// 帮助模型对同一项目的文件保持一致的目录选择。
pub fn build_prompt(
    input: &ClassifyInput,
    similar: Option<&str>,
    experience_folder: Option<&str>,
    folder_readme: Option<&str>,
    library_dirs: Option<&str>,
) -> String {
    let mut p = String::new();
    p.push_str("你是一名文件分类助手。请对下面的文件进行分类，并只输出一个严格的 JSON 对象。\n\n");
    if let Some(folder) = experience_folder {
        // 经验直投（v0.2.2）：目录由库内经验决定。
        p.push_str("## 归档目录（库内经验决定）\n");
        p.push_str(&format!("本文件将根据库内相似文件的经验直接归档到目录：{folder}\n"));
        p.push_str("category 字段必须输出该目录路径（不要输出其他目录）。\n");
        p.push_str("你仍需要给出符合命名规范的重命名建议、标签、一句话摘要、置信度与理由。\n");
        // 目标目录 README（v0.2.6）：经验命中后读取目录说明，辅助命名/标签/摘要。
        if let Some(readme) = folder_readme {
            p.push_str(&format!("\n## 目标目录说明\n目录 {folder} 的 README（供重命名/标签/摘要参考）：\n{readme}\n"));
        }
        p.push_str("\n");
    } else {
        // 目录自主决策：库内现有目录与相似文件经验优先、模型命名补位，可自建子目录。
        p.push_str("## 归档目录（由你自主决定）\n");
        p.push_str("归档目录由你自主决策：优先沿用下方「库内现有目录」与「库内相似文件」中已有的目录；确需新建时才自主命名一个简洁的目录（可含子目录）；目录不存在时会进入审核队列由用户确认创建。\n");
        p.push_str("目录最多两级、用 / 连接，每段名称简洁（20 字以内），不得包含 \\ / : * ? \" < > | 字符。\n\n");
    }
    p.push_str("## 命名规范\n");
    p.push_str("{日期}_{来源}_{主题}[_v{版本}].{扩展名}，例：2026-12-18_微信_量子计算综述_v1.pdf。\n");
    p.push_str("来源从上下文推断（微信/QQ/邮件/手动），主题简洁达意；若保留原名更实用，new_name 可输出 null。\n\n");
    p.push_str("## 文件信息\n");
    p.push_str(&format!("- 文件名：{}\n", input.file_name));
    p.push_str(&format!(
        "- 扩展名：{}\n",
        if input.ext.is_empty() { "（无）" } else { input.ext }
    ));
    p.push_str(&format!("- 大小：{} 字节\n", input.size));
    p.push_str(&format!("- 来源收件箱：{}\n\n", input.source_inbox));
    p.push_str("## 内容摘要（可能已截断）\n");
    p.push_str(
        input
            .excerpt
            .unwrap_or("（未提取到文本内容，请仅依据元数据判断）"),
    );
    if input.excerpt.is_some() {
        p.push_str("\n分类时以「内容摘要」为主要依据，文件名与扩展名仅作辅助参考。\n");
    }
    match similar {
        Some(block) => {
            p.push_str("\n");
            p.push_str(block);
        }
        None => p.push_str("\n"),
    }
    // 库内现有目录参考块（v0.3.6）：仅自主决策分支注入，经验直投目录已定。
    if experience_folder.is_none() {
        if let Some(dirs) = library_dirs {
            p.push_str("\n");
            p.push_str(dirs);
        }
    }
    // 跨文件记忆块（v0.3.8）：同名关联文件的近期决策，帮助保持目录一致性。
    if let Some(memory) = input.memory {
        p.push_str("\n");
        p.push_str(memory);
    }
    p.push_str("\n## 输出要求\n");
    p.push_str("只输出一个 JSON 对象，不要用 markdown 代码块，不要输出其他文字：\n");
    p.push_str("{\"category\": \"目录完整路径\", \"tags\": [\"标签1\", \"标签2\"], \"new_name\": \"新文件名或null\", \"summary\": \"一句话内容摘要\", \"confidence\": 0.92, \"reason\": \"一句话分类理由\"}\n\n");
    p.push_str("要求：\n");
    p.push_str("1. category 输出「归档目录」说明中确定的目录路径。\n");
    p.push_str("2. tags 给 2-5 个简洁的中文标签。\n");
    p.push_str("3. confidence 是 0 到 1 之间的小数，表示你的确定程度。\n");
    p.push_str("4. 拿不准时 confidence 给低值，reason 说明不确定原因。\n");
    p
}

/// 剥掉模型可能包裹的 markdown 代码块。
fn strip_code_fence(s: &str) -> &str {
    let s = s
        .strip_prefix("```json")
        .or_else(|| s.strip_prefix("```"))
        .unwrap_or(s);
    s.strip_suffix("```").unwrap_or(s).trim()
}

/// 解析并校验模型输出（纯函数，便于测试）。
///
/// 校验点：JSON 合法、category 为合法目录路径（sanitize 后返回，目录不存在时
/// 由归档流程创建）、confidence 截断到 0..1、tags 去空去重限量、
/// new_name 的 "null" 字符串视为无建议。
pub fn parse_result(text: &str) -> Result<ClassifyResult, String> {
    let json_str = strip_code_fence(text.trim());
    let value: Value =
        serde_json::from_str(json_str).map_err(|e| format!("模型输出不是合法 JSON: {e}"))?;

    let category_raw = value
        .get("category")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if category_raw.is_empty() {
        return Err("模型输出缺少 category 字段".to_string());
    }
    // 目录路径一律 sanitize 校验（非法则重试）；不存在时归档流程自动创建。
    let category = sanitize_category_path(&category_raw).ok_or_else(|| {
        format!("目录路径不合法（最多两级，每段 20 字以内，不含 \\ / : * ? \" < > |）: {category_raw}")
    })?;

    let mut tags: Vec<String> = value
        .get("tags")
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|t| t.as_str())
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();
    // 去重（保持顺序），再限量 8 个。
    let mut seen = std::collections::HashSet::new();
    tags.retain(|t| seen.insert(t.clone()));
    tags.truncate(8);

    let new_name = value
        .get("new_name")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty() && s != "null");

    let summary = value
        .get("summary")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    let confidence = value
        .get("confidence")
        .and_then(|v| v.as_f64())
        .unwrap_or(0.0)
        .clamp(0.0, 1.0);

    let reason = value
        .get("reason")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    Ok(ClassifyResult {
        category,
        tags,
        new_name,
        summary,
        confidence,
        reason,
    })
}

fn truncate(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

/// 给请求加 Bearer 鉴权头（api_key 为空则不加）。
fn apply_auth(
    req: reqwest::blocking::RequestBuilder,
    api_key: &str,
) -> reqwest::blocking::RequestBuilder {
    let key = api_key.trim();
    if key.is_empty() {
        req
    } else {
        req.bearer_auth(key)
    }
}

/// 调用 OpenAI 兼容接口分类（阻塞式，供串行队列线程使用）。
///
/// 网络错误/服务错误立即返回（文件转入 waiting_model 等待重试）；
/// 输出校验失败时重试，最多 [`MAX_ATTEMPTS`] 次。
/// `experience_folder` 为经验直投目录（v0.2.2），Some 时提示词强制
/// category 输出该目录。`folder_readme` 为经验命中目录的 README 内容
/// （v0.2.6），Some 时注入提示词辅助命名/标签/摘要。
/// library_dirs 为库根下现有目录参考块（v0.3.6），自主决策分支注入。
pub fn classify(
    model: &ModelConfig,
    input: &ClassifyInput,
    similar: Option<&str>,
    experience_folder: Option<&str>,
    folder_readme: Option<&str>,
    library_dirs: Option<&str>,
) -> Result<ClassifyResult, String> {
    let prompt = build_prompt(
        input,
        similar,
        experience_folder,
        folder_readme,
        library_dirs,
    );
    let client = reqwest::blocking::Client::builder()
        .timeout(REQUEST_TIMEOUT)
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;

    let url = format!("{}/v1/chat/completions", model.endpoint.trim_end_matches('/'));
    let mut last_err = String::new();

    for attempt in 1..=MAX_ATTEMPTS {
        let body = json!({
            "model": model.model,
            "messages": [
                {"role": "system", "content": "你是一名严谨的文件分类助手，只输出严格的 JSON。"},
                {"role": "user", "content": prompt}
            ],
            "max_tokens": model.max_tokens,
            "temperature": model.temperature,
            "reasoning_effort": "low"
        });

        let resp = match apply_auth(client.post(&url).json(&body), &model.api_key).send() {
            Ok(r) => r,
            // 网络错误不重试：模型离线是常态场景，交给 waiting_model 重试机制。
            Err(e) => return Err(format!("模型请求失败: {e}")),
        };

        if !resp.status().is_success() {
            let status = resp.status();
            let text = resp.text().unwrap_or_default();
            return Err(format!(
                "模型服务返回 {status}: {}",
                truncate(&text, 200)
            ));
        }

        let value: Value = resp
            .json()
            .map_err(|e| format!("模型响应解析失败: {e}"))?;
        let content = value
            .pointer("/choices/0/message/content")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        if content.trim().is_empty() {
            last_err = "模型返回空内容".to_string();
            log::warn!("分类第 {attempt} 次尝试: {last_err}");
            continue;
        }

        match parse_result(content) {
            Ok(result) => return Ok(result),
            Err(e) => {
                last_err = e;
                log::warn!("分类第 {attempt} 次尝试校验失败: {last_err}");
            }
        }
    }

    Err(format!("模型输出重试后仍不合法: {last_err}"))
}

/// 探测模型服务是否在线（GET /v1/models，短超时）。
pub fn check_online(endpoint: &str, api_key: &str) -> bool {
    let client = match reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(3))
        .build()
    {
        Ok(c) => c,
        Err(_) => return false,
    };
    let url = format!("{}/v1/models", endpoint.trim_end_matches('/'));
    apply_auth(client.get(url), api_key)
        .send()
        .map(|r| r.status().is_success())
        .unwrap_or(false)
}

/// 模型连通性测试结果（设置页「测试连接」）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct TestResult {
    /// 补全请求往返耗时（毫秒）。
    pub latency_ms: u64,
    /// 模型回复预览（截断到 60 字符）。
    pub preview: String,
}

/// 测试模型连接：发一个小补全请求验证连通 + 鉴权 + 生成能力。
///
/// 连接失败/服务错误/空回复都返回明确的中文错误（设置页直接展示）。
pub fn test_model(endpoint: &str, model: &str, api_key: &str) -> Result<TestResult, String> {
    let base = endpoint.trim_end_matches('/');
    if base.is_empty() {
        return Err("接口地址不能为空".to_string());
    }
    let client = reqwest::blocking::Client::builder()
        .build()
        .map_err(|e| format!("创建 HTTP 客户端失败: {e}"))?;

    let body = json!({
        "model": model,
        "messages": [{"role": "user", "content": "请只回复两个字：收到"}],
        // 推理型模型（如 Qwen4）会先消耗 reasoning tokens，给足余量避免 content 被截断。
        "max_tokens": 512,
        "temperature": 0.0,
        "stream": false
    });
    let start = Instant::now();
    let resp = apply_auth(
        client.post(format!("{base}/v1/chat/completions")).json(&body),
        api_key,
    )
    .timeout(Duration::from_secs(30))
    .send();
    let resp = match resp {
        Ok(r) => r,
        Err(e) => {
            if e.is_connect() {
                return Err(format!("无法连接模型服务 {base}: {e}"));
            }
            return Err(format!("模型请求失败: {e}"));
        }
    };
    let status = resp.status();
    let value: Value = resp
        .json()
        .map_err(|e| format!("模型响应解析失败: {e}"))?;
    if !status.is_success() {
        let detail = value
            .pointer("/error/message")
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim();
        if detail.is_empty() {
            return Err(format!(
                "模型服务返回 {status}: {}",
                truncate(&serde_json::to_string(&value).unwrap_or_default(), 200)
            ));
        }
        return Err(format!("模型服务返回 {status}: {detail}"));
    }
    let latency_ms = start.elapsed().as_millis() as u64;
    let content = value
        .pointer("/choices/0/message/content")
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .trim()
        .to_string();
    if content.is_empty() {
        let finish = value
            .pointer("/choices/0/finish_reason")
            .and_then(|v| v.as_str())
            .unwrap_or("unknown");
        return Err(format!("模型返回空内容（finish_reason: {finish}，请检查模型名称是否正确）"));
    }
    Ok(TestResult {
        latency_ms,
        preview: truncate(&content, 60),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input<'a>(excerpt: Option<&'a str>) -> ClassifyInput<'a> {
        ClassifyInput {
            file_name: "报告.txt",
            ext: "txt",
            size: 1234,
            source_inbox: r"C:\Inbox",
            excerpt,
            memory: None,
        }
    }

    #[test]
    fn build_prompt_includes_cross_file_memory() {
        let mut i = input(Some("内容"));
        i.memory = Some("## 跨文件记忆（近期关联决策）\n- basalt引擎说明.txt → 10-项目/basalt 标签:引擎");
        let p = build_prompt(&i, None, None, None, None);
        assert!(p.contains("## 跨文件记忆"));
        assert!(p.contains("basalt引擎说明.txt"));
        // 无记忆时不注入该块
        let p2 = build_prompt(&input(Some("内容")), None, None, None, None);
        assert!(!p2.contains("跨文件记忆"));
    }

    #[test]
    fn build_prompt_contains_key_parts() {
        let p = build_prompt(&input(Some("量子计算综述内容")), None, None, None, None);
        assert!(p.contains("由你自主决定"));
        assert!(p.contains("报告.txt"));
        assert!(p.contains("1234 字节"));
        assert!(p.contains(r"C:\Inbox"));
        assert!(p.contains("量子计算综述内容"));
        assert!(p.contains("\"category\""));
        assert!(p.contains("confidence"));
    }

    #[test]
    fn build_prompt_handles_missing_excerpt() {
        let p = build_prompt(&input(None), None, None, None, None);
        assert!(p.contains("未提取到文本内容"));
    }

    #[test]
    fn build_prompt_experience_folder_wins_over_free_mode() {
        let p = build_prompt(&input(Some("内容")), None, Some("量子物理"), None, None);
        assert!(p.contains("库内经验决定"));
        assert!(!p.contains("由你自主决定"));
    }
    #[test]
    fn build_prompt_injects_library_dirs() {
        // v0.3.6：自主决策分支注入库内现有目录参考块；经验直投分支不注入。
        let dirs = "## 库内现有目录\n- 健身记录\n- 20-知识\n";
        let p = build_prompt(&input(Some("内容")), None, None, None, Some(dirs));
        assert!(p.contains("库内现有目录"));
        assert!(p.contains("健身记录"));
        assert!(p.contains("优先沿用"));
        let p2 = build_prompt(&input(Some("内容")), None, Some("20-知识/技术文章"), None, Some(dirs));
        assert!(!p2.contains("库内现有目录"));
    }

    #[test]
    fn parse_valid_json() {
        let json = r#"{"category": "20-知识/技术文章", "tags": ["量子", "综述"], "new_name": "2026-12-18_微信_量子计算综述_v1.txt", "summary": "一篇综述", "confidence": 0.92, "reason": "内容为学术综述"}"#;
        let r = parse_result(json).unwrap();
        assert_eq!(r.category, "20-知识/技术文章");
        assert_eq!(r.tags, vec!["量子", "综述"]);
        assert_eq!(r.new_name.as_deref(), Some("2026-12-18_微信_量子计算综述_v1.txt"));
        assert_eq!(r.confidence, 0.92);
        assert_eq!(r.summary, "一篇综述");
    }

    #[test]
    fn parse_strips_code_fence() {
        let json = "```json\n{\"category\": \"10-项目\", \"confidence\": 0.5}\n```";
        let r = parse_result(json).unwrap();
        assert_eq!(r.category, "10-项目");
    }

    #[test]
    fn parse_sanitize_unknown_path() {
        // 模型自拟路径 → sanitize 校验通过（目录不存在时由归档流程创建）。
        let json = r#"{"category": "99-幻觉/不存在", "confidence": 0.9}"#;
        let r = parse_result(json).unwrap();
        assert_eq!(r.category, "99-幻觉/不存在");
    }

    #[test]
    fn parse_rejects_missing_category() {
        let err = parse_result(r#"{"confidence": 0.9}"#).unwrap_err();
        assert!(err.contains("缺少 category"), "unexpected: {err}");
    }

    #[test]
    fn parse_rejects_invalid_json() {
        let err = parse_result("not json at all").unwrap_err();
        assert!(err.contains("不是合法 JSON"), "unexpected: {err}");
    }

    #[test]
    fn parse_clamps_confidence() {
        let r = parse_result(r#"{"category": "10-项目", "confidence": 1.7}"#).unwrap();
        assert_eq!(r.confidence, 1.0);
        let r = parse_result(r#"{"category": "10-项目", "confidence": -0.3}"#).unwrap();
        assert_eq!(r.confidence, 0.0);
        // 缺失 confidence → 0。
        let r = parse_result(r#"{"category": "10-项目"}"#).unwrap();
        assert_eq!(r.confidence, 0.0);
    }

    #[test]
    fn parse_tags_dedup_and_limit() {
        let tags: Vec<String> = (0..12).map(|i| format!("标签{i}")).collect();
        let json = format!(
            r#"{{"category": "10-项目", "tags": ["重复", "重复", {}]}}"#,
            tags.iter()
                .map(|t| format!("\"{t}\""))
                .collect::<Vec<_>>()
                .join(",")
        );
        let r = parse_result(&json).unwrap();
        assert_eq!(r.tags.len(), 8, "tags 应截断到 8 个");
        assert_eq!(r.tags[0], "重复");
        assert!(!r.tags.contains(&"重复".to_string()) || r.tags.iter().filter(|t| *t == "重复").count() == 1);
    }

    #[test]
    fn parse_new_name_null_string_is_none() {
        let r = parse_result(r#"{"category": "10-项目", "new_name": "null"}"#).unwrap();
        assert_eq!(r.new_name, None);
        let r = parse_result(r#"{"category": "10-项目", "new_name": "  "}"#).unwrap();
        assert_eq!(r.new_name, None);
    }

    #[test]
    fn classify_unreachable_endpoint_errors_fast() {
        let model = ModelConfig {
            endpoint: "http://127.0.0.1:9".to_string(), // discard 端口，必然连接拒绝
            model: "test".to_string(),
            api_key: String::new(),
            auto_threshold: 0.85,
            max_batch: 5,
            temperature: 0.1,
            max_tokens: 2048,
            context_tokens: 8192,
        };
        let err = classify(&model, &input(Some("内容")), None, None, None, None).unwrap_err();
        assert!(err.contains("模型请求失败"), "unexpected: {err}");
    }

    #[test]
    fn check_online_unreachable_is_false() {
        assert!(!check_online("http://127.0.0.1:9", ""));
    }

    #[test]
    fn parse_accepts_suggested_folder() {
        // 模型自拟目录 → sanitize 后通过（由归档流程创建）。
        let json = r#"{"category": "20-知识/健身记录", "confidence": 0.8, "reason": "知识下无健身"}"#;
        let r = parse_result(json).unwrap();
        assert_eq!(r.category, "20-知识/健身记录");
        // 带非法字符 → 清洗后通过。
        let r = parse_result(
            r#"{"category": " 40-生活 / 记账:笔记 ", "confidence": 0.7}"#,
        )
        .unwrap();
        assert_eq!(r.category, "40-生活/记账笔记");
    }

    #[test]
    fn parse_rejects_invalid_folder() {
        // 超过两级 → 校验失败（触发重试）。
        let err = parse_result(r#"{"category": "a/b/c", "confidence": 0.9}"#).unwrap_err();
        assert!(err.contains("目录路径不合法"), "unexpected: {err}");
        // 全非法字符 → 失败。
        let err = parse_result(r#"{"category": "***", "confidence": 0.9}"#).unwrap_err();
        assert!(err.contains("目录路径不合法"), "unexpected: {err}");
    }

    #[test]
    fn test_model_unreachable_errors() {
        let err = test_model("http://127.0.0.1:9", "test", "").unwrap_err();
        assert!(err.contains("无法连接模型服务"), "unexpected: {err}");
        // 空地址。
        assert!(test_model("  ", "test", "").is_err());
    }

    #[test]
    fn build_prompt_includes_similar_block() {
        let block = "## 库内相似文件（OpenViking 语义检索）\n- 20-知识/技术文章 | 0.87 | 综述\n归类时参考相似文件的类目保持一致。\n";
        let with = build_prompt(&input(Some("内容")), Some(block), None, None, None);
        assert!(with.contains("库内相似文件"));
        assert!(with.contains("20-知识/技术文章"));
        // 块位于内容摘要与输出要求之间（指令段的「库内相似文件」措辞不算块头）。
        let excerpt_pos = with.find("内容摘要").unwrap();
        let block_pos = with.find("## 库内相似文件").unwrap();
        let output_pos = with.find("输出要求").unwrap();
        assert!(excerpt_pos < block_pos && block_pos < output_pos);
        // 不注入时无块。
        let without = build_prompt(&input(Some("内容")), None, None, None, None);
        assert!(!without.contains("## 库内相似文件"));
    }

    #[test]
    fn build_prompt_experience_folder_forces_category() {
        // 经验直投：归档目录指令替代自主决策段，category 必须输出经验目录。
        let p = build_prompt(&input(Some("内容")), None, Some("20-知识/技术文章"), None, None);
        assert!(p.contains("归档目录（库内经验决定）"));
        assert!(p.contains("直接归档到目录：20-知识/技术文章"));
        assert!(p.contains("category 字段必须输出该目录路径"));
        assert!(!p.contains("由你自主决定"));
        // 命名规范仍在。
        assert!(p.contains("## 命名规范"));
        // 无经验时提示词为自主决策段。
        let plain = build_prompt(&input(Some("内容")), None, None, None, None);
        assert!(plain.contains("归档目录（由你自主决定）"));
        assert!(!plain.contains("归档目录（库内经验决定）"));
    }

    #[test]
    fn prompt_injects_folder_readme_for_experience() {
        // v0.2.6：经验命中后注入目标目录 README，辅助命名/标签/摘要。
        let p = build_prompt(&input(Some("内容")), None, Some("20-知识/技术文章"), Some("放技术文章与教程"), None);
        assert!(p.contains("## 目标目录说明"));
        assert!(p.contains("目录 20-知识/技术文章 的 README"));
        assert!(p.contains("放技术文章与教程"));
        // 无 README 时不出现该段。
        let p2 = build_prompt(&input(Some("内容")), None, Some("20-知识/技术文章"), None, None);
        assert!(!p2.contains("## 目标目录说明"));
        // 非经验分支即使有 readme 也不注入（仅经验直投用）。
        let p3 = build_prompt(&input(Some("内容")), None, None, Some("无关说明"), None);
        assert!(!p3.contains("## 目标目录说明"));
    }
}

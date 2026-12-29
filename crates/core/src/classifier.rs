//! LLM 分类器（DESIGN.md ⑤）：OpenAI 兼容客户端 + 提示词构建 + JSON 结果校验。
//!
//! 分类上下文 = 类目树 + 文件元数据 + 内容摘要 + （可选）OpenViking
//! 相似文件检索注入（v0.2 语义检索，调用方传入已格式化的块）
//! + （可选）经验直投目录（v0.2.2，强制 category 输出库内经验目录）。
//! 模型输出必须通过校验（置信度合法等），校验失败最多重试 2 次。
//! 类目允许模型建议新路径（sanitize 校验后由管线/审核流程创建，
//! 见 config::sanitize_category_path）。

use std::time::Instant;
use std::time::Duration;

use serde_json::{Value, json};

use crate::config::{Category, ModelConfig, category_exists, sanitize_category_path};

/// 分类请求上下文（文件元数据 + 内容摘要 + 类目树）。
pub struct ClassifyInput<'a> {
    pub file_name: &'a str,
    pub ext: &'a str,
    pub size: u64,
    pub source_inbox: &'a str,
    pub excerpt: Option<&'a str>,
    pub categories: &'a [Category],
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

/// 把类目树渲染为缩进列表（提示词用）。
pub fn render_categories(categories: &[Category]) -> String {
    let mut out = String::new();
    render_recursive(categories, 0, &mut out);
    out
}

fn render_recursive(nodes: &[Category], depth: usize, out: &mut String) {
    for n in nodes {
        let name = n.name.trim();
        if name.is_empty() {
            continue;
        }
        out.push_str(&"  ".repeat(depth));
        out.push_str(name);
        out.push('\n');
        render_recursive(&n.children, depth + 1, out);
    }
}

/// 构建分类提示词（纯函数，便于测试）。
///
/// `similar` 为 OpenViking 相似文件检索结果的格式化块（v0.2 语义检索
/// 注入）；None 表示不注入。
/// `experience_folder` 为经验直投目录（v0.2.2）：Some 时提示词以归档目录
/// 指令替代类目树，category 必须输出该目录（管线解析后硬覆盖）。
/// 类目树为空（用户未设置分类目录）且非经验直投时进入自由目录模式
/// （v0.2.4）：不展示类目树，归档目录由库内相似文件经验优先决定。
/// 模型建议的新目录一律进审核队列（v0.2.5）：用户采纳后才创建目录并归档。
pub fn build_prompt(
    input: &ClassifyInput,
    similar: Option<&str>,
    experience_folder: Option<&str>,
    folder_readme: Option<&str>,
) -> String {
    let mut p = String::new();
    p.push_str("你是一名文件分类助手。请对下面的文件进行分类，并只输出一个严格的 JSON 对象。\n\n");
    if let Some(folder) = experience_folder {
        // 经验直投（v0.2.2）：目录由库内经验决定，不再展示类目树。
        p.push_str("## 归档目录（库内经验决定）\n");
        p.push_str(&format!("本文件将根据库内相似文件的经验直接归档到目录：{folder}\n"));
        p.push_str("category 字段必须输出该目录路径（不要输出其他类目，也不要建议新类目）。\n");
        p.push_str("你仍需要给出符合命名规范的重命名建议、标签、一句话摘要、置信度与理由。\n");
        // 目标目录 README（v0.2.6）：经验命中后读取目录说明，辅助命名/标签/摘要。
        if let Some(readme) = folder_readme {
            p.push_str(&format!("\n## 目标目录说明\n目录 {folder} 的 README（供重命名/标签/摘要参考）：\n{readme}\n"));
        }
        p.push_str("\n");
    } else if input.categories.is_empty() {
        // 自由目录模式（v0.2.4）：未设置类目树，目录由库内经验优先、模型命名补位。
        p.push_str("## 归档目录（未设置类目树）\n");
        p.push_str("用户未设置分类目录，归档目录由你决定：优先沿用下方「库内相似文件」所在的目录；没有可参考的相似文件时，提议一个简洁的新目录名。\n");
        p.push_str("目录最多两级、用 / 连接，每段名称简洁（20 字以内），不得包含 \\ / : * ? \" < > | 字符。\n\n");
    } else {
        p.push_str("## 类目树\n");
        p.push_str("category 优先从下面的类目树中选择（用 / 连接的完整路径，如 \"20-知识/技术文章\"；也可以选顶层类目）。\n");
        p.push_str("如果现有类目确实都不合适，可以建议一个新类目：最多两级、用 / 连接（如 \"20-知识/健身记录\"），每段名称简洁（20 字以内），不得包含 \\ / : * ? \" < > | 字符；reason 中说明为什么现有类目不够用。\n");
        p.push_str(&render_categories(input.categories));
        p.push_str("\n");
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
    p.push_str("\n## 输出要求\n");
    p.push_str("只输出一个 JSON 对象，不要用 markdown 代码块，不要输出其他文字：\n");
    p.push_str("{\"category\": \"类目完整路径\", \"tags\": [\"标签1\", \"标签2\"], \"new_name\": \"新文件名或null\", \"summary\": \"一句话内容摘要\", \"confidence\": 0.92, \"reason\": \"一句话分类理由\"}\n\n");
    p.push_str("要求：\n");
    if experience_folder.is_none() && input.categories.is_empty() {
        p.push_str("1. category 输出「归档目录」说明中确定的目录路径。\n");
    } else {
        p.push_str("1. category 优先使用类目树中真实存在的路径；确实没有合适类目时才建议新路径（最多两级、名称合法简洁）。\n");
    }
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
/// 校验点：JSON 合法、category 为树内路径或合法的新类目建议（sanitize 后返回）、
/// confidence 截断到 0..1、tags 去空去重限量、new_name 的 "null" 字符串视为无建议。
pub fn parse_result(text: &str, categories: &[Category]) -> Result<ClassifyResult, String> {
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
    // 树内路径原样使用；否则视为模型的新类目建议，sanitize 校验（非法则重试）。
    let category = if category_exists(categories, &category_raw) {
        category_raw
    } else {
        sanitize_category_path(&category_raw).ok_or_else(|| {
            format!("类目路径不合法（最多两级，每段 20 字以内，不含 \\ / : * ? \" < > |）: {category_raw}")
        })?
    };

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
pub fn classify(
    model: &ModelConfig,
    input: &ClassifyInput,
    similar: Option<&str>,
    experience_folder: Option<&str>,
    folder_readme: Option<&str>,
) -> Result<ClassifyResult, String> {
    let prompt = build_prompt(
        input,
        similar,
        experience_folder,
        folder_readme,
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
            "max_tokens": 2048,
            "temperature": 0.1,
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

        match parse_result(content, input.categories) {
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
    use crate::config::AppConfig;

    fn tree() -> Vec<crate::config::Category> {
        AppConfig::default().categories
    }

    fn input<'a>(excerpt: Option<&'a str>) -> ClassifyInput<'a> {
        ClassifyInput {
            file_name: "报告.txt",
            ext: "txt",
            size: 1234,
            source_inbox: r"C:\Inbox",
            excerpt,
            // 测试内泄漏类目树，让返回值可以带 'static 生命周期。
            categories: Box::leak(tree().into_boxed_slice()),
        }
    }

    #[test]
    fn render_categories_is_indented() {
        let rendered = render_categories(&tree());
        assert!(rendered.contains("10-项目\n"));
        assert!(rendered.contains("  Basalt\n"));
        assert!(rendered.contains("20-知识\n"));
        assert!(rendered.contains("  技术文章\n"));
    }

    #[test]
    fn build_prompt_contains_key_parts() {
        let p = build_prompt(&input(Some("量子计算综述内容")), None, None, None);
        assert!(p.contains("10-项目"));
        assert!(p.contains("报告.txt"));
        assert!(p.contains("1234 字节"));
        assert!(p.contains(r"C:\Inbox"));
        assert!(p.contains("量子计算综述内容"));
        assert!(p.contains("\"category\""));
        assert!(p.contains("confidence"));
    }

    #[test]
    fn build_prompt_handles_missing_excerpt() {
        let p = build_prompt(&input(None), None, None, None);
        assert!(p.contains("未提取到文本内容"));
    }

    /// 自由目录模式输入：类目树为空。
    fn input_free(excerpt: Option<&'static str>) -> ClassifyInput<'static> {
        ClassifyInput {
            file_name: "报告.txt",
            ext: "txt",
            size: 1234,
            source_inbox: r"C:\Inbox",
            excerpt,
            categories: Box::leak(Vec::<crate::config::Category>::new().into_boxed_slice()),
        }
    }

    #[test]
    fn build_prompt_free_mode_when_tree_empty() {
        let p = build_prompt(&input_free(Some("量子计算综述内容")), None, None, None);
        assert!(p.contains("未设置类目树"));
        assert!(p.contains("优先沿用下方「库内相似文件」所在的目录"));
        assert!(!p.contains("## 类目树"));
        assert!(p.contains("category 输出「归档目录」说明中确定的目录路径"));
    }

    #[test]
    fn build_prompt_experience_folder_wins_over_free_mode() {
        let p = build_prompt(&input_free(Some("内容")), None, Some("量子物理"), None);
        assert!(p.contains("库内经验决定"));
        assert!(!p.contains("未设置类目树"));
    }

    #[test]
    fn parse_valid_json() {
        let json = r#"{"category": "20-知识/技术文章", "tags": ["量子", "综述"], "new_name": "2026-12-18_微信_量子计算综述_v1.txt", "summary": "一篇综述", "confidence": 0.92, "reason": "内容为学术综述"}"#;
        let r = parse_result(json, &tree()).unwrap();
        assert_eq!(r.category, "20-知识/技术文章");
        assert_eq!(r.tags, vec!["量子", "综述"]);
        assert_eq!(r.new_name.as_deref(), Some("2026-12-18_微信_量子计算综述_v1.txt"));
        assert_eq!(r.confidence, 0.92);
        assert_eq!(r.summary, "一篇综述");
    }

    #[test]
    fn parse_strips_code_fence() {
        let json = "```json\n{\"category\": \"10-项目\", \"confidence\": 0.5}\n```";
        let r = parse_result(json, &tree()).unwrap();
        assert_eq!(r.category, "10-项目");
    }

    #[test]
    fn parse_treats_unknown_category_as_suggestion() {
        // 树外但合法的路径 → 作为新类目建议接受（M5 起由管线/审核流程创建）。
        let json = r#"{"category": "99-幻觉/不存在", "confidence": 0.9}"#;
        let r = parse_result(json, &tree()).unwrap();
        assert_eq!(r.category, "99-幻觉/不存在");
    }

    #[test]
    fn parse_rejects_missing_category() {
        let err = parse_result(r#"{"confidence": 0.9}"#, &tree()).unwrap_err();
        assert!(err.contains("缺少 category"), "unexpected: {err}");
    }

    #[test]
    fn parse_rejects_invalid_json() {
        let err = parse_result("not json at all", &tree()).unwrap_err();
        assert!(err.contains("不是合法 JSON"), "unexpected: {err}");
    }

    #[test]
    fn parse_clamps_confidence() {
        let r = parse_result(r#"{"category": "10-项目", "confidence": 1.7}"#, &tree()).unwrap();
        assert_eq!(r.confidence, 1.0);
        let r = parse_result(r#"{"category": "10-项目", "confidence": -0.3}"#, &tree()).unwrap();
        assert_eq!(r.confidence, 0.0);
        // 缺失 confidence → 0。
        let r = parse_result(r#"{"category": "10-项目"}"#, &tree()).unwrap();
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
        let r = parse_result(&json, &tree()).unwrap();
        assert_eq!(r.tags.len(), 8, "tags 应截断到 8 个");
        assert_eq!(r.tags[0], "重复");
        assert!(!r.tags.contains(&"重复".to_string()) || r.tags.iter().filter(|t| *t == "重复").count() == 1);
    }

    #[test]
    fn parse_new_name_null_string_is_none() {
        let r = parse_result(r#"{"category": "10-项目", "new_name": "null"}"#, &tree()).unwrap();
        assert_eq!(r.new_name, None);
        let r = parse_result(r#"{"category": "10-项目", "new_name": "  "}"#, &tree()).unwrap();
        assert_eq!(r.new_name, None);
    }

    #[test]
    fn category_exists_variants() {
        let t = tree();
        assert!(category_exists(&t, "10-项目"));
        assert!(category_exists(&t, "10-项目/Basalt"));
        assert!(category_exists(&t, "20-知识/技术文章"));
        assert!(!category_exists(&t, "10-项目/不存在"));
        assert!(!category_exists(&t, ""));
        assert!(!category_exists(&t, "不存在"));
    }

    #[test]
    fn classify_unreachable_endpoint_errors_fast() {
        let model = ModelConfig {
            endpoint: "http://127.0.0.1:9".to_string(), // discard 端口，必然连接拒绝
            model: "test".to_string(),
            api_key: String::new(),
            auto_threshold: 0.85,
            max_batch: 5,
        };
        let err = classify(&model, &input(Some("内容")), None, None, None).unwrap_err();
        assert!(err.contains("模型请求失败"), "unexpected: {err}");
    }

    #[test]
    fn check_online_unreachable_is_false() {
        assert!(!check_online("http://127.0.0.1:9", ""));
    }

    #[test]
    fn parse_accepts_new_category_suggestion() {
        // 树外路径 → sanitize 后作为新类目建议通过（由管线/审核流程创建）。
        let json = r#"{"category": "20-知识/健身记录", "confidence": 0.8, "reason": "现有类目无健身"}"#;
        let r = parse_result(json, &tree()).unwrap();
        assert_eq!(r.category, "20-知识/健身记录");
        // 带非法字符 → 清洗后通过。
        let r = parse_result(
            r#"{"category": " 40-生活 / 记账:笔记 ", "confidence": 0.7}"#,
            &tree(),
        )
        .unwrap();
        assert_eq!(r.category, "40-生活/记账笔记");
    }

    #[test]
    fn parse_rejects_invalid_new_category() {
        // 超过两级 → 校验失败（触发重试）。
        let err = parse_result(r#"{"category": "a/b/c", "confidence": 0.9}"#, &tree()).unwrap_err();
        assert!(err.contains("类目路径不合法"), "unexpected: {err}");
        // 全非法字符 → 失败。
        let err = parse_result(r#"{"category": "***", "confidence": 0.9}"#, &tree()).unwrap_err();
        assert!(err.contains("类目路径不合法"), "unexpected: {err}");
    }

    #[test]
    fn test_model_unreachable_errors() {
        let err = test_model("http://127.0.0.1:9", "test", "").unwrap_err();
        assert!(err.contains("无法连接模型服务"), "unexpected: {err}");
        // 空地址。
        assert!(test_model("  ", "test", "").is_err());
    }
    #[test]
    fn prompt_always_allows_new_category_suggestion() {
        // v0.2.5 起新目录一律进审核：提示词不再有自动新建开关分支，统一允许建议新类目。
        let p = build_prompt(&input(Some("内容")), None, None, None);
        assert!(p.contains("可以建议一个新类目"));
        assert!(p.contains("最多两级"));
        assert!(!p.contains("不要建议新类目"));
    }

    #[test]
    fn build_prompt_includes_similar_block() {
        let block = "## 库内相似文件（OpenViking 语义检索）\n- 20-知识/技术文章 | 0.87 | 综述\n归类时参考相似文件的类目保持一致。\n";
        let with = build_prompt(&input(Some("内容")), Some(block), None, None);
        assert!(with.contains("库内相似文件"));
        assert!(with.contains("20-知识/技术文章"));
        // 块位于内容摘要与输出要求之间。
        let excerpt_pos = with.find("内容摘要").unwrap();
        let block_pos = with.find("库内相似文件").unwrap();
        let output_pos = with.find("输出要求").unwrap();
        assert!(excerpt_pos < block_pos && block_pos < output_pos);
        // 不注入时无块。
        let without = build_prompt(&input(Some("内容")), None, None, None);
        assert!(!without.contains("库内相似文件"));
    }

    #[test]
    fn build_prompt_experience_folder_forces_category() {
        // 经验直投：类目树被归档目录指令替代，category 必须输出经验目录。
        let p = build_prompt(&input(Some("内容")), None, Some("20-知识/技术文章"), None);
        assert!(p.contains("归档目录（库内经验决定）"));
        assert!(p.contains("直接归档到目录：20-知识/技术文章"));
        assert!(p.contains("category 字段必须输出该目录路径"));
        // 类目树段被替代。
        assert!(!p.contains("## 类目树"));
        assert!(!p.contains("可以建议一个新类目"));
        // 命名规范仍在。
        assert!(p.contains("## 命名规范"));
        // 无经验时类目树照旧。
        let plain = build_prompt(&input(Some("内容")), None, None, None);
        assert!(plain.contains("## 类目树"));
        assert!(!plain.contains("归档目录（库内经验决定）"));
    }

    #[test]
    fn prompt_injects_folder_readme_for_experience() {
        // v0.2.6：经验命中后注入目标目录 README，辅助命名/标签/摘要。
        let p = build_prompt(&input(Some("内容")), None, Some("20-知识/技术文章"), Some("放技术文章与教程"));
        assert!(p.contains("## 目标目录说明"));
        assert!(p.contains("目录 20-知识/技术文章 的 README"));
        assert!(p.contains("放技术文章与教程"));
        // 无 README 时不出现该段。
        let p2 = build_prompt(&input(Some("内容")), None, Some("20-知识/技术文章"), None);
        assert!(!p2.contains("## 目标目录说明"));
        // 非经验分支即使有 readme 也不注入（仅经验直投用）。
        let p3 = build_prompt(&input(Some("内容")), None, None, Some("无关说明"));
        assert!(!p3.contains("## 目标目录说明"));
    }
}

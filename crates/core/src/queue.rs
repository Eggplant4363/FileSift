//! 串行处理队列：稳定检测 → SHA256 → 文本提取 → LLM 分类 → 分流归档。
//!
//! 本地模型 max-running=1，所有 LLM 调用都经本队列串行执行；
//! 归档目录由模型自主决策（库内经验优先）；需新建目录时进审核队列，采纳后创建。
//! 模型不可用时文件转入 waiting_model，工作线程空闲时每 30 秒自动重试。

use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

use crate::classifier::{self, ClassifyInput};
use crate::config::AppConfig;
use crate::extractor;
use crate::filer;
use crate::openviking;
use crate::store::{ClassifyFields, STATUS_REVIEW, STATUS_WAITING_MODEL, Store};
use crate::watcher::Detected;
use crate::activity;

/// 大小稳定检测的采样间隔与采样次数。
const STABLE_INTERVAL: Duration = Duration::from_millis(400);
const STABLE_SAMPLES: usize = 5;
/// 哈希分块大小。
const HASH_CHUNK: usize = 64 * 1024;
/// waiting_model 文件的空闲重试间隔。
pub const MODEL_RETRY_INTERVAL: Duration = Duration::from_secs(30);
/// 单次重试的最大文件数。
const MODEL_RETRY_BATCH: usize = 50;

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

/// 类目路径 → 库内目录（如 library_root/10-项目/Basalt）。
pub fn category_dir(library_root: &str, category: &str) -> Result<String, String> {
    let root = library_root.trim();
    if root.is_empty() {
        return Err("库根目录未配置".to_string());
    }
    let mut p = PathBuf::from(root);
    for seg in category.split('/').map(|s| s.trim()).filter(|s| !s.is_empty()) {
        p.push(seg);
    }
    Ok(p.to_string_lossy().into_owned())
}

/// 扫描库根下现有目录（最多两级、只列目录名、排序、限量 100 条），
/// 格式化为提示词「库内现有目录」参考块（v0.3.6 目录结构感知）。
/// 库根为空、不可读或无目录时返回 None。
pub fn list_library_dirs(root: &str) -> Option<String> {
    let root = root.trim();
    if root.is_empty() {
        return None;
    }
    let mut lines: Vec<String> = Vec::new();
    collect_lib_dirs(Path::new(root), "", 1, &mut lines);
    if lines.is_empty() {
        return None;
    }
    let mut block = String::from("## 库内现有目录\n");
    for l in &lines {
        block.push_str(&format!("- {l}\n"));
    }
    block.push_str("以上为库根下现有目录（最多两级，/ 连接）。分类时优先复用这些目录，确有必要时才自主命名新目录。\n");
    Some(block)
}

/// 递归收集目录相对路径（depth 从 1 起，> 2 停止；out 达 100 条停止）。
fn collect_lib_dirs(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<String>) {
    if depth > 2 || out.len() >= 100 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    let mut names: Vec<String> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    for name in names {
        let full = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        out.push(full.clone());
        collect_lib_dirs(&dir.join(&name), &full, depth + 1, out);
    }
}

/// 处理单个检测到的文件：大小过滤 → 稳定检测 → 哈希 → 提取 → 分类归档。
pub fn process_item(
    item: &Detected,
    cfg: &mut AppConfig,
    store: &Store,
) {
    let path = Path::new(&item.path);
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| item.path.clone());

    // 收件箱大小过滤（0 = 不限制）。事件触发时文件可能还没写完，
    // 所以大小过滤放在处理时做。
    if let Some(inbox) = cfg.inbox_folders.iter().find(|i| i.path == item.inbox) {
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
    let excerpt = match extractor::extract(path) {
        Ok(result) => {
            if let Err(e) = store.mark_extracted(id, &result.kind, result.excerpt.as_deref()) {
                log::error!("台账更新失败 {name}: {e}");
                return;
            }
            activity::record(
                "info",
                "管线",
                &format!(
                    "已提取: {name} → {}（摘要 {} 字符，读取 {} 字节{}）",
                    result.kind,
                    result.excerpt.as_ref().map(|s| s.chars().count()).unwrap_or(0),
                    result.bytes_read,
                    if result.truncated { "，已截断" } else { "" }
                ),
            );
            result.excerpt
        }
        Err(e) => {
            activity::record("error", "管线", &format!("提取失败 {name}: {e}"));
            if let Err(e2) = store.mark_error(id, &e) {
                log::error!("台账更新失败 {name}: {e2}");
            }
            return;
        }
    };

    // 分类归档（规则 → LLM → 分流）。
    classify_and_file(
        store,
        cfg,
        id,
        &item.path,
        &name,
        &ext,
        meta.len() as i64,
        excerpt.as_deref(),
        &item.inbox,
    );
}

/// 两串最长公共子串长度（简单 DP；文件名很短，开销可忽略）。
fn lcs_len(a: &str, b: &str) -> usize {
    let av: Vec<char> = a.chars().collect();
    let bv: Vec<char> = b.chars().collect();
    let mut prev = vec![0usize; bv.len() + 1];
    let mut cur = vec![0usize; bv.len() + 1];
    let mut best = 0;
    for i in 1..=av.len() {
        for j in 1..=bv.len() {
            if av[i - 1] == bv[j - 1] {
                cur[j] = prev[j - 1] + 1;
                if cur[j] > best {
                    best = cur[j];
                }
            } else {
                cur[j] = 0;
            }
        }
        std::mem::swap(&mut prev, &mut cur);
    }
    best
}

/// 去掉扩展名并小写（跨文件记忆匹配用）。
fn stem_lower(name: &str) -> String {
    name.rsplit_once('.')
        .map(|(s, _)| s)
        .unwrap_or(name)
        .to_lowercase()
}

/// 跨文件记忆块（v0.3.8）：近 30 天已出决策的记录中，取与当前文件名
/// 公共子串 ≥2 字的关联文件最多 8 条，格式化为提示词块；无关联时 None。
fn memory_block(store: &Store, source_name: &str) -> Option<String> {
    let stem = stem_lower(source_name);
    if stem.trim().is_empty() {
        return None;
    }
    let records = store.memory_records(30, 200).ok()?;
    let mut lines = Vec::new();
    for r in &records {
        let other = stem_lower(&r.source_name);
        if lcs_len(&stem, &other) < 2 {
            continue;
        }
        let summary: String = r.summary.chars().take(40).collect();
        lines.push(format!(
            "- {} → {} 标签:{} 摘要:{}",
            r.source_name,
            r.category,
            r.tags.join(","),
            summary
        ));
        if lines.len() >= 8 {
            break;
        }
    }
    if lines.is_empty() {
        return None;
    }
    Some(format!(
        "## 跨文件记忆（近期关联决策）\n以下近期文件与当前文件名相关，目录选择可优先与其一致（内容明显不同时可偏离，并在 reason 说明）：\n{}\n",
        lines.join("\n")
    ))
}

/// 分类归档：LLM 分类（目录自主决策）→ 置信度分流（自动归档 / 审核队列 / 等待模型）。
fn classify_and_file(
    store: &Store,
    cfg: &mut AppConfig,
    id: i64,
    source_path: &str,
    file_name: &str,
    ext: &str,
    size: i64,
    excerpt: Option<&str>,
    inbox: &str,
) {
    // 库根未配置：归档无处可去，直接标记错误（省得白跑模型）。
    if cfg.library_root.trim().is_empty() {
        let msg = "库根目录未配置，无法归档（请到设置页设置）";
        activity::record("error", "管线", &format!("{msg}: {file_name}"));
        if let Err(e) = store.mark_error(id, msg) {
            log::error!("台账更新失败 {file_name}: {e}");
        }
        return;
    }

    // LLM 分类。
    // OpenViking 语义检索：分类前检索库内相似文件（失败降级为空，不阻塞）。
    let similar_hits = ov_similar_hits(cfg, excerpt);
    // 库内现有目录参考块（v0.3.6）：让模型感知库结构、优先复用已有目录。
    let library_dirs = list_library_dirs(&cfg.library_root);
    // 经验直投（v0.2.2）：最高分命中且得分达标、目录合法 → 其目录即目的目录。
    let experience_folder = similar_hits
        .first()
        .filter(|h| h.score >= EXPERIENCE_MIN_SCORE)
        .map(|h| h.folder.as_str())
        .and_then(sanitize_library_folder);
    // 经验直投命中后：读取目标目录的 README 作为分类参考（v0.2.6）。
    let folder_readme = experience_folder
        .as_deref()
        .and_then(|f| crate::folderguide::read_folder_readme(&cfg.library_root, f));
    let similar_block = if similar_hits.is_empty() {
        None
    } else {
        Some(format_similar_block(&similar_hits, experience_folder.is_some()))
    };
    // 跨文件记忆（v0.3.8）：同名关联文件的近期决策，帮助模型保持同项目目录一致。
    let memory = memory_block(store, file_name);
    // 内容摘要按上下文预算截断（v0.3.8），为相似检索/记忆块留空间。
    let excerpt_owned = excerpt
        .map(|s| s.chars().take(cfg.model.context_tokens as usize).collect::<String>());
    let input = ClassifyInput {
        file_name,
        ext,
        size: size.max(0) as u64,
        source_inbox: inbox,
        excerpt: excerpt_owned.as_deref(),
        memory: memory.as_deref(),
    };
    match classifier::classify(
        &cfg.model,
        &input,
        similar_block.as_deref(),
        experience_folder.as_deref(),
        folder_readme.as_deref(),
        library_dirs.as_deref(),
    ) {
        Ok(mut result) => {
            // 经验直投硬覆盖：目录跟随库内经验（模型仍负责重命名/标签/置信度）。
            if let Some(folder) = experience_folder.as_deref() {
                result.category = folder.to_string();
            }
            let fields = ClassifyFields {
                category: &result.category,
                tags: &result.tags,
                new_name: result.new_name.as_deref(),
                summary: &result.summary,
                confidence: result.confidence,
                reason: &result.reason,
            };
            // v0.3.6：目标目录不存在（需新建）一律进审核队列；自动归档仅限高置信 + 已有目录。
            let dest_exists = category_dir(&cfg.library_root, &result.category)
                .map(|p| Path::new(&p).exists())
                .unwrap_or(false);
            if result.confidence >= cfg.model.auto_threshold && dest_exists {
                // 高置信 + 已有目录 → 自动归档。
                if experience_folder.is_some() {
                    // 经验直投：台账记录相似得分。
                    if let Some(score) = similar_hits.first().map(|h| h.score) {
                        activity::record(
                            "info",
                            "管线",
                            &format!(
                                "经验直投: {file_name} → {}（相似得分 {:.2}）",
                                result.category, score
                            ),
                        );
                    }
                }
                match archive(store, cfg, id, source_path, file_name, ext, &fields) {
                    Ok(dest) => ov_index(cfg, file_name, &dest, &result.category, &result.tags),
                    Err(e) => {
                        activity::record("error", "管线", &format!("自动归档失败 {file_name}: {e}"));
                        if let Err(e2) = store.mark_error(id, &e) {
                            log::error!("台账更新失败 {file_name}: {e2}");
                        }
                    }
                }
            } else {
                // 低置信或需新建目录 → 审核队列（文件留在收件箱）。
                let why = if dest_exists {
                    format!("低置信（{:.2}）", result.confidence)
                } else {
                    format!("需新建目录（{}）", result.category)
                };
                match store.mark_review(id, &fields) {
                    Ok(()) => activity::record(
                        "warn",
                        "审核",
                        &format!("{why}进审核队列: {file_name} → {}", result.category),
                    ),
                    Err(e) => {
                        activity::record("error", "审核", &format!("写入审核队列失败 {file_name}: {e}"));
                        if let Err(e2) = store.mark_error(id, &e) {
                            log::error!("台账更新失败 {file_name}: {e2}");
                        }
                    }
                }
            }
        }
        Err(e) => {
            // 模型不可用或输出不合法 → 等待模型，空闲时重试。
            match store.mark_waiting_model(id, &e) {
                Ok(()) => {
                    activity::record("warn", "管线", &format!("分类暂缓（等待模型）: {file_name}: {e}"));
                }
                Err(e2) => log::error!("台账更新失败 {file_name}: {e2}"),
            }
        }
    }
}

/// 重新分类一条审核记录（审核页手动触发）：重新提取内容（失败回退台账摘要）、
/// 重跑相似检索 / 目录感知 / LLM 分类，并按分流规则重新路由
/// （高置信 + 已有目录 → 自动归档；否则更新审核字段留审核）。
pub fn reclassify(store: &Store, cfg: &mut AppConfig, id: i64) -> Result<(), String> {
    let rec = store
        .get(id)?
        .ok_or_else(|| format!("台账记录不存在: id={id}"))?;
    if rec.status != STATUS_REVIEW {
        return Err(format!("记录不在审核队列（当前状态: {}）", rec.status));
    }
    if !Path::new(&rec.source_path).exists() {
        return Err(format!("文件已不在收件箱: {}", rec.source_name));
    }
    activity::record("info", "审核", &format!("手动重新分类: {}", rec.source_name));
    let excerpt = match extractor::extract(Path::new(&rec.source_path)) {
        Ok(result) => result.excerpt,
        Err(e) => {
            activity::record("warn", "审核", &format!("重新提取失败，回退台账摘要 {}: {e}", rec.source_name));
            rec.excerpt.clone()
        }
    };
    classify_and_file(
        store,
        cfg,
        id,
        &rec.source_path,
        &rec.source_name,
        &rec.ext,
        rec.size,
        excerpt.as_deref(),
        &rec.inbox_path,
    );
    Ok(())
}

/// 构建 OpenViking 客户端（辅助开关关闭或未配置服务地址时返回 None）。
fn ov_client(cfg: &AppConfig) -> Option<openviking::OvClient> {
    if !cfg.openviking.assist_classification {
        return None;
    }
    if cfg.openviking.base_url.trim().is_empty() {
        return None;
    }
    match openviking::OvClient::new(&cfg.openviking.base_url, &cfg.openviking.api_key) {
        Ok(c) => Some(c),
        Err(e) => {
            log::warn!("OpenViking 客户端创建失败: {e}");
            None
        }
    }
}

/// 经验直投得分门槛：最高分命中 ≥ 此值才把其目录作为目的目录（v0.2.2）。
const EXPERIENCE_MIN_SCORE: f64 = 0.5;

/// 语义检索：用内容摘要作查询检索库内相似文件。
/// 开关关/未配置/无摘要/检索失败都降级为空列表（不注入、不直投）。
fn ov_similar_hits(cfg: &AppConfig, excerpt: Option<&str>) -> Vec<openviking::SimilarHit> {
    let Some(excerpt) = excerpt.map(|s| s.trim()).filter(|s| !s.is_empty()) else {
        return Vec::new();
    };
    let Some(client) = ov_client(cfg) else {
        return Vec::new();
    };
    match openviking::search_similar(&client, excerpt, 5) {
        Ok(hits) => hits,
        Err(e) => {
            activity::record(
                "warn",
                "管线",
                &format!("OpenViking 检索失败（不注入继续分类）: {e}"),
            );
            Vec::new()
        }
    }
}

/// 清洗经验目的目录（外部数据防御）：拒绝空/绝对路径/盘符/`..`/`.`/空段，
/// 反斜杠归一为 `/`。合法返回 "/" 连接的相对路径。
fn sanitize_library_folder(folder: &str) -> Option<String> {
    let normalized = folder.trim().replace('\\', "/");
    if normalized.is_empty() || normalized.starts_with('/') {
        return None;
    }
    let mut segs = Vec::new();
    for seg in normalized.split('/') {
        let seg = seg.trim();
        if seg.is_empty() || seg == ".." || seg == "." || seg.contains(':') {
            return None;
        }
        segs.push(seg);
    }
    if segs.is_empty() {
        return None;
    }
    Some(segs.join("/"))
}

/// 归档文件索引进 OpenViking（best-effort：失败只记日志，不影响归档）。
fn ov_index(cfg: &AppConfig, file_name: &str, dest: &str, folder: &str, tags: &[String]) {
    let Some(client) = ov_client(cfg) else {
        return;
    };
    match openviking::index_file(&client, dest, folder, tags, "归档") {
        Ok(()) => activity::record(
            "info",
            "管线",
            &format!("OpenViking 已索引: {file_name} → {folder}"),
        ),
        Err(e) => activity::record(
            "warn",
            "管线",
            &format!("OpenViking 索引失败（不影响归档）: {file_name}: {e}"),
        ),
    }
}

/// 相似命中格式化为提示词注入块。
/// `experience_decided` 为真时目录已由经验决定，引导语相应调整。
fn format_similar_block(hits: &[openviking::SimilarHit], experience_decided: bool) -> String {
    let mut s = String::from(
        "## 库内相似文件（OpenViking 语义检索）\n以下是库内文件中与当前文件语义最相似的几个（目录 | 得分 | 摘要）：\n",
    );
    for h in hits {
        s.push_str(&format!("- {} | {:.2} | {}\n", h.folder, h.score, h.summary));
    }
    if experience_decided {
        s.push_str("本文件的归档目录已由库内经验决定（见「归档目录」说明）；你仍需给出重命名、标签、摘要与置信度。若内容与相似文件明显不符，降低 confidence 以便人工复核。\n");
    } else {
        s.push_str("归类时参考相似文件所在目录保持一致；若内容与相似文件明显不符，以内容为准并降低置信度。\n");
    }
    s
}

/// 归档：类目路径 → 库内目录，解析目标文件名，移动并写台账。返回归档后的目标路径。
fn archive(
    store: &Store,
    cfg: &AppConfig,
    id: i64,
    source_path: &str,
    file_name: &str,
    ext: &str,
    fields: &ClassifyFields,
) -> Result<String, String> {
    let dest_dir = category_dir(&cfg.library_root, fields.category)?;
    let target_name = filer::resolve_target_name(fields.new_name, file_name, ext);
    let dest = filer::archive_file(Path::new(source_path), Path::new(&dest_dir), &target_name)?;
    store.mark_archived(id, fields, &dest.to_string_lossy())?;
    activity::record(
        "ok",
        "管线",
        &format!(
            "已归档: {file_name} → {}（{}）",
            dest.to_string_lossy(),
            fields.reason
        ),
    );
    Ok(dest.to_string_lossy().into_owned())
}

/// 空闲重试：把 waiting_model 的文件重新走分类流程（已提取，不重复提取）。
pub fn retry_waiting_model(store: &Store, cfg: &mut AppConfig) {
    let ids = match store.list_waiting_model(MODEL_RETRY_BATCH) {
        Ok(ids) => ids,
        Err(e) => {
            log::warn!("查询等待模型记录失败: {e}");
            return;
        }
    };
    if ids.is_empty() {
        return;
    }
    log::info!("重试等待模型的文件: {} 个", ids.len());
    for id in ids {
        match store.get(id) {
            Ok(Some(rec)) => {
                if rec.status != STATUS_WAITING_MODEL {
                    continue; // 状态可能已变（如用户已处理）。
                }
                classify_and_file(
                    store,
                    cfg,
                    rec.id,
                    &rec.source_path,
                    &rec.source_name,
                    &rec.ext,
                    rec.size,
                    rec.excerpt.as_deref(),
                    &rec.inbox_path,
                );
            }
            Ok(None) => {}
            Err(e) => log::warn!("读取台账失败 id={id}: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::InboxFolder;
    use crate::store::{STATUS_ARCHIVED, STATUS_ERROR, STATUS_REVIEW, STATUS_WAITING_MODEL};
    use tempfile::TempDir;

    /// 测试配置：库根给定，模型端点必然连不上（规则路径不受影响，
    /// LLM 路径用于验证 waiting_model 流转）。
    fn test_cfg(lib_root: &str) -> AppConfig {
        let mut cfg = AppConfig::default();
        cfg.library_root = lib_root.to_string();
        cfg.model.endpoint = "http://127.0.0.1:9".to_string();
        // OpenViking 辅助默认关闭：现有测试不发起真实网络请求（新测试显式开启）。
        cfg.openviking.assist_classification = false;
        cfg
    }

    fn detected(path: &str, inbox: &str) -> Detected {
        Detected {
            path: path.to_string(),
            inbox: inbox.to_string(),
        }
    }
    #[test]
    fn memory_block_matches_related_names_only() {
        let store = Store::open_in_memory().unwrap();
        let id = store
            .insert_new(r"C:\Inbox\basalt引擎说明.txt", r"C:\Inbox", "sha1", "txt", 10)
            .unwrap()
            .unwrap();
        let tags = vec!["引擎".to_string()];
        let summary = "basalt 引擎的使用说明";
        let fields = ClassifyFields {
            category: "10-项目/basalt",
            tags: &tags,
            new_name: None,
            summary,
            confidence: 0.9,
            reason: "同名关联",
        };
        store.mark_review(id, &fields).unwrap();
        // 同项目关联名（公共子串 basalt）命中
        let block = memory_block(&store, "basalt启动器说明.txt").unwrap();
        assert!(block.contains("## 跨文件记忆"));
        assert!(block.contains("basalt引擎说明.txt"));
        assert!(block.contains("10-项目/basalt"));
        // 无关文件名不命中
        assert!(memory_block(&store, "完全无关的文件.txt").is_none());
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
    fn category_dir_joins_segments() {
        assert_eq!(
            category_dir(r"D:\库", "20-知识/技术文章").unwrap(),
            r"D:\库\20-知识\技术文章"
        );
        assert_eq!(category_dir(r"D:\库", "10-项目").unwrap(), r"D:\库\10-项目");
        assert!(category_dir("  ", "10-项目").is_err());
    }


    #[test]
    fn process_text_file_waits_model_when_offline() {
        // 普通文本 → 无规则命中 → LLM 连不上 → waiting_model（文件不丢）。
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let src = dir.path().join("report.txt");
        std::fs::write(&src, "季度报告内容").unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&root);

        process_item(&detected(&src.to_string_lossy(), &root), &mut cfg, &store);

        let rec = store.recent(1).unwrap().remove(0);
        assert_eq!(rec.status, STATUS_WAITING_MODEL);
        assert!(rec.error.unwrap_or_default().contains("模型请求失败"));
        // 摘要已入库（重试时不需要重新提取）。
        assert_eq!(rec.excerpt.as_deref(), Some("季度报告内容"));
        assert_eq!(rec.kind, "text");
        // 文件仍在收件箱（没归档也没丢）。
        assert!(src.exists());
    }

    #[test]
    fn process_empty_library_root_marks_error() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let src = dir.path().join("report.txt");
        std::fs::write(&src, "内容").unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&root);
        cfg.library_root = "   ".to_string();

        process_item(&detected(&src.to_string_lossy(), &root), &mut cfg, &store);

        let rec = store.recent(1).unwrap().remove(0);
        assert_eq!(rec.status, STATUS_ERROR);
        assert!(rec.error.unwrap_or_default().contains("库根"));
        assert!(src.exists());
    }

    #[test]
    fn process_skips_files_outside_size_bounds() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let path = dir.path().join("big.txt");
        std::fs::write(&path, "x".repeat(100)).unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&root);
        cfg.inbox_folders.push(InboxFolder {
            path: root.clone(),
            max_size: 10,
            ..Default::default()
        });

        process_item(&detected(&path.to_string_lossy(), &root), &mut cfg, &store);
        assert_eq!(store.counts().unwrap().total, 0);
    }

    #[test]
    fn process_missing_file_leaves_no_record() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&root);

        process_item(
            &detected(&dir.path().join("gone.txt").to_string_lossy(), &root),
            &mut cfg,
            &store,
        );
        assert_eq!(store.counts().unwrap().total, 0);
    }

    #[test]
    fn process_duplicate_event_not_double_recorded() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let path = dir.path().join("a.txt");
        std::fs::write(&path, "内容").unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&root);
        let item = detected(&path.to_string_lossy(), &root);

        process_item(&item, &mut cfg, &store);
        process_item(&item, &mut cfg, &store);
        let counts = store.counts().unwrap();
        assert_eq!(counts.total, 1);
        assert_eq!(counts.waiting_model, 1);
    }

    #[test]
    fn retry_waiting_model_reprocesses_stored_excerpt() {
        // 模型离线 → waiting_model；重试仍离线 → 保持 waiting_model 且摘要仍在。
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let src = dir.path().join("note.txt");
        std::fs::write(&src, "重试内容").unwrap();
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&root);

        process_item(&detected(&src.to_string_lossy(), &root), &mut cfg, &store);
        retry_waiting_model(&store, &mut cfg);

        let rec = store.recent(1).unwrap().remove(0);
        assert_eq!(rec.status, STATUS_WAITING_MODEL);
        assert_eq!(rec.excerpt.as_deref(), Some("重试内容"));
        assert_eq!(store.list_waiting_model(10).unwrap().len(), 1);
    }

    #[test]
    fn statuses_coexist_after_mixed_processing() {
        // 归档/错误/等待模型三种状态互不干扰（审核路径需要真实模型，由实机验证覆盖）。
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&root);
        // 归档路径需目录已存在（v0.3.6：新目录进审核）。
        std::fs::create_dir_all(dir.path().join("工具/脚本")).unwrap();

        // 1) 模型高置信 + 已有目录 → archived。
        let (endpoint, model_h) = mock_model_server(&chat_response(
            r#"{"category": "工具/脚本", "tags": ["脚本"], "new_name": null, "summary": "汇总", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        cfg.model.endpoint = endpoint;
        let exe = dir.path().join("tool.exe");
        std::fs::write(&exe, b"MZ").unwrap();
        process_item(&detected(&exe.to_string_lossy(), &root), &mut cfg, &store);

        // 2) 库根为空 → error。
        let mut bad_cfg = cfg.clone();
        bad_cfg.library_root = String::new();
        let txt = dir.path().join("x.txt");
        std::fs::write(&txt, "x").unwrap();
        process_item(&detected(&txt.to_string_lossy(), &root), &mut bad_cfg, &store);

        // 3) 模型离线 → waiting_model。
        let mut off_cfg = cfg.clone();
        off_cfg.model.endpoint = "http://127.0.0.1:1".to_string();
        let txt2 = dir.path().join("y.txt");
        std::fs::write(&txt2, "y").unwrap();
        process_item(&detected(&txt2.to_string_lossy(), &root), &mut off_cfg, &store);
        model_h.join().unwrap();

        let counts = store.counts().unwrap();
        assert_eq!(counts.archived, 1);
        assert_eq!(counts.error, 1);
        assert_eq!(counts.waiting_model, 1);
        assert_eq!(counts.total, 3);
        let _ = STATUS_REVIEW;
    }
    /// 读一条 HTTP 请求：返回（请求行+头, body）。
    fn read_http_request(stream: &mut std::net::TcpStream) -> (String, String) {
        use std::io::Read;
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
                            let headers = String::from_utf8_lossy(&buf[..pos]).into_owned();
                            for line in headers.lines() {
                                // HTTP 头字段名大小写不敏感（reqwest 用小写）。
                                let lower = line.to_ascii_lowercase();
                                if let Some(v) = lower.strip_prefix("content-length:") {
                                    content_length = v.trim().parse().unwrap_or(0);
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
        let he = header_end.unwrap_or(buf.len());
        let head = String::from_utf8_lossy(&buf[..he]).into_owned();
        let body_end = (he + content_length).min(buf.len());
        let body = String::from_utf8_lossy(&buf[he..body_end]).into_owned();
        (head, body)
    }

    /// 一次性 mock 模型服务：接受一条连接并返回 canned chat completion；
    /// 同时捕获请求文本（用于断言提示词注入内容）。
    fn mock_model_server(content_json: &str) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let body = content_json.to_string();
        let handle = std::thread::spawn(move || {
            use std::io::Write;
            if let Ok((mut stream, _)) = listener.accept() {
                let (head, body_req) = read_http_request(&mut stream);
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
                format!("{head}{body_req}")
            } else {
                String::new()
            }
        });
        (format!("http://{addr}"), handle)
    }

    /// 包装分类 JSON 为 chat completion 响应体。
    fn chat_response(content: &str) -> String {
        format!(
            r#"{{"id":"x","object":"chat.completion","model":"m","choices":[{{"index":0,"message":{{"role":"assistant","content":{}}},"finish_reason":"stop"}}]}}"#,
            serde_json::json!(content).to_string()
        )
    }

    /// 高置信 + 新目录（v0.3.6 起）：进审核队列（目录不创建、文件留收件箱）。
    #[test]
    fn high_confidence_new_folder_goes_to_review() {
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        let (endpoint, h) = mock_model_server(&chat_response(
            r#"{"category": "20-知识/量子计算", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = endpoint;
        let store = Store::open_in_memory().unwrap();
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        classify_and_file(
            &store,
            &mut cfg,
            id,
            &file.to_string_lossy(),
            "report.txt",
            "txt",
            10,
            Some("量子计算综述内容"),
            &inbox_dir.path().to_string_lossy(),
        );
        h.join().unwrap();
        // v0.3.6：需新建目录 → 审核队列（文件留收件箱、目录未创建）。
        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_REVIEW);
        assert_eq!(rec.category, "20-知识/量子计算");
        assert!(file.exists());
        assert!(!lib.path().join("20-知识").join("量子计算").exists());
    }

    /// 模型自主决策目录（v0.3.6 起）：自拟新目录进审核队列（高置信不跳过审核）。
    #[test]
    fn model_decides_folder_new_dir_goes_to_review() {
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        let (endpoint, h) = mock_model_server(&chat_response(
            r#"{"category": "量子计算笔记", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = endpoint;
        let store = Store::open_in_memory().unwrap();
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        classify_and_file(
            &store,
            &mut cfg,
            id,
            &file.to_string_lossy(),
            "report.txt",
            "txt",
            10,
            Some("量子计算综述内容"),
            &inbox_dir.path().to_string_lossy(),
        );
        let req = h.join().unwrap();
        // 提示词进入自主决策分支。
        assert!(req.contains("由你自主决定"));
        // v0.3.6：需新建目录 → 审核队列（高置信不跳过）。
        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_REVIEW);
        assert_eq!(rec.category, "量子计算笔记");
        assert!(file.exists());
        assert!(!lib.path().join("量子计算笔记").exists());
    }

    /// 经验直投：相似命中 ≥0.5 硬覆盖目录，直接归档不进审核。
    #[test]
    fn free_mode_experience_direct_archive() {
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        let (model_endpoint, model_h) = mock_model_server(&chat_response(
            r#"{"category": "量子计算笔记", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.9, "reason": "学术综述"}"#,
        ));
        let (ov_base, ov_h) = mock_ov_server(true, 0.87, 3);
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = model_endpoint;
        cfg.openviking.assist_classification = true;
        cfg.openviking.base_url = ov_base;
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        std::fs::create_dir_all(lib.path().join("20-知识/技术文章")).unwrap();
        classify_and_file(
            &store,
            &mut cfg,
            id,
            &file.to_string_lossy(),
            "report.txt",
            "txt",
            10,
            Some("量子计算综述内容"),
            &inbox_dir.path().to_string_lossy(),
        );
        model_h.join().unwrap();
        let (mcp_calls, uploads) = ov_h.join().unwrap();
        let rec = store.get(id).unwrap().unwrap();
        // 经验目录硬覆盖模型目录，直接归档（不进审核）。
        assert_eq!(rec.status, STATUS_ARCHIVED);
        assert_eq!(rec.category, "20-知识/技术文章");
        assert!(lib
            .path()
            .join("20-知识")
            .join("技术文章")
            .join("report.txt")
            .exists());
        assert_eq!(mcp_calls, 2);
        assert_eq!(uploads, 1);
    }

    /// mock OpenViking 服务器：/mcp 响应 find（find_ok 控制成败、find_score 控制得分）
    /// 与 add_resource，/api/v1/resources/* 接受上传。expected_calls = 接受的连接数。
    /// 返回 (base_url, handle → (mcp_calls, uploads))。
    fn mock_ov_server(
        find_ok: bool,
        find_score: f64,
        expected_calls: usize,
    ) -> (String, std::thread::JoinHandle<(usize, usize)>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            use std::io::Write;
            let mut mcp_calls = 0usize;
            let mut uploads = 0usize;
            for stream in listener.incoming().take(expected_calls) {
                let Ok(mut stream) = stream else { continue };
                let (head, body) = read_http_request(&mut stream);
                let path = head
                    .lines()
                    .next()
                    .and_then(|l| l.split(' ').nth(1))
                    .unwrap_or("")
                    .to_string();
                if path == "/mcp" {
                    mcp_calls += 1;
                    let req: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
                    let tool = req
                        .pointer("/params/name")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    let (text, is_error) = match tool.as_str() {
                        "find" if find_ok => (
                            serde_json::json!([
                                {
                                    "uri": "viking://~/resources/filesift/20-知识/技术文章/旧文章.txt",
                                    "tags": ["filesift=1", "folder=20-知识/技术文章"],
                                    "summary": "一篇旧技术文章",
                                    "score": find_score
                                }
                            ])
                            .to_string(),
                            false,
                        ),
                        "find" => ("Error executing tool find".to_string(), true),
                        "add_resource" => (
                            format!("HTTP POST the file bytes to:\n\n  http://{addr}/api/v1/resources/temp_upload?token=abc123\n\nexpires in ~10 minutes"),
                            false,
                        ),
                        _ => (String::new(), false),
                    };
                    let resp_body = serde_json::json!({
                        "jsonrpc": "2.0",
                        "id": 1,
                        "result": {
                            "content": [{"type": "text", "text": text}],
                            "isError": is_error,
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
                } else if path.starts_with("/api/v1/resources/") {
                    uploads += 1;
                    let _ = stream.write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                    );
                }
            }
            (mcp_calls, uploads)
        });
        (format!("http://{addr}"), handle)
    }

    #[test]
    fn ov_similar_injected_and_archived_file_indexed() {
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        // 模型：现有类目 + 高置信 → 自动归档；捕获请求断言注入块。
        let (model_endpoint, model_h) = mock_model_server(&chat_response(
            r#"{"category": "20-知识/技术文章", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        // OpenViking mock：find 命中 + add_resource 上传指令 + 接受上传（3 连接）。
        let (ov_base, ov_h) = mock_ov_server(true, 0.87, 3);
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = model_endpoint;
        cfg.openviking.assist_classification = true;
        cfg.openviking.base_url = ov_base;
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        std::fs::create_dir_all(lib.path().join("20-知识/技术文章")).unwrap();
        classify_and_file(
            &store,
            &mut cfg,
            id,
            &file.to_string_lossy(),
            "report.txt",
            "txt",
            10,
            Some("量子计算综述内容"),
            &inbox_dir.path().to_string_lossy(),
        );
        let model_request = model_h.join().unwrap();
        let (mcp_calls, uploads) = ov_h.join().unwrap();
        // 提示词里有相似文件注入块（含命中类目）。
        assert!(
            model_request.contains("库内相似文件"),
            "缺少注入块: {model_request}"
        );
        assert!(model_request.contains("20-知识/技术文章"));
        // 归档 + 索引：find + add_resource 共 2 次 MCP 调用，上传 1 次。
        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_ARCHIVED);
        assert_eq!(mcp_calls, 2);
        assert_eq!(uploads, 1);
    }

    #[test]
    fn ov_find_failure_degrades_without_blocking_archive() {
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        let (model_endpoint, model_h) = mock_model_server(&chat_response(
            r#"{"category": "20-知识/技术文章", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        // find 失败（isError）→ 降级不注入；索引照常（3 连接）。
        let (ov_base, ov_h) = mock_ov_server(false, 0.87, 3);
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = model_endpoint;
        cfg.openviking.assist_classification = true;
        cfg.openviking.base_url = ov_base;
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        std::fs::create_dir_all(lib.path().join("20-知识/技术文章")).unwrap();
        classify_and_file(
            &store,
            &mut cfg,
            id,
            &file.to_string_lossy(),
            "report.txt",
            "txt",
            10,
            Some("量子计算综述内容"),
            &inbox_dir.path().to_string_lossy(),
        );
        let model_request = model_h.join().unwrap();
        let (mcp_calls, uploads) = ov_h.join().unwrap();
        // 无注入块（检索失败），但归档照常、索引不受影响。
        assert!(!model_request.contains("## 库内相似文件"));
        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_ARCHIVED);
        assert_eq!(mcp_calls, 2);
        assert_eq!(uploads, 1);
    }

    #[test]
    fn ov_helpers_gate_and_format() {
        // 开关关 → 无客户端（不会发网络请求）。
        let mut cfg = test_cfg(r"D:\库");
        cfg.openviking.assist_classification = false;
        cfg.openviking.base_url = "http://127.0.0.1:1".to_string();
        assert!(ov_client(&cfg).is_none());
        // 服务地址空 → 无客户端。
        cfg.openviking.assist_classification = true;
        cfg.openviking.base_url = "  ".to_string();
        assert!(ov_client(&cfg).is_none());
        // 无摘要 → 空命中列表。
        assert!(ov_similar_hits(&cfg, None).is_empty());
        assert!(ov_similar_hits(&cfg, Some("   ")).is_empty());
        // 格式化：目录 | 得分 | 摘要（经验已决定 / 未决定两种引导语）。
        let hits = vec![openviking::SimilarHit {
            folder: "20-知识/技术文章".to_string(),
            summary: "综述".to_string(),
            score: 0.876,
        }];
        let block = format_similar_block(&hits, false);
        assert!(block.contains("库内相似文件"));
        assert!(block.contains("- 20-知识/技术文章 | 0.88 | 综述"));
        assert!(block.contains("归类时参考相似文件所在目录"));
        let block2 = format_similar_block(&hits, true);
        assert!(block2.contains("归档目录已由库内经验决定"));
    }

    #[test]
    fn experience_direct_filing_overrides_model_category() {
        // find 命中（folder= 目录 + 得分 0.87 ≥ 门槛）→ 经验直投：
        // 归档到经验目录，覆盖模型选择的类目；提示词含归档目录指令。
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        // 模型故意输出另一个类目 —— 应被经验目录覆盖。
        let (model_endpoint, model_h) = mock_model_server(&chat_response(
            r#"{"category": "10-项目/别的类目", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        let (ov_base, ov_h) = mock_ov_server(true, 0.87, 3);
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = model_endpoint;
        cfg.openviking.assist_classification = true;
        cfg.openviking.base_url = ov_base;
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        std::fs::create_dir_all(lib.path().join("20-知识/技术文章")).unwrap();
        classify_and_file(
            &store,
            &mut cfg,
            id,
            &file.to_string_lossy(),
            "report.txt",
            "txt",
            10,
            Some("量子计算综述内容"),
            &inbox_dir.path().to_string_lossy(),
        );
        let model_request = model_h.join().unwrap();
        let (mcp_calls, uploads) = ov_h.join().unwrap();
        // 提示词：归档目录指令 + 经验目录。
        assert!(
            model_request.contains("归档目录（库内经验决定）"),
            "缺少经验直投指令: {model_request}"
        );
        assert!(model_request.contains("20-知识/技术文章"));
        // 归档到经验目录（而非模型类目）；索引照常。
        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_ARCHIVED);
        assert_eq!(rec.category, "20-知识/技术文章");
        let dest = Path::new(rec.dest_path.as_deref().unwrap());
        assert_eq!(
            dest.parent().unwrap(),
            Path::new(&lib.path()).join("20-知识").join("技术文章")
        );
        assert_eq!(mcp_calls, 2);
        assert_eq!(uploads, 1);
        // 模型自拟的目录未被创建（覆盖生效；经验直投直接归档）。
        assert!(!lib.path().join("10-项目").join("别的类目").exists());
    }

    #[test]
    fn experience_hit_reads_folder_readme_into_prompt() {
        // v0.2.6：经验命中目标目录后，读取该目录 README 注入提示词辅助命名/标签/摘要。
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        // 目标目录内放置 README（经验命中 folder=20-知识/技术文章）。
        std::fs::create_dir_all(lib.path().join("20-知识").join("技术文章")).unwrap();
        std::fs::write(
            lib.path().join("20-知识").join("技术文章").join("README.md"),
            "本目录收录量子计算相关技术文章与综述。",
        )
        .unwrap();
        let (model_endpoint, model_h) = mock_model_server(&chat_response(
            r#"{"category": "20-知识/技术文章", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        let (ov_base, ov_h) = mock_ov_server(true, 0.87, 3);
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = model_endpoint;
        cfg.openviking.assist_classification = true;
        cfg.openviking.base_url = ov_base;
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        classify_and_file(
            &store,
            &mut cfg,
            id,
            &file.to_string_lossy(),
            "report.txt",
            "txt",
            10,
            Some("量子计算综述内容"),
            &inbox_dir.path().to_string_lossy(),
        );
        let model_request = model_h.join().unwrap();
        let (_mcp_calls, _uploads) = ov_h.join().unwrap();
        // 提示词注入目标目录 README。
        assert!(
            model_request.contains("## 目标目录说明"),
            "缺少目录说明段: {model_request}"
        );
        assert!(model_request.contains("本目录收录量子计算相关技术文章与综述。"));
        // 正常归档到经验目录。
        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_ARCHIVED);
        assert_eq!(rec.category, "20-知识/技术文章");
    }

    #[test]
    fn experience_low_score_falls_back_to_model_category() {
        // 命中得分 0.3 < 门槛 0.5 → 不直投：模型类目生效，提示词无归档目录指令。
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        let (model_endpoint, model_h) = mock_model_server(&chat_response(
            r#"{"category": "10-项目", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        let (ov_base, ov_h) = mock_ov_server(true, 0.3, 3);
        let store = Store::open_in_memory().unwrap();
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = model_endpoint;
        cfg.openviking.assist_classification = true;
        cfg.openviking.base_url = ov_base;
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        std::fs::create_dir_all(lib.path().join("10-项目")).unwrap();
        classify_and_file(
            &store,
            &mut cfg,
            id,
            &file.to_string_lossy(),
            "report.txt",
            "txt",
            10,
            Some("量子计算综述内容"),
            &inbox_dir.path().to_string_lossy(),
        );
        let model_request = model_h.join().unwrap();
        ov_h.join().unwrap();
        // 相似文件块仍注入（作参考），但无归档目录指令。
        assert!(model_request.contains("库内相似文件"));
        assert!(!model_request.contains("归档目录（库内经验决定）"));
        // 模型类目生效。
        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_ARCHIVED);
        assert_eq!(rec.category, "10-项目");
        let dest = Path::new(rec.dest_path.as_deref().unwrap());
        assert_eq!(dest.parent().unwrap(), Path::new(&lib.path()).join("10-项目"));
    }

    #[test]
    fn sanitize_library_folder_rejects_unsafe_paths() {
        assert_eq!(
            sanitize_library_folder("20-知识/技术文章"),
            Some("20-知识/技术文章".to_string())
        );
        assert_eq!(sanitize_library_folder("  a\\b  "), Some("a/b".to_string()));
        assert_eq!(sanitize_library_folder(""), None);
        assert_eq!(sanitize_library_folder("   "), None);
        assert_eq!(sanitize_library_folder("/abs/path"), None);
        assert_eq!(sanitize_library_folder("C:/windows"), None);
        assert_eq!(sanitize_library_folder("../escape"), None);
        assert_eq!(sanitize_library_folder("a/./b"), None);
        assert_eq!(sanitize_library_folder("a//b"), None);
        assert_eq!(sanitize_library_folder("a/.."), None);
    }

    #[test]
    fn list_library_dirs_formats_two_level_tree() {
        // v0.3.6：扫库根两级目录树，排序输出参考块；文件不计入。
        let dir = TempDir::new().unwrap();
        std::fs::create_dir_all(dir.path().join("20-知识/技术文章")).unwrap();
        std::fs::create_dir_all(dir.path().join("10-项目")).unwrap();
        std::fs::write(dir.path().join("10-项目/notes.txt"), "x").unwrap();
        std::fs::create_dir_all(dir.path().join("20-知识/技术文章/深层")).unwrap();
        let block = list_library_dirs(&dir.path().to_string_lossy()).unwrap();
        assert!(block.contains("## 库内现有目录"));
        assert!(block.contains("- 10-项目\n"));
        assert!(block.contains("- 20-知识\n"));
        assert!(block.contains("- 20-知识/技术文章\n"));
        assert!(!block.contains("notes.txt"));
        assert!(!block.contains("深层")); // 超过两级不列
        assert!(block.contains("优先复用"));
    }

    #[test]
    fn list_library_dirs_empty_cases() {
        // 空库根 / 无目录 → None。
        assert_eq!(list_library_dirs(""), None);
        assert_eq!(list_library_dirs("   "), None);
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("only-file.txt"), "x").unwrap();
        assert_eq!(list_library_dirs(&dir.path().to_string_lossy()), None);
    }

    #[test]
    fn reclassify_reruns_model_and_routes() {
        // 手动重新分类：重跑模型流程；高置信 + 已有目录 → 自动归档；非审核记录报错。
        let lib = TempDir::new().unwrap();
        let inbox_dir = TempDir::new().unwrap();
        let file = inbox_dir.path().join("report.txt");
        std::fs::write(&file, "量子计算综述内容").unwrap();
        std::fs::create_dir_all(lib.path().join("20-知识")).unwrap();
        let (endpoint, h) = mock_model_server(&chat_response(
            r#"{"category": "20-知识", "tags": ["量子"], "new_name": null, "summary": "综述", "confidence": 0.95, "reason": "学术综述"}"#,
        ));
        let mut cfg = test_cfg(&lib.path().to_string_lossy());
        cfg.model.endpoint = endpoint;
        let store = Store::open_in_memory().unwrap();
        let id = store
            .insert_new(
                &file.to_string_lossy(),
                &inbox_dir.path().to_string_lossy(),
                "h",
                "txt",
                10,
            )
            .unwrap()
            .unwrap();
        store
            .mark_review(
                id,
                &ClassifyFields {
                    category: "旧目录",
                    tags: &[],
                    new_name: None,
                    summary: "",
                    confidence: 0.3,
                    reason: "旧理由",
                },
            )
            .unwrap();
        reclassify(&store, &mut cfg, id).unwrap();
        h.join().unwrap();
        let rec = store.get(id).unwrap().unwrap();
        assert_eq!(rec.status, STATUS_ARCHIVED);
        assert_eq!(rec.category, "20-知识");
        assert!(reclassify(&store, &mut cfg, id).is_err());
    }
}

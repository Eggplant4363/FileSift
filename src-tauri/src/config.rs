//! 应用配置模型与持久化。
//!
//! 配置文件位于系统配置目录（Windows 为 %APPDATA%\<identifier>\config.json），
//! 首次读取时若不存在则写入默认配置（PARA 类目树模板）。
//!
//! 可测试性设计：文件读写集中在 [`load_from`] / [`save_cfg`] 纯路径函数上，
//! Tauri 的 [`load`] / [`save`] 只是"解析配置目录 + 委托"的薄包装。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::Manager;

// ---- 字段级默认值（容器级 #[serde(default)] 对缺失字段只用类型零值，
// ---- 标量必须用 default = "..." 才能保住业务默认值）----

fn default_endpoint() -> String {
    "http://127.0.0.1:8080".to_string()
}

fn default_model_name() -> String {
    "Qwen4-35B-A3B".to_string()
}

fn default_threshold() -> f64 {
    0.85
}

fn default_max_batch() -> u32 {
    5
}

fn default_ov_url() -> String {
    "http://10.10.1.8:1933".to_string()
}

fn default_enabled() -> bool {
    true
}

/// 一个被监视的收件箱文件夹。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InboxFolder {
    pub path: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// 是否递归监视子目录。
    #[serde(default)]
    pub recursive: bool,
    /// 扩展名白名单（不含点、大小写不敏感；空 = 不限制）。
    #[serde(default)]
    pub extensions: Vec<String>,
    /// 处理的最小文件大小（字节，0 = 不限制）。
    #[serde(default)]
    pub min_size: u64,
    /// 处理的最大文件大小（字节，0 = 不限制）。
    #[serde(default)]
    pub max_size: u64,
}

impl Default for InboxFolder {
    fn default() -> Self {
        Self {
            path: String::new(),
            enabled: true,
            recursive: false,
            extensions: Vec::new(),
            min_size: 0,
            max_size: 0,
        }
    }
}

/// 分类类目树节点。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Category {
    pub name: String,
    pub children: Vec<Category>,
}

impl Default for Category {
    fn default() -> Self {
        Self {
            name: String::new(),
            children: Vec::new(),
        }
    }
}

/// 本地大模型相关配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelConfig {
    /// OpenAI 兼容接口基地址，如 http://127.0.0.1:8080
    #[serde(default = "default_endpoint")]
    pub endpoint: String,
    /// 模型名（/v1/models 返回的 id）。
    #[serde(default = "default_model_name")]
    pub model: String,
    /// API 密钥（Bearer 鉴权）。安全约定：永不写入 config.json（skip_serializing），
    /// 持久化走 Windows 凭据管理器（store_api_key / load_api_key）。
    #[serde(default, skip_serializing)]
    pub api_key: String,
    /// 置信度不低于该值的文件自动归档，其余进审核队列。
    #[serde(default = "default_threshold")]
    pub auto_threshold: f64,
    /// 单批处理文件数上限。
    #[serde(default = "default_max_batch")]
    pub max_batch: u32,
    /// 允许大模型自动创建新类目：开启时高置信的新类目建议自动建类并持久化；
    /// 关闭时提示词限定只能从现有类目选择，仍产出的新类目建议转审核队列。
    #[serde(default = "default_true")]
    pub auto_create_categories: bool,
}

fn default_true() -> bool {
    true
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            endpoint: default_endpoint(),
            model: default_model_name(),
            api_key: String::new(),
            auto_threshold: default_threshold(),
            max_batch: default_max_batch(),
            auto_create_categories: default_true(),
        }
    }
}

/// OpenViking 向量知识库配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenVikingConfig {
    #[serde(default = "default_ov_url")]
    pub base_url: String,
    /// API 密钥（只存 Windows 凭据管理器，config.json 永不落盘）。
    #[serde(default, skip_serializing)]
    pub api_key: String,
    /// 语义检索辅助分类（v0.2）：分类前检索 OpenViking 相似文件并注入
    /// 其类目到提示词；归档后的文件索引进 OpenViking。服务不可用时
    /// 自动降级（不注入/不索引），绝不阻塞归档。
    #[serde(default = "default_true")]
    pub assist_classification: bool,
}

impl Default for OpenVikingConfig {
    fn default() -> Self {
        Self {
            base_url: default_ov_url(),
            api_key: String::new(),
            assist_classification: true,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    /// 文件库根目录（PARA 结构的顶层）。
    pub library_root: String,
    /// 被监视的收件箱文件夹列表。
    pub inbox_folders: Vec<InboxFolder>,
    /// 分类类目树。
    pub categories: Vec<Category>,
    pub model: ModelConfig,
    pub openviking: OpenVikingConfig,
    /// 监视启动（含配置保存后的监视重建）时是否扫描收件箱已有文件：
    /// 开启则把收件箱中已存在的文件按过滤规则入队处理（台账去重）；
    /// 关闭（默认）只处理监视启动后新出现的文件。
    #[serde(default)]
    pub scan_existing: bool,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            library_root: String::new(),
            inbox_folders: Vec::new(),
            categories: default_categories(),
            model: ModelConfig::default(),
            openviking: OpenVikingConfig::default(),
            scan_existing: false,
        }
    }
}

fn leaf(name: &str) -> Category {
    Category {
        name: name.to_string(),
        children: Vec::new(),
    }
}

/// 初始类目树：GTD 收件箱 + PARA 混合结构（见 docs/DESIGN.md 第 4 节）。
fn default_categories() -> Vec<Category> {
    vec![
        Category {
            name: "10-项目".to_string(),
            children: vec![
                leaf("Basalt"),
                leaf("BasaltMonitor"),
                leaf("HomeControl"),
                leaf("HomeDesktop"),
            ],
        },
        Category {
            name: "20-知识".to_string(),
            children: vec![leaf("技术文章"), leaf("教程指南"), leaf("截图收集"), leaf("数据表格")],
        },
        Category {
            name: "30-资料".to_string(),
            children: vec![leaf("安装包"), leaf("模板"), leaf("字体图标")],
        },
        Category {
            name: "90-归档".to_string(),
            children: Vec::new(),
        },
    ]
}

/// 按节点名序列在类目树中查找完整路径；未找到返回 None。
pub fn find_category_path(categories: &[Category], parts: &[&str]) -> Option<String> {
    let mut nodes = categories;
    let mut path = String::new();
    for (i, part) in parts.iter().enumerate() {
        let part = part.trim();
        if part.is_empty() {
            return None;
        }
        let node = nodes.iter().find(|n| n.name.trim() == part)?;
        if !path.is_empty() {
            path.push('/');
        }
        path.push_str(node.name.trim());
        if i + 1 == parts.len() {
            return Some(path);
        }
        nodes = &node.children;
    }
    None
}

/// 类目路径（/ 分隔）是否存在于类目树。
pub fn category_exists(categories: &[Category], path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    find_category_path(categories, &parts).is_some()
}

/// 类目路径段的最大长度（字符数）与最大层级数。
const CATEGORY_SEG_MAX: usize = 20;
const CATEGORY_DEPTH_MAX: usize = 2;

/// 校验并清洗模型建议的类目路径（纯函数）。
///
/// 规则：`/` 分隔、最多两级；每段去空白、剔除 Windows 文件名非法字符
///（\ : * ? " < > | 与控制字符）、截断到 20 字符；无有效段返回 None。
pub fn sanitize_category_path(raw: &str) -> Option<String> {
    let segs: Vec<&str> = raw
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if segs.is_empty() || segs.len() > CATEGORY_DEPTH_MAX {
        return None;
    }
    let cleaned: Vec<String> = segs
        .iter()
        .map(|s| {
            s.chars()
                .filter(|c| {
                    !matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') && !c.is_control()
                })
                .collect::<String>()
                .trim()
                .chars()
                .take(CATEGORY_SEG_MAX)
                .collect()
        })
        .filter(|s: &String| !s.is_empty())
        .collect();
    if cleaned.is_empty() {
        return None;
    }
    Some(cleaned.join("/"))
}

/// 确保类目路径存在于树中（逐级创建缺失节点）；返回是否新建了节点。
pub fn ensure_category_path(categories: &mut Vec<Category>, path: &str) -> bool {
    let segs: Vec<&str> = path
        .split('/')
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .collect();
    if segs.is_empty() {
        return false;
    }
    let mut created = false;
    let mut nodes = categories;
    for (i, seg) in segs.iter().enumerate() {
        let idx = match nodes.iter().position(|n| n.name.trim() == *seg) {
            Some(i) => i,
            None => {
                nodes.push(Category {
                    name: seg.to_string(),
                    children: Vec::new(),
                });
                created = true;
                nodes.len() - 1
            }
        };
        if i + 1 == segs.len() {
            break;
        }
        nodes = &mut nodes[idx].children;
    }
    created
}

/// 保存前的业务校验（阈值与批量上限需合法）。
///
/// 库根允许为空：新装用户可能先配模型/OpenViking 密钥再设库根，
/// 管线在库根未配置时会把文件标记错误并提示（queue 运行时守卫），
/// 状态栏也持续显示「库根未配置」警告，保存阶段不强制。
pub fn validate(cfg: &AppConfig) -> Result<(), String> {
    if !(0.0..=1.0).contains(&cfg.model.auto_threshold) {
        return Err("自动归档阈值必须在 0 到 1 之间".to_string());
    }
    if cfg.model.model.trim().is_empty() {
        return Err("模型名称不能为空（/v1/models 返回的模型 id）".to_string());
    }
    if cfg.model.max_batch == 0 {
        return Err("批量处理上限必须大于 0".to_string());
    }
    Ok(())
}

pub fn config_file_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("无法解析配置目录: {e}"))?;
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建配置目录 {}: {e}", dir.display()))?;
    Ok(dir.join("config.json"))
}

/// 从指定路径读取配置；文件不存在时写入默认配置并返回。
pub fn load_from(path: &Path) -> Result<AppConfig, String> {
    if !path.exists() {
        let cfg = AppConfig::default();
        write_to(path, &cfg)?;
        log::info!("配置文件不存在，已写入默认配置: {}", path.display());
        return Ok(cfg);
    }
    let text =
        fs::read_to_string(path).map_err(|e| format!("读取配置失败 {}: {e}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|e| format!("配置解析失败 {}: {e}", path.display()))
}

/// 将配置写入指定路径（pretty JSON）。
pub fn save_cfg(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    write_to(path, cfg)
}

/// 读取应用配置（路径由 Tauri 配置目录解析）。
pub fn load(app: &tauri::AppHandle) -> Result<AppConfig, String> {
    let mut cfg = load_from(&config_file_path(app)?)?;
    // API 密钥只存 Windows 凭据管理器（配置文件从不落盘明文密钥）。
    cfg.model.api_key = load_api_key();
    cfg.openviking.api_key = load_ov_api_key();
    Ok(cfg)
}

/// 保存应用配置。
pub fn save(app: &tauri::AppHandle, cfg: &AppConfig) -> Result<(), String> {
    save_cfg(&config_file_path(app)?, cfg)?;
    store_api_key(&cfg.model.api_key)?;
    store_ov_api_key(&cfg.openviking.api_key)
}

// ---- API 密钥持久化（Windows 凭据管理器）----

const KEYRING_SERVICE: &str = "FileSift";
/// 凭据管理器用户名：模型 API 密钥。
const MODEL_KEY_USER: &str = "model_api_key";
/// 凭据管理器用户名：OpenViking API 密钥。
const OV_KEY_USER: &str = "openviking_api_key";

/// 读取凭据条目；不存在或不可用时返回空串（不阻塞启动）。
fn load_credential(user: &str) -> String {
    match keyring::Entry::new(KEYRING_SERVICE, user) {
        Ok(entry) => match entry.get_password() {
            Ok(key) => key,
            Err(keyring::Error::NoEntry) => String::new(),
            Err(e) => {
                log::warn!("读取凭据管理器失败 ({user}): {e}");
                String::new()
            }
        },
        Err(e) => {
            log::warn!("创建凭据管理器条目失败 ({user}): {e}");
            String::new()
        }
    }
}

/// 写入或删除凭据条目（空 = 删除）。
fn store_credential(user: &str, key: &str) -> Result<(), String> {
    let entry = keyring::Entry::new(KEYRING_SERVICE, user)
        .map_err(|e| format!("凭据管理器不可用: {e}"))?;
    if key.trim().is_empty() {
        match entry.delete_password() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(e) => Err(format!("删除凭据失败 ({user}): {e}")),
        }
    } else {
        entry
            .set_password(key.trim())
            .map_err(|e| format!("写入凭据失败 ({user}): {e}"))
    }
}

/// 模型 API 密钥。
pub fn load_api_key() -> String {
    load_credential(MODEL_KEY_USER)
}

/// 写入或删除模型 API 密钥。
pub fn store_api_key(key: &str) -> Result<(), String> {
    store_credential(MODEL_KEY_USER, key)
}

/// OpenViking API 密钥。
pub fn load_ov_api_key() -> String {
    load_credential(OV_KEY_USER)
}

/// 写入或删除 OpenViking API 密钥。
pub fn store_ov_api_key(key: &str) -> Result<(), String> {
    store_credential(OV_KEY_USER, key)
}

fn write_to(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cfg).map_err(|e| format!("配置序列化失败: {e}"))?;
    fs::write(path, text).map_err(|e| format!("写入配置失败 {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// 类目树允许留空：自由目录模式（v0.2.4）下保存校验不拦截。
    #[test]
    fn validate_allows_empty_category_tree() {
        let mut cfg = AppConfig::default();
        cfg.categories = Vec::new();
        assert!(validate(&cfg).is_ok());
    }

    #[test]
    fn m7_toggles_defaults_and_roundtrip() {
        // 默认值：允许新建类目、不扫描已有文件。
        let cfg = AppConfig::default();
        assert!(cfg.model.auto_create_categories);
        assert!(!cfg.scan_existing);
        assert!(cfg.openviking.assist_classification);
        // 旧配置（两个字段都缺失）→ 取默认值。
        let parsed: AppConfig = serde_json::from_str(r#"{"library_root": "D:/库"}"#).unwrap();
        assert!(parsed.model.auto_create_categories);
        assert!(!parsed.scan_existing);
        assert!(parsed.openviking.assist_classification);
        // 显式值往返。
        let mut cfg2 = AppConfig::default();
        cfg2.model.auto_create_categories = false;
        cfg2.scan_existing = true;
        let text = serde_json::to_string(&cfg2).unwrap();
        let back: AppConfig = serde_json::from_str(&text).unwrap();
        assert!(!back.model.auto_create_categories);
        assert!(back.scan_existing);
    }

    #[test]
    fn default_config_has_para_tree() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.categories.len(), 4);
        assert_eq!(cfg.categories[0].name, "10-项目");
        assert_eq!(cfg.categories[0].children.len(), 4);
        assert_eq!(cfg.categories[1].name, "20-知识");
        assert_eq!(cfg.categories[1].children.len(), 4);
        assert_eq!(cfg.categories[3].name, "90-归档");
        assert!(cfg.categories[3].children.is_empty());
        assert_eq!(cfg.model.endpoint, "http://127.0.0.1:8080");
        assert_eq!(cfg.model.model, "Qwen4-35B-A3B");
        assert_eq!(cfg.model.auto_threshold, 0.85);
        assert_eq!(cfg.model.max_batch, 5);
        assert_eq!(cfg.openviking.base_url, "http://10.10.1.8:1933");
        assert!(cfg.inbox_folders.is_empty());
        assert!(cfg.library_root.is_empty());
    }

    #[test]
    fn round_trip_preserves_config() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = AppConfig::default();
        cfg.library_root = r"D:\Test库".to_string();
        cfg.inbox_folders.push(InboxFolder {
            path: r"C:\Downloads".to_string(),
            enabled: false,
            ..Default::default()
        });
        cfg.model.auto_threshold = 0.7;
        cfg.categories[0].children.push(leaf("新项目"));

        save_cfg(&path, &cfg).unwrap();
        let loaded = load_from(&path).unwrap();

        assert_eq!(loaded.library_root, cfg.library_root);
        assert_eq!(loaded.inbox_folders.len(), 1);
        assert_eq!(loaded.inbox_folders[0].path, r"C:\Downloads");
        assert!(!loaded.inbox_folders[0].enabled);
        assert_eq!(loaded.model.auto_threshold, 0.7);
        assert_eq!(loaded.categories[0].children.len(), 5);
    }

    #[test]
    fn load_missing_file_writes_defaults() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");

        let cfg = load_from(&path).unwrap();
        assert_eq!(cfg.categories.len(), 4);
        assert!(path.exists(), "缺失时应自动写入默认配置文件");

        // 二次读取走磁盘解析路径，结果一致。
        let cfg2 = load_from(&path).unwrap();
        assert_eq!(cfg2.categories.len(), 4);
    }

    #[test]
    fn load_corrupt_file_errors() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        fs::write(&path, "{ not json").unwrap();
        let err = load_from(&path).unwrap_err();
        assert!(err.contains("配置解析失败"), "unexpected error: {err}");
    }

    #[test]
    fn partial_config_uses_field_defaults() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");

        // 只有 library_root：容器级 #[serde(default)] 用结构体 Default 实现补齐缺失字段——
        // 类目树恢复 PARA 模板，收件箱为空集合，标量取业务默认值。
        fs::write(&path, r#"{"library_root": "D:\\库"}"#).unwrap();
        let cfg = load_from(&path).unwrap();
        assert_eq!(cfg.library_root, "D:\\库");
        assert_eq!(cfg.categories.len(), 4);
        assert!(cfg.inbox_folders.is_empty());
        assert_eq!(cfg.model.endpoint, "http://127.0.0.1:8080");
        assert_eq!(cfg.model.model, "Qwen4-35B-A3B");
        assert_eq!(cfg.model.auto_threshold, 0.85);
        assert_eq!(cfg.model.max_batch, 5);
        assert_eq!(cfg.openviking.base_url, "http://10.10.1.8:1933");

        // 收件箱项缺 enabled：应为 true 而非 false。
        fs::write(&path, r#"{"inbox_folders": [{"path": "C:\\DL"}]}"#).unwrap();
        let cfg = load_from(&path).unwrap();
        assert!(cfg.inbox_folders[0].enabled);

        // 嵌套对象只给部分字段：缺失标量仍取字段级默认。
        fs::write(&path, r#"{"model": {"endpoint": "http://example"}}"#).unwrap();
        let cfg = load_from(&path).unwrap();
        assert_eq!(cfg.model.endpoint, "http://example");
        assert_eq!(cfg.model.model, "Qwen4-35B-A3B");
        assert_eq!(cfg.model.auto_threshold, 0.85);
    }

    #[test]
    fn validate_rules() {
        let mut cfg = AppConfig::default();
        cfg.library_root = r"D:\库".to_string();
        assert!(validate(&cfg).is_ok());

        // 库根为空允许保存（新装先配密钥场景；运行时守卫兜底）。
        cfg.library_root = "   ".to_string();
        assert!(validate(&cfg).is_ok());

        cfg.library_root = r"D:\库".to_string();
        cfg.model.auto_threshold = 1.5;
        assert!(validate(&cfg).is_err());
        cfg.model.auto_threshold = -0.1;
        assert!(validate(&cfg).is_err());
        cfg.model.auto_threshold = 0.85;

        cfg.model.model = "  ".to_string();
        assert!(validate(&cfg).is_err());
        cfg.model.model = "Qwen4-35B-A3B".to_string();
        assert!(validate(&cfg).is_ok());

        cfg.model.max_batch = 0;
        assert!(validate(&cfg).is_err());
    }

    #[test]
    fn api_key_never_written_to_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("config.json");
        let mut cfg = AppConfig::default();
        cfg.library_root = r"D:\库".to_string();
        cfg.model.api_key = "sk-secret-123".to_string();
        cfg.openviking.api_key = "ov-secret-456".to_string();

        save_cfg(&path, &cfg).unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("api_key"), "密钥不应写入配置文件: {text}");
        assert!(!text.contains("sk-secret-123"));
        assert!(!text.contains("ov-secret-456"));

        // 反序列化仍接受外部传入的 api_key（前端保存路径需要）。
        let loaded = load_from(&path).unwrap();
        assert_eq!(loaded.model.api_key, "", "文件读取后密钥应为空");
        let from_json: AppConfig = serde_json::from_str(
            r#"{"library_root": "D:/库", "model": {"api_key": "sk-x"}, "openviking": {"api_key": "ov-x"}}"#,
        )
        .unwrap();
        assert_eq!(from_json.model.api_key, "sk-x");
        assert_eq!(from_json.openviking.api_key, "ov-x");
    }

    #[test]
    fn sanitize_category_path_rules() {
        assert_eq!(
            sanitize_category_path(" 20-知识/健身记录 ").as_deref(),
            Some("20-知识/健身记录")
        );
        // 非法字符剔除（: * ? " < > | 移除，其余保留）。
        assert_eq!(
            sanitize_category_path(r#"10-项目/健身:a*b?c"d<e>f|g"#).as_deref(),
            Some("10-项目/健身abcdefg")
        );
        // 超过两级 → None（触发模型重试）。
        assert_eq!(sanitize_category_path("a/b/c"), None);
        // 空路径 / 全非法 → None。
        assert_eq!(sanitize_category_path(""), None);
        assert_eq!(sanitize_category_path("///"), None);
        // 超长段截断到 20 字符。
        let long = "知".repeat(30);
        let out = sanitize_category_path(&long).unwrap();
        assert_eq!(out.chars().count(), 20);
        // 多级空白合并后仍合法。
        assert_eq!(sanitize_category_path(" 10-项目 / 新方向 ").as_deref(), Some("10-项目/新方向"));
    }

    #[test]
    fn ensure_category_path_creates_and_detects() {
        let mut tree = default_categories();
        // 已存在 → false。
        assert!(!ensure_category_path(&mut tree, "20-知识"));
        assert!(!ensure_category_path(&mut tree, "10-项目/Basalt"));
        // 新建顶层 → true。
        assert!(ensure_category_path(&mut tree, "40-生活"));
        assert!(category_exists(&tree, "40-生活"));
        // 新建子类目 → true，父节点不变。
        assert!(ensure_category_path(&mut tree, "40-生活/健身"));
        assert!(category_exists(&tree, "40-生活/健身"));
        assert_eq!(tree.len(), 5);
        // 重复创建 → false。
        assert!(!ensure_category_path(&mut tree, "40-生活/健身"));
        // 空路径 → false。
        assert!(!ensure_category_path(&mut tree, ""));
    }

    #[test]
    fn category_path_lookup() {
        let tree = default_categories();
        assert_eq!(
            find_category_path(&tree, &["10-项目"]).as_deref(),
            Some("10-项目")
        );
        assert_eq!(
            find_category_path(&tree, &["10-项目", "Basalt"]).as_deref(),
            Some("10-项目/Basalt")
        );
        assert_eq!(
            find_category_path(&tree, &["30-资料", "安装包"]).as_deref(),
            Some("30-资料/安装包")
        );
        assert_eq!(find_category_path(&tree, &["10-项目", "不存在"]), None);
        assert_eq!(find_category_path(&tree, &["不存在"]), None);
        assert_eq!(find_category_path(&tree, &[]), None);
        assert!(category_exists(&tree, "20-知识/技术文章"));
        assert!(!category_exists(&tree, "20-知识/不存在"));
        assert!(!category_exists(&tree, ""));
    }
}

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
    /// 置信度不低于该值的文件自动归档，其余进审核队列。
    #[serde(default = "default_threshold")]
    pub auto_threshold: f64,
    /// 单批处理文件数上限。
    #[serde(default = "default_max_batch")]
    pub max_batch: u32,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            endpoint: default_endpoint(),
            model: default_model_name(),
            auto_threshold: default_threshold(),
            max_batch: default_max_batch(),
        }
    }
}

/// OpenViking 向量知识库配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenVikingConfig {
    #[serde(default = "default_ov_url")]
    pub base_url: String,
}

impl Default for OpenVikingConfig {
    fn default() -> Self {
        Self {
            base_url: default_ov_url(),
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
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            library_root: String::new(),
            inbox_folders: Vec::new(),
            categories: default_categories(),
            model: ModelConfig::default(),
            openviking: OpenVikingConfig::default(),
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

/// 保存前的业务校验（库根必填；阈值与批量上限需合法）。
pub fn validate(cfg: &AppConfig) -> Result<(), String> {
    if cfg.library_root.trim().is_empty() {
        return Err("库根目录不能为空，请先设置文件库的存放位置".to_string());
    }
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
    load_from(&config_file_path(app)?)
}

/// 保存应用配置。
pub fn save(app: &tauri::AppHandle, cfg: &AppConfig) -> Result<(), String> {
    save_cfg(&config_file_path(app)?, cfg)
}

fn write_to(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cfg).map_err(|e| format!("配置序列化失败: {e}"))?;
    fs::write(path, text).map_err(|e| format!("写入配置失败 {}: {e}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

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

        cfg.library_root = "   ".to_string();
        assert!(validate(&cfg).is_err());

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
//! 应用配置模型与持久化。
//!
//! 配置文件位于系统配置目录（Windows 为 %APPDATA%\<identifier>\config.json），
//! 首次读取时若不存在则写入默认配置（PARA 类目树模板）。

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use tauri::Manager;

/// 一个被监视的收件箱文件夹。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InboxFolder {
    pub path: String,
    pub enabled: bool,
}

impl Default for InboxFolder {
    fn default() -> Self {
        Self {
            path: String::new(),
            enabled: true,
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
    pub endpoint: String,
    /// 置信度不低于该值的文件自动归档，其余进审核队列。
    pub auto_threshold: f64,
    /// 单批处理文件数上限。
    pub max_batch: u32,
}

impl Default for ModelConfig {
    fn default() -> Self {
        Self {
            endpoint: "http://127.0.0.1:8080".to_string(),
            auto_threshold: 0.85,
            max_batch: 5,
        }
    }
}

/// OpenViking 向量知识库配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct OpenVikingConfig {
    pub base_url: String,
}

impl Default for OpenVikingConfig {
    fn default() -> Self {
        Self {
            base_url: "http://10.10.1.8:1933".to_string(),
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

pub fn config_file_path(app: &tauri::AppHandle) -> Result<PathBuf, String> {
    let dir = app
        .path()
        .app_config_dir()
        .map_err(|e| format!("无法解析配置目录: {e}"))?;
    fs::create_dir_all(&dir).map_err(|e| format!("无法创建配置目录 {}: {e}", dir.display()))?;
    Ok(dir.join("config.json"))
}

/// 读取配置；文件不存在时写入默认配置并返回。
pub fn load(app: &tauri::AppHandle) -> Result<AppConfig, String> {
    let path = config_file_path(app)?;
    if !path.exists() {
        let cfg = AppConfig::default();
        write_to(&path, &cfg)?;
        log::info!("配置文件不存在，已写入默认配置: {}", path.display());
        return Ok(cfg);
    }
    let text =
        fs::read_to_string(&path).map_err(|e| format!("读取配置失败 {}: {e}", path.display()))?;
    serde_json::from_str(&text)
        .map_err(|e| format!("配置解析失败 {}: {e}", path.display()))
}

pub fn save(app: &tauri::AppHandle, cfg: &AppConfig) -> Result<(), String> {
    let path = config_file_path(app)?;
    write_to(&path, cfg)
}

fn write_to(path: &Path, cfg: &AppConfig) -> Result<(), String> {
    let text = serde_json::to_string_pretty(cfg).map_err(|e| format!("配置序列化失败: {e}"))?;
    fs::write(path, text).map_err(|e| format!("写入配置失败 {}: {e}", path.display()))
}
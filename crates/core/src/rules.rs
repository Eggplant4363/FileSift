//! 确定性规则引擎（DESIGN.md ④）：LLM 之前先走便宜的规则，省 token、更快、更稳。
//!
//! 规则命中 → 跳过模型直接归档。规则的可视化编辑是 v0.4 的事，本版内置两条：
//! 1. 安装包扩展名 → 30-资料/安装包（保留原名）；
//! 2. 文件名含已知项目名（10-项目 的子类目）→ 对应项目目录。

use crate::config::{self, Category};

/// 规则命中结果。
#[derive(Debug, Clone, PartialEq)]
pub struct RuleHit {
    /// 类目完整路径（如 "30-资料/安装包"）。
    pub category: String,
    /// 命中原因（写入台账并在界面展示）。
    pub reason: String,
}

/// 安装包类扩展名（归档时保留原名，不走 LLM）。
const INSTALLER_EXTS: &[&str] = &["exe", "msi", "dmg", "appimage", "deb", "rpm", "apk"];

/// 应用内置规则；未命中返回 None（交给 LLM）。
pub fn apply_rules(file_name: &str, ext: &str, categories: &[Category]) -> Option<RuleHit> {
    // 规则 1：安装包扩展名 → 30-资料/安装包（类目树里存在该类目时才生效）。
    let ext_lower = ext.to_ascii_lowercase();
    if INSTALLER_EXTS.contains(&ext_lower.as_str()) {
        if let Some(path) = config::find_category_path(categories, &["30-资料", "安装包"]) {
            return Some(RuleHit {
                category: path,
                reason: format!("安装包规则：扩展名 .{ext_lower}"),
            });
        }
    }

    // 规则 2：文件名含已知项目名 → 对应项目目录。
    // 关键词按长度降序匹配，避免 BasaltMonitor 被误判为 Basalt。
    if let Some(projects) = categories.iter().find(|c| c.name.trim() == "10-项目") {
        let mut keywords: Vec<&Category> = projects
            .children
            .iter()
            .filter(|c| !c.name.trim().is_empty())
            .collect();
        keywords.sort_by_key(|c| std::cmp::Reverse(c.name.chars().count()));
        let name_lower = file_name.to_ascii_lowercase();
        for kw in keywords {
            let kw_lower = kw.name.to_ascii_lowercase();
            if name_lower.contains(&kw_lower) {
                return Some(RuleHit {
                    category: format!("10-项目/{}", kw.name.trim()),
                    reason: format!("项目关键词规则：文件名含 {}", kw.name.trim()),
                });
            }
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{AppConfig, Category};

    fn tree() -> Vec<Category> {
        AppConfig::default().categories
    }

    #[test]
    fn exe_hits_installer_rule() {
        let hit = apply_rules("setup-tool.exe", "exe", &tree()).unwrap();
        assert_eq!(hit.category, "30-资料/安装包");
        assert!(hit.reason.contains("安装包规则"), "unexpected: {hit:?}");
    }

    #[test]
    fn installer_exts_are_case_insensitive() {
        assert!(apply_rules("TOOL.MSI", "MSI", &tree()).is_some());
        assert!(apply_rules("app.DMG", "dmg", &tree()).is_some());
        assert!(apply_rules("pkg.apk", "apk", &tree()).is_some());
    }

    #[test]
    fn installer_rule_skipped_when_category_missing() {
        // 类目树里没有 30-资料/安装包 → 规则 1 不生效，落空。
        let tree = vec![Category {
            name: "10-项目".to_string(),
            children: Vec::new(),
        }];
        assert!(apply_rules("setup.exe", "exe", &tree).is_none());
    }

    #[test]
    fn project_keyword_matches_longest_first() {
        // BasaltMonitor 含 Basalt 子串，必须优先匹配更长的关键词。
        let hit = apply_rules("BasaltMonitor日志.txt", "txt", &tree()).unwrap();
        assert_eq!(hit.category, "10-项目/BasaltMonitor");
        assert!(hit.reason.contains("BasaltMonitor"));

        let hit = apply_rules("basalt_config.json", "json", &tree()).unwrap();
        assert_eq!(hit.category, "10-项目/Basalt");
    }

    #[test]
    fn project_keyword_is_case_insensitive() {
        let hit = apply_rules("homecontrol_notes.md", "md", &tree()).unwrap();
        assert_eq!(hit.category, "10-项目/HomeControl");
    }

    #[test]
    fn unknown_file_hits_nothing() {
        assert!(apply_rules("随机笔记.txt", "txt", &tree()).is_none());
        assert!(apply_rules("", "", &tree()).is_none());
    }

    #[test]
    fn installer_rule_wins_over_project_keyword() {
        // HomeControl-setup.exe：规则 1（安装包）优先于规则 2（项目名）。
        let hit = apply_rules("HomeControl-setup.exe", "exe", &tree()).unwrap();
        assert_eq!(hit.category, "30-资料/安装包");
    }
}
//! 目录说明（README）定向读取：经验直投命中后，读取目标目录的 README 作为分类参考。
//!
//! v0.2.6：用户在库内目录放置 README.md / README.txt 说明该目录收什么文件；
//! OpenViking 经验命中目标目录后，管线读取该目录 README 注入提示词，辅助命名/标签/摘要。

use std::path::Path;

/// 单个 README 最多保留的字符数（提示词注入预算控制）。
pub const MAX_README_CHARS: usize = 500;

/// 读取 README 内容：UTF-8 读取，截断到 MAX_README_CHARS，去首尾空白。
fn read_readme(path: &Path) -> std::io::Result<String> {
    let raw = std::fs::read_to_string(path)?;
    let trimmed = raw.trim();
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() > MAX_README_CHARS {
        let cut: String = chars[..MAX_README_CHARS].iter().collect();
        Ok(format!("{cut}…"))
    } else {
        Ok(trimmed.to_string())
    }
}

/// 定向读取指定目录的 README（library_root/folder/README.md 优先，次选 README.txt）。
/// 目录不存在、无 README、内容为空或读取失败时返回 None（best-effort，不阻塞分类）。
/// folder 为相对库根的目录路径（"/" 分隔）；空串表示库根本身。
pub fn read_folder_readme(library_root: &str, folder: &str) -> Option<String> {
    let dir = if folder.is_empty() {
        Path::new(library_root).to_path_buf()
    } else {
        Path::new(library_root).join(folder)
    };
    for name in ["README.md", "README.txt"] {
        let candidate = dir.join(name);
        if candidate.is_file() {
            if let Ok(text) = read_readme(&candidate) {
                if !text.is_empty() {
                    return Some(text);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn read_folder_readme_md_then_txt_fallback() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        std::fs::create_dir_all(dir.path().join("20-知识")).unwrap();
        std::fs::write(dir.path().join("20-知识/README.md"), "知识目录").unwrap();
        assert_eq!(read_folder_readme(&root, "20-知识").as_deref(), Some("知识目录"));
        // md 删除后回退 txt。
        std::fs::remove_file(dir.path().join("20-知识/README.md")).unwrap();
        std::fs::write(dir.path().join("20-知识/README.txt"), "txt 说明").unwrap();
        assert_eq!(read_folder_readme(&root, "20-知识").as_deref(), Some("txt 说明"));
        // 目录不存在。
        assert_eq!(read_folder_readme(&root, "不存在"), None);
    }

    #[test]
    fn read_folder_readme_root_and_truncation() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        std::fs::write(dir.path().join("README.md"), "库根说明").unwrap();
        assert_eq!(read_folder_readme(&root, "").as_deref(), Some("库根说明"));
        // 超长截断。
        let long: String = "字".repeat(MAX_README_CHARS + 50);
        std::fs::write(dir.path().join("README.md"), &long).unwrap();
        let got = read_folder_readme(&root, "").unwrap();
        assert!(got.ends_with('…'));
        assert_eq!(got.chars().count(), MAX_README_CHARS + 1);
    }

    #[test]
    fn read_folder_readme_empty_content_returns_none() {
        let dir = TempDir::new().unwrap();
        let root = dir.path().to_string_lossy().into_owned();
        std::fs::write(dir.path().join("README.md"), "   \n ").unwrap();
        assert_eq!(read_folder_readme(&root, ""), None);
    }
}

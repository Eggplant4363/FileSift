//! Filer（DESIGN.md ⑦）：归档移动、重命名、冲突处理、退避重试与撤销。
//!
//! 同卷移动走 rename（原子、零拷贝）；跨卷或 rename 失败回退为流式复制+删除。
//! 目标重名自动追加 `_2`、`_3`；撤销时原路径被占用则追加 `_undo` 后缀。

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Windows 文件名非法字符 + 控制字符。
fn is_invalid_char(c: char) -> bool {
    matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') || (c as u32) < 0x20
}

/// 清洗文件名：去掉路径分隔符与非法字符，修剪首尾的点与空格。
pub fn sanitize_file_name(name: &str) -> String {
    let cleaned: String = name.chars().filter(|c| !is_invalid_char(*c)).collect();
    cleaned.trim_matches(|c| c == '.' || c == ' ').to_string()
}

/// 拆分为（主名, 扩展名），扩展名不含点；无扩展名时扩展名为空。
fn split_stem_ext(name: &str) -> (String, String) {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() && !ext.is_empty() => {
            (stem.to_string(), ext.to_string())
        }
        _ => (name.to_string(), String::new()),
    }
}

/// 确保扩展名与原文件一致：缺失则补上，不一致则替换。
fn ensure_ext(name: &str, ext: &str) -> String {
    if ext.is_empty() {
        return name.to_string();
    }
    let p = Path::new(name);
    match p.extension() {
        Some(cur) if cur.eq_ignore_ascii_case(ext) => name.to_string(),
        Some(_) => {
            let stem = p
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| name.to_string());
            format!("{stem}.{ext}")
        }
        None => format!("{name}.{ext}"),
    }
}

/// 确定归档文件名：优先模型建议（清洗 + 扩展名对齐），否则保留原名。
pub fn resolve_target_name(suggested: Option<&str>, orig_name: &str, orig_ext: &str) -> String {
    match suggested
        .map(sanitize_file_name)
        .filter(|s| !s.is_empty())
    {
        Some(name) => ensure_ext(&name, orig_ext),
        None => orig_name.to_string(),
    }
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// 生成不冲突的目标路径：同名存在时依次追加 `_2`、`_3`…
pub fn unique_path(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = split_stem_ext(name);
    let ext_part = if ext.is_empty() {
        String::new()
    } else {
        format!(".{ext}")
    };
    for i in 2..=999 {
        let cand = dir.join(format!("{stem}_{i}{ext_part}"));
        if !cand.exists() {
            return cand;
        }
    }
    // 理论不可达；用时间戳兜底。
    dir.join(format!("{stem}_{}{ext_part}", now_ms()))
}

/// 退避重试的移动：先 rename（同卷原子），失败后回退复制+删除（跨卷/占用）。
fn move_with_retry(src: &Path, dest: &Path) -> Result<PathBuf, String> {
    let delays_ms = [200u64, 500, 1000];
    for (i, delay) in delays_ms.iter().enumerate() {
        match std::fs::rename(src, dest) {
            Ok(()) => return Ok(dest.to_path_buf()),
            Err(e) => {
                log::debug!("rename 失败（第 {} 次）{} → {}: {e}", i + 1, src.display(), dest.display());
                if i + 1 < delays_ms.len() {
                    std::thread::sleep(Duration::from_millis(*delay));
                }
            }
        }
    }
    // 回退：流式复制 + 删除源文件（跨卷移动）。
    copy_file(src, dest)?;
    match std::fs::remove_file(src) {
        Ok(()) => Ok(dest.to_path_buf()),
        Err(e) => {
            // 源文件被占用删不掉：两处都保留，记录日志交由用户处理。
            log::warn!("已归档但删除源文件失败（可能被占用）: {}: {e}", src.display());
            Ok(dest.to_path_buf())
        }
    }
}

/// 流式复制文件（1 MB 分块，避免大文件整体进内存）。
fn copy_file(src: &Path, dest: &Path) -> Result<(), String> {
    let mut from = std::fs::File::open(src)
        .map_err(|e| format!("打开源文件失败 {}: {e}", src.display()))?;
    let mut to = std::fs::File::create(dest)
        .map_err(|e| format!("创建目标文件失败 {}: {e}", dest.display()))?;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = from
            .read(&mut buf)
            .map_err(|e| format!("读取源文件失败 {}: {e}", src.display()))?;
        if n == 0 {
            break;
        }
        to.write_all(&buf[..n])
            .map_err(|e| format!("写入目标文件失败 {}: {e}", dest.display()))?;
    }
    to.flush()
        .map_err(|e| format!("刷新目标文件失败 {}: {e}", dest.display()))?;
    Ok(())
}

/// 归档：在目标目录创建文件（重名自动加后缀），返回最终路径。
pub fn archive_file(src: &Path, dest_dir: &Path, target_name: &str) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dest_dir)
        .map_err(|e| format!("创建归档目录失败 {}: {e}", dest_dir.display()))?;
    let dest = unique_path(dest_dir, target_name);
    move_with_retry(src, &dest)
}

/// 撤销归档：把文件从库移回原路径；原路径被占用时追加 `_undo` 后缀。
pub fn undo_move(archived: &Path, original: &Path) -> Result<PathBuf, String> {
    if !archived.exists() {
        return Err(format!(
            "归档文件不存在，无法撤销: {}",
            archived.display()
        ));
    }
    let parent = original
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .ok_or_else(|| format!("原路径缺少父目录: {}", original.display()))?;
    std::fs::create_dir_all(parent)
        .map_err(|e| format!("创建原目录失败 {}: {e}", parent.display()))?;
    let target = if original.exists() {
        let fname = original
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("file");
        let (stem, ext) = split_stem_ext(fname);
        let ext_part = if ext.is_empty() {
            String::new()
        } else {
            format!(".{ext}")
        };
        unique_path(parent, &format!("{stem}_undo{ext_part}"))
    } else {
        original.to_path_buf()
    };
    move_with_retry(archived, &target)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn sanitize_strips_invalid_chars() {
        assert_eq!(sanitize_file_name("a<b>c:d|e?f*g\"h.txt"), "abcdefgh.txt");
        assert_eq!(sanitize_file_name(".. spaced .."), "spaced");
        assert_eq!(sanitize_file_name(r"C:\x\y.txt"), "Cxy.txt");
        assert_eq!(sanitize_file_name("正常文件名.md"), "正常文件名.md");
    }

    #[test]
    fn resolve_target_name_prefers_suggestion() {
        assert_eq!(
            resolve_target_name(Some("报告 v1.pdf"), "原始名.pdf", "pdf"),
            "报告 v1.pdf"
        );
        // 建议名扩展名与原文件不符 → 替换为原扩展名。
        assert_eq!(resolve_target_name(Some("report.txt"), "原始名.pdf", "pdf"), "report.pdf");
        // 建议名无扩展名 → 补上。
        assert_eq!(resolve_target_name(Some("report"), "原始名.pdf", "pdf"), "report.pdf");
        // 无建议 → 保留原名。
        assert_eq!(resolve_target_name(None, "原始名.pdf", "pdf"), "原始名.pdf");
        // 建议清洗后为空 → 保留原名。
        assert_eq!(resolve_target_name(Some("<>"), "原始名.pdf", "pdf"), "原始名.pdf");
    }

    #[test]
    fn ensure_ext_replaces_mismatched_extension() {
        assert_eq!(ensure_ext("a.b.txt", "txt"), "a.b.txt");
        assert_eq!(ensure_ext("a.b.txt", "md"), "a.b.md");
        assert_eq!(ensure_ext("noext", "txt"), "noext.txt");
        assert_eq!(ensure_ext("anyname", ""), "anyname");
    }

    #[test]
    fn unique_path_adds_suffix_on_conflict() {
        let dir = TempDir::new().unwrap();
        std::fs::write(dir.path().join("f.txt"), "x").unwrap();
        assert_eq!(unique_path(dir.path(), "new.txt").file_name().unwrap(), "new.txt");
        assert_eq!(unique_path(dir.path(), "f.txt").file_name().unwrap(), "f_2.txt");
        std::fs::write(dir.path().join("f_2.txt"), "x").unwrap();
        assert_eq!(unique_path(dir.path(), "f.txt").file_name().unwrap(), "f_3.txt");
    }

    #[test]
    fn archive_file_moves_and_creates_dirs() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src.txt");
        std::fs::write(&src, "内容数据").unwrap();
        let dest_dir = dir.path().join("库").join("20-知识").join("技术文章");

        let dest = archive_file(&src, &dest_dir, "报告.txt").unwrap();
        assert!(dest_dir.join("报告.txt").exists());
        assert!(!src.exists(), "源文件应已被移动");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "内容数据");
    }

    #[test]
    fn archive_file_resolves_name_conflict() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("src.txt");
        std::fs::write(&src, "新内容").unwrap();
        let dest_dir = dir.path().join("lib");
        std::fs::create_dir(&dest_dir).unwrap();
        std::fs::write(dest_dir.join("报告.txt"), "旧内容").unwrap();

        let dest = archive_file(&src, &dest_dir, "报告.txt").unwrap();
        assert_eq!(dest.file_name().unwrap(), "报告_2.txt");
        assert_eq!(std::fs::read_to_string(&dest).unwrap(), "新内容");
        // 旧文件不受影响。
        assert_eq!(std::fs::read_to_string(dest_dir.join("报告.txt")).unwrap(), "旧内容");
    }

    #[test]
    fn copy_file_handles_multiple_chunks() {
        let dir = TempDir::new().unwrap();
        let src = dir.path().join("big.bin");
        let data: Vec<u8> = (0..2_500_000).map(|i| (i % 251) as u8).collect();
        std::fs::write(&src, &data).unwrap();
        let dest = dir.path().join("copy.bin");

        copy_file(&src, &dest).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
    }

    #[test]
    fn undo_round_trip_restores_original() {
        let dir = TempDir::new().unwrap();
        let inbox = dir.path().join("inbox");
        std::fs::create_dir(&inbox).unwrap();
        let src = inbox.join("文件.txt");
        std::fs::write(&src, "重要内容").unwrap();
        let src_str = src.to_string_lossy().into_owned();

        // 归档到库。
        let dest_dir = dir.path().join("lib").join("20-知识");
        let dest = archive_file(&src, &dest_dir, "文件.txt").unwrap();
        assert!(!src.exists());

        // 撤销 → 回到原路径。
        let restored = undo_move(&dest, Path::new(&src_str)).unwrap();
        assert_eq!(restored, src);
        assert!(src.exists());
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "重要内容");
        assert!(!dest.exists());
    }

    #[test]
    fn undo_occupied_original_gets_suffix() {
        let dir = TempDir::new().unwrap();
        let inbox = dir.path().join("inbox");
        std::fs::create_dir(&inbox).unwrap();
        let src = inbox.join("文件.txt");
        std::fs::write(&src, "原文件").unwrap();

        // 模拟：文件已归档到库，但原路径又被新文件占用。
        let dest = dir.path().join("lib").join("文件.txt");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, "归档副本").unwrap();
        std::fs::write(&src, "占用者").unwrap();

        let restored = undo_move(&dest, &src).unwrap();
        assert_eq!(restored.file_name().unwrap(), "文件_undo.txt");
        // 占用者不受影响。
        assert_eq!(std::fs::read_to_string(&src).unwrap(), "占用者");
        assert_eq!(std::fs::read_to_string(&restored).unwrap(), "归档副本");
    }

    #[test]
    fn undo_missing_archived_errors() {
        let dir = TempDir::new().unwrap();
        let err = undo_move(
            &dir.path().join("不存在.txt"),
            &dir.path().join("inbox").join("x.txt"),
        )
        .unwrap_err();
        assert!(err.contains("归档文件不存在"), "unexpected: {err}");
    }
}
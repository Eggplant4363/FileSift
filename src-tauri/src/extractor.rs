//! 内容提取（v0.1 仅文本类；PDF/Office/图片为后续版本，见 DESIGN.md ②）。
//!
//! 编码策略：UTF-8 优先，GBK 兜底（中文 Windows 上微信/QQ 旧文件常见），
//! 最后 UTF-8 lossy 保底。提取结果截断为摘要以控制 token 消耗。

use std::path::Path;

use encoding_rs::GBK;

/// 提取时最多读取的字节数（超大文件截断读取，避免内存与 token 爆炸）。
pub const MAX_EXTRACT_BYTES: usize = 2 * 1024 * 1024;
/// 摘要截断字符数（设计文档 ②：前 2000 字符）。
pub const EXCERPT_CHARS: usize = 2000;
/// 二进制嗅探使用的前导字节数。
const SNIFF_BYTES: usize = 8192;

/// 纯文本/代码/Markdown 扩展名白名单（小写、不含点）。
pub const TEXT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "json", "jsonc", "json5", "log", "csv", "tsv", "xml", "yaml", "yml",
    "toml", "ini", "conf", "cfg", "properties", "env", "gitignore", "editorconfig", "rs", "ts",
    "tsx", "js", "jsx", "mjs", "cjs", "svelte", "vue", "py", "go", "java", "kt", "c", "h", "cpp",
    "hpp", "cc", "cs", "rb", "php", "swift", "sh", "bash", "zsh", "bat", "cmd", "ps1", "psm1",
    "sql", "html", "htm", "css", "scss", "less", "sass", "lua", "r", "pl", "dart", "ex", "exs",
    "erl", "hs", "clj", "scala", "tex", "bib", "adoc", "org", "rst", "diff", "patch",
];

#[derive(Debug, Clone)]
pub struct ExtractResult {
    /// text = 已提取内容；metadata = 仅元数据（非文本文件）。
    pub kind: String,
    /// 提取出的文本摘要（已截断）。
    pub excerpt: Option<String>,
    /// 内容是否因大小限制被截断。
    pub truncated: bool,
    /// 实际读取的字节数。
    pub bytes_read: usize,
}

/// 扩展名是否属于纯文本（白名单，大小写不敏感）。
pub fn is_text_ext(ext: &str) -> bool {
    TEXT_EXTS.contains(&ext.to_ascii_lowercase().as_str())
}

/// 字节解码为字符串：UTF-8 优先，GBK 兜底，最后 lossy 保底。
pub fn decode_text(bytes: &[u8]) -> String {
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    let (cow, _enc, had_errors) = GBK.decode(bytes);
    if !had_errors {
        return cow.into_owned();
    }
    String::from_utf8_lossy(bytes).into_owned()
}

/// NUL 字节嗅探：前导字节中出现 NUL 即视为二进制。
pub fn looks_binary(bytes: &[u8]) -> bool {
    let n = bytes.len().min(SNIFF_BYTES);
    bytes[..n].contains(&0)
}

/// 从文件提取内容。非白名单扩展名或二进制内容 → 仅元数据。
pub fn extract(path: &Path) -> Result<ExtractResult, String> {
    use std::io::Read;

    // 先确认文件可读（不存在/无权限时给出明确错误）。
    std::fs::metadata(path)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_string();

    // 非白名单扩展名 → 仅元数据。
    if !is_text_ext(&ext) {
        return Ok(ExtractResult {
            kind: "metadata".to_string(),
            excerpt: None,
            truncated: false,
            bytes_read: 0,
        });
    }

    // 限长读取，避免超大文件整体进内存。
    let mut buf = Vec::new();
    let file = std::fs::File::open(path)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    file.take((MAX_EXTRACT_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    let byte_truncated = buf.len() > MAX_EXTRACT_BYTES;
    if byte_truncated {
        buf.truncate(MAX_EXTRACT_BYTES);
    }

    // 扩展名是文本但内容含 NUL（伪装/误标）→ 按元数据处理。
    if looks_binary(&buf) {
        return Ok(ExtractResult {
            kind: "metadata".to_string(),
            excerpt: None,
            truncated: byte_truncated,
            bytes_read: buf.len(),
        });
    }

    let text = decode_text(&buf);
    let total_chars = text.chars().count();
    let excerpt: String = text.chars().take(EXCERPT_CHARS).collect();
    Ok(ExtractResult {
        kind: "text".to_string(),
        excerpt: Some(excerpt),
        truncated: byte_truncated || total_chars > EXCERPT_CHARS,
        bytes_read: buf.len(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    #[test]
    fn decode_prefers_utf8() {
        assert_eq!(decode_text("你好 UTF-8".as_bytes()), "你好 UTF-8");
    }

    #[test]
    fn decode_falls_back_to_gbk() {
        let (gbk_bytes, _, _) = GBK.encode("中文GBK文件");
        assert_eq!(decode_text(&gbk_bytes), "中文GBK文件");
    }

    #[test]
    fn decode_invalid_bytes_are_lossy() {
        // 0xFF/0xFE 既非合法 UTF-8 也非合法 GBK 序列：应替换而非 panic。
        let out = decode_text(&[0xFF, 0xFE, 0x41]);
        assert!(out.contains('A'));
    }

    #[test]
    fn ext_whitelist_is_case_insensitive() {
        assert!(is_text_ext("txt"));
        assert!(is_text_ext("MD"));
        assert!(is_text_ext("svelte"));
        assert!(!is_text_ext("exe"));
        assert!(!is_text_ext(""));
    }

    #[test]
    fn nul_sniff_detects_binary() {
        assert!(looks_binary(b"abc\0def"));
        assert!(!looks_binary(b"plain text"));
        assert!(!looks_binary(b""));
    }

    #[test]
    fn extract_utf8_text_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("note.txt");
        std::fs::write(&path, "第一条记录\n第二条记录").unwrap();
        let r = extract(&path).unwrap();
        assert_eq!(r.kind, "text");
        assert_eq!(r.excerpt.as_deref(), Some("第一条记录\n第二条记录"));
        assert!(!r.truncated);
    }

    #[test]
    fn extract_gbk_text_file() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("gbk.txt");
        let (bytes, _, _) = GBK.encode("微信传来的旧文件");
        std::fs::write(&path, bytes).unwrap();
        let r = extract(&path).unwrap();
        assert_eq!(r.kind, "text");
        assert_eq!(r.excerpt.as_deref(), Some("微信传来的旧文件"));
    }

    #[test]
    fn extract_truncates_long_excerpt() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("long.md");
        std::fs::write(&path, "甲".repeat(EXCERPT_CHARS + 500)).unwrap();
        let r = extract(&path).unwrap();
        assert_eq!(r.excerpt.unwrap().chars().count(), EXCERPT_CHARS);
        assert!(r.truncated);
    }

    #[test]
    fn extract_non_text_extension_is_metadata_only() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("setup.exe");
        std::fs::write(&path, b"MZ\x90\x00").unwrap();
        let r = extract(&path).unwrap();
        assert_eq!(r.kind, "metadata");
        assert_eq!(r.excerpt, None);
    }

    #[test]
    fn extract_text_ext_with_binary_content_is_metadata() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("fake.txt");
        std::fs::write(&path, b"abc\0def").unwrap();
        let r = extract(&path).unwrap();
        assert_eq!(r.kind, "metadata");
        assert_eq!(r.excerpt, None);
    }

    #[test]
    fn extract_oversized_file_is_capped() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("big.txt");
        std::fs::write(&path, vec![b'a'; MAX_EXTRACT_BYTES + 100]).unwrap();
        let r = extract(&path).unwrap();
        assert_eq!(r.bytes_read, MAX_EXTRACT_BYTES);
        assert!(r.truncated);
        assert_eq!(r.excerpt.unwrap().chars().count(), EXCERPT_CHARS);
    }

    #[test]
    fn extract_missing_file_errors() {
        let err = extract(Path::new(r"Z:\filesift-no-such-12345.txt")).unwrap_err();
        assert!(err.contains("读取文件失败"), "unexpected: {err}");
    }
}
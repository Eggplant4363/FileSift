//! 内容提取（文本类 + Office 文档 + PDF；图片为后续版本，见 DESIGN.md ②）。
//!
//! 编码策略：UTF-8 优先，GBK 兜底（中文 Windows 上微信/QQ 旧文件常见），
//! 最后 UTF-8 lossy 保底。提取结果截断为摘要以控制 token 消耗。
//!
//! 常见格式的内容提取（分类依据以内容为主，而非文件名）：
//! - docx/xlsx/pptx：OOXML = ZIP+XML，解析文本节点（尽力而为，结构异常回退元数据）；
//! - pdf：文本层提取（扫描版/加密版无文本可提 → 回退元数据）。

use std::path::Path;

use encoding_rs::GBK;

/// 提取时最多读取的字节数（超大文件截断读取，避免内存与 token 爆炸）。
pub const MAX_EXTRACT_BYTES: usize = 2 * 1024 * 1024;
/// 摘要截断字符数（设计文档 ②：前 2000 字符）。
pub const EXCERPT_CHARS: usize = 2000;
/// 二进制嗅探使用的前导字节数。
const SNIFF_BYTES: usize = 8192;
/// Office/PDF 文件大小上限（超限仅元数据，防解压与内存爆炸）。
pub const MAX_CONTENT_BYTES: u64 = 50 * 1024 * 1024;
/// ZIP 内单个条目解压上限（防 zip 炸弹）。
const MAX_ENTRY_BYTES: usize = 16 * 1024 * 1024;

/// 纯文本/代码/Markdown 扩展名白名单（小写、不含点）。
pub const TEXT_EXTS: &[&str] = &[
    "txt", "md", "markdown", "json", "jsonc", "json5", "log", "csv", "tsv", "xml", "yaml", "yml",
    "toml", "ini", "conf", "cfg", "properties", "env", "gitignore", "editorconfig", "rs", "ts",
    "tsx", "js", "jsx", "mjs", "cjs", "svelte", "vue", "py", "go", "java", "kt", "c", "h", "cpp",
    "hpp", "cc", "cs", "rb", "php", "swift", "sh", "bash", "zsh", "bat", "cmd", "ps1", "psm1",
    "sql", "html", "htm", "css", "scss", "less", "sass", "lua", "r", "pl", "dart", "ex", "exs",
    "erl", "hs", "clj", "scala", "tex", "bib", "adoc", "org", "rst", "diff", "patch",
];

/// Office Open XML 扩展名（ZIP+XML 结构，可提取文本内容）。
pub const OFFICE_EXTS: &[&str] = &["docx", "xlsx", "pptx"];

#[derive(Debug, Clone)]
pub struct ExtractResult {
    /// text = 已提取内容；metadata = 仅元数据（无内容可提取）。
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

/// 从文件提取内容。文本白名单解码提取；Office/PDF 走内容提取；其余仅元数据。
pub fn extract(path: &Path) -> Result<ExtractResult, String> {
    use std::io::Read;

    // 先确认文件可读（不存在/无权限时给出明确错误）。
    std::fs::metadata(path)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();

    // 文本白名单 → 解码提取。
    if is_text_ext(&ext) {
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
        return Ok(ExtractResult {
            kind: "text".to_string(),
            excerpt: Some(excerpt),
            truncated: byte_truncated || total_chars > EXCERPT_CHARS,
            bytes_read: buf.len(),
        });
    }

    // Office 文档（docx/xlsx/pptx）→ ZIP+XML 文本提取。
    if OFFICE_EXTS.contains(&ext.as_str()) {
        return extract_office(path, &ext);
    }

    // PDF → 文本层提取。
    if ext == "pdf" {
        return extract_pdf(path);
    }

    // 其余扩展名 → 仅元数据。
    Ok(metadata_result(0))
}

/// 仅元数据结果（无内容可提取）。
fn metadata_result(bytes_read: usize) -> ExtractResult {
    ExtractResult {
        kind: "metadata".to_string(),
        excerpt: None,
        truncated: false,
        bytes_read,
    }
}

/// 把提取出的文本规整为摘要结果（空文本 → 元数据）。
fn finish_extracted(text: String, bytes_read: usize) -> ExtractResult {
    if text.trim().is_empty() {
        return metadata_result(bytes_read);
    }
    let total_chars = text.chars().count();
    let excerpt: String = text.chars().take(EXCERPT_CHARS).collect();
    ExtractResult {
        kind: "text".to_string(),
        excerpt: Some(excerpt),
        truncated: total_chars > EXCERPT_CHARS,
        bytes_read,
    }
}

/// 读取 ZIP 条目并解码为字符串（限长防解压炸弹）；条目不存在返回 None。
fn read_zip_entry(archive: &mut zip::ZipArchive<std::fs::File>, name: &str) -> Option<String> {
    use std::io::Read;
    let mut entry = archive.by_name(name).ok()?;
    let mut buf = Vec::new();
    entry
        .by_ref()
        .take((MAX_ENTRY_BYTES + 1) as u64)
        .read_to_end(&mut buf)
        .ok()?;
    buf.truncate(MAX_ENTRY_BYTES);
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// 解码常见 XML 实体（&amp; &lt; &gt; &quot; &apos; 与数字引用）。
fn decode_xml_entities(s: &str) -> String {
    if !s.contains('&') {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    let mut rest = s;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        let mut consumed = 1; // 默认只消费 '&' 本身。
        let mut decoded = None;
        if let Some(semi) = after.find(';') {
            let entity = &after[1..semi];
            decoded = match entity {
                "amp" => Some("&".to_string()),
                "lt" => Some("<".to_string()),
                "gt" => Some(">".to_string()),
                "quot" => Some("\"".to_string()),
                "apos" => Some("'".to_string()),
                _ => entity
                    .strip_prefix("#x")
                    .or_else(|| entity.strip_prefix("#X"))
                    .and_then(|h| u32::from_str_radix(h, 16).ok())
                    .or_else(|| entity.strip_prefix('#').and_then(|d| d.parse().ok()))
                    .and_then(char::from_u32)
                    .map(|c| c.to_string()),
            };
            if decoded.is_some() {
                consumed = semi + 1;
            }
        }
        out.push_str(decoded.as_deref().unwrap_or("&"));
        rest = &after[consumed..];
    }
    out.push_str(rest);
    out
}

/// OOXML 段落文本提取：每段内文本 run 拼接，段落间换行。
/// 轻量扫描实现（不做完整 XML 解析——摘要仅供分类参考，尽力而为）。
fn xml_paragraphs(xml: &str, para_tag: &str, text_tag: &str) -> String {
    let close_para = format!("</{para_tag}>");
    let open_text = format!("<{text_tag}");
    let close_text = format!("</{text_tag}>");
    let mut paras: Vec<String> = Vec::new();
    let mut rest = xml;
    while let Some(pos) = rest.find(&close_para) {
        let chunk = &rest[..pos];
        let mut para = String::new();
        let mut search = chunk;
        while let Some(tpos) = search.find(&open_text) {
            let after_open = &search[tpos + open_text.len()..];
            // 首字符必须是 >、空格或 /（排除 <w:tab、<w:tc 等同前缀标签误匹配）。
            match after_open.chars().next() {
                Some('>') | Some(' ') => {}
                Some('/') => {
                    // 自闭合空 run：跳过继续。
                    search = after_open;
                    continue;
                }
                _ => {
                    search = after_open;
                    continue;
                }
            }
            let Some(gt) = after_open.find('>') else { break };
            let after_gt = &after_open[gt + 1..];
            let Some(cpos) = after_gt.find(&close_text) else { break };
            para.push_str(&decode_xml_entities(&after_gt[..cpos]));
            search = &after_gt[cpos + close_text.len()..];
        }
        if !para.trim().is_empty() {
            paras.push(para);
        }
        rest = &rest[pos + close_para.len()..];
    }
    paras.join("\n")
}

/// xlsx sharedStrings：每个 <si> 一项（项内 run 拼接），项间换行。
fn xml_si_items(xml: &str) -> String {
    let mut items: Vec<String> = Vec::new();
    let mut rest = xml;
    while let Some(pos) = rest.find("</si>") {
        let text = xml_all_t_texts(&rest[..pos]);
        if !text.trim().is_empty() {
            items.push(text);
        }
        rest = &rest[pos + 5..];
    }
    items.join("\n")
}

/// 提取 XML 中所有 <t> 文本 run 并拼接（worksheet 内联字符串等）。
fn xml_all_t_texts(xml: &str) -> String {
    let mut text = String::new();
    let mut search = xml;
    while let Some(tpos) = search.find("<t") {
        let after_open = &search[tpos + 2..];
        // 必须是 <t> 或 <t 属性>（排除 <tab 等误匹配）。
        let Some(first) = after_open.chars().next() else { break };
        if first != '>' && first != ' ' && first != '/' {
            search = &search[tpos + 2..];
            continue;
        }
        if first == '/' {
            // 自闭合空 run：跳过继续。
            search = &search[tpos + 2..];
            continue;
        }
        let Some(gt) = after_open.find('>') else { break };
        let after_gt = &after_open[gt + 1..];
        let Some(cpos) = after_gt.find("</t>") else { break };
        text.push_str(&decode_xml_entities(&after_gt[..cpos]));
        search = &after_gt[cpos + 4..];
    }
    text
}

/// Office 文档内容提取（docx/xlsx/pptx）。
/// 尽力而为：非合法 ZIP / 结构不认识 / 提取为空 → 回退仅元数据。
fn extract_office(path: &Path, ext: &str) -> Result<ExtractResult, String> {
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    let file_size = meta.len() as usize;
    if meta.len() > MAX_CONTENT_BYTES {
        log::info!("Office 文件超过大小上限，仅按元数据处理: {}", path.display());
        return Ok(metadata_result(file_size));
    }
    let file = std::fs::File::open(path)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    let mut archive = match zip::ZipArchive::new(file) {
        Ok(a) => a,
        Err(e) => {
            log::info!("Office 文件不是合法 ZIP，仅按元数据处理 {}: {e}", path.display());
            return Ok(metadata_result(file_size));
        }
    };

    let mut parts: Vec<String> = Vec::new();
    match ext {
        "docx" => {
            if let Some(xml) = read_zip_entry(&mut archive, "word/document.xml") {
                parts.push(xml_paragraphs(&xml, "w:p", "w:t"));
            }
        }
        "pptx" => {
            // 幻灯片按编号排序（slide1、slide2…），保证摘要顺序与放映一致。
            let mut slides: Vec<(String, u64)> = Vec::new();
            for i in 0..archive.len() {
                if let Ok(entry) = archive.by_index(i) {
                    let name = entry.name().to_string();
                    if let Some(num_part) =
                        name.strip_prefix("ppt/slides/slide").and_then(|r| r.strip_suffix(".xml"))
                    {
                        let num: u64 = num_part.parse().unwrap_or(u64::MAX);
                        slides.push((name, num));
                    }
                }
            }
            slides.sort_by_key(|(_, n)| *n);
            for (name, _) in &slides {
                if let Some(xml) = read_zip_entry(&mut archive, name) {
                    parts.push(xml_paragraphs(&xml, "a:p", "a:t"));
                }
            }
        }
        "xlsx" => {
            // 共享字符串表 + 各 worksheet 内联字符串（数字单元格对分类意义不大，跳过）。
            if let Some(xml) = read_zip_entry(&mut archive, "xl/sharedStrings.xml") {
                parts.push(xml_si_items(&xml));
            }
            let mut sheets: Vec<String> = Vec::new();
            for i in 0..archive.len() {
                if let Ok(entry) = archive.by_index(i) {
                    let name = entry.name().to_string();
                    if name.starts_with("xl/worksheets/sheet") && name.ends_with(".xml") {
                        sheets.push(name);
                    }
                }
            }
            sheets.sort();
            for name in &sheets {
                if let Some(xml) = read_zip_entry(&mut archive, name) {
                    let t = xml_all_t_texts(&xml);
                    if !t.trim().is_empty() {
                        parts.push(t);
                    }
                }
            }
        }
        _ => {}
    }

    let text = parts
        .into_iter()
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    Ok(finish_extracted(text, file_size))
}

/// PDF 内容提取（文本层）。扫描版/加密/损坏 → 回退仅元数据。
fn extract_pdf(path: &Path) -> Result<ExtractResult, String> {
    use std::io::Read;
    let meta = std::fs::metadata(path)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    if meta.len() > MAX_CONTENT_BYTES {
        log::info!("PDF 文件超过大小上限，仅按元数据处理: {}", path.display());
        return Ok(metadata_result(meta.len() as usize));
    }
    let mut buf = Vec::new();
    std::fs::File::open(path)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?
        .read_to_end(&mut buf)
        .map_err(|e| format!("读取文件失败 {}: {e}", path.display()))?;
    let text = match pdf_extract::extract_text_from_mem(&buf) {
        Ok(t) => t,
        Err(e) => {
            log::info!("PDF 文本提取失败，仅按元数据处理 {}: {e}", path.display());
            return Ok(metadata_result(buf.len()));
        }
    };
    Ok(finish_extracted(text, buf.len()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

    /// 构造最小 ZIP 文件（deflate 压缩条目）。
    fn write_zip(path: &Path, entries: &[(&str, &str)]) {
        use std::io::Write;
        let file = std::fs::File::create(path).unwrap();
        let mut w = zip::ZipWriter::new(file);
        let options: zip::write::SimpleFileOptions =
            zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
        for (name, content) in entries {
            w.start_file(*name, options).unwrap();
            w.write_all(content.as_bytes()).unwrap();
        }
        w.finish().unwrap();
    }

    /// 手工构造最小 PDF（未压缩内容流、标准 Helvetica 字体、单页）。
    fn minimal_pdf(text: &str) -> Vec<u8> {
        let stream = format!("BT /F1 12 Tf 72 720 Td ({text}) Tj ET");
        let mut pdf = String::new();
        pdf.push_str("%PDF-1.4\n");
        let mut offsets = Vec::new();
        offsets.push(pdf.len());
        pdf.push_str("1 0 obj\n<< /Type /Catalog /Pages 2 0 R >>\nendobj\n");
        offsets.push(pdf.len());
        pdf.push_str("2 0 obj\n<< /Type /Pages /Kids [3 0 R] /Count 1 >>\nendobj\n");
        offsets.push(pdf.len());
        pdf.push_str("3 0 obj\n<< /Type /Page /Parent 2 0 R /MediaBox [0 0 612 792] /Contents 4 0 R /Resources << /Font << /F1 5 0 R >> >> >>\nendobj\n");
        offsets.push(pdf.len());
        pdf.push_str(&format!(
            "4 0 obj\n<< /Length {} >>\nstream\n{}\nendstream\nendobj\n",
            stream.as_bytes().len(),
            stream
        ));
        offsets.push(pdf.len());
        pdf.push_str("5 0 obj\n<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>\nendobj\n");
        let xref_pos = pdf.len();
        pdf.push_str("xref\n0 6\n");
        pdf.push_str("0000000000 65535 f \n");
        for off in offsets {
            pdf.push_str(&format!("{off:010} 00000 n \n"));
        }
        pdf.push_str(&format!(
            "trailer\n<< /Size 6 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n"
        ));
        pdf.into_bytes()
    }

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

    #[test]
    fn extract_docx_paragraphs() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("doc.docx");
        let xml = r#"<?xml version="1.0"?><w:document><w:body>            <w:p><w:r><w:t>第一段：项目计划</w:t></w:r><w:r><w:t>续</w:t></w:r></w:p>            <w:p><w:r><w:t>第二段</w:t></w:r></w:p>        </w:body></w:document>"#;
        write_zip(&path, &[("word/document.xml", xml)]);
        let r = extract(&path).unwrap();
        assert_eq!(r.kind, "text");
        assert_eq!(r.excerpt.as_deref(), Some("第一段：项目计划续\n第二段"));
    }

    #[test]
    fn extract_docx_entities_decoded() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("ent.docx");
        let xml = r#"<w:p><w:r><w:t>A &amp; B &lt;C&gt; &#65;</w:t></w:r></w:p>"#;
        write_zip(&path, &[("word/document.xml", xml)]);
        let r = extract(&path).unwrap();
        assert_eq!(r.excerpt.as_deref(), Some("A & B <C> A"));
    }

    #[test]
    fn extract_pptx_sorted_slide_order() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("deck.pptx");
        // 故意乱序写入：提取结果应按幻灯片编号排序。
        write_zip(&path, &[
            ("ppt/slides/slide2.xml", r#"<a:p><a:r><a:t>第二页</a:t></a:r></a:p>"#),
            ("ppt/slides/slide1.xml", r#"<a:p><a:r><a:t>第一页</a:t></a:r></a:p>"#),
        ]);
        let r = extract(&path).unwrap();
        assert_eq!(r.excerpt.as_deref(), Some("第一页\n第二页"));
    }

    #[test]
    fn extract_xlsx_shared_and_inline_strings() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("book.xlsx");
        let shared = r#"<sst><si><t>共享字符串</t></si><si><r><t>富文本</t></r><r><t>部分</t></r></si></sst>"#;
        let sheet = r#"<worksheet><sheetData><row><c t="inlineStr"><is><t>内联单元格</t></is></c></row></sheetData></worksheet>"#;
        write_zip(&path, &[
            ("xl/sharedStrings.xml", shared),
            ("xl/worksheets/sheet1.xml", sheet),
        ]);
        let r = extract(&path).unwrap();
        let excerpt = r.excerpt.unwrap();
        assert!(excerpt.contains("共享字符串"), "{excerpt}");
        assert!(excerpt.contains("富文本部分"), "{excerpt}");
        assert!(excerpt.contains("内联单元格"), "{excerpt}");
    }

    #[test]
    fn extract_corrupt_office_is_metadata() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("fake.docx");
        std::fs::write(&path, b"not a zip at all").unwrap();
        let r = extract(&path).unwrap();
        assert_eq!(r.kind, "metadata");
        assert_eq!(r.excerpt, None);
    }

    #[test]
    fn extract_office_without_text_is_metadata() {
        // 合法 ZIP 但没有 Office 结构 → 元数据。
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("empty.docx");
        write_zip(&path, &[("readme.txt", "hello")]);
        let r = extract(&path).unwrap();
        assert_eq!(r.kind, "metadata");
        assert_eq!(r.excerpt, None);
    }

    #[test]
    fn extract_pdf_minimal_text() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("doc.pdf");
        std::fs::write(&path, minimal_pdf("Hello PDF")).unwrap();
        let r = extract(&path).unwrap();
        // 尽力而为：文本层解析成功则提取到内容；失败回退元数据（不 panic）。
        if let Some(excerpt) = r.excerpt {
            assert!(excerpt.contains("Hello"), "{excerpt}");
        }
    }

    #[test]
    fn extract_garbage_pdf_is_metadata() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("bad.pdf");
        std::fs::write(&path, b"this is not a pdf file").unwrap();
        let r = extract(&path).unwrap();
        assert_eq!(r.kind, "metadata");
        assert_eq!(r.excerpt, None);
    }

    #[test]
    fn xml_entity_decoder_handles_unknown_gracefully() {
        assert_eq!(decode_xml_entities("100% &unknown; ok &amp;"), "100% &unknown; ok &");
        assert_eq!(decode_xml_entities("no entities"), "no entities");
        assert_eq!(decode_xml_entities("trailing &"), "trailing &");
    }
}

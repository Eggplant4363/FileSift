//! 主题与展示辅助：沿用旧 Web 前端的浅色主题（app.css 变量）与格式化函数。

use gpui::Rgba;

/// const 版 rgb()（gpui 的 rgb() 非 const，常量颜色需要它）。
const fn c(r: u8, g: u8, b: u8) -> Rgba {
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
}

// ---- 颜色（对应 app.css 的 CSS 变量）----
pub const BG: Rgba = c(0xf3, 0xf5, 0xf7); // --bg
pub const PANEL: Rgba = c(0xff, 0xff, 0xff); // --panel
pub const BORDER: Rgba = c(0xe2, 0xe6, 0xeb); // --border
pub const TEXT: Rgba = c(0x1f, 0x23, 0x28); // --text
pub const MUTED: Rgba = c(0x7a, 0x82, 0x8c); // --muted
pub const ACCENT: Rgba = c(0x2f, 0x6f, 0xeb); // --accent
pub const ACCENT_WEAK: Rgba = c(0xea, 0xf1, 0xfe); // --accent-weak
pub const DANGER: Rgba = c(0xd6, 0x45, 0x45); // --danger
pub const OK: Rgba = c(0x3f, 0xb9, 0x50); // 成功/在线
pub const WARN: Rgba = c(0xd2, 0x99, 0x22); // 警告/等模型

/// 卡片圆角（px）。
pub const RADIUS: f32 = 10.0;

// ---- 格式化（对应 src/lib/types.ts）----

/// 字节数 → 人类可读大小。
pub fn format_size(n: i64) -> String {
    let n = n as f64;
    if n < 1024.0 {
        format!("{n} B")
    } else if n < 1024.0 * 1024.0 {
        format!("{:.1} KB", n / 1024.0)
    } else if n < 1024.0 * 1024.0 * 1024.0 {
        format!("{:.1} MB", n / 1024.0 / 1024.0)
    } else {
        format!("{:.2} GB", n / 1024.0 / 1024.0 / 1024.0)
    }
}

fn zoned(ms: i64) -> jiff::Zoned {
    let ts = jiff::Timestamp::from_millisecond(ms).unwrap_or(jiff::Timestamp::UNIX_EPOCH);
    let tz = jiff::tz::TimeZone::system();
    ts.to_zoned(tz)
}

/// 毫秒时间戳 → "YYYY-MM-DD HH:MM"（本地时区；0 显示为 —）。
pub fn format_time(ms: i64) -> String {
    if ms == 0 {
        return "—".to_string();
    }
    zoned(ms).strftime("%Y-%m-%d %H:%M").to_string()
}

/// 毫秒时间戳 → "YYYY-MM-DD HH:MM:SS"（活动日志用）。
pub fn format_time_seconds(ms: i64) -> String {
    zoned(ms).strftime("%Y-%m-%d %H:%M:%S").to_string()
}

/// 台账状态 → (标签, 徽章颜色)。对应 ReviewQueue.svelte 的 statusInfo。
pub fn status_info(status: &str) -> (String, Rgba) {
    match status {
        "queued" => ("排队".to_string(), MUTED),
        "extracted" => ("分类中".to_string(), ACCENT),
        "waiting_model" => ("等模型".to_string(), WARN),
        "review" => ("待审核".to_string(), ACCENT),
        "archived" => ("已归档".to_string(), OK),
        "undone" => ("已撤销".to_string(), MUTED),
        "kept" => ("已留下".to_string(), MUTED),
        "deleted" => ("已删除".to_string(), MUTED),
        "error" => ("出错".to_string(), DANGER),
        other => (other.to_string(), MUTED),
    }
}

/// 活动日志级别 → 标签。对应 ActivityLog.svelte 的 levelLabel。
pub fn level_label(level: &str) -> &'static str {
    match level {
        "info" => "信息",
        "ok" => "完成",
        "warn" => "注意",
        "error" => "错误",
        _ => "信息",
    }
}

/// 活动日志级别颜色。
pub fn level_color(level: &str) -> Rgba {
    match level {
        "ok" => OK,
        "warn" => WARN,
        "error" => DANGER,
        _ => MUTED,
    }
}

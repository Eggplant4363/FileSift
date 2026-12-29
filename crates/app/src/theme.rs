//! 主题与展示辅助：Lucian 式现代浅/深双主题（暖白底 / 近黑底，紫罗兰强调）。
//! 色板取自 dsh-lucian-uxui 组件库 tokens（MIT, Seokwoooo）的 light/dark 两套，
//! 按 gpui 能力适配（无阴影）。运行时经 [`set_dark`] 切换，视图渲染时读取。

use gpui::Rgba;
use std::sync::atomic::{AtomicBool, Ordering};

/// const 版 rgb()（gpui 的 rgb() 非 const，常量颜色需要它）。
const fn c(r: u8, g: u8, b: u8) -> Rgba {
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a: 1.0,
    }
}

const fn ca(r: u8, g: u8, b: u8, a: f32) -> Rgba {
    Rgba {
        r: r as f32 / 255.0,
        g: g as f32 / 255.0,
        b: b as f32 / 255.0,
        a,
    }
}

/// 一套完整色板（Copy，读取即克隆）。
#[derive(Clone, Copy)]
pub struct Palette {
    pub bg: Rgba,
    pub panel: Rgba,
    pub surface2: Rgba,
    pub surface3: Rgba,
    pub border: Rgba,
    pub border2: Rgba,
    pub text: Rgba,
    pub muted: Rgba,
    pub muted2: Rgba,
    pub accent: Rgba,
    pub accent2: Rgba,
    pub accent_weak: Rgba,
    pub danger: Rgba,
    pub danger_soft: Rgba,
    pub ok: Rgba,
    pub ok_soft: Rgba,
    pub warn: Rgba,
    pub warn_soft: Rgba,
    pub muted_soft: Rgba,
    pub grad_from: Rgba,
    pub grad_to: Rgba,
    /// 顶栏底色：浅色为白卡片色；暗色与身体同色（仅细线分隔，避免分层突兀）。
    pub topbar: Rgba,
}

/// 浅色（--ux-page #F4F2EE 等）。
pub const LIGHT: Palette = Palette {
    bg: c(0xf4, 0xf2, 0xee),
    panel: c(0xff, 0xff, 0xff),
    surface2: c(0xf5, 0xf3, 0xef),
    surface3: c(0xea, 0xe7, 0xe1),
    border: ca(0x16, 0x15, 0x1b, 0.09),
    border2: ca(0x16, 0x15, 0x1b, 0.17),
    text: c(0x16, 0x15, 0x1b),
    muted: c(0x57, 0x53, 0x5f),
    muted2: c(0x8e, 0x8a, 0x97),
    accent: c(0x6a, 0x57, 0xf2),
    accent2: c(0x2f, 0x8f, 0xe0),
    accent_weak: ca(0x6a, 0x57, 0xf2, 0.12),
    danger: c(0xd9, 0x3a, 0x55),
    danger_soft: ca(0xd9, 0x3a, 0x55, 0.12),
    ok: c(0x11, 0x9c, 0x72),
    ok_soft: ca(0x11, 0x9c, 0x72, 0.12),
    warn: c(0xd6, 0x73, 0x1e),
    warn_soft: ca(0xd6, 0x73, 0x1e, 0.14),
    muted_soft: ca(0x57, 0x53, 0x5f, 0.10),
    grad_from: c(0x7b, 0x61, 0xff),
    grad_to: c(0x3d, 0x8b, 0xff),
    topbar: c(0xff, 0xff, 0xff),
};

/// 深色（--ux-page #07080D 等）。
pub const DARK: Palette = Palette {
    bg: c(0x07, 0x08, 0x0d),
    panel: c(0x13, 0x14, 0x1c),
    surface2: c(0x1a, 0x1b, 0x25),
    surface3: c(0x25, 0x26, 0x32),
    border: ca(0xff, 0xff, 0xff, 0.08),
    border2: ca(0xff, 0xff, 0xff, 0.16),
    text: c(0xf4, 0xf0, 0xe8),
    muted: ca(0xf4, 0xf0, 0xe8, 0.68),
    muted2: ca(0xf4, 0xf0, 0xe8, 0.42),
    accent: c(0xb7, 0xa4, 0xff),
    accent2: c(0x7d, 0xb4, 0xff),
    accent_weak: ca(0xb7, 0xa4, 0xff, 0.15),
    danger: c(0xff, 0x7d, 0x8c),
    danger_soft: ca(0xff, 0x7d, 0x8c, 0.15),
    ok: c(0x7e, 0xe8, 0xc0),
    ok_soft: ca(0x7e, 0xe8, 0xc0, 0.15),
    warn: c(0xff, 0xb2, 0x6b),
    warn_soft: ca(0xff, 0xb2, 0x6b, 0.15),
    muted_soft: ca(0xf4, 0xf0, 0xe8, 0.10),
    grad_from: c(0xb7, 0xa4, 0xff),
    grad_to: c(0x7d, 0xb4, 0xff),
    topbar: c(0x07, 0x08, 0x0d),
};

static DARK_ON: AtomicBool = AtomicBool::new(false);

fn pal() -> Palette {
    if DARK_ON.load(Ordering::Relaxed) {
        DARK
    } else {
        LIGHT
    }
}

/// 当前是否暗色。
pub fn is_dark() -> bool {
    DARK_ON.load(Ordering::Relaxed)
}

/// 切换主题（渲染时即时生效；调用方负责 notify 与持久化）。
pub fn set_dark(on: bool) {
    DARK_ON.store(on, Ordering::Relaxed);
}

// ---- 颜色访问器（与旧 const 同名，改为函数）----
pub fn BG() -> Rgba {
    pal().bg
}
pub fn PANEL() -> Rgba {
    pal().panel
}
pub fn SURFACE2() -> Rgba {
    pal().surface2
}
pub fn SURFACE3() -> Rgba {
    pal().surface3
}
pub fn BORDER() -> Rgba {
    pal().border
}
pub fn BORDER2() -> Rgba {
    pal().border2
}
pub fn TEXT() -> Rgba {
    pal().text
}
pub fn MUTED() -> Rgba {
    pal().muted
}
pub fn MUTED2() -> Rgba {
    pal().muted2
}
pub fn ACCENT() -> Rgba {
    pal().accent
}
pub fn ACCENT2() -> Rgba {
    pal().accent2
}
pub fn ACCENT_WEAK() -> Rgba {
    pal().accent_weak
}
pub fn DANGER() -> Rgba {
    pal().danger
}
pub fn DANGER_SOFT() -> Rgba {
    pal().danger_soft
}
pub fn OK() -> Rgba {
    pal().ok
}
pub fn OK_SOFT() -> Rgba {
    pal().ok_soft
}
pub fn WARN() -> Rgba {
    pal().warn
}
pub fn WARN_SOFT() -> Rgba {
    pal().warn_soft
}
pub fn MUTED_SOFT() -> Rgba {
    pal().muted_soft
}
pub fn TOPBAR() -> Rgba {
    pal().topbar
}

/// 卡片圆角（px）。
pub const RADIUS: f32 = 16.0;
/// 控件圆角（px）。
pub const RADIUS_SM: f32 = 10.0;

/// 品牌/主操作渐变（--ux-grad 取前两段，gpui 仅支持双色）。
pub fn accent_gradient() -> gpui::Background {
    let p = pal();
    gpui::linear_gradient(
        120.0,
        gpui::linear_color_stop(p.grad_from, 0.0),
        gpui::linear_color_stop(p.grad_to, 1.0),
    )
}

/// 任意色的 12% 透明软底（徽章/高亮用）。
pub fn soft(color: Rgba) -> Rgba {
    Rgba {
        r: color.r,
        g: color.g,
        b: color.b,
        a: 0.12,
    }
}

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
        "queued" => ("排队".to_string(), MUTED()),
        "extracted" => ("分类中".to_string(), ACCENT()),
        "waiting_model" => ("等模型".to_string(), WARN()),
        "review" => ("待审核".to_string(), ACCENT()),
        "archived" => ("已归档".to_string(), OK()),
        "undone" => ("已撤销".to_string(), MUTED()),
        "kept" => ("已留下".to_string(), MUTED()),
        "deleted" => ("已删除".to_string(), MUTED()),
        "error" => ("出错".to_string(), DANGER()),
        other => (other.to_string(), MUTED()),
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
        "ok" => OK(),
        "warn" => WARN(),
        "error" => DANGER(),
        _ => MUTED(),
    }
}
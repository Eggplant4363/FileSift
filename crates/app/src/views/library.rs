//! 文件库视图：移植旧前端 LibraryView.svelte。
//!
//! 三栏布局：目录树（250px，读库根下真实目录）/ 文件列表（弹性）/ 详情（340px）。
//! 阻塞命令（list_folder、read_text_preview）放到后台执行器运行，
//! 结果回主线程写入视图；另起 5 秒定时任务监视库根目录变化
//! （对应旧前端 $effect 对配置的响应）。

use std::time::Duration;

use filesift_core::commands::FileEntry;
use gpui::{
    AnyElement, App, ClickEvent, ClipboardItem, Context, Div, Entity, FontWeight, Render, ScrollHandle, Window,
    div, prelude::*, px,
};

use crate::state::AppState;
use crate::theme;

/// 库根未配置时的错误文案（与 Svelte 原版一致）。
const NO_ROOT_ERROR: &str = "尚未设置库根目录，请先到「设置」页面配置。";

/// 拼接库内路径：统一为反斜杠分隔并去掉库根尾部分隔符
/// （对应 types.ts 的 joinLibraryPath）。
fn join_library_path(root: &str, parts: &[String]) -> String {
    let trimmed = root
        .trim()
        .trim_end_matches(|c: char| c == '/' || c == '\\')
        .replace('/', "\\");
    std::iter::once(trimmed.as_str())
        .chain(parts.iter().map(String::as_str))
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\\")
}

pub struct LibraryView {
    state: Entity<AppState>,
    /// 当前选中的类目路径（空 = 库根）。
    active_path: Vec<String>,
    entries: Vec<FileEntry>,
    current_dir: String,
    selected: Option<FileEntry>,
    preview: Option<String>,
    preview_note: String,
    error: String,
    loading: bool,
    /// 目录树展开的键（目录路径以 "\" 连接）。
    expanded: Vec<String>,
    /// 最近一次加载所用的库根（轮询比对用）。
    loaded_root: String,
    tree_scroll: ScrollHandle,
    list_scroll: ScrollHandle,
    detail_scroll: ScrollHandle,
    preview_scroll: ScrollHandle,
}

impl LibraryView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            state: state.clone(),
            active_path: Vec::new(),
            entries: Vec::new(),
            current_dir: String::new(),
            selected: None,
            preview: None,
            preview_note: String::new(),
            error: String::new(),
            loading: false,
            expanded: Vec::new(),
            loaded_root: String::new(),
            tree_scroll: ScrollHandle::new(),
            list_scroll: ScrollHandle::new(),
            detail_scroll: ScrollHandle::new(),
            preview_scroll: ScrollHandle::new(),
        };
        // 初始加载（对应旧前端 $effect：库根 + 当前类目路径拼出当前目录）。
        let root = state.read(cx).config.library_root.clone();
        if root.trim().is_empty() {
            this.error = NO_ROOT_ERROR.to_string();
        } else {
            this.loaded_root = root.clone();
            let dir = join_library_path(&root, &this.active_path);
            this.current_dir = dir.clone();
            this.load_dir(dir, cx);
        }
        this.start_root_watch(cx);
        this
    }

    /// 每 5 秒监视库根目录变化：与上次加载不同时重新加载
    /// （对应旧前端 $effect 对 app.config 的响应）。
    fn start_root_watch(&self, cx: &mut Context<Self>) {
        let state = self.state.clone();
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(5)).await;
                let root = cx.update(|cx| state.read(cx).config.library_root.clone());
                let alive = this.update(cx, |this, cx| {
                    if root == this.loaded_root {
                        return;
                    }
                    this.loaded_root = root.clone();
                    if root.trim().is_empty() {
                        this.current_dir = String::new();
                        this.entries = Vec::new();
                        this.error = NO_ROOT_ERROR.to_string();
                    } else {
                        let dir = join_library_path(&root, &this.active_path);
                        this.current_dir = dir.clone();
                        this.load_dir(dir, cx);
                    }
                });
                if alive.is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    /// 加载目录：list_folder 后台执行；成功清空选中与预览，失败记录错误。
    fn load_dir(&mut self, dir: String, cx: &mut Context<Self>) {
        self.loading = true;
        self.error = String::new();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { filesift_core::commands::list_folder(dir.clone()) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(entries) => {
                        this.entries = entries;
                        this.selected = None;
                        this.preview = None;
                        this.preview_note = String::new();
                    }
                    Err(e) => {
                        this.entries = Vec::new();
                        this.error = e;
                    }
                }
                this.loading = false;
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 类目树/库根选择：更新 active_path 并重载当前目录
    /// （对应 CategoryTree 的 onSelect + LibraryView 的 $effect）。
    fn select_path(&mut self, path: Vec<String>, cx: &mut Context<Self>) {
        self.active_path = path;
        self.reload_current(cx);
        cx.notify();
    }

    /// 按「库根 + active_path」重算当前目录并加载；库根为空时显示错误。
    fn reload_current(&mut self, cx: &mut Context<Self>) {
        let root = self.state.read(cx).config.library_root.clone();
        if root.trim().is_empty() {
            self.current_dir = String::new();
            self.entries = Vec::new();
            self.error = NO_ROOT_ERROR.to_string();
            return;
        }
        let dir = join_library_path(&root, &self.active_path);
        self.current_dir = dir.clone();
        self.load_dir(dir, cx);
    }

    /// 上级：parent 在库根内才生效，否则回库根（照抄 Svelte 的 goUp）。
    fn go_up(&mut self, cx: &mut Context<Self>) {
        if self.current_dir.is_empty() {
            return;
        }
        let root = self.state.read(cx).config.library_root.clone();
        let idx = self
            .current_dir
            .rfind('\\')
            .max(self.current_dir.rfind('/'))
            .unwrap_or(0);
        let parent = if idx > 0 {
            self.current_dir[..idx].to_string()
        } else {
            String::new()
        };
        if !parent.is_empty() && !root.is_empty() && parent.starts_with(&root) {
            self.load_dir(parent, cx);
        } else {
            self.load_dir(root, cx);
        }
    }

    /// 刷新：重载当前目录（current_dir 为空时不动，照抄 Svelte）。
    fn refresh(&mut self, cx: &mut Context<Self>) {
        if self.current_dir.is_empty() {
            return;
        }
        let dir = self.current_dir.clone();
        self.load_dir(dir, cx);
    }

    /// 文件行点击：目录进入、文件选中并后台加载文本预览
    /// （对应 Svelte 的 clickEntry）。
    fn click_entry(&mut self, path: String, is_dir: bool, cx: &mut Context<Self>) {
        if is_dir {
            self.load_dir(path, cx);
            return;
        }
        // 选中文件（详情栏展示）；预览后台加载，加载期间保留旧预览（与 Svelte 一致）。
        if let Some(entry) = self.entries.iter().find(|e| e.path == path) {
            self.selected = Some(FileEntry {
                name: entry.name.clone(),
                path: entry.path.clone(),
                is_dir: entry.is_dir,
                size: entry.size,
                modified_ms: entry.modified_ms,
            });
        }
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { filesift_core::commands::read_text_preview(path, None) })
                .await;
            this.update(cx, |this, cx| {
                match result {
                    Ok(text) => {
                        this.preview = Some(text);
                        this.preview_note = String::new();
                    }
                    Err(e) => {
                        this.preview = None;
                        this.preview_note = e;
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// 打开文件：用系统默认程序打开（App::open_with_system）。
    fn open_selected(&self, cx: &mut Context<Self>) {
        if let Some(sel) = self.selected.as_ref() {
            cx.open_with_system(std::path::Path::new(&sel.path));
        }
    }

    /// 复制路径：写入系统剪贴板（App::write_to_clipboard）。
    fn copy_selected(&self, cx: &mut Context<Self>) {
        if let Some(sel) = self.selected.as_ref() {
            cx.write_to_clipboard(ClipboardItem::new_string(sel.path.clone()));
        }
    }

    /// 错误横幅（对应 app.css 的 .error-banner.small）。
    fn error_banner(text: String) -> Div {
        div()
            .my_2()
            .bg(theme::DANGER_SOFT())
            .rounded(px(theme::RADIUS_SM))
            .px_3()
            .py_2()
            .text_size(px(13.))
            .text_color(theme::DANGER())
            .child(text)
    }

    /// 普通按钮（对应 app.css 的 button：PANEL 底、BORDER 边、hover 变强调色）。
    fn action_button(
        &self,
        label: &str,
        listener: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    ) -> impl IntoElement {
        div()
            .id(format!("lib-btn-{label}"))
            .px_3p5()
            .py_1p5()
            .rounded_full()
            .border_1()
            .border_color(theme::BORDER())
            .bg(theme::PANEL())
            .text_size(px(13.))
            .cursor_pointer()
            .hover(|s| s.border_color(theme::ACCENT()).text_color(theme::ACCENT()).bg(theme::ACCENT_WEAK()))
            .child(label.to_string())
            .on_click(listener)
    }

    /// 左栏：分类目录（对应 LibraryView 的 .tree-pane + CategoryTree）。
    fn render_tree_pane(&self, cx: &Context<Self>) -> impl IntoElement {
        let root_ok = !self.state.read(cx).config.library_root.trim().is_empty();
        let active_root = self.active_path.is_empty();

        let mut pane = div()
            .id("lib-tree-pane")
            .w(px(250.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme::PANEL())
            .border_1()
            .border_color(theme::BORDER())
            .rounded(px(theme::RADIUS))
            .p_3()
            .overflow_y_scroll()
            .track_scroll(&self.tree_scroll)
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::MUTED())
                    .mb_2()
                    .child("目录"),
            );

        // 「📁 库根目录」按钮（active 高亮；边框用 PANEL 色模拟透明）。
        pane = pane.child(
            div()
                .id("lib-root-btn")
                .w_full()
                .text_left()
                .mb_1p5()
                .px_3()
                .py_1p5()
                .rounded_full()
                .border_1()
                .cursor_pointer()
                .text_size(px(13.))
                .hover(|s| s.bg(theme::ACCENT_WEAK()).text_color(theme::ACCENT()))
                .when(active_root, |d| {
                    d.bg(theme::ACCENT_WEAK())
                        .border_color(theme::PANEL())
                        .text_color(theme::ACCENT())
                        .font_weight(FontWeight::SEMIBOLD)
                })
                .when(!active_root, |d| {
                    d.bg(theme::PANEL())
                        .border_color(theme::BORDER())
                })
                .child("📁 库根目录")
                .on_click(cx.listener(|this, _, _, cx| this.select_path(Vec::new(), cx))),
        );

        // 目录树（读库根下真实目录；库根未配置时不显示）。
        if root_ok {
            pane = pane.child(self.render_tree_nodes(&[], cx));
        }
        pane
    }

    /// 目录树递归渲染（读库根下真实目录，v0.3.5 起类目树移除）：
    /// ▸/▾ 展开收起、点击选中、active 路径高亮；子目录展开时才扫盘。
    fn render_tree_nodes(&self, parent: &[String], cx: &Context<Self>) -> AnyElement {
        let root = self.state.read(cx).config.library_root.clone();
        let base = join_library_path(&root, parent);
        let mut dirs: Vec<(String, String)> = Vec::new();
        if let Ok(rd) = std::fs::read_dir(&base) {
            for entry in rd.flatten() {
                if entry.path().is_dir() {
                    dirs.push((
                        entry.file_name().to_string_lossy().into_owned(),
                        entry.path().to_string_lossy().into_owned(),
                    ));
                }
            }
        }
        dirs.sort();
        let mut col = div().flex().flex_col();
        for (name, path) in dirs {
            let mut seg = parent.to_vec();
            seg.push(name.clone());
            let key = seg.join("\\");
            let has_kids = std::fs::read_dir(&path)
                .map(|mut rd| rd.any(|e| e.map(|e| e.path().is_dir()).unwrap_or(false)))
                .unwrap_or(false);
            let active = seg == self.active_path;
            let expanded = self.expanded.iter().any(|k| *k == key);

            let mut row = div()
                .flex()
                .items_center()
                .rounded(px(theme::RADIUS_SM))
                .when(active, |d| d.bg(theme::ACCENT_WEAK()));

            // 展开箭头：只切换展开收起，不选中节点。
            if has_kids {
                let key2 = key.clone();
                row = row.child(
                    div()
                        .id(format!("lib-tree-arrow-{key}"))
                        .w(px(22.))
                        .px_1()
                        .py(px(2.))
                        .cursor_pointer()
                        .text_size(px(12.))
                        .child(if expanded { "▾" } else { "▸" })
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(pos) = this.expanded.iter().position(|k| *k == key2) {
                                this.expanded.remove(pos);
                            } else {
                                this.expanded.push(key2.clone());
                            }
                            cx.notify();
                        })),
                );
            } else {
                row = row.child(div().w(px(22.)));
            }

            // 节点标签：点击选中该目录路径。
            let node_path = seg.clone();
            row = row.child(
                div()
                    .id(format!("lib-tree-node-{key}"))
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .px_1p5()
                    .py(px(5.))
                    .cursor_pointer()
                    .child(name.clone())
                    .on_click(
                        cx.listener(move |this, _, _, cx| this.select_path(node_path.clone(), cx)),
                    ),
            );

            col = col.child(row);
            if has_kids && expanded {
                col = col.child(self.render_tree_nodes(&seg, cx));
            }
        }
        col.into_any()
    }

    /// 中栏：文件列表（对应 LibraryView 的 .list-pane）。
    fn render_list_pane(&self, cx: &Context<Self>) -> impl IntoElement {
        let crumb = if self.active_path.is_empty() {
            "库根目录".to_string()
        } else {
            self.active_path.join(" / ")
        };
        let count = if self.loading {
            "加载中…".to_string()
        } else {
            format!("{} 项", self.entries.len())
        };

        let mut pane = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .bg(theme::PANEL())
            .border_1()
            .border_color(theme::BORDER())
            .rounded(px(theme::RADIUS))
            .overflow_hidden();

        // 头行：上级 / 面包屑 / 计数 / 刷新。
        let up_listener = cx.listener(|this, _, _, cx| this.go_up(cx));
        let refresh_listener = cx.listener(|this, _, _, cx| this.refresh(cx));
        pane = pane.child(
            div()
                .flex()
                .items_center()
                .gap_2p5()
                .px_3()
                .py_2p5()
                .border_b_1()
                .border_color(theme::BORDER())
                .child(self.action_button("⬆ 上级", up_listener))
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .truncate()
                        .child(crumb),
                )
                .child(
                    div()
                        .ml_auto()
                        .text_size(px(13.))
                        .whitespace_nowrap()
                        .text_color(theme::MUTED())
                        .child(count),
                )
                .child(self.action_button("刷新", refresh_listener)),
        );

        // 错误横幅。
        if !self.error.is_empty() {
            pane = pane.child(Self::error_banner(self.error.clone()));
        }

        // 文件列表（可滚动）。
        let mut list = div().id("lib-list").flex_1().overflow_y_scroll().track_scroll(&self.list_scroll);
        // 表头行（Svelte 为 sticky，GPUI 无 sticky，改为普通首行）。
        list = list.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .px_3()
                .py(px(7.))
                .bg(theme::SURFACE2())
                .text_size(px(12.5))
                .text_color(theme::MUTED2())
                .child(div().flex_1().min_w_0().child("名称"))
                .child(div().w(px(90.)).text_right().child("大小"))
                .child(div().w(px(130.)).text_right().child("修改时间")),
        );
        // 文件行：名称弹性 / 大小 90px 右对齐 / 时间 130px 右对齐。
        for entry in &self.entries {
            let path = entry.path.clone();
            let is_dir = entry.is_dir;
            let selected = self
                .selected
                .as_ref()
                .map_or(false, |s| s.path == entry.path);
            let row_click = cx.listener(move |this, _, _, cx| this.click_entry(path.clone(), is_dir, cx));
            list = list.child(
                div()
                    .id(format!("lib-row-{}", entry.name))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_3()
                    .py(px(7.))
                    .border_b_1()
                    .border_color(theme::BORDER())
                    .cursor_pointer()
                    .text_size(px(14.))
                    .when(selected, |d| d.bg(theme::ACCENT_WEAK()))
                    .hover(|s| s.bg(theme::ACCENT_WEAK()))
                    .child(div().flex_1().min_w_0().truncate().child(format!(
                        "{} {}",
                        if is_dir { "📁" } else { "📄" },
                        entry.name
                    )))
                    .child(
                        div()
                            .w(px(90.))
                            .text_right()
                            .text_size(px(13.))
                            .text_color(theme::MUTED())
                            .child(if is_dir {
                                "—".to_string()
                            } else {
                                theme::format_size(entry.size as i64)
                            }),
                    )
                    .child(
                        div()
                            .w(px(130.))
                            .text_right()
                            .text_size(px(13.))
                            .text_color(theme::MUTED())
                            .child(theme::format_time(entry.modified_ms as i64)),
                    )
                .on_click(row_click),
            );
        }
        // 空目录提示。
        if !self.loading && self.error.is_empty() && self.entries.is_empty() {
            list = list.child(
                div()
                    .p_6()
                    .text_center()
                    .text_color(theme::MUTED())
                    .child("空目录"),
            );
        }
        pane = pane.child(list);
        pane
    }

    /// 右栏：详情（对应 LibraryView 的 .detail-pane）。
    fn render_detail_pane(&self, cx: &Context<Self>) -> impl IntoElement {
        let mut pane = div()
            .id("lib-detail-pane")
            .w(px(340.))
            .flex_shrink_0()
            .flex()
            .flex_col()
            .bg(theme::PANEL())
            .border_1()
            .border_color(theme::BORDER())
            .rounded(px(theme::RADIUS))
            .p_3()
            .overflow_y_scroll()
            .track_scroll(&self.detail_scroll)
            .child(
                div()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme::MUTED())
                    .mb_2()
                    .child("详情"),
            );

        match self.selected.as_ref() {
            Some(sel) => {
                let name = sel.name.clone();
                let path = sel.path.clone();
                let size_text = theme::format_size(sel.size as i64);
                let time_text = theme::format_time(sel.modified_ms as i64);

                // 文件名（粗体）。
                pane = pane
                    .child(div().font_weight(FontWeight::SEMIBOLD).mb_2().child(name))
                    // 元信息（大小/修改时间/路径；标签 70px、值弹性）。
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .text_size(px(13.))
                            .mb_2p5()
                            .child(Self::meta_row("大小", size_text, false))
                            .child(Self::meta_row("修改时间", time_text, false))
                            .child(Self::meta_row("路径", path.clone(), true)),
                    );

                // 操作按钮：打开文件 / 复制路径。
                let open_listener = cx.listener(|this, _, _, cx| this.open_selected(cx));
                let copy_listener = cx.listener(|this, _, _, cx| this.copy_selected(cx));
                pane = pane.child(
                    div()
                        .flex()
                        .gap_2()
                        .mb_2p5()
                        .child(self.action_button("打开文件", open_listener))
                        .child(self.action_button("复制路径", copy_listener)),
                );

                // 文本预览（或预览错误提示）。
                match self.preview.as_ref() {
                    Some(text) => {
                        pane = pane
                            .child(
                                div()
                                    .text_size(px(13.))
                                    .text_color(theme::MUTED())
                                    .mb_1()
                                    .child("文本预览（前 2000 字符）"),
                            )
                            .child(
                                div()
                                    .id("lib-preview")
                                    .bg(theme::SURFACE2())
                                    .border_1()
                                    .border_color(theme::BORDER())
                                    .rounded(px(theme::RADIUS_SM))
                                    .p_2p5()
                                    .text_size(px(12.5))
                                    .font_family("Consolas")
                                    .max_h(px(320.))
                                    .overflow_y_scroll()
                                    .track_scroll(&self.preview_scroll)
                                    .child(text.clone()),
                            );
                    }
                    None => {
                        if !self.preview_note.is_empty() {
                            pane = pane.child(Self::error_banner(self.preview_note.clone()));
                        }
                    }
                }
            }
            None => {
                pane = pane.child(
                    div()
                        .text_color(theme::MUTED())
                        .child("单击文件查看详情与文本预览；单击文件夹进入。"),
                );
            }
        }
        pane
    }

    /// 元信息行（对应 detail-meta 的 dt/dd）。
    fn meta_row(label: &str, value: String, mono: bool) -> Div {
        div()
            .flex()
            .gap_2()
            .child(div().w(px(70.)).text_color(theme::MUTED()).child(label.to_string()))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(mono, |d| d.font_family("Consolas"))
                    .child(value),
            )
    }
}

impl Render for LibraryView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .size_full()
            .flex()
            .p_3()
            .gap_3()
            .child(
                // 左：目录树
                self.render_tree_pane(cx),
            )
            .child(self.render_list_pane(cx))
            .child(self.render_detail_pane(cx))
    }
}

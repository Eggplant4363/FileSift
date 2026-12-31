//! 审核队列视图：上方审核卡片（可编辑目录/名称/标签），下方管线台账表格。
//! 移植自 src/lib/components/ReviewQueue.svelte。
//!
//! 键盘快捷键：Enter 采纳 / R 重新分类 / Delete 删除（两步确认），
//! 经 gpui observe_keystrokes 全局观察器实现（焦点无关）；输入框聚焦时
//! Enter 仅标签输入框让位、Esc 仅失焦、Delete 不触发删除。

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

use filesift_core::store::LedgerRecord;
use gpui::{
    ClickEvent, Context, Div, Entity, FontWeight, KeystrokeEvent, SharedString, Subscription,
    Window, div, prelude::*, px,
};

use crate::state::{AppState, View};
use crate::text_input::TextInput;
use crate::theme;

/// 编辑草稿中不属于输入框的部分（目录/名称直接读输入框当前值）。
#[derive(Default, Clone)]
struct Draft {
    tags: Vec<String>,
}

pub struct ReviewView {
    state: Entity<AppState>,
    /// 台账（下方表格，最近 50 条）。
    records: Vec<LedgerRecord>,
    /// 审核队列（上方卡片）。
    cards: Vec<LedgerRecord>,
    drafts: HashMap<i64, Draft>,
    /// 卡片文本输入（按台账 id 键控；轮询刷新保留，防止编辑丢失）。
    cat_inputs: HashMap<i64, Entity<TextInput>>,
    name_inputs: HashMap<i64, Entity<TextInput>>,
    tag_inputs: HashMap<i64, Entity<TextInput>>,
    error: String,
    action_error: String,
    loading: bool,
    busy: bool,
    /// Card ids currently being reclassified in the background (independent state per card, doesn't occupy global busy).
    reclassifying: HashSet<i64>,
    /// 等待二次确认删除的卡片 id。
    confirm_delete: Option<i64>,
    /// 快捷键观察器订阅（保持存活：drop 即退订）。
    _shortcut_sub: Subscription,
}

impl ReviewView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        // 全局键盘观察器：审核视图的 Enter/Esc/Delete 快捷键（焦点无关，
        // 旧版 document keydown 的等价物；规则见 on_shortcut）。
        // 订阅必须存字段：Subscription 被 drop 即退订。
        let shortcut_sub = cx.observe_keystrokes(
            |this, event: &KeystrokeEvent, window: &mut Window, cx: &mut Context<Self>| {
                let key = event.keystroke.key.as_str();
                if !matches!(key, "enter" | "escape" | "delete" | "r") {
                    return;
                }
                this.on_shortcut(key, window, cx);
            },
        );
        let mut this = Self {
            state,
            records: Vec::new(),
            cards: Vec::new(),
            drafts: HashMap::new(),
            cat_inputs: HashMap::new(),
            name_inputs: HashMap::new(),
            tag_inputs: HashMap::new(),
            error: String::new(),
            action_error: String::new(),
            loading: false,
            busy: false,
            reclassifying: HashSet::new(),
            confirm_delete: None,
            _shortcut_sub: shortcut_sub,
        };
        this.load(cx);
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_secs(5))
                    .await;
                cx.update(|cx| entity.update(cx, |this, cx| this.load(cx)));
            }
        })
        .detach();
        this
    }

    /// 拉取台账与审核队列（后台执行），并同步草稿/输入框的生命周期。
    fn load(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.loading {
            return;
        }
        self.loading = true;
        let pipeline = self.state.read(cx).pipeline.clone();
        let entity = cx.entity();
        let p1 = pipeline.clone();
        cx.spawn(async move |_weak, cx| {
            let ledger = cx
                .background_executor()
                .spawn(async move {
                    filesift_core::commands::recent_records(&p1, Some(50))
                })
                .await;
            let review = cx
                .background_executor()
                .spawn(async move {
                    filesift_core::commands::list_review_queue(&pipeline, Some(50))
                })
                .await;
            cx.update(|cx| {
                entity.update(cx, |this, cx| {
                    this.loading = false;
                    match (ledger, review) {
                        (Ok(records), Ok(cards)) => {
                            this.error = String::new();
                            this.records = records;
                            this.cards = cards;
                            // 轮询重载后保持「重新分类中的卡片在队尾」，不抢当前焦点。
                            if !this.reclassifying.is_empty() {
                                this.cards
                                    .sort_by_key(|r| this.reclassifying.contains(&r.id) as u8);
                            }
                            this.sync_inputs(cx);
                        }
                        (Err(e), _) | (_, Err(e)) => this.error = e,
                    }
                })
            });
        })
        .detach();
    }

    /// 初始化/清理草稿与输入框（仍排队的保留，防止轮询冲掉编辑）。
    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        let alive: std::collections::HashSet<i64> = self.cards.iter().map(|r| r.id).collect();
        for r in self.cards.iter() {
            if self.cat_inputs.contains_key(&r.id) {
                continue;
            }
            let noop = Rc::new(|_| {});
            // v0.3.6：预填模型建议目录（卡片上直接可见路径，可改）。
            let cat = cx.new(|inner_cx| {
                TextInput::new("目录路径（可输入新目录）".into(), noop.clone(), inner_cx)
            });
            if !r.category.trim().is_empty() {
                cat.update(cx, |t, cx| t.set_value(r.category.clone().into(), cx));
            }
            self.cat_inputs.insert(r.id, cat);
            self.name_inputs.insert(
                r.id,
                cx.new(|inner_cx| {
                    TextInput::new(format!("保留原名：{}", r.source_name).into(), noop.clone(), inner_cx)
                }),
            );
            self.tag_inputs
                .insert(r.id, cx.new(|inner_cx| TextInput::new("添加标签".into(), noop, inner_cx)));
            self.drafts.entry(r.id).or_default();
        }
        self.cat_inputs.retain(|id, _| alive.contains(id));
        self.name_inputs.retain(|id, _| alive.contains(id));
        self.tag_inputs.retain(|id, _| alive.contains(id));
        self.drafts.retain(|id, _| alive.contains(id));
        if !alive.contains(&self.confirm_delete.unwrap_or(-1)) {
            self.confirm_delete = None;
        }
    }

    /// 当前值：目录/名称读输入框，标签读草稿。
    fn current_fields(
        &self,
        cx: &Context<Self>,
        r: &LedgerRecord,
    ) -> (Option<String>, Option<String>, Vec<String>) {
        let category = self
            .cat_inputs
            .get(&r.id)
            .map(|e| e.read(cx).value().to_string())
            .filter(|s| !s.trim().is_empty());
        let new_name = self
            .name_inputs
            .get(&r.id)
            .map(|e| e.read(cx).value().to_string())
            .filter(|s| !s.trim().is_empty());
        (
            category,
            new_name,
            self.drafts.get(&r.id).map(|d| d.tags.clone()).unwrap_or_default(),
        )
    }

    /// 执行一个审核动作（后台），结束后清理草稿并重载。
    fn run_action(
        &mut self,
        cx: &mut Context<Self>,
        f: impl FnOnce(Arc<filesift_core::Pipeline>) -> Result<String, String> + Send + 'static,
        cleanup_id: i64,
    ) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.action_error = String::new();
        let state = self.state.clone();
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let pipeline = cx.update(|cx| state.read(cx).pipeline.clone());
            let result = cx
                .background_executor()
                .spawn(async move { f(pipeline) })
                .await;
            cx.update(|cx| {
                entity.update(cx, |this, cx| {
                    this.busy = false;
                    match result {
                        Ok(_) => {
                            this.drafts.remove(&cleanup_id);
                            this.cat_inputs.remove(&cleanup_id);
                            this.name_inputs.remove(&cleanup_id);
                            this.tag_inputs.remove(&cleanup_id);
                            this.load(cx);
                        }
                        Err(e) => this.action_error = e,
                    }
                })
            });
        })
        .detach();
    }

    /// 采纳一张卡片：按编辑草稿的当前值归档（空名称 = 保留原名）。
    fn approve_card(&mut self, r: &LedgerRecord, cx: &mut Context<Self>) {
        if self.busy || self.reclassifying.contains(&r.id) {
            return;
        }
        let (category, new_name, tags) = self.current_fields(cx, r);
        let id = r.id;
        self.run_action(
            cx,
            move |pipeline| {
                filesift_core::commands::approve_review(&pipeline, id, category, new_name, Some(tags))
            },
            id,
        );
    }

    /// 重新分类：后台重跑模型流程（重新提取 + 分类 + 分流路由）。
    /// 每卡片独立状态：不占全局 busy，模型重跑期间页面其它操作不被阻塞。
    fn reclassify_card(&mut self, r: &LedgerRecord, cx: &mut Context<Self>) {
        let id = r.id;
        if self.reclassifying.contains(&id) {
            return;
        }
        self.reclassifying.insert(id);
        // 该卡片移到队尾：立刻处理下一条，模型重跑在后台进行。
        if let Some(pos) = self.cards.iter().position(|r| r.id == id) {
            let rec = self.cards.remove(pos);
            self.cards.push(rec);
        }
        self.action_error = String::new();
        cx.notify();
        let state = self.state.clone();
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let pipeline = cx.update(|cx| state.read(cx).pipeline.clone());
            let result = cx
                .background_executor()
                .spawn(async move { filesift_core::commands::reclassify_review(&pipeline, id) })
                .await;
            cx.update(|cx| {
                entity.update(cx, |this, cx| {
                    this.reclassifying.remove(&id);
                    if let Err(e) = result {
                        this.action_error = e;
                    }
                    this.load(cx);
                })
            });
        })
        .detach();
    }

    /// 删除文件（移入回收站）：二次确认。
    fn delete_card(&mut self, r: &LedgerRecord, cx: &mut Context<Self>) {
        if self.busy || self.reclassifying.contains(&r.id) {
            return;
        }
        if self.confirm_delete != Some(r.id) {
            self.confirm_delete = Some(r.id);
            cx.notify();
            return;
        }
        self.confirm_delete = None;
        let id = r.id;
        self.run_action(
            cx,
            move |pipeline| {
                filesift_core::commands::delete_review(&pipeline, id).map(|_| "已删除".to_string())
            },
            id,
        );
    }

    /// 全局快捷键：Enter 采纳 / R 重新分类 / Delete 删除（两步确认），
    /// 仅审核视图、队列非空且非忙时生效；作用于队列第一张卡片。
    /// 输入框聚焦时：标签输入框内 Enter 让位（交给「添加」按钮），
    /// R 在任意输入框内让位，Esc 仅失焦，Delete 不触发删除（交给输入框自身）。
    fn on_shortcut(&mut self, key: &str, window: &mut Window, cx: &mut Context<Self>) {
        if self.state.read(cx).view != View::Review
            || self.busy
            || self.loading
            || self.cards.is_empty()
        {
            return;
        }
        let (focus_id, focus_is_tag) = self.focused_input(window, cx);
        let current = match self.cards.first() {
            Some(r) => r.clone(),
            None => return,
        };
        match key {
            "enter" => {
                if focus_is_tag {
                    return;
                }
                self.approve_card(&current, cx);
            }
            "escape" => {
                if focus_id.is_some() {
                    window.blur(cx);
                }
            }
            "r" => {
                if focus_id.is_some() {
                    return;
                }
                self.reclassify_card(&current, cx);
            }
            "delete" => {
                if focus_id.is_some() {
                    return;
                }
                self.delete_card(&current, cx);
            }
            _ => {}
        }
    }

    /// 当前聚焦输入框所属卡片 id，及是否为标签输入框。
    fn focused_input(&self, window: &mut Window, cx: &Context<Self>) -> (Option<i64>, bool) {
        for (id, e) in self.tag_inputs.iter() {
            if e.read(cx).focus_handle.is_focused(window) {
                return (Some(*id), true);
            }
        }
        for (id, e) in self.cat_inputs.iter().chain(self.name_inputs.iter()) {
            if e.read(cx).focus_handle.is_focused(window) {
                return (Some(*id), false);
            }
        }
        (None, false)
    }

    /// 批量采纳：全部卡片按建议值一键归档。
    fn approve_all(&mut self, cx: &mut Context<Self>) {
        if self.busy || self.cards.is_empty() {
            return;
        }
        self.busy = true;
        self.action_error = String::new();
        let ids: Vec<i64> = self.cards.iter().map(|r| r.id).collect();
        let state = self.state.clone();
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let pipeline = cx.update(|cx| state.read(cx).pipeline.clone());
            let err = cx
                .background_executor()
                .spawn(async move {
                    let mut err = None;
                    for id in ids {
                        if let Err(e) =
                            filesift_core::commands::approve_review(&pipeline, id, None, None, None)
                        {
                            err = Some(e);
                            break;
                        }
                    }
                    err
                })
                .await;
            cx.update(|cx| {
                entity.update(cx, |this, cx| {
                    this.busy = false;
                    if let Some(e) = err {
                        this.action_error = e;
                    }
                    this.load(cx);
                })
            });
        })
        .detach();
    }

    fn add_tag(&mut self, r: &LedgerRecord, cx: &mut Context<Self>) {
        let Some(input) = self.tag_inputs.get(&r.id).cloned() else {
            return;
        };
        let t = input.read(cx).value().to_string();
        let t = t.trim().to_string();
        if !t.is_empty() {
            let draft = self.drafts.entry(r.id).or_default();
            if !draft.tags.contains(&t) && draft.tags.len() < 8 {
                draft.tags.push(t);
            }
        }
        input.update(cx, |i, cx| i.set_value(SharedString::default(), cx));
        cx.notify();
    }

    fn remove_tag(&mut self, r: &LedgerRecord, tag: &str, cx: &mut Context<Self>) {
        if let Some(draft) = self.drafts.get_mut(&r.id) {
            draft.tags.retain(|t| t != tag);
        }
        cx.notify();
    }

    /// 撤销归档（台账行）。
    fn undo(&mut self, r: &LedgerRecord, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let id = r.id;
        self.run_action(
            cx,
            move |pipeline| filesift_core::commands::undo_archive(&pipeline, id),
            id,
        );
    }

    fn inbox_name(r: &LedgerRecord) -> String {
        let parts: Vec<&str> = r
            .inbox_path
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .collect();
        parts.last().copied().unwrap_or(&r.inbox_path).to_string()
    }

    /// 台账「说明」列：错误 > 审核建议 > 归档理由。
    fn note(r: &LedgerRecord) -> String {
        if let Some(e) = &r.error {
            return e.clone();
        }
        if r.status == "review" {
            return format!("建议 {} · 置信度 {:.0}%", r.category, r.confidence * 100.0);
        }
        if r.status == "archived" {
            return r.reason.clone();
        }
        String::new()
    }

    // ---- 渲染辅助 ----

    fn render_card(
        &mut self,
        r: &LedgerRecord,
        is_current: bool,
        threshold: f64,
        cx: &mut Context<Self>,
    ) -> Div {
        let id = r.id;
        let excerpt = r
            .excerpt
            .as_deref()
            .map(|e| {
                let truncated: String = e.chars().take(160).collect();
                if e.chars().count() > 160 {
                    format!("{truncated}…")
                } else {
                    truncated
                }
            })
            .unwrap_or_else(|| "无文本摘要（元数据提取）".to_string());
        let current_category = self
            .cat_inputs
            .get(&id)
            .map(|e| e.read(cx).value().to_string())
            .unwrap_or_default();
        // 目录在库根下已存在 → 非新建（v0.3.5 起按磁盘判断，不再对照类目树）。
        let root = self.state.read(cx).config.library_root.trim().to_string();
        let is_new_category = !current_category.is_empty()
            && !filesift_core::queue::category_dir(&root, &current_category)
                .map(|p| std::path::Path::new(&p).exists())
                .unwrap_or(false);
        let tags = self.drafts.get(&id).map(|d| d.tags.clone()).unwrap_or_default();
        let low_conf = r.confidence < threshold;
        let confirming = self.confirm_delete == Some(id);
        let busy = self.busy;
        let reclass = self.reclassifying.contains(&id);

        // 标签 chips
        let mut tags_row = div().flex().flex_wrap().items_center().gap_1().flex_1();
        for t in tags {
            tags_row = tags_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .bg(theme::ACCENT_WEAK())
                    .text_color(theme::ACCENT())
                    .rounded_full()
                    .px_2()
                    .text_size(px(12.5))
                    .child(t.clone())
                    .child(
                        div()
                            .id(format!("rv-tag-x-{id}-{t}"))
                            .cursor_pointer()
                            .text_size(px(13.0))
                            .child("×")
                            .on_click({
                                let tag = t.clone();
                                cx.listener(move |this, _: &ClickEvent, _, cx| {
                                    let rec = this.cards.iter().find(|r| r.id == id);
                                    if let Some(rec) = rec.cloned() {
                                        this.remove_tag(&rec, &tag, cx);
                                    }
                                })
                            }),
                    ),
            );
        }
        if let Some(tag_input) = self.tag_inputs.get(&id).cloned() {
            tags_row = tags_row
                .child(div().w(px(110.0)).h(px(24.0)).child(tag_input))
                .child(
                    div()
                        .id(format!("rv-tag-add-{id}"))
                        .px_2()
                        .py_1()
                        .rounded_full()
                        .border_1()
                        .border_color(theme::BORDER())
                        .cursor_pointer()
                        .text_size(px(12.5))
                        .child("添加")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            let rec = this.cards.iter().find(|r| r.id == id);
                            if let Some(rec) = rec.cloned() {
                                this.add_tag(&rec, cx);
                            }
                        })),
                );
        }

        let mut card = div()
            .w_full()
            .flex()
            .flex_col()
            .bg(theme::PANEL())
            .border_1()
            .rounded(px(theme::RADIUS))
            .border_color(if is_current { theme::ACCENT() } else { theme::BORDER() })
            .p_4()
            .mb_3();

        // 顶行：文件名 / 来源 / 置信度
        card = card.child(
            div()
                .flex()
                .items_baseline()
                .gap_2()
                .mb_1()
                .child(
                    div()
                        .text_size(px(15.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_ellipsis()
                        .child(r.source_name.clone()),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .text_color(theme::MUTED())
                        .child(format!("来自 {}", Self::inbox_name(r))),
                )
                .child(div().flex_1())
                .child(
                    div()
                        .text_size(px(12.5))
                        .text_color(if low_conf { theme::WARN() } else { theme::MUTED() })
                        .child(format!("置信度 {:.0}% ⚠ 需确认", r.confidence * 100.0)),
                ),
        );

        // 摘要
        card = card.child(
            div()
                .text_size(px(13.0))
                .text_color(theme::MUTED())
                .mb_2()
                .child(excerpt),
        );

        // 编辑行 1：建议分类 + 建议名称
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .mb_2()
                .child(label("建议目录"))
                .child(
                    div()
                        .flex_1()
                        .h(px(28.0))
                        .child(self.cat_inputs.get(&id).cloned().unwrap()),
                )
                .when(is_new_category, |d| {
                    d.child(
                        div()
                            .text_size(px(12.0))
                            .text_color(theme::WARN())
                            .child("采纳后新建目录"),
                    )
                })
                .child(label("建议名称"))
                .child(
                    div()
                        .flex_1()
                        .h(px(28.0))
                        .child(self.name_inputs.get(&id).cloned().unwrap()),
                ),
        );

        // 编辑行 2：标签
        card = card.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .mb_1()
                .child(label("标签"))
                .child(tags_row),
        );

        // 理由
        card = card.child(
            div()
                .text_size(px(13.0))
                .text_color(theme::MUTED())
                .mt_1()
                .mb_2()
                .child(format!("理由：{}", if r.reason.is_empty() { "—" } else { &r.reason })),
        );

        // 操作按钮
        card = card.child(
            div()
                .flex()
                .gap_2()
                .child(
                    div()
                        .id(format!("rv-adopt-{id}"))
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .bg(theme::ACCENT())
                        .text_color(theme::PANEL())
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .when(busy || reclass, |d| d.opacity(0.5))
                        .child("✓ 采纳")
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(rec) = this.cards.iter().find(|r| r.id == id).cloned() {
                                this.approve_card(&rec, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .id(format!("rv-reclassify-{id}"))
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .border_1()
                        .border_color(theme::BORDER())
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .when(busy || reclass, |d| d.opacity(0.5))
                        .child(if reclass {
                            "↻ 重新分类中…".to_string()
                        } else {
                            "↻ 重新分类".to_string()
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(rec) = this.cards.iter().find(|r| r.id == id).cloned() {
                                this.reclassify_card(&rec, cx);
                            }
                        })),
                )
                .child(
                    div()
                        .id(format!("rv-delete-{id}"))
                        .px_3()
                        .py_1()
                        .rounded_full()
                        .border_1()
                        .border_color(if confirming { theme::DANGER() } else { theme::BORDER() })
                        .text_color(theme::DANGER())
                        .cursor_pointer()
                        .text_size(px(13.0))
                        .when(busy || reclass, |d| d.opacity(0.5))
                        .child(if confirming {
                            "确认删除？".to_string()
                        } else {
                            "删除".to_string()
                        })
                        .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                            if let Some(rec) = this.cards.iter().find(|r| r.id == id).cloned() {
                                this.delete_card(&rec, cx);
                            }
                        })),
                ),
        );
        card
    }

    /// 台账表格。
    fn render_ledger(&mut self, cx: &mut Context<Self>) -> Div {
        let busy = self.busy;
        let mut table = div()
            .w_full()
            .bg(theme::PANEL())
            .border_1()
            .border_color(theme::BORDER())
            .rounded_full()
            .overflow_hidden()
            .text_size(px(13.0));

        // 表头
        table = table.child(
            div()
                .flex()
                .gap_2()
                .px_3()
                .py_2()
                .text_color(theme::MUTED())
                .font_weight(FontWeight::SEMIBOLD)
                .child(div().w(px(140.0)).child("时间"))
                .child(div().flex_1().child("文件"))
                .child(div().w(px(50.0)).child("类型"))
                .child(div().w(px(80.0)).child("大小"))
                .child(div().w(px(70.0)).child("状态"))
                .child(div().flex_1().child("说明"))
                .child(div().w(px(50.0)).child("操作")),
        );

        if self.records.is_empty() {
            table = table.child(
                div()
                    .w_full()
                    .text_center()
                    .py_7()
                    .text_color(theme::MUTED())
                    .child(if self.loading {
                        "加载中…"
                    } else {
                        "暂无记录——到「设置」添加收件箱，往里面放个文件试试。"
                    }),
            );
        } else {
            for r in self.records.iter() {
                let id = r.id;
                let (label, color) = theme::status_info(&r.status);
                let kind = if r.kind == "text" { "文本" } else { "元数据" };
                let mut row = div()
                    .flex()
                    .gap_2()
                    .px_3()
                    .py_2()
                    .border_b_1()
                    .border_color(theme::BORDER())
                    .items_center();
                row = row
                    .child(div().w(px(140.0)).text_color(theme::MUTED()).child(theme::format_time(r.created_ms)))
                    .child(
                        div()
                            .flex_1()
                            .text_ellipsis()
                            .child(r.source_name.clone()),
                    )
                    .child(div().w(px(50.0)).child(kind))
                    .child(div().w(px(80.0)).child(theme::format_size(r.size)))
                    .child(
                        div()
                            .w(px(70.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .px_2()
                                    .rounded_full()
                                    .bg(theme::soft(color))
                                    .text_color(color)
                                    .text_size(px(12.0))
                                    .child(label),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            // min_w(0)：flex 子项默认 min-width:auto，长说明会撑开
                            // 行宽把「撤销」按钮挤出可视区（按钮消失、无法点击）。
                            .min_w(px(0.))
                            .text_color(theme::MUTED())
                            .text_ellipsis()
                            .child(Self::note(r)),
                    )
                    .child(div().w(px(50.0)));
                if r.status == "archived" {
                    row = row.child(
                        div()
                            .id(format!("rv-undo-{id}"))
                            .px_2()
                            .py_1()
                            .rounded_full()
                            .border_1()
                            .border_color(theme::BORDER())
                            .cursor_pointer()
                            .text_size(px(12.0))
                            .when(busy, |d| d.opacity(0.5))
                            .child("撤销")
                            .on_click(cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(rec) = this.records.iter().find(|r| r.id == id).cloned() {
                                    this.undo(&rec, cx);
                                }
                            })),
                    );
                } else {
                    row = row.child(div().w(px(50.0)).child("—"));
                }
                table = table.child(row);
            }
        }
        table
    }
}

fn label(text: &str) -> Div {
    div()
        .text_size(px(13.0))
        .text_color(theme::MUTED())
        .min_w(px(64.0))
        .child(text.to_string())
}

impl Render for ReviewView {
    fn render(&mut self, _window: &mut gpui::Window, cx: &mut Context<Self>) -> impl IntoElement {
        let threshold = self.state.read(cx).config.model.auto_threshold;
        let busy = self.busy;

        let mut root = div()
            .w_full()
            .flex()
            .flex_col()
            .px_4()
            .py_5()
            .on_children_prepainted(crate::store_content_bottom);

        // 头部：标题 + 提示 + 全部采纳 + 刷新
        let mut head = div().w_full().flex().items_center().gap_3().mb_3();
        head = head
            .child(
                div()
                    .text_size(px(17.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child("审核队列"),
            )
            .child(
                div()
                    .flex_1()
                    .text_size(px(12.5))
                    .text_color(theme::MUTED())
                    .child("低置信或需新建目录的文件需人工确认；高置信且目录已存在时自动归档。"),
            );
        if !self.cards.is_empty() {
            head = head.child(
                div()
                    .id("rv-approve-all")
                    .px_3()
                    .py_1()
                    .rounded_full()
                    .border_1()
                    .border_color(theme::BORDER())
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .when(busy, |d| d.opacity(0.5))
                    .child(format!("全部采纳（{}）", self.cards.len()))
                    .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.approve_all(cx))),
            );
        }
        head = head.child(
            div()
                .id("rv-refresh")
                .px_3()
                .py_1()
                .rounded_full()
                .border_1()
                .border_color(theme::BORDER())
                .cursor_pointer()
                .text_size(px(13.0))
                .child(if self.loading { "加载中…" } else { "刷新" })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.load(cx))),
        );
        root = root.child(head);

        if !self.error.is_empty() {
            root = root.child(error_banner(&self.error));
        }
        if !self.action_error.is_empty() {
            // 操作错误横幅可手动关闭：否则失败一次后横幅长期残留
            // （视图实体被缓存，切视图也不清除），误导后续操作。
            let msg = self.action_error.clone();
            root = root.child(
                div()
                    .w_full()
                    .my_2()
                    .px_3()
                    .py_2()
                    .rounded_full()
                    .bg(theme::DANGER_SOFT())
                    .text_color(theme::DANGER())
                    .text_size(px(13.0))
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(msg))
                    .child(
                        div()
                            .id("rv-err-dismiss")
                            .cursor_pointer()
                            .px_1()
                            .child("✕")
                            .on_click(cx.listener(|this, _: &ClickEvent, _, cx| {
                                this.action_error = String::new();
                                cx.notify();
                            })),
                    ),
            );
        }

        // 审核卡片
        if self.cards.is_empty() {
            root = root.child(
                div()
                    .w_full()
                    .text_center()
                    .py_7()
                    .bg(theme::PANEL())
                    .border_1()
                    .border_color(theme::BORDER())
                    .rounded_full()
                    .text_color(theme::MUTED())
                    .child(if self.loading {
                        "加载中…"
                    } else {
                        "审核队列为空——低置信或需新建目录的文件会出现在这里，高置信且目录已存在时自动归档。"
                    }),
            );
        } else {
            let cards = self.cards.clone();
            for (i, r) in cards.iter().enumerate() {
                root = root.child(self.render_card(r, i == 0, threshold, cx));
            }
        }

        root = root.child(
            div()
                .text_size(px(16.0))
                .font_weight(FontWeight::SEMIBOLD)
                .mt_5()
                .mb_2()
                .child("管线台账"),
        );
        root = root.child(self.render_ledger(cx));
        root
    }
}

fn error_banner(msg: &str) -> Div {
    div()
        .w_full()
        .my_2()
        .px_3()
        .py_2()
        .rounded_full()
        .bg(theme::DANGER_SOFT())
        .text_color(theme::DANGER())
        .text_size(px(13.0))
        .child(msg.to_string())
}

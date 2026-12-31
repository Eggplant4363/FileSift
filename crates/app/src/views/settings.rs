//! 设置视图：编辑配置草稿（库根/收件箱/模型/OpenViking），保存生效。
//! 归档目录由大模型自主决策（v0.3.5 起类目树移除），不在设置页配置。
//!
//! v1 差异：阈值与批量上限用 −/+ 按钮（滑块无对应控件）；勾选框为自定义样式。

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use filesift_core::config::{AppConfig, InboxFolder};
use filesift_core::libindex::IndexStatus;
use gpui::{
    AppContext as _,
    ClickEvent, Context, Div, Entity, FontWeight, PathPromptOptions, Window, div, prelude::*, px,
};

use crate::state::AppState;
use crate::text_input::TextInput;
use crate::theme;

pub struct SettingsView {
    state: Entity<AppState>,
    draft: AppConfig,
    /// 收件箱行 id（与 draft.inbox_folders 一一对应）。
    inbox_ids: Vec<u32>,
    next_id: u32,
    /// 文本输入框：键 = 用途标识（"library_root"、"model_endpoint"…、收件箱节点 id）。
    inputs: HashMap<String, Entity<TextInput>>,
    testing: bool,
    test_result: Option<(bool, String)>,
    ov_testing: bool,
    ov_test_result: Option<(bool, String)>,
    index_status: Option<IndexStatus>,
    index_error: String,
    index_busy: bool,
    saving: bool,
    toast: Option<(bool, String)>,
}

impl SettingsView {
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let draft = state.read(cx).config.clone();
        let inbox_ids: Vec<u32> = (0..draft.inbox_folders.len()).map(|i| i as u32).collect();
        let next_id = draft.inbox_folders.len() as u32 + 1;
        let mut this = Self {
            state,
            draft,
            inbox_ids,
            next_id,
            inputs: HashMap::new(),
            testing: false,
            test_result: None,
            ov_testing: false,
            ov_test_result: None,
            index_status: None,
            index_error: String::new(),
            index_busy: false,
            saving: false,
            toast: None,
        };
        this.sync_inputs(cx);
        // 密钥（凭据管理器）与索引状态异步加载。
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let (mk, ok) = cx
                .background_executor()
                .spawn(async move {
                    (
                        filesift_core::commands::get_api_key(),
                        filesift_core::commands::get_openviking_api_key(),
                    )
                })
                .await;
            cx.update(|cx| {
                entity.update(cx, |this, cx| {
                    this.draft.model.api_key = mk.clone();
                    this.draft.openviking.api_key = ok.clone();
                    if let Some(e) = this.inputs.get("model_key").cloned() {
                        e.update(cx, |i, cx| i.set_value(mk.into(), cx));
                    }
                    if let Some(e) = this.inputs.get("ov_key").cloned() {
                        e.update(cx, |i, cx| i.set_value(ok.into(), cx));
                    }
                })
            });
            let pipeline = cx.update(|cx| entity.read(cx).state.read(cx).pipeline.clone());
            let st = cx
                .background_executor()
                .spawn(async move { filesift_core::commands::libindex_status(&pipeline) })
                .await;
            cx.update(|cx| entity.update(cx, |this, _| this.index_status = Some(st)));
        })
        .detach();
        this
    }

    /// 为草稿中的文本字段创建输入框（已存在则保留，防止轮询/重绘冲掉编辑）。
    fn sync_inputs(&mut self, cx: &mut Context<Self>) {
        let noop = Rc::new(|_| {});
        let mut ensure = |this: &mut Self, key: &str, placeholder: &str, value: String| {
            if this.inputs.contains_key(key) {
                return;
            }
            let e = cx.new(|inner_cx| TextInput::new(placeholder.into(), noop.clone(), inner_cx));
            e.update(cx, |i, cx| i.set_value(value.into(), cx));
            this.inputs.insert(key.to_string(), e);
        };
        ensure(
            self,
            "library_root",
            "例如 D:\\FileSift库",
            self.draft.library_root.clone(),
        );
        let inbox: Vec<(String, String)> = self
            .draft
            .inbox_folders
            .iter()
            .zip(self.inbox_ids.iter())
            .map(|(f, id)| (id.to_string(), f.path.clone()))
            .collect();
        for (key, path) in inbox {
            ensure(self, &key, "文件夹路径", path);
        }
        ensure(
            self,
            "model_endpoint",
            "http://127.0.0.1:8080",
            self.draft.model.endpoint.clone(),
        );
        ensure(
            self,
            "model_name",
            "Qwen4-35B-A3B",
            self.draft.model.model.clone(),
        );
        ensure(
            self,
            "model_key",
            "留空则不鉴权（本地模型无需填写）",
            self.draft.model.api_key.clone(),
        );
        ensure(
            self,
            "model_temperature",
            "0.1（0 到 2）",
            format!("{}", self.draft.model.temperature),
        );
        ensure(
            self,
            "model_max_tokens",
            "2048（256 到 65536）",
            format!("{}", self.draft.model.max_tokens),
        );
        ensure(
            self,
            "model_context_tokens",
            "8192（内容摘要截断预算）",
            format!("{}", self.draft.model.context_tokens),
        );
        ensure(
            self,
            "ov_base",
            "http://10.10.1.8:1933",
            self.draft.openviking.base_url.clone(),
        );
        ensure(
            self,
            "ov_key",
            "留空则不鉴权",
            self.draft.openviking.api_key.clone(),
        );
    }

    /// 读取所有输入框当前值回草稿。
    fn collect_inputs(&mut self, cx: &mut Context<Self>) {
        let read = |inputs: &HashMap<String, Entity<TextInput>>, key: &str| -> String {
            inputs
                .get(key)
                .map(|e| e.read(cx).value().to_string())
                .unwrap_or_default()
        };
        self.draft.library_root = read(&self.inputs, "library_root");
        let keys: Vec<String> = self.inbox_ids.iter().map(|id| id.to_string()).collect();
        for (i, f) in self.draft.inbox_folders.iter_mut().enumerate() {
            f.path = read(&self.inputs, &keys[i]);
        }
        self.draft.model.endpoint = read(&self.inputs, "model_endpoint");
        self.draft.model.model = read(&self.inputs, "model_name");
        self.draft.model.api_key = read(&self.inputs, "model_key");
        if let Ok(v) = read(&self.inputs, "model_temperature").trim().parse::<f64>() {
            self.draft.model.temperature = v;
        }
        if let Ok(v) = read(&self.inputs, "model_max_tokens").trim().parse::<u32>() {
            self.draft.model.max_tokens = v;
        }
        if let Ok(v) = read(&self.inputs, "model_context_tokens").trim().parse::<u32>() {
            self.draft.model.context_tokens = v;
        }
        self.draft.openviking.base_url = read(&self.inputs, "ov_base");
        self.draft.openviking.api_key = read(&self.inputs, "ov_key");
    }

    /// 选择文件夹（原生对话框）：add_inbox=false 设库根，true 追加收件箱。
    fn pick_dir(&mut self, cx: &mut Context<Self>, add_inbox: bool) {
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let rx = cx.update(|cx| cx.prompt_for_paths(PathPromptOptions {
                files: false,
                directories: true,
                multiple: false,
                prompt: Some("选择文件夹".into()),
            }));
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.first() {
                    let dir = p.to_string_lossy().to_string();
                    cx.update(|cx| {
                        entity.update(cx, |this, cx| {
                            if add_inbox {
                                this.draft.inbox_folders.push(InboxFolder::default());
                                let id = this.next_id;
                                this.next_id += 1;
                                this.inbox_ids.push(id);
                                let input = cx.new(|inner_cx| {
                                    TextInput::new("文件夹路径".into(), Rc::new(|_| {}), inner_cx)
                                });
                                this.inputs.insert(id.to_string(), input.clone());
                                // 所选目录直接填入路径输入框，避免新增行显示空路径。
                                input.update(cx, |i, cx| i.set_value(dir.into(), cx));
                            } else {
                                this.draft.library_root = dir.clone();
                                if let Some(e) = this.inputs.get("library_root").cloned() {
                                    e.update(cx, |i, cx| i.set_value(dir.into(), cx));
                                }
                            }
                            cx.notify();
                        })
                    });
                }
            }
        })
        .detach();
    }

    fn remove_inbox(&mut self, i: usize, cx: &mut Context<Self>) {
        if i < self.draft.inbox_folders.len() {
            self.draft.inbox_folders.remove(i);
            let id = self.inbox_ids.remove(i);
            self.inputs.remove(&id.to_string());
            cx.notify();
        }
    }

    fn test_model(&mut self, cx: &mut Context<Self>) {
        if self.testing {
            return;
        }
        self.testing = true;
        self.test_result = None;
        self.collect_inputs(cx);
        let (endpoint, model, key) = (
            self.draft.model.endpoint.clone(),
            self.draft.model.model.clone(),
            self.draft.model.api_key.clone(),
        );
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    filesift_core::commands::test_model(endpoint, model, key).map(|t| {
                        (true, format!("连接成功 · 延迟 {} ms · 回复: {}", t.latency_ms, t.preview))
                    })
                })
                .await;
            cx.update(|cx| {
                entity.update(cx, |this, _| {
                    this.testing = false;
                    this.test_result = Some(match r {
                        Ok(v) => v,
                        Err(e) => (false, e),
                    });
                })
            });
        })
        .detach();
    }

    fn test_openviking(&mut self, cx: &mut Context<Self>) {
        if self.ov_testing {
            return;
        }
        self.ov_testing = true;
        self.ov_test_result = None;
        self.collect_inputs(cx);
        let (base, key) = (
            self.draft.openviking.base_url.clone(),
            self.draft.openviking.api_key.clone(),
        );
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    filesift_core::commands::test_openviking(base, key).map(|t| {
                        (true, format!("连接成功 · 延迟 {} ms · {}", t.latency_ms, t.preview))
                    })
                })
                .await;
            cx.update(|cx| {
                entity.update(cx, |this, _| {
                    this.ov_testing = false;
                    this.ov_test_result = Some(match r {
                        Ok(v) => v,
                        Err(e) => (false, e),
                    });
                })
            });
        })
        .detach();
    }

    /// 启动全库索引（用已保存配置）并轮询进度（2 秒一次，任务结束即停）。
    fn start_index(&mut self, cx: &mut Context<Self>) {
        if self.index_busy || self.index_status.as_ref().map(|s| s.running).unwrap_or(false) {
            return;
        }
        self.index_busy = true;
        self.index_error = String::new();
        let pipeline = self.state.read(cx).pipeline.clone();
        let entity = cx.entity();
        let p_start = pipeline.clone();
        cx.spawn(async move |_weak, cx| {
            let first = cx
                .background_executor()
                .spawn(async move { filesift_core::commands::libindex_start(&p_start) })
                .await;
            let mut status = match first {
                Ok(s) => s,
                Err(e) => {
                    cx.update(|cx| {
                        entity.update(cx, |this, _| {
                            this.index_busy = false;
                            this.index_error = e;
                        })
                    });
                    return;
                }
            };
            while status.running {
                cx.background_executor()
                    .timer(Duration::from_secs(2))
                    .await;
                let p = pipeline.clone();
                status = cx
                    .background_executor()
                    .spawn(async move { filesift_core::commands::libindex_status(&p) })
                    .await;
                let s = status.clone();
                cx.update(|cx| entity.update(cx, |this, _| this.index_status = Some(s)));
            }
            cx.update(|cx| {
                entity.update(cx, |this, _| {
                    this.index_busy = false;
                    this.index_status = Some(status);
                })
            });
        })
        .detach();
    }

    fn cancel_index(&mut self, cx: &mut Context<Self>) {
        let pipeline = self.state.read(cx).pipeline.clone();
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let s = cx
                .background_executor()
                .spawn(async move { filesift_core::commands::libindex_cancel(&pipeline) })
                .await;
            cx.update(|cx| entity.update(cx, |this, _| this.index_status = Some(s)));
        })
        .detach();
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if self.saving {
            return;
        }
        self.saving = true;
        self.collect_inputs(cx);
        let draft = self.draft.clone();
        let pipeline = self.state.read(cx).pipeline.clone();
        let state = self.state.clone();
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            let r = cx
                .background_executor()
                .spawn(async move { filesift_core::commands::save_config(&pipeline, draft) })
                .await;
            cx.update(|cx| {
                entity.update(cx, |this, cx| {
                    this.saving = false;
                    match r {
                        Ok(()) => {
                            state.update(cx, |s, cx| {
                                s.config = this.draft.clone();
                                // 通知 AppState：顶栏「库根已配置/监视 N 个」随保存即时刷新。
                                cx.notify();
                            });
                            // 开机自启随保存即时生效（HKCU Run 键登记/移除）。
                            crate::autostart::apply(this.draft.autostart);
                            this.show_toast(false, "设置已保存".into(), cx);
                        }
                        Err(e) => this.show_toast(true, e, cx),
                    }
                })
            });
        })
        .detach();
    }

    fn show_toast(&mut self, err: bool, msg: String, cx: &mut Context<Self>) {
        self.toast = Some((err, msg));
        let entity = cx.entity();
        cx.spawn(async move |_weak, cx| {
            cx.background_executor()
                .timer(Duration::from_secs(3))
                .await;
            cx.update(|cx| entity.update(cx, |this, _| this.toast = None));
        })
        .detach();
    }

    // ---- 渲染 ----

    fn render_card(&self, title: &str, body: Div) -> Div {
        div()
            .w_full()
            .flex()
            .flex_col()
            .bg(theme::PANEL())
            .border_1()
            .border_color(theme::BORDER())
            .rounded(px(theme::RADIUS))
            .p_4()
            .mb_3()
            .child(
                div()
                    .text_size(px(15.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .mb_2()
                    .child(title.to_string()),
            )
            .child(body)
    }

    fn input(&self, key: &str) -> Div {
        let mut d = div().flex_1().h(px(28.0));
        if let Some(e) = self.inputs.get(key).cloned() {
            d = d.child(e);
        }
        d
    }
}

impl Render for SettingsView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // 计数器归零：同一布局每次渲染得到相同元素 id（on_click 要求 down/up 命中同一 id，
        // 自增 id 会在 hover 重渲染后失配，导致按钮点击不生效）。
        UI_ID.store(0, std::sync::atomic::Ordering::Relaxed);

        let mut root = div()
            .w_full()
            .flex()
            .flex_col()
            .px_4()
            .py_5()
            .on_children_prepainted(crate::store_content_bottom);
        root = root.child(
            div()
                .text_size(px(17.0))
                .font_weight(FontWeight::SEMIBOLD)
                .mb_3()
                .child("设置"),
        );

        // ---- 库根目录 ----
        let lib_body = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(self.input("library_root"))
                    .child(ghost_button(
                        "选择…",
                        cx.listener(|this, _: &ClickEvent, _, cx| this.pick_dir(cx, false)),
                    )),
            )
            .child(hint("归档目录由大模型自主决策（可含子目录）；目录不存在时进审核队列，采纳后在库根下创建。"));
        root = root.child(self.render_card("库根目录", lib_body));

        // ---- 监视收件箱 ----
        let mut inbox_body = div().flex().flex_col();
        if self.draft.inbox_folders.is_empty() {
            inbox_body =
                inbox_body.child(hint("还没有收件箱。添加微信/QQ 的文件接收目录或下载目录。"));
        } else {
            for i in 0..self.draft.inbox_folders.len() {
                let enabled = self.draft.inbox_folders[i].enabled;
                let id = self.inbox_ids[i];
                inbox_body = inbox_body.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .mb_1()
                        .child(toggle(
                            enabled,
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(pos) = this.inbox_ids.iter().position(|x| *x == id) {
                                    if let Some(f) = this.draft.inbox_folders.get_mut(pos) {
                                        f.enabled = !f.enabled;
                                    }
                                }
                            }),
                        ))
                        .child(self.input(&id.to_string()))
                        .child(ghost_button_danger(
                            "删除",
                            cx.listener(move |this, _: &ClickEvent, _, cx| {
                                if let Some(pos) = this.inbox_ids.iter().position(|x| *x == id) {
                                    this.remove_inbox(pos, cx);
                                }
                            }),
                        )),
                );
            }
        }
        inbox_body = inbox_body
            .child(
                div()
                    .mt_1()
                    .child(ghost_button(
                        "＋ 添加收件箱",
                        cx.listener(|this, _: &ClickEvent, _, cx| this.pick_dir(cx, true)),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mt_2()
                    .child(label("扫描已有文件"))
                    .child(toggle(
                        self.draft.scan_existing,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.draft.scan_existing = !this.draft.scan_existing;
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mt_2()
                    .child(label("开机自启"))
                    .child(toggle(
                        self.draft.autostart,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.draft.autostart = !this.draft.autostart;
                        }),
                    )),
            )
            .child(hint(
                "软件将监视这些文件夹中的新文件并自动分类归档。开启「扫描已有文件」后，收件箱中已存在的 \
                 文件也会在监视启动或保存设置时入队处理（台账去重，不会重复归档）。「开机自启」把 FileSift \
                 登记进系统启动项，保证监视常驻。",
            ));
        root = root.child(self.render_card("监视收件箱", inbox_body));


        // ---- 本地模型 ----
        let threshold = self.draft.model.auto_threshold;
        let mut model_body = div().flex().flex_col();
        model_body = model_body
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("接口地址"))
                    .child(self.input("model_endpoint")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("模型名称"))
                    .child(self.input("model_name")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("API 密钥"))
                    .child(self.input("model_key")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(ghost_button(
                        if self.testing { "测试中…" } else { "测试连接" },
                        cx.listener(|this, _: &ClickEvent, _, cx| this.test_model(cx)),
                    ))
                    .when_some(self.test_result.clone(), |d, (ok, text)| {
                        d.child(
                            div()
                                .text_size(px(13.0))
                                .text_color(if ok { theme::OK() } else { theme::DANGER() })
                                .child(text),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("自动归档阈值"))
                    .child(step_button(
                        "−",
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.draft.model.auto_threshold =
                                ((this.draft.model.auto_threshold - 0.05) * 100.0).round() / 100.0;
                            if this.draft.model.auto_threshold < 0.5 {
                                this.draft.model.auto_threshold = 0.5;
                            }
                        }),
                    ))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(13.0))
                            .child(format!("{:.2}", threshold)),
                    )
                    .child(step_button(
                        "＋",
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.draft.model.auto_threshold =
                                ((this.draft.model.auto_threshold + 0.05) * 100.0).round() / 100.0;
                            if this.draft.model.auto_threshold > 0.95 {
                                this.draft.model.auto_threshold = 0.95;
                            }
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("批量处理上限"))
                    .child(step_button(
                        "−",
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.draft.model.max_batch = this.draft.model.max_batch.saturating_sub(1);
                        }),
                    ))
                    .child(
                        div()
                            .font_family("Consolas")
                            .text_size(px(13.0))
                            .child(format!("{}", self.draft.model.max_batch)),
                    )
                    .child(step_button(
                        "＋",
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.draft.model.max_batch = (this.draft.model.max_batch + 1).min(20);
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("采样温度 temperature"))
                    .child(self.input("model_temperature")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("最大输出 max_tokens"))
                    .child(self.input("model_max_tokens")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("上下文长度 context_tokens"))
                    .child(self.input("model_context_tokens")),
            )
            .child(hint(
                "置信度不低于阈值且目录已存在的文件自动归档；低于阈值或需新建目录的 \
                 结果进入审核队列人工确认（审核时可删除文件或自定义目录）。API 密钥只存入 Windows 凭据 \
                 管理器，绝不写入配置文件；本地模型（llama-swap 等）通常无需填写。",
            ));
        root = root.child(self.render_card("本地模型", model_body));

        // ---- OpenViking 知识库 ----
        let running = self.index_status.as_ref().map(|s| s.running).unwrap_or(false);
        let mut ov_body = div().flex().flex_col();
        ov_body = ov_body
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("服务地址"))
                    .child(self.input("ov_base")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("API 密钥"))
                    .child(self.input("ov_key")),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(label("语义检索辅助分类"))
                    .child(toggle(
                        self.draft.openviking.assist_classification,
                        cx.listener(|this, _: &ClickEvent, _, cx| {
                            this.draft.openviking.assist_classification =
                                !this.draft.openviking.assist_classification;
                        }),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(ghost_button(
                        if self.ov_testing { "测试中…" } else { "测试连接" },
                        cx.listener(|this, _: &ClickEvent, _, cx| this.test_openviking(cx)),
                    ))
                    .when_some(self.ov_test_result.clone(), |d, (ok, text)| {
                        d.child(
                            div()
                                .text_size(px(13.0))
                                .text_color(if ok { theme::OK() } else { theme::DANGER() })
                                .child(text),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .mb_2()
                    .child(ghost_button(
                        if running { "索引中…" } else { "索引库目录" },
                        cx.listener(|this, _: &ClickEvent, _, cx| this.start_index(cx)),
                    ))
                    .when(running, |d| {
                        d.child(ghost_button_danger(
                            "取消",
                            cx.listener(|this, _: &ClickEvent, _, cx| this.cancel_index(cx)),
                        ))
                    })
                    .when(!self.index_error.is_empty(), |d| {
                        d.child(
                            div()
                                .text_size(px(13.0))
                                .text_color(theme::DANGER())
                                .child(self.index_error.clone()),
                        )
                    }),
            );
        if let Some(s) = &self.index_status {
            let text = if s.running {
                format!(
                    "已处理 {}/{} · 索引 {} · 跳过 {} · 失败 {}{}",
                    s.indexed + s.skipped + s.failed,
                    s.total,
                    s.indexed,
                    s.skipped,
                    s.failed,
                    if s.current.is_empty() {
                        String::new()
                    } else {
                        format!(" · 当前: {}", s.current)
                    }
                )
            } else if s.ledger_total > 0 {
                format!(
                    "台账已索引 {} 个文件。新文件与已索引文件相似时，会直接归档到该文件所在目录（经验直投）。",
                    s.ledger_total
                )
            } else {
                "库尚未索引。索引后，库内已有文件将成为「经验直投」的经验来源（文件直接归档到相似文件所在目录）。"
                    .to_string()
            };
            ov_body = ov_body.child(hint(&text));
        }
        ov_body = ov_body.child(hint(
            "用于语义检索辅助分类与库内文件索引。开启「语义检索辅助分类」后，分类前会检索库内相似 \
             文件：命中高分文件时直接归档到其所在目录（经验直投），否则注入其目录作参考；归档后 \
             的文件会索引进 OpenViking。服务不可用时自动降级（不注入/不索引），绝不阻塞归档。 \
             API 密钥只存入 Windows 凭据管理器，绝不写入配置文件。",
        ));
        root = root.child(self.render_card("OpenViking 知识库", ov_body));

        // ---- 保存 ----
        let mut save_bar = div().flex().items_center().justify_end().gap_3().mt_2();
        if let Some((err, msg)) = &self.toast {
            save_bar = save_bar.child(
                div()
                    .text_size(px(14.0))
                    .text_color(if *err { theme::DANGER() } else { theme::ACCENT() })
                    .child(msg.clone()),
            );
        }
        save_bar = save_bar.child(
            div()
                .id("settings-save")
                .px_4()
                .py(px(6.))
                .rounded_full()
                .bg(theme::ACCENT())
                .text_color(theme::PANEL())
                .cursor_pointer()
                .text_size(px(13.5))
                .font_weight(FontWeight::SEMIBOLD)
                .hover(|s| s.opacity(0.88))
                .when(self.saving, |d| d.opacity(0.5))
                .child(if self.saving { "保存中…" } else { "保存设置" })
                .on_click(cx.listener(|this, _: &ClickEvent, _, cx| this.save(cx))),
        );
        root = root.child(save_bar);
        root
    }
}

// ---- 小部件辅助 ----

fn hint(text: &str) -> Div {
    div()
        .text_size(px(13.0))
        .text_color(theme::MUTED())
        .mt_1()
        .child(text.to_string())
}

fn label(text: &str) -> Div {
    div()
        .text_size(px(13.0))
        .text_color(theme::MUTED())
        .min_w(px(110.0))
        .child(text.to_string())
}

/// 全局按钮 id 计数器：on_click 在 gpui 0.3.0 需要 Stateful（.id() 转换），
/// 每次渲染重新生成即可（id 只承载瞬时交互状态，无副作用）。
static UI_ID: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn ui_id(prefix: &str) -> String {
    format!("{prefix}-{}", UI_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed))
}

/// 按钮助手：handler 为 cx.listener 产生的点击闭包。
fn ghost_button<F>(text: &str, handler: F) -> impl IntoElement
where
    F: 'static + Fn(&ClickEvent, &mut Window, &mut gpui::App),
{
    div()
        .id(ui_id("ghost"))
        .px_3()
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(theme::BORDER())
        .cursor_pointer()
        .text_size(px(13.0))
        .hover(|s| s.bg(theme::SURFACE2()).text_color(theme::TEXT()))
        .child(text.to_string())
        .on_click(handler)
}

fn ghost_button_danger<F>(text: &str, handler: F) -> impl IntoElement
where
    F: 'static + Fn(&ClickEvent, &mut Window, &mut gpui::App),
{
    div()
        .id(ui_id("ghost-danger"))
        .px_3()
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(theme::BORDER())
        .text_color(theme::DANGER())
        .cursor_pointer()
        .text_size(px(13.0))
        .hover(|s| s.bg(theme::DANGER_SOFT()))
        .child(text.to_string())
        .on_click(handler)
}

fn step_button<F>(text: &str, handler: F) -> impl IntoElement
where
    F: 'static + Fn(&ClickEvent, &mut Window, &mut gpui::App),
{
    div()
        .id(ui_id("step"))
        .px_2()
        .py_1()
        .rounded_full()
        .border_1()
        .border_color(theme::BORDER())
        .cursor_pointer()
        .text_size(px(13.0))
        .hover(|s| s.bg(theme::SURFACE2()).text_color(theme::TEXT()))
        .child(text.to_string())
        .on_click(handler)
}

/// 勾选框（自定义样式：方形，选中 ACCENT 底 + ✓）。
fn toggle<F>(on: bool, handler: F) -> impl IntoElement
where
    F: 'static + Fn(&ClickEvent, &mut Window, &mut gpui::App),
{
    div()
        .id(ui_id("toggle"))
        .w(px(16.0))
        .h(px(16.0))
        .rounded(px(5.))
        .border_1()
        .cursor_pointer()
        .text_size(px(12.0))
        .when(on, |d| {
            d.bg(theme::ACCENT())
                .border_color(theme::ACCENT())
                .text_color(theme::PANEL())
                .child("✓")
        })
        .when(!on, |d| d.bg(theme::PANEL()).border_color(theme::BORDER()))
        .on_click(handler)
}

# FileSift

大模型驱动的文件分类归档助手。

监视收件箱文件夹（微信/QQ 接收目录、下载目录等），自动读取文件内容，
结合本地大模型与 OpenViking 向量知识库完成分类、重命名、打标签，
并归档到 PARA 结构的文件库中；低置信度文件进入人工审核队列，全程可撤销。

- 设计文档：[docs/DESIGN.md](docs/DESIGN.md)
- 当前版本：v0.3.8（跨文件记忆：同名关联文件注入近期决策保持目录一致；模型参数可配置 temperature/max_tokens/上下文长度；重新分类后台化+队尾排序；GPUI 原生界面：四视图、双主题、顶栏实时统计、审核队列全局快捷键）

## 开发

```bash
cargo run -p filesift-gpui   # GPUI 前端（需要 Rust 工具链）
```

注意：

- 工具链由 `rust-toolchain.toml` 指定为 GNU 工具链（本机无 MSVC）。
- 构建前需将 `D:\Document\ToolChain\mingw64\bin` 加入 PATH（gcc/dlltool 等，
  另见 `.cargo/config.toml` 内注释，沿用 HomeDesktop 约定）。

## 测试

```bash
cargo test -p filesift-core  # Rust 单元测试（配置 / 台账 / 提取 / 监视过滤 / 队列 / 分类 / 规则 / 归档 / 活动日志）
```

## 构建

```bash
cargo build -p filesift-gpui --release
# 产物：target/x86_64-pc-windows-gnu/release/filesift-gpui.exe
# dist/ 内为旧版 Tauri 安装包（v0.1.x–v0.2.x）；GPUI 版安装器管线待建
```

## 技术栈

Rust 工作区：`filesift-core`（领域逻辑）+ `filesift-gpui`（GPUI 0.3 前端，Zed 框架）。
v0.3 开发中：前端由 Tauri 2 + SvelteKit 重写为 GPUI；v1 差异——键盘快捷键、原生下拉/滑块
改为按钮式交互（各视图文件头注释有列）。架构与迭代路线见设计文档第 6、7 节。
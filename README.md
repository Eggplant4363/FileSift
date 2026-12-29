# FileSift

大模型驱动的文件分类归档助手。

监视收件箱文件夹（微信/QQ 接收目录、下载目录等），自动读取文件内容，
结合本地大模型与 OpenViking 向量知识库完成分类、重命名、打标签，
并归档到 PARA 结构的文件库中；低置信度文件进入人工审核队列，全程可撤销。

- 设计文档：[docs/DESIGN.md](docs/DESIGN.md)
- 当前版本：v0.2.6（目录 README 参考：OpenViking 经验命中目标目录后，读取该目录的 README.md/README.txt 注入提示词，辅助模型重命名/标签/摘要）

## 开发

```bash
pnpm install
pnpm tauri dev        # 开发模式（需要 Rust 工具链与 WebView2）
```

注意：

- 工具链由 `rust-toolchain.toml` 指定为 GNU 工具链（本机无 MSVC）。
- 构建前需将 `D:\Document\ToolChain\mingw64\bin` 加入 PATH（gcc/dlltool 等，
  另见 `.cargo/config.toml` 内注释，沿用 HomeDesktop 约定）。

## 测试

```bash
pnpm test                   # 前端单元测试（vitest：types / api / app-state）
pnpm test:coverage          # 带覆盖率报告
cd src-tauri && cargo test  # Rust 单元测试（配置 / 台账 / 提取 / 监视过滤 / 队列 / 分类 / 规则 / 归档 / 活动日志）
```

## 构建

```bash
pnpm tauri build --bundles nsis  # NSIS 安装包（需 makensis 在 PATH）
# 产物复制到 dist/FileSift-<ver>-setup.exe（沿用 BasaltMonitor 惯例）
```

## 技术栈

Tauri 2 + SvelteKit 2（Svelte 5）+ Rust。架构与迭代路线见设计文档第 6、7 节。
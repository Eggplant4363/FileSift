<script lang="ts">
	import CategoryTree from "./CategoryTree.svelte";
	import { app } from "$lib/app-state.svelte";
	import { listFolder, readTextPreview } from "$lib/api";
	import { formatSize, formatTime, joinLibraryPath, type FileEntry } from "$lib/types";
	import { openPath } from "@tauri-apps/plugin-opener";

	let activePath = $state<string[]>([]);
	let entries = $state<FileEntry[]>([]);
	let currentDir = $state("");
	let selected = $state<FileEntry | null>(null);
	let preview = $state<string | null>(null);
	let previewNote = $state("");
	let error = $state("");
	let loading = $state(false);

	// 配置或类目选择变化时重新加载当前目录。
	$effect(() => {
		const cfg = app.config;
		if (!cfg) return;
		if (!cfg.library_root.trim()) {
			currentDir = "";
			entries = [];
			error = "尚未设置库根目录，请先到「设置」页面配置。";
			return;
		}
		const dir = joinLibraryPath(cfg.library_root, activePath);
		currentDir = dir;
		void loadDir(dir);
	});

	async function loadDir(dir: string) {
		loading = true;
		error = "";
		try {
			entries = await listFolder(dir);
			selected = null;
			preview = null;
			previewNote = "";
		} catch (e) {
			entries = [];
			error = e instanceof Error ? e.message : String(e);
		}
		loading = false;
	}

	async function clickEntry(entry: FileEntry) {
		if (entry.is_dir) {
			await loadDir(entry.path);
			return;
		}
		selected = entry;
		try {
			preview = await readTextPreview(entry.path);
			previewNote = "";
		} catch (err) {
			preview = null;
			previewNote = err instanceof Error ? err.message : String(err);
		}
	}

	function goUp() {
		const cfg = app.config;
		if (!cfg || !currentDir) return;
		const idx = Math.max(currentDir.lastIndexOf("\\"), currentDir.lastIndexOf("/"));
		const parent = idx > 0 ? currentDir.slice(0, idx) : "";
		if (parent && cfg.library_root && parent.startsWith(cfg.library_root)) {
			void loadDir(parent);
		} else {
			void loadDir(cfg.library_root);
		}
	}

	async function copyPath() {
		if (selected) await navigator.clipboard.writeText(selected.path);
	}
</script>

<div class="library">
	<aside class="tree-pane">
		<div class="pane-title">分类目录</div>
		{#if app.config}
			<button
				class="tree-root"
				class:active={activePath.length === 0}
				onclick={() => (activePath = [])}>📁 库根目录</button
			>
			<CategoryTree
				categories={app.config.categories}
				parentPath={[]}
				active={activePath}
				onSelect={(p) => (activePath = p)}
			/>
		{:else}
			<p class="muted">加载中…</p>
		{/if}
	</aside>

	<section class="list-pane">
		<div class="list-head">
			<button class="ghost" onclick={goUp}>⬆ 上级</button>
			<span class="crumb" title={currentDir}
				>{activePath.length ? activePath.join(" / ") : "库根目录"}</span
			>
			<span class="muted count"
				>{loading ? "加载中…" : `${entries.length} 项`}</span
			>
			<button class="ghost" onclick={() => currentDir && loadDir(currentDir)}>刷新</button>
		</div>
		{#if error}
			<div class="error-banner small">{error}</div>
		{/if}
		<div class="file-list">
			<div class="file-row head">
				<span class="c-name">名称</span>
				<span class="c-size">大小</span>
				<span class="c-time">修改时间</span>
			</div>
			{#each entries as entry (entry.path)}
				<div
					class="file-row"
					class:sel={selected?.path === entry.path}
					role="button"
					tabindex="0"
					onclick={() => clickEntry(entry)}
					onkeydown={(ev) => {
						if (ev.key === "Enter" || ev.key === " ") clickEntry(entry);
					}}
					title={entry.path}
				>
					<span class="c-name">{entry.is_dir ? "📁" : "📄"} {entry.name}</span>
					<span class="c-size">{entry.is_dir ? "—" : formatSize(entry.size)}</span>
					<span class="c-time">{formatTime(entry.modified_ms)}</span>
				</div>
			{:else}
				{#if !loading && !error}
					<div class="empty muted">空目录</div>
				{/if}
			{/each}
		</div>
	</section>

	<aside class="detail-pane">
		<div class="pane-title">详情</div>
		{#if selected}
			{@const sel = selected}
			<div class="detail-name">{sel.name}</div>
			<dl class="detail-meta">
				<dt>大小</dt>
				<dd>{formatSize(sel.size)}</dd>
				<dt>修改时间</dt>
				<dd>{formatTime(sel.modified_ms)}</dd>
				<dt>路径</dt>
				<dd class="mono">{sel.path}</dd>
			</dl>
			<div class="detail-actions">
				<button onclick={() => openPath(sel.path)}>打开文件</button>
				<button onclick={copyPath}>复制路径</button>
			</div>
			{#if preview !== null}
				<div class="preview-title">文本预览（前 2000 字符）</div>
				<pre class="preview">{preview}</pre>
			{:else if previewNote}
				<div class="error-banner small">{previewNote}</div>
			{/if}
		{:else}
			<p class="muted">单击文件查看详情与文本预览；单击文件夹进入。</p>
		{/if}
	</aside>
</div>

<style>
	.library {
		display: grid;
		grid-template-columns: 250px minmax(0, 1fr) 340px;
		gap: 12px;
		height: 100%;
		padding: 12px;
	}

	.pane-title {
		font-weight: 600;
		margin-bottom: 8px;
		font-size: 14px;
		color: var(--muted);
	}

	.tree-pane,
	.detail-pane {
		background: var(--panel);
		border: 1px solid var(--border);
		border-radius: var(--radius);
		padding: 12px;
		overflow-y: auto;
	}

	.tree-root {
		display: block;
		width: 100%;
		text-align: left;
		margin-bottom: 6px;
	}

	.tree-root.active {
		background: var(--accent-weak);
		border-color: transparent;
		color: var(--accent);
		font-weight: 600;
	}

	.list-pane {
		background: var(--panel);
		border: 1px solid var(--border);
		border-radius: var(--radius);
		display: flex;
		flex-direction: column;
		min-width: 0;
	}

	.list-head {
		display: flex;
		align-items: center;
		gap: 10px;
		padding: 10px 12px;
		border-bottom: 1px solid var(--border);
	}

	.crumb {
		font-weight: 600;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.count {
		margin-left: auto;
		font-size: 13px;
		white-space: nowrap;
	}

	.file-list {
		flex: 1;
		overflow-y: auto;
	}

	.file-row {
		display: grid;
		grid-template-columns: minmax(0, 1fr) 90px 130px;
		gap: 8px;
		padding: 7px 12px;
		border-bottom: 1px solid #f0f2f4;
		cursor: pointer;
		align-items: center;
	}

	.file-row:hover {
		background: var(--accent-weak);
	}

	.file-row.sel {
		background: var(--accent-weak);
	}

	.file-row.head {
		color: var(--muted);
		font-size: 13px;
		cursor: default;
		position: sticky;
		top: 0;
		background: var(--panel);
	}

	.file-row.head:hover {
		background: var(--panel);
	}

	.c-name {
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.c-size,
	.c-time {
		color: var(--muted);
		font-size: 13px;
		text-align: right;
	}

	.empty {
		padding: 24px;
		text-align: center;
	}

	.detail-name {
		font-weight: 600;
		word-break: break-all;
		margin-bottom: 8px;
	}

	.detail-meta {
		display: grid;
		grid-template-columns: 70px 1fr;
		gap: 4px 8px;
		margin: 0 0 10px;
		font-size: 13px;
	}

	.detail-meta dt {
		color: var(--muted);
	}

	.detail-meta dd {
		margin: 0;
		word-break: break-all;
	}

	.detail-actions {
		display: flex;
		gap: 8px;
		margin-bottom: 10px;
	}

	.preview-title {
		font-size: 13px;
		color: var(--muted);
		margin-bottom: 4px;
	}

	.preview {
		background: #f7f8fa;
		border: 1px solid var(--border);
		border-radius: 8px;
		padding: 10px;
		font-size: 12.5px;
		white-space: pre-wrap;
		word-break: break-all;
		max-height: 320px;
		overflow-y: auto;
		font-family: Consolas, "Microsoft YaHei", monospace;
	}
</style>
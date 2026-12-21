<script lang="ts">
	import CategoryEditor from "./CategoryEditor.svelte";
	import { app, loadStatus, setConfig } from "$lib/app-state.svelte";
	import {
		getApiKey,
		getOpenVikingApiKey,
		libindexCancel,
		libindexStart,
		libindexStatus,
		saveConfig,
		testModel,
		testOpenViking
	} from "$lib/api";
	import { open } from "@tauri-apps/plugin-dialog";
	import type { AppConfig, LibraryIndexStatus } from "$lib/types";

	let draft = $state<AppConfig | null>(null);
	let toast = $state("");
	let toastError = $state(false);
	let testing = $state(false);
	let testResult = $state<{ ok: boolean; text: string } | null>(null);
	let ovTesting = $state(false);
	let ovTestResult = $state<{ ok: boolean; text: string } | null>(null);
	let indexStatus = $state<LibraryIndexStatus | null>(null);
	let indexError = $state("");
	let indexTimer: ReturnType<typeof setInterval> | null = null;

	/** AppConfig 是纯 JSON 数据：JSON 克隆避免 structuredClone 对 $state 代理的兼容问题。 */
	function cloneConfig(cfg: AppConfig): AppConfig {
		return JSON.parse(JSON.stringify(cfg)) as AppConfig;
	}

	$effect(() => {
		const cfg = app.config;
		if (cfg && draft === null) {
			draft = cloneConfig(cfg);
			// API 密钥不随 get_config 返回（配置文件从不存密钥），单独从凭据管理器读取。
			void getApiKey().then((key) => {
				if (draft) draft.model.api_key = key;
			});
			void getOpenVikingApiKey().then((key) => {
				if (draft) draft.openviking.api_key = key;
			});
			void refreshIndexStatus();
		}
	});

	// 组件销毁时清理索引轮询定时器。
	$effect(() => {
		return () => stopIndexPolling();
	});

	async function pickDir(): Promise<string | null> {
		const result = await open({ directory: true, title: "选择文件夹" });
		return typeof result === "string" ? result : null;
	}

	async function onPickLibraryRoot() {
		const dir = await pickDir();
		if (dir && draft) draft.library_root = dir;
	}

	async function onAddInbox() {
		const dir = await pickDir();
		if (dir && draft) {
			draft.inbox_folders.push({
				path: dir,
				enabled: true,
				recursive: false,
				extensions: [],
				min_size: 0,
				max_size: 0
			});
		}
	}

	function removeInbox(i: number) {
		draft?.inbox_folders.splice(i, 1);
	}

	function onThresholdInput(e: Event) {
		if (draft) draft.model.auto_threshold = Number((e.target as HTMLInputElement).value);
	}

	async function onSave() {
		if (!draft) return;
		if (!draft.model.model.trim()) {
			showToast("模型名称不能为空", true);
			return;
		}
		if (
			!Number.isFinite(draft.model.auto_threshold) ||
			draft.model.auto_threshold < 0 ||
			draft.model.auto_threshold > 1
		) {
			showToast("自动归档阈值必须在 0 到 1 之间", true);
			return;
		}
		if (!Number.isInteger(draft.model.max_batch) || draft.model.max_batch < 1) {
			showToast("批量处理上限必须是 ≥1 的整数", true);
			return;
		}
		try {
			const snapshot = cloneConfig(draft);
			await saveConfig(snapshot);
			setConfig(snapshot);
			void loadStatus(); // 保存后立即刷新管线状态。
			showToast("设置已保存");
		} catch (e) {
			showToast(e instanceof Error ? e.message : String(e), true);
		}
	}

	async function onTestModel() {
		if (!draft || testing) return;
		testing = true;
		testResult = null;
		try {
			const r = await testModel(
				draft.model.endpoint,
				draft.model.model,
				draft.model.api_key ?? ""
			);
			testResult = {
				ok: true,
				text: `连接成功 · 延迟 ${r.latency_ms} ms · 回复: ${r.preview}`
			};
		} catch (e) {
			testResult = { ok: false, text: e instanceof Error ? e.message : String(e) };
		}
		testing = false;
	}

	/** 索引轮询：每 2 秒拉一次状态，任务结束即停。 */
	function startIndexPolling() {
		stopIndexPolling();
		indexTimer = setInterval(async () => {
			try {
				const st = await libindexStatus();
				indexStatus = st;
				if (!st.running) stopIndexPolling();
			} catch {
				stopIndexPolling();
			}
		}, 2000);
	}

	function stopIndexPolling() {
		if (indexTimer !== null) {
			clearInterval(indexTimer);
			indexTimer = null;
		}
	}

	async function refreshIndexStatus() {
		try {
			indexStatus = await libindexStatus();
			if (indexStatus.running) startIndexPolling();
		} catch {
			/* 状态接口不可用时静默（不影响设置页其他功能）。 */
		}
	}

	async function onStartIndex() {
		if (indexStatus?.running) return;
		indexError = "";
		try {
			indexStatus = await libindexStart();
			startIndexPolling();
		} catch (e) {
			indexError = e instanceof Error ? e.message : String(e);
		}
	}

	async function onCancelIndex() {
		try {
			indexStatus = await libindexCancel();
		} catch (e) {
			indexError = e instanceof Error ? e.message : String(e);
		}
	}

	async function onTestOpenViking() {
		if (!draft || ovTesting) return;
		ovTesting = true;
		ovTestResult = null;
		try {
			const r = await testOpenViking(
				draft.openviking.base_url,
				draft.openviking.api_key ?? ""
			);
			ovTestResult = {
				ok: true,
				text: `连接成功 · 延迟 ${r.latency_ms} ms · ${r.preview}`
			};
		} catch (e) {
			ovTestResult = { ok: false, text: e instanceof Error ? e.message : String(e) };
		}
		ovTesting = false;
	}

	function showToast(msg: string, err = false) {
		toast = msg;
		toastError = err;
		setTimeout(() => {
			if (toast === msg) toast = "";
		}, 3000);
	}
</script>

<div class="settings">
	{#if !draft}
		<p class="muted">加载中…</p>
	{:else}
		<section class="card">
			<h3>库根目录</h3>
			<div class="row">
				<input
					type="text"
					class="grow"
					bind:value={draft.library_root}
					placeholder="例如 D:\FileSift库"
				/>
				<button onclick={onPickLibraryRoot}>选择…</button>
			</div>
			<p class="hint">分类归档的文件都会放进这个目录下的类目子目录。</p>
		</section>

		<section class="card">
			<h3>监视收件箱</h3>
			{#each draft.inbox_folders as folder, i}
				<div class="row">
					<input type="checkbox" bind:checked={folder.enabled} title="启用监视" />
					<input type="text" class="grow" bind:value={folder.path} placeholder="文件夹路径" />
					<button class="ghost danger" onclick={() => removeInbox(i)}>删除</button>
				</div>
			{:else}
				<p class="muted">还没有收件箱。添加微信/QQ 的文件接收目录或下载目录。</p>
			{/each}
			<button onclick={onAddInbox}>＋ 添加收件箱</button>
			<div class="row">
				<label class="label" for="scan-existing">扫描已有文件</label>
				<input id="scan-existing" type="checkbox" bind:checked={draft.scan_existing} />
			</div>
			<p class="hint">
				软件将监视这些文件夹中的新文件并自动分类归档。开启「扫描已有文件」后，收件箱中已存在的
				文件也会在监视启动或保存设置时入队处理（台账去重，不会重复归档）。
			</p>
		</section>

		<section class="card">
			<h3>分类类目</h3>
			<CategoryEditor categories={draft.categories} />
			{#if draft.categories.length === 0}
				<p class="hint">
					类目树为空：已启用自由目录模式——归档目录由 OpenViking 检索经验优先决定
					（沿用相似文件所在目录），无相似参考时由大模型提议新目录；新目录直接在库根下创建，不写回类目树。
				</p>
			{:else}
				<p class="hint">默认采用 PARA 结构（项目/知识/资料/归档）。大模型只会把文件归档到这棵类目树中。</p>
			{/if}
		</section>

		<section class="card">
			<h3>本地模型</h3>
			<div class="row">
				<label class="label" for="model-endpoint">接口地址</label>
				<input id="model-endpoint" type="text" class="grow" bind:value={draft.model.endpoint} />
			</div>
			<div class="row">
				<label class="label" for="model-name">模型名称</label>
				<input
					id="model-name"
					type="text"
					class="grow"
					bind:value={draft.model.model}
					placeholder="Qwen4-35B-A3B"
				/>
			</div>
			<div class="row">
				<label class="label" for="model-api-key">API 密钥</label>
				<input
					id="model-api-key"
					type="password"
					class="grow"
					bind:value={draft.model.api_key}
					placeholder="留空则不鉴权（本地模型无需填写）"
					autocomplete="off"
				/>
			</div>
			<div class="row">
				<button disabled={testing} onclick={onTestModel}>
					{testing ? "测试中…" : "测试连接"}
				</button>
				{#if testResult}
					<span class="test-result" class:error={!testResult.ok}>{testResult.text}</span>
				{/if}
			</div>
			<div class="row">
				<label class="label" for="auto-threshold">自动归档阈值</label>
				<input
					id="auto-threshold"
					type="range"
					min="0.5"
					max="0.95"
					step="0.05"
					value={draft.model.auto_threshold}
					oninput={onThresholdInput}
				/>
				<span class="mono">{draft.model.auto_threshold.toFixed(2)}</span>
			</div>
			<div class="row">
				<label class="label" for="max-batch">批量处理上限</label>
				<input id="max-batch" type="number" min="1" max="20" bind:value={draft.model.max_batch} />
			</div>
			<div class="row">
				<label class="label" for="auto-create-cats">自动新建类目</label>
				<input id="auto-create-cats" type="checkbox" bind:checked={draft.model.auto_create_categories} />
			</div>
			<p class="hint">
				置信度不低于阈值的文件自动归档，其余进入审核队列人工确认。开启「自动新建类目」时，大模型
				建议的新类目在高置信下自动创建并持久化；关闭则新类目建议一律进审核队列由你决定。API
				密钥只存入 Windows 凭据管理器，绝不写入配置文件；本地模型（llama-swap 等）通常无需填写。
			</p>
		</section>

		<section class="card">
			<h3>OpenViking 知识库</h3>
			<div class="row">
				<label class="label" for="ov-base-url">服务地址</label>
				<input id="ov-base-url" type="text" class="grow" bind:value={draft.openviking.base_url} />
			</div>
			<div class="row">
				<label class="label" for="ov-api-key">API 密钥</label>
				<input
					id="ov-api-key"
					type="password"
					class="grow"
					bind:value={draft.openviking.api_key}
					placeholder="留空则不鉴权"
					autocomplete="off"
				/>
			</div>
			<div class="row">
				<label class="label" for="ov-assist">语义检索辅助分类</label>
				<input id="ov-assist" type="checkbox" bind:checked={draft.openviking.assist_classification} />
			</div>
			<div class="row">
				<button disabled={ovTesting} onclick={onTestOpenViking}>
					{ovTesting ? "测试中…" : "测试连接"}
				</button>
				{#if ovTestResult}
					<span class="test-result" class:error={!ovTestResult.ok}>{ovTestResult.text}</span>
				{/if}
			</div>
			<div class="row">
				<button disabled={indexStatus?.running ?? false} onclick={onStartIndex}>
					{indexStatus?.running ? "索引中…" : "索引库目录"}
				</button>
				{#if indexStatus?.running}
					<button class="ghost danger" onclick={onCancelIndex}>取消</button>
				{/if}
				{#if indexError}
					<span class="test-result error">{indexError}</span>
				{/if}
			</div>
			{#if indexStatus}
				<p class="hint">
					{#if indexStatus.running}
						已处理 {indexStatus.indexed + indexStatus.skipped + indexStatus.failed}/{indexStatus.total} ·
						索引 {indexStatus.indexed} · 跳过 {indexStatus.skipped} · 失败 {indexStatus.failed}{indexStatus.current
							? ` · 当前: ${indexStatus.current}`
							: ""}
					{:else if indexStatus.ledgerTotal > 0}
						台账已索引 {indexStatus.ledgerTotal} 个文件。新文件与已索引文件相似时，会直接归档到该文件所在目录（经验直投）。
					{:else}
						库尚未索引。索引后，库内已有文件将成为「经验直投」的经验来源（文件直接归档到相似文件所在目录）。
					{/if}
				</p>
			{/if}
			<p class="hint">
				用于语义检索辅助分类与库内文件索引。开启「语义检索辅助分类」后，分类前会检索库内相似
				文件：命中高分文件时直接归档到其所在目录（经验直投），否则注入其目录作参考；归档后
				的文件会索引进 OpenViking。服务不可用时自动降级（不注入/不索引），绝不阻塞归档。
				API 密钥只存入 Windows 凭据管理器，绝不写入配置文件。
			</p>
		</section>

		<div class="save-bar">
			{#if toast}
				<span class="toast" class:error={toastError}>{toast}</span>
			{/if}
			<button class="primary" onclick={onSave}>保存设置</button>
		</div>
	{/if}
</div>

<style>
	.settings {
		max-width: 760px;
		margin: 0 auto;
		padding: 16px;
		display: flex;
		flex-direction: column;
		gap: 14px;
	}

	.card {
		background: var(--panel);
		border: 1px solid var(--border);
		border-radius: var(--radius);
		padding: 16px;
	}

	.card h3 {
		font-size: 15px;
	}

	.card .row {
		display: flex;
		gap: 8px;
		align-items: center;
		margin-bottom: 8px;
	}

	.card input[type="text"].grow {
		flex: 1;
		min-width: 0;
	}

	.hint {
		color: var(--muted);
		font-size: 13px;
		margin: 6px 0 0;
	}

	.test-result {
		font-size: 12.5px;
		color: #3fb950;
		word-break: break-all;
	}

	.test-result.error {
		color: var(--danger);
	}

	.label {
		color: var(--muted);
		font-size: 13px;
		min-width: 92px;
	}

	.save-bar {
		position: sticky;
		bottom: 0;
		display: flex;
		justify-content: flex-end;
		align-items: center;
		gap: 12px;
		padding: 10px 0;
	}

	.toast {
		font-size: 14px;
		color: var(--accent);
	}

	.toast.error {
		color: var(--danger);
	}
</style>

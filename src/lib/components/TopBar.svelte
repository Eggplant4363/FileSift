<script lang="ts">
	import { onDestroy, onMount } from "svelte";
	import { app, loadStatus, setView } from "$lib/app-state.svelte";

	const nav = [
		{ id: "library", label: "文件库" },
		{ id: "review", label: "审核队列" },
		{ id: "settings", label: "设置" }
	] as const;

	// 轮询管线状态（轻量计数查询，5 秒一次）。
	let timer: ReturnType<typeof setInterval> | undefined = undefined;
	onMount(() => {
		void loadStatus();
		timer = setInterval(() => void loadStatus(), 5000);
	});
	onDestroy(() => clearInterval(timer));
</script>

<header class="topbar">
	<div class="brand">🗂️ FileSift</div>
	<nav>
		{#each nav as item}
			<button
				class="nav-btn"
				class:active={app.view === item.id}
				onclick={() => setView(item.id)}>{item.label}</button
			>
		{/each}
	</nav>
	<div class="status muted">
		{#if app.config}
			监视收件箱 {app.config.inbox_folders.filter((f) => f.enabled).length} 个 ·
			{#if app.pipelineStatus}
				待处理 {app.pipelineStatus.queued} · 已处理 {app.pipelineStatus.extracted}
				{#if app.pipelineStatus.error > 0}
					· <span class="err-text">错误 {app.pipelineStatus.error}</span>
				{/if}
			{:else}
				管线状态…
			{/if}
			· {app.config.library_root ? "库根已配置" : "⚠ 库根未配置"}
		{:else}
			加载中…
		{/if}
	</div>
</header>

<style>
	.topbar {
		display: flex;
		align-items: center;
		gap: 20px;
		padding: 10px 16px;
		background: var(--panel);
		border-bottom: 1px solid var(--border);
	}

	.brand {
		font-weight: 700;
		font-size: 17px;
	}

	nav {
		display: flex;
		gap: 6px;
	}

	.nav-btn {
		border-color: transparent;
		background: transparent;
	}

	.nav-btn.active {
		background: var(--accent-weak);
		color: var(--accent);
		border-color: transparent;
		font-weight: 600;
	}

	.status {
		margin-left: auto;
		font-size: 13px;
	}

	.err-text {
		color: var(--danger);
	}
</style>
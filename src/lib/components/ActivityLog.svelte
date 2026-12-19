<script lang="ts">
	import { onDestroy, onMount } from "svelte";
	import { listActivity } from "$lib/api";
	import { formatTime, type ActivityEvent } from "$lib/types";

	let events = $state<ActivityEvent[]>([]);
	let error = $state("");
	let loading = $state(false);
	let filter = $state("all");
	let timer: ReturnType<typeof setInterval> | undefined = undefined;

	const shown = $derived(filter === "all" ? events : events.filter((e) => e.level === filter));

	const levelLabel: Record<string, string> = {
		info: "信息",
		ok: "完成",
		warn: "注意",
		error: "错误"
	};

	function withSeconds(ms: number): string {
		return `${formatTime(ms)}:${String(new Date(ms).getSeconds()).padStart(2, "0")}`;
	}

	async function load() {
		loading = true;
		error = "";
		try {
			events = await listActivity(200);
		} catch (e) {
			error = e instanceof Error ? e.message : String(e);
		}
		loading = false;
	}

	onMount(() => {
		void load();
		timer = setInterval(() => void load(), 5000);
	});
	onDestroy(() => clearInterval(timer));
</script>

<div class="activity">
	<div class="head">
		<h2>活动日志</h2>
		<span class="muted note">内存日志（最近 500 条），重启清空；持久审计见「审核队列」页的管线台账。</span>
		<select bind:value={filter} title="按级别过滤">
			<option value="all">全部级别</option>
			<option value="info">信息</option>
			<option value="ok">完成</option>
			<option value="warn">注意</option>
			<option value="error">错误</option>
		</select>
		<button class="ghost" onclick={() => void load()} disabled={loading}>
			{loading ? "加载中…" : "刷新"}
		</button>
	</div>
	{#if error}
		<div class="error-banner small">{error}</div>
	{/if}
	<ul class="log">
		{#each shown as e, i (i)}
			<li class="row">
				<span class="time">{withSeconds(e.ms)}</span>
				<span class="badge lvl-{e.level}">{levelLabel[e.level] ?? e.level}</span>
				<span class="source">{e.source}</span>
				<span class="msg">{e.message}</span>
			</li>
		{:else}
			<li class="muted empty">
				{loading ? "加载中…" : "暂无活动——往收件箱放个文件试试。"}
			</li>
		{/each}
	</ul>
</div>

<style>
	.activity {
		max-width: 960px;
		margin: 24px auto;
		padding: 0 16px;
	}

	.head {
		display: flex;
		align-items: center;
		gap: 12px;
		margin-bottom: 12px;
	}

	.head h2 {
		font-size: 17px;
	}

	.head .note {
		flex: 1;
		font-size: 12.5px;
	}

	.log {
		list-style: none;
		margin: 0;
		padding: 0;
		background: var(--panel);
		border: 1px solid var(--border);
		border-radius: var(--radius);
		overflow: hidden;
		font-size: 13px;
	}

	.row {
		display: flex;
		align-items: baseline;
		gap: 10px;
		padding: 6px 12px;
		border-bottom: 1px solid var(--border);
	}

	.row:last-child {
		border-bottom: none;
	}

	.row:hover {
		background: var(--accent-weak);
	}

	.time {
		color: var(--muted);
		white-space: nowrap;
		font-variant-numeric: tabular-nums;
	}

	.source {
		color: var(--muted);
		min-width: 32px;
		white-space: nowrap;
	}

	.msg {
		flex: 1;
		min-width: 0;
		word-break: break-all;
	}

	.empty {
		text-align: center;
		padding: 28px 12px;
	}

	.badge {
		display: inline-block;
		padding: 0 8px;
		border-radius: 10px;
		font-size: 12px;
		white-space: nowrap;
		background: transparent;
		color: var(--muted);
		border: 1px solid var(--border);
	}

	.badge.lvl-ok {
		color: #3fb950;
		border-color: #3fb950;
	}

	.badge.lvl-warn {
		color: #d29922;
		border-color: #d29922;
	}

	.badge.lvl-error {
		color: var(--danger);
		border-color: var(--danger);
	}
</style>
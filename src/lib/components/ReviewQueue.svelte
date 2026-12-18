<script lang="ts">
	import { onDestroy, onMount } from "svelte";
	import { getRecentRecords } from "$lib/api";
	import { formatSize, formatTime, type LedgerRecord } from "$lib/types";

	let records = $state<LedgerRecord[]>([]);
	let error = $state("");
	let loading = $state(false);
	let timer: ReturnType<typeof setInterval> | undefined = undefined;

	async function load() {
		loading = true;
		error = "";
		try {
			records = await getRecentRecords(50);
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

<div class="review">
	<div class="head">
		<h2>管线台账</h2>
		<span class="muted note"
			>审核队列卡片 UI 在 M4 到来；当前显示最近 50 条处理记录（5 秒自动刷新）。</span
		>
		<button class="ghost" onclick={() => void load()} disabled={loading}>
			{loading ? "加载中…" : "刷新"}
		</button>
	</div>
	{#if error}
		<div class="error-banner small">{error}</div>
	{/if}
	<table class="ledger">
		<thead>
			<tr>
				<th>时间</th>
				<th>文件</th>
				<th>类型</th>
				<th>大小</th>
				<th>状态</th>
				<th>说明</th>
			</tr>
		</thead>
		<tbody>
			{#each records as r (r.id)}
				<tr title={r.source_path}>
					<td class="nowrap">{formatTime(r.created_ms)}</td>
					<td class="fname">{r.source_name}</td>
					<td>{r.kind === "text" ? "文本" : "元数据"}</td>
					<td class="nowrap">{formatSize(r.size)}</td>
					<td>
						<span
							class="badge"
							class:ok={r.status === "extracted"}
							class:err={r.status === "error"}
							>{r.status === "extracted"
								? "已处理"
								: r.status === "error"
									? "出错"
									: "排队"}</span
						>
					</td>
					<td class="muted note">{r.error ?? ""}</td>
				</tr>
			{:else}
				<tr>
					<td colspan="6" class="muted empty-cell">
						{loading ? "加载中…" : "暂无记录——到「设置」添加收件箱，往里面放个文件试试。"}
					</td>
				</tr>
			{/each}
		</tbody>
	</table>
</div>

<style>
	.review {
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

	.ledger {
		width: 100%;
		border-collapse: collapse;
		background: var(--panel);
		border: 1px solid var(--border);
		border-radius: var(--radius);
		overflow: hidden;
		font-size: 13px;
	}

	.ledger th,
	.ledger td {
		padding: 7px 10px;
		text-align: left;
		border-bottom: 1px solid var(--border);
	}

	.ledger th {
		background: var(--panel);
		color: var(--muted);
		font-weight: 600;
	}

	.ledger tbody tr:last-child td {
		border-bottom: none;
	}

	.ledger tbody tr:hover td {
		background: var(--accent-weak);
	}

	.fname {
		max-width: 260px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.nowrap {
		white-space: nowrap;
	}

	.note {
		max-width: 260px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.empty-cell {
		text-align: center;
		padding: 28px 10px;
	}

	.badge {
		display: inline-block;
		padding: 1px 8px;
		border-radius: 10px;
		font-size: 12px;
		background: var(--accent-weak);
		color: var(--accent);
	}

	.badge.ok {
		background: transparent;
		color: var(--muted);
		border: 1px solid var(--border);
	}

	.badge.err {
		background: transparent;
		color: var(--danger);
		border: 1px solid var(--danger);
	}
</style>
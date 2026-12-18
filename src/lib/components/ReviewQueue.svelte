<script lang="ts">
	import { onDestroy, onMount } from "svelte";
	import { approveReview, getRecentRecords, rejectReview, undoArchive } from "$lib/api";
	import { formatSize, formatTime, type LedgerRecord } from "$lib/types";

	let records = $state<LedgerRecord[]>([]);
	let error = $state("");
	let loading = $state(false);
	let busyId = $state<number | null>(null);
	let actionError = $state("");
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

	/** 行操作：采纳 / 留在收件箱 / 撤销（M3 最小交互；卡片 UI 在 M4）。 */
	async function runAction(id: number, action: () => Promise<unknown>) {
		busyId = id;
		actionError = "";
		try {
			await action();
			await load();
		} catch (e) {
			actionError = e instanceof Error ? e.message : String(e);
		} finally {
			busyId = null;
		}
	}

	function statusInfo(r: LedgerRecord): { label: string; cls: string } {
		switch (r.status) {
			case "queued":
				return { label: "排队", cls: "ok" };
			case "extracted":
				return { label: "分类中", cls: "" };
			case "waiting_model":
				return { label: "等模型", cls: "warn" };
			case "review":
				return { label: "待审核", cls: "" };
			case "archived":
				return { label: "已归档", cls: "good" };
			case "undone":
				return { label: "已撤销", cls: "ok" };
			case "kept":
				return { label: "已留下", cls: "ok" };
			case "error":
				return { label: "出错", cls: "err" };
			default:
				return { label: r.status, cls: "" };
		}
	}

	function note(r: LedgerRecord): string {
		if (r.error) return r.error;
		if (r.status === "review")
			return `建议 ${r.category} · 置信度 ${(r.confidence * 100).toFixed(0)}%`;
		if (r.status === "archived") return r.reason;
		return "";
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
			>低置信文件可在此采纳或留下；已归档记录可撤销（卡片 UI 在 M4）。</span
		>
		<button class="ghost" onclick={() => void load()} disabled={loading}>
			{loading ? "加载中…" : "刷新"}
		</button>
	</div>
	{#if error}
		<div class="error-banner small">{error}</div>
	{/if}
	{#if actionError}
		<div class="error-banner small">{actionError}</div>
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
				<th>操作</th>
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
						<span class="badge {statusInfo(r).cls}">{statusInfo(r).label}</span>
					</td>
					<td class="muted note">{note(r)}</td>
					<td class="nowrap actions">
						{#if r.status === "review"}
							<button
								disabled={busyId === r.id}
								onclick={() => void runAction(r.id, () => approveReview(r.id))}
								>采纳</button
							>
							<button
								disabled={busyId === r.id}
								onclick={() => void runAction(r.id, () => rejectReview(r.id))}
								>留下</button
							>
						{:else if r.status === "archived"}
							<button
								disabled={busyId === r.id}
								onclick={() => void runAction(r.id, () => undoArchive(r.id))}
								>撤销</button
							>
						{:else}
							<span class="muted">—</span>
						{/if}
					</td>
				</tr>
			{:else}
				<tr>
					<td colspan="7" class="muted empty-cell">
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

	.badge.good {
		background: transparent;
		color: #3fb950;
		border: 1px solid #3fb950;
	}

	.badge.warn {
		background: transparent;
		color: #d29922;
		border: 1px solid #d29922;
	}

	.actions {
		display: flex;
		gap: 6px;
	}

	.actions button {
		padding: 2px 8px;
		font-size: 12px;
	}
</style>
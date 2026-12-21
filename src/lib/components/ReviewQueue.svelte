<script lang="ts">
	import { onDestroy, onMount } from "svelte";
	import {
		approveReview,
		deleteReview,
		getRecentRecords,
		listReviewQueue,
		rejectReview,
		undoArchive
	} from "$lib/api";
	import { app } from "$lib/app-state.svelte";
	import { flattenCategories, formatSize, formatTime, type LedgerRecord } from "$lib/types";

	/** 审核卡片的编辑草稿（按台账 id 键控；轮询刷新时保留，防止编辑丢失）。 */
	interface Draft {
		category: string;
		newName: string;
		tags: string[];
	}

	let records = $state<LedgerRecord[]>([]); // 台账（下方表格）
	let cards = $state<LedgerRecord[]>([]); // 审核队列（上方卡片）
	let drafts = $state<Record<number, Draft>>({});
	let tagInputs = $state<Record<number, string>>({});
	let error = $state("");
	let actionError = $state("");
	let loading = $state(false);
	let busyId = $state<number | null>(null);
	let timer: ReturnType<typeof setInterval> | undefined = undefined;

	const categoryOptions = $derived(flattenCategories(app.config?.categories ?? []));

	function draftOf(r: LedgerRecord): Draft {
		return (
			drafts[r.id] ?? {
				category: r.category,
				newName: r.new_name ?? "",
				tags: [...r.tags]
			}
		);
	}

	function inboxName(r: LedgerRecord): string {
		const parts = r.inbox_path.split(/[\\/]/).filter(Boolean);
		return parts.length ? parts[parts.length - 1] : r.inbox_path;
	}

	async function load() {
		loading = true;
		error = "";
		try {
			const [ledger, review] = await Promise.all([getRecentRecords(50), listReviewQueue(50)]);
			records = ledger;
			cards = review;
			// 初始化/清理草稿与标签输入（按 id 键控；仍排队的保留，防止轮询冲掉编辑）。
			const alive = new Set(review.map((r) => r.id));
			for (const r of review) {
				if (!drafts[r.id]) {
					drafts[r.id] = {
						category: r.category,
						newName: r.new_name ?? "",
						tags: [...r.tags]
					};
				}
				if (tagInputs[r.id] === undefined) tagInputs[r.id] = "";
			}
			for (const key of Object.keys(drafts)) {
				if (!alive.has(Number(key))) {
					delete drafts[Number(key)];
					delete tagInputs[Number(key)];
				}
			}
		} catch (e) {
			error = e instanceof Error ? e.message : String(e);
		}
		loading = false;
	}

	async function runAction(id: number, action: () => Promise<unknown>) {
		busyId = id;
		actionError = "";
		try {
			await action();
			delete drafts[id];
			delete tagInputs[id];
			await load();
		} catch (e) {
			actionError = e instanceof Error ? e.message : String(e);
		} finally {
			busyId = null;
		}
	}

	/** 采纳一张卡片：按编辑草稿的当前值归档（空名称 = 保留原名）。 */
	async function approveCard(r: LedgerRecord) {
		if (busyId !== null) return;
		const d = draftOf(r);
		await runAction(r.id, () =>
			approveReview(r.id, d.category || undefined, d.newName.trim() || undefined, d.tags)
		);
	}

	async function keepCard(r: LedgerRecord) {
		if (busyId !== null) return;
		await runAction(r.id, () => rejectReview(r.id));
	}

	/** 删除卡片：收件箱文件移入回收站（二次确认），台账标记已删除。 */
	async function deleteCard(r: LedgerRecord) {
		if (busyId !== null) return;
		if (!confirm(`确定删除「${r.source_name}」？文件将移入回收站，可从回收站恢复。`)) return;
		await runAction(r.id, () => deleteReview(r.id));
	}

	/** 批量采纳：队列中全部卡片按建议值一键归档（可在台账中逐条撤销）。 */
	async function approveAll() {
		if (busyId !== null || cards.length === 0) return;
		busyId = -1;
		actionError = "";
		try {
			for (const r of [...cards]) {
				await approveReview(r.id);
				delete drafts[r.id];
				delete tagInputs[r.id];
			}
		} catch (e) {
			actionError = e instanceof Error ? e.message : String(e);
		} finally {
			busyId = null;
			await load();
		}
	}

	function resetDraft(r: LedgerRecord) {
		drafts[r.id] = { category: r.category, newName: r.new_name ?? "", tags: [...r.tags] };
		tagInputs[r.id] = "";
	}

	function addTag(r: LedgerRecord) {
		const d = draftOf(r);
		const t = (tagInputs[r.id] ?? "").trim();
		if (t && !d.tags.includes(t) && d.tags.length < 8) d.tags.push(t);
		tagInputs[r.id] = "";
	}

	function removeTag(r: LedgerRecord, tag: string) {
		draftOf(r).tags = draftOf(r).tags.filter((t) => t !== tag);
	}

	// 键盘驱动（DESIGN 5.2）：Enter 采纳当前卡片（队列第一张），Esc 留在收件箱。
	// Delete 删除当前卡片（移入回收站）；标签输入框内 Enter = 添加标签；
	// 其他输入框内 Esc = 取消焦点、Delete 不触发删除。
	function onKeydown(e: KeyboardEvent) {
		if (app.view !== "review" || cards.length === 0 || busyId !== null) return;
		const target = e.target as HTMLElement | null;
		const current = cards[0];
		if (e.key === "Enter") {
			if (target instanceof HTMLInputElement && target.dataset.role === "tag") return;
			e.preventDefault();
			void approveCard(current);
		} else if (e.key === "Escape") {
			if (target instanceof HTMLInputElement || target instanceof HTMLSelectElement) {
				target.blur();
				return;
			}
			e.preventDefault();
			void keepCard(current);
		} else if (e.key === "Delete") {
			if (
				target instanceof HTMLInputElement ||
				target instanceof HTMLTextAreaElement ||
				target instanceof HTMLSelectElement
			) {
				return;
			}
			e.preventDefault();
			void deleteCard(current);
		}
	}

	// ---- 台账表格（下方）：状态徽章与说明 ----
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
			case "deleted":
				return { label: "已删除", cls: "ok" };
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
		document.addEventListener("keydown", onKeydown);
	});
	onDestroy(() => {
		clearInterval(timer);
		document.removeEventListener("keydown", onKeydown);
	});
</script>

<div class="review">
	<div class="head">
		<h2>审核队列</h2>
		<span class="muted note">Enter 采纳 · Esc 留在收件箱 · 修改字段后回车即按修改值采纳</span>
		{#if cards.length > 0}
			<button class="ghost" disabled={busyId !== null} onclick={approveAll}>
				全部采纳（{cards.length}）
			</button>
		{/if}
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

	{#if cards.length === 0}
		<div class="card empty muted">
			{loading ? "加载中…" : "审核队列为空——低置信度的文件会出现在这里，高置信文件自动归档。"}
		</div>
	{:else}
		{#each cards as r, i (r.id)}
			{@const d = draftOf(r)}
			<div class="card review-card" class:current={i === 0}>
				<div class="card-top">
					<span class="fname" title={r.source_path}>{r.source_name}</span>
					<span class="muted">来自 {inboxName(r)}</span>
					<span
						class="conf"
						class:low={app.config ? r.confidence < app.config.model.auto_threshold : false}
						>置信度 {(r.confidence * 100).toFixed(0)}% ⚠ 需确认</span
					>
				</div>
				{#if r.excerpt}
					<p class="excerpt muted">{r.excerpt.slice(0, 160)}{r.excerpt.length > 160 ? "…" : ""}</p>
				{:else}
					<p class="excerpt muted">无文本摘要（元数据提取）</p>
				{/if}
				<div class="edit-row">
					<label class="label" for="cat-{r.id}">建议分类</label>
					<input
						id="cat-{r.id}"
						type="text"
						class="grow"
						list="cat-options-{r.id}"
						bind:value={d.category}
						placeholder="类目路径（可输入新类目）"
					/>
					<datalist id="cat-options-{r.id}">
						{#each categoryOptions as opt}
							<option value={opt}></option>
						{/each}
					</datalist>
					{#if !categoryOptions.includes(d.category)}
						<span class="new-cat">采纳后新建类目</span>
					{/if}
					<label class="label" for="name-{r.id}">建议名称</label>
					<input
						id="name-{r.id}"
						type="text"
						class="grow"
						bind:value={d.newName}
						placeholder="保留原名：{r.source_name}"
					/>
				</div>
				<div class="edit-row">
					<span class="label">标签</span>
					<div class="tags">
						{#each d.tags as t}
							<span class="tag">
								{t}
								<button class="tag-x" title="移除标签" onclick={() => removeTag(r, t)}>×</button>
							</span>
						{/each}
						<input
							type="text"
							data-role="tag"
							bind:value={tagInputs[r.id]}
							placeholder="添加标签"
							onkeydown={(e) => {
								if (e.key === "Enter") {
									e.preventDefault();
									e.stopPropagation();
									addTag(r);
								}
							}}
						/>
					</div>
					<button class="ghost" onclick={() => resetDraft(r)}>重置</button>
				</div>
				<p class="reason muted">理由：{r.reason || "—"}</p>
				<div class="card-actions">
					<button class="primary" disabled={busyId !== null} onclick={() => void approveCard(r)}>
						✓ 采纳 Enter
					</button>
					<button class="ghost" disabled={busyId !== null} onclick={() => void keepCard(r)}>
						✗ 留在收件箱 Esc
					</button>
					<button class="ghost danger" disabled={busyId !== null} onclick={() => void deleteCard(r)}>
						🗑 删除 Del
					</button>
				</div>
			</div>
		{/each}
	{/if}

	<h2 class="ledger-title">管线台账</h2>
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
						{#if r.status === "archived"}
							<button disabled={busyId !== null} onclick={() => void runAction(r.id, () => undoArchive(r.id))}>
								撤销
							</button>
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

	.card {
		background: var(--panel);
		border: 1px solid var(--border);
		border-radius: var(--radius);
		padding: 14px 16px;
		margin-bottom: 12px;
	}

	.card.empty {
		text-align: center;
		padding: 28px 16px;
	}

	.review-card.current {
		border-color: var(--accent);
		box-shadow: 0 0 0 1px var(--accent);
	}

	.card-top {
		display: flex;
		align-items: baseline;
		gap: 10px;
		margin-bottom: 6px;
	}

	.fname {
		font-size: 15px;
		font-weight: 600;
		max-width: 320px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.conf {
		margin-left: auto;
		font-size: 12.5px;
		color: var(--muted);
		white-space: nowrap;
	}

	.conf.low {
		color: #d29922;
	}

	.excerpt {
		font-size: 13px;
		margin: 0 0 8px;
		display: -webkit-box;
		-webkit-line-clamp: 3;
		line-clamp: 3;
		-webkit-box-orient: vertical;
		overflow: hidden;
	}

	.edit-row {
		display: flex;
		align-items: center;
		gap: 8px;
		margin-bottom: 8px;
	}

	.edit-row .label {
		color: var(--muted);
		font-size: 13px;
		min-width: 64px;
		white-space: nowrap;
	}

	.edit-row input[type="text"].grow {
		flex: 1;
		min-width: 0;
	}

	.tags {
		display: flex;
		flex-wrap: wrap;
		align-items: center;
		gap: 6px;
		flex: 1;
	}

	.tag {
		display: inline-flex;
		align-items: center;
		gap: 4px;
		background: var(--accent-weak);
		color: var(--accent);
		border-radius: 10px;
		padding: 1px 8px;
		font-size: 12.5px;
	}

	.tag-x {
		border: none;
		background: transparent;
		color: var(--accent);
		padding: 0 2px;
		font-size: 13px;
		line-height: 1;
	}

	.tags input[type="text"] {
		width: 110px;
	}

	.reason {
		font-size: 13px;
		margin: 4px 0 10px;
	}

	.new-cat {
		color: #d29922;
		font-size: 12px;
		white-space: nowrap;
	}

	.card-actions {
		display: flex;
		gap: 10px;
	}

	.card-actions .danger {
		color: #f14c4c;
	}

	.ledger-title {
		font-size: 16px;
		margin: 20px 0 10px;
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

	.ledger .fname {
		max-width: 220px;
		font-weight: 400;
		font-size: 13px;
	}

	.nowrap {
		white-space: nowrap;
	}

	.note {
		max-width: 240px;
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

	.actions button {
		padding: 2px 8px;
		font-size: 12px;
	}
</style>

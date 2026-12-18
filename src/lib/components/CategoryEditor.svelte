<script lang="ts">
	import type { Category } from "$lib/types";
	import CategoryEditor from "./CategoryEditor.svelte";

	let { categories }: { categories: Category[] } = $props();
</script>

<ul class="cat-editor">
	{#each categories as cat, i}
		<li>
			<div class="row">
				<input type="text" bind:value={cat.name} placeholder="类目名称" />
				<button
					class="ghost"
					onclick={() => cat.children.push({ name: "新类目", children: [] })}
					>＋ 子级</button
				>
				<button class="ghost danger" onclick={() => categories.splice(i, 1)}>删除</button>
			</div>
			{#if cat.children.length}
				<div class="kids">
					<CategoryEditor categories={cat.children} />
				</div>
			{/if}
		</li>
	{/each}
</ul>
<button class="ghost" onclick={() => categories.push({ name: "新类目", children: [] })}
	>＋ 添加类目</button
>

<style>
	.cat-editor {
		list-style: none;
		margin: 0 0 8px;
		padding: 0;
	}

	.cat-editor .row {
		display: flex;
		gap: 6px;
		margin-bottom: 6px;
		align-items: center;
	}

	.cat-editor .row input {
		flex: 1;
		min-width: 0;
	}

	.cat-editor .kids {
		margin-left: 24px;
	}
</style>
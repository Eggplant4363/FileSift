<script lang="ts">
	import type { Category } from "$lib/types";
	import CategoryTree from "./CategoryTree.svelte";

	let {
		categories,
		parentPath = [],
		active = [],
		onSelect
	}: {
		categories: Category[];
		parentPath?: string[];
		active?: string[];
		onSelect: (path: string[]) => void;
	} = $props();

	let expanded = $state<string[]>([]);

	function toggle(key: string) {
		expanded = expanded.includes(key)
			? expanded.filter((k) => k !== key)
			: [...expanded, key];
	}

	function isActive(path: string[]) {
		return path.length === active.length && path.every((s, i) => s === active[i]);
	}
</script>

<ul class="tree">
	{#each categories as cat (cat.name)}
		{@const path = [...parentPath, cat.name]}
		{@const key = path.join("\\")}
		{@const hasKids = cat.children.length > 0}
		<li>
			<div class="node" class:active={isActive(path)}>
				{#if hasKids}
					<button
						class="chev"
						onclick={(e) => {
							e.stopPropagation();
							toggle(key);
						}}>{expanded.includes(key) ? "▾" : "▸"}</button
					>
				{:else}
					<span class="chev-space"></span>
				{/if}
				<button class="node-label" onclick={() => onSelect(path)} title={path.join("\\")}
					>{cat.name}</button
				>
			</div>
			{#if hasKids && expanded.includes(key)}
				<CategoryTree {categories} parentPath={path} {active} {onSelect} />
			{/if}
		</li>
	{/each}
</ul>

<style>
	.tree {
		list-style: none;
		margin: 0;
		padding: 0;
	}

	.node {
		display: flex;
		align-items: center;
		border-radius: 6px;
	}

	.node.active {
		background: var(--accent-weak);
	}

	.chev {
		border: none;
		background: transparent;
		padding: 2px 4px;
		width: 22px;
	}

	.chev:hover {
		border: none;
	}

	.chev-space {
		width: 22px;
		display: inline-block;
	}

	.node-label {
		border: none;
		background: transparent;
		text-align: left;
		flex: 1;
		min-width: 0;
		padding: 5px 6px;
		overflow: hidden;
		text-overflow: ellipsis;
		white-space: nowrap;
	}

	.node-label:hover {
		border: none;
	}
</style>
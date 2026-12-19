<script lang="ts">
	import { onMount } from "svelte";
	import TopBar from "$lib/components/TopBar.svelte";
	import LibraryView from "$lib/components/LibraryView.svelte";
	import ReviewQueue from "$lib/components/ReviewQueue.svelte";
	import ActivityLog from "$lib/components/ActivityLog.svelte";
	import SettingsView from "$lib/components/SettingsView.svelte";
	import { app, loadConfig } from "$lib/app-state.svelte";

	onMount(loadConfig);
</script>

<div class="shell">
	<TopBar />
	{#if app.configError}
		<div class="error-banner">配置加载失败：{app.configError}</div>
	{/if}
	<main class="content">
		{#if app.view === "library"}
			<LibraryView />
		{:else if app.view === "review"}
			<ReviewQueue />
		{:else if app.view === "log"}
			<ActivityLog />
		{:else}
			<SettingsView />
		{/if}
	</main>
</div>

<style>
	.shell {
		display: flex;
		flex-direction: column;
		height: 100vh;
	}

	.content {
		flex: 1;
		min-height: 0;
		overflow: auto;
	}
</style>

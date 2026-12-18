// 全局应用状态（Svelte 5 runes 模块）。
// 用单一 $state 对象承载全局状态，避免对导出常量重新赋值。
import { getConfig, getPipelineStatus } from "./api";
import type { AppConfig, PipelineStatus } from "./types";

export type View = "library" | "review" | "settings";

export interface AppState {
	config: AppConfig | null;
	configError: string | null;
	view: View;
	pipelineStatus: PipelineStatus | null;
}

export const app = $state<AppState>({
	config: null,
	configError: null,
	view: "library",
	pipelineStatus: null
});

export function setView(v: View) {
	app.view = v;
}

export function setConfig(cfg: AppConfig | null) {
	app.config = cfg;
}

export async function loadConfig() {
	try {
		app.config = await getConfig();
		app.configError = null;
	} catch (e) {
		app.configError = e instanceof Error ? e.message : String(e);
	}
}

/// 轮询管线统计：失败时保留旧值并记录日志（状态栏不打断操作）。
export async function loadStatus() {
	try {
		app.pipelineStatus = await getPipelineStatus();
	} catch (e) {
		console.warn("获取管线状态失败:", e);
	}
}
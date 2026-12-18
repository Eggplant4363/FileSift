// 全局应用状态（Svelte 5 runes 模块）。
// 用单个 $state 对象承载全局状态，避免对导出 const 重新赋值。
import { getConfig } from "./api";
import type { AppConfig } from "./types";

export type View = "library" | "review" | "settings";

export interface AppState {
	config: AppConfig | null;
	configError: string | null;
	view: View;
}

export const app = $state<AppState>({
	config: null,
	configError: null,
	view: "library"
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
import { beforeEach, describe, expect, it, vi } from "vitest";

// mock api 模块，验证全局状态的读写逻辑。
const { getConfigSpy, getPipelineStatusSpy } = vi.hoisted(() => ({
	getConfigSpy: vi.fn(),
	getPipelineStatusSpy: vi.fn()
}));

vi.mock("./api", () => ({
	getConfig: getConfigSpy,
	getPipelineStatus: getPipelineStatusSpy
}));

import { app, loadConfig, loadStatus, setConfig, setView } from "./app-state.svelte";
import type { AppConfig, PipelineStatus } from "./types";

function fakeConfig(): AppConfig {
	return {
		library_root: "D:\\FileSift库",
		inbox_folders: [],
		categories: [],
		model: { endpoint: "http://127.0.0.1:8080", auto_threshold: 0.85, max_batch: 5 },
		openviking: { base_url: "http://10.10.1.8:1933" }
	};
}

function fakeStatus(): PipelineStatus {
	return { queued: 2, extracted: 5, error: 1, total: 8 };
}

describe("app-state 全局状态", () => {
	beforeEach(() => {
		getConfigSpy.mockReset();
		getPipelineStatusSpy.mockReset();
		setConfig(null);
		app.configError = null;
		app.pipelineStatus = null;
		setView("library");
	});

	it("初始状态：无配置、库视图、无错误、无管线状态", () => {
		expect(app.config).toBe(null);
		expect(app.configError).toBe(null);
		expect(app.pipelineStatus).toBe(null);
		expect(app.view).toBe("library");
	});

	it("loadConfig 成功时写入配置并清除错误", async () => {
		const cfg = fakeConfig();
		getConfigSpy.mockResolvedValue(cfg);
		await loadConfig();
		expect(getConfigSpy).toHaveBeenCalledOnce();
		expect(app.config).toBe(cfg);
		expect(app.configError).toBe(null);
	});

	it("loadConfig 失败时记录 Error 的 message", async () => {
		getConfigSpy.mockRejectedValue(new Error("配置加载失败"));
		await loadConfig();
		expect(app.configError).toBe("配置加载失败");
		expect(app.config).toBe(null);
	});

	it("loadConfig 失败时非 Error 值转字符串", async () => {
		getConfigSpy.mockRejectedValue("boom");
		await loadConfig();
		expect(app.configError).toBe("boom");
	});

	it("loadStatus 成功时写入管线状态", async () => {
		const status = fakeStatus();
		getPipelineStatusSpy.mockResolvedValue(status);
		await loadStatus();
		expect(app.pipelineStatus).toEqual(status);
	});

	it("loadStatus 失败时保留旧值且不抛出", async () => {
		const old = fakeStatus();
		app.pipelineStatus = old;
		getPipelineStatusSpy.mockRejectedValue(new Error("网络错误"));
		await loadStatus();
		expect(app.pipelineStatus).toEqual(old);
	});

	it("setView / setConfig 更新对应状态", () => {
		setView("settings");
		expect(app.view).toBe("settings");
		const cfg = fakeConfig();
		setConfig(cfg);
		expect(app.config).toBe(cfg);
	});
});
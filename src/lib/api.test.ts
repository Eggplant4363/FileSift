import { beforeEach, describe, expect, it, vi } from "vitest";

// 模拟 Tauri 的 invoke，验证命令名与参数封装正确。
const { invokeSpy } = vi.hoisted(() => ({ invokeSpy: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeSpy }));

import {
	getConfig,
	getPipelineStatus,
	getRecentRecords,
	listFolder,
	readTextPreview,
	saveConfig
} from "./api";
import type { AppConfig } from "./types";

function fakeConfig(): AppConfig {
	return {
		library_root: "D:\\FileSift库",
		inbox_folders: [],
		categories: [],
		model: { endpoint: "http://127.0.0.1:8080", auto_threshold: 0.85, max_batch: 5 },
		openviking: { base_url: "http://10.10.1.8:1933" }
	};
}

describe("api 命令封装", () => {
	beforeEach(() => {
		invokeSpy.mockReset();
	});

	it("getConfig 调用 get_config 并返回结果", async () => {
		const cfg = fakeConfig();
		invokeSpy.mockResolvedValue(cfg);
		const result = await getConfig();
		expect(invokeSpy).toHaveBeenCalledWith("get_config");
		expect(result).toBe(cfg);
	});

	it("saveConfig 以 config 参数调用 save_config", async () => {
		const cfg = fakeConfig();
		await saveConfig(cfg);
		expect(invokeSpy).toHaveBeenCalledWith("save_config", { config: cfg });
	});

	it("listFolder 以 path 参数调用 list_folder", async () => {
		invokeSpy.mockResolvedValue([]);
		await listFolder("D:\\FileSift库");
		expect(invokeSpy).toHaveBeenCalledWith("list_folder", { path: "D:\\FileSift库" });
	});

	it("readTextPreview 默认 maxChars 为 2000", async () => {
		invokeSpy.mockResolvedValue("内容");
		const out = await readTextPreview("D:\\a.txt");
		expect(out).toBe("内容");
		expect(invokeSpy).toHaveBeenCalledWith("read_text_preview", {
			path: "D:\\a.txt",
			maxChars: 2000
		});
	});

	it("readTextPreview 透传自定义 maxChars", async () => {
		invokeSpy.mockResolvedValue("");
		await readTextPreview("D:\\a.txt", 50);
		expect(invokeSpy).toHaveBeenLastCalledWith("read_text_preview", {
			path: "D:\\a.txt",
			maxChars: 50
		});
	});

	it("getPipelineStatus 调用 pipeline_status", async () => {
		invokeSpy.mockResolvedValue({ queued: 0, extracted: 0, error: 0, total: 0 });
		const s = await getPipelineStatus();
		expect(invokeSpy).toHaveBeenCalledWith("pipeline_status");
		expect(s.extracted).toBe(0);
	});

	it("getRecentRecords 默认 limit 50 并可透传", async () => {
		invokeSpy.mockResolvedValue([]);
		await getRecentRecords();
		expect(invokeSpy).toHaveBeenCalledWith("recent_records", { limit: 50 });
		await getRecentRecords(10);
		expect(invokeSpy).toHaveBeenLastCalledWith("recent_records", { limit: 10 });
	});
});
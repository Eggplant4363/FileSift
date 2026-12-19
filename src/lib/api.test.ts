import { beforeEach, describe, expect, it, vi } from "vitest";

// 模拟 Tauri 的 invoke，验证命令名与参数封装正确。
const { invokeSpy } = vi.hoisted(() => ({ invokeSpy: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({ invoke: invokeSpy }));

import {
	approveReview,
	checkModel,
	getConfig,
	getPipelineStatus,
	getRecentRecords,
	getApiKey,
	getOpenVikingApiKey,
	libindexCancel,
	libindexStart,
	libindexStatus,
	listFolder,
	listReviewQueue,
	listActivity,
	readTextPreview,
	rejectReview,
	saveConfig,
	testModel,
	testOpenViking,
	undoArchive
} from "./api";
import type { AppConfig } from "./types";

function fakeConfig(): AppConfig {
	return {
		library_root: "D:\\FileSift库",
		inbox_folders: [],
		categories: [],
		model: {
			endpoint: "http://127.0.0.1:8080",
			model: "Qwen4-35B-A3B",
			auto_threshold: 0.85,
			max_batch: 5,
			auto_create_categories: true
		},
		openviking: { base_url: "http://10.10.1.8:1933", assist_classification: true },
		scan_existing: false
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
		invokeSpy.mockResolvedValue({
			queued: 0,
			extracted: 0,
			waiting_model: 0,
			review: 0,
			archived: 0,
			undone: 0,
			error: 0,
			total: 0
		});
		const s = await getPipelineStatus();
		expect(invokeSpy).toHaveBeenCalledWith("pipeline_status");
		expect(s.archived).toBe(0);
	});

	it("getRecentRecords 默认 limit 50 并可透传", async () => {
		invokeSpy.mockResolvedValue([]);
		await getRecentRecords();
		expect(invokeSpy).toHaveBeenCalledWith("recent_records", { limit: 50 });
		await getRecentRecords(10);
		expect(invokeSpy).toHaveBeenLastCalledWith("recent_records", { limit: 10 });
	});

	it("listReviewQueue 默认 limit 50 并可透传", async () => {
		invokeSpy.mockResolvedValue([]);
		await listReviewQueue();
		expect(invokeSpy).toHaveBeenCalledWith("list_review_queue", { limit: 50 });
		await listReviewQueue(5);
		expect(invokeSpy).toHaveBeenLastCalledWith("list_review_queue", { limit: 5 });
	});

	it("approveReview 透传 id 与可选覆写参数（含标签）", async () => {
		invokeSpy.mockResolvedValue("D:\\库\\10-项目\\a.txt");
		const dest = await approveReview(3, "10-项目/Basalt", "a.txt", ["甲", "乙"]);
		expect(dest).toBe("D:\\库\\10-项目\\a.txt");
		expect(invokeSpy).toHaveBeenCalledWith("approve_review", {
			id: 3,
			category: "10-项目/Basalt",
			newName: "a.txt",
			tags: ["甲", "乙"]
		});
		await approveReview(4);
		expect(invokeSpy).toHaveBeenLastCalledWith("approve_review", {
			id: 4,
			category: undefined,
			newName: undefined,
			tags: undefined
		});
	});

	it("rejectReview 调用 reject_review", async () => {
		invokeSpy.mockResolvedValue(undefined);
		await rejectReview(7);
		expect(invokeSpy).toHaveBeenCalledWith("reject_review", { id: 7 });
	});

	it("undoArchive 调用 undo_archive 并返回恢复路径", async () => {
		invokeSpy.mockResolvedValue("D:\\inbox\\a.txt");
		const restored = await undoArchive(9);
		expect(restored).toBe("D:\\inbox\\a.txt");
		expect(invokeSpy).toHaveBeenCalledWith("undo_archive", { id: 9 });
	});

	it("checkModel 调用 check_model 返回布尔", async () => {
		invokeSpy.mockResolvedValue(true);
		const online = await checkModel();
		expect(online).toBe(true);
		expect(invokeSpy).toHaveBeenCalledWith("check_model");
	});

	it("listActivity 默认 limit 200 并可透传", async () => {
		invokeSpy.mockResolvedValue([]);
		await listActivity();
		expect(invokeSpy).toHaveBeenCalledWith("list_activity", { limit: 200 });
		await listActivity(10);
		expect(invokeSpy).toHaveBeenLastCalledWith("list_activity", { limit: 10 });
	});

	it("getApiKey 调用 get_api_key 返回密钥字符串", async () => {
		invokeSpy.mockResolvedValue("sk-test-123");
		const key = await getApiKey();
		expect(key).toBe("sk-test-123");
		expect(invokeSpy).toHaveBeenCalledWith("get_api_key");
	});

	it("testModel 透传草稿值并返回测试结果", async () => {
		invokeSpy.mockResolvedValue({ latency_ms: 123, preview: "收到" });
		const r = await testModel("http://x", "m", "k");
		expect(r).toEqual({ latency_ms: 123, preview: "收到" });
		expect(invokeSpy).toHaveBeenCalledWith("test_model", {
			endpoint: "http://x",
			model: "m",
			apiKey: "k"
		});
	});

	it("getOpenVikingApiKey 调用 get_openviking_api_key", async () => {
		invokeSpy.mockResolvedValue("ov-key-456");
		const key = await getOpenVikingApiKey();
		expect(key).toBe("ov-key-456");
		expect(invokeSpy).toHaveBeenCalledWith("get_openviking_api_key");
	});

	it("testOpenViking 透传地址与密钥", async () => {
		invokeSpy.mockResolvedValue({
			latency_ms: 45,
			preview: "服务在线，API 密钥有效"
		});
		const r = await testOpenViking("http://ov:1933", "ov-key-456");
		expect(r.preview).toBe("服务在线，API 密钥有效");
		expect(invokeSpy).toHaveBeenCalledWith("test_openviking", {
			baseUrl: "http://ov:1933",
			apiKey: "ov-key-456"
		});
	});

	it("libindexStart 调用 libindex_start", async () => {
		const st = {
			running: true,
			total: 0,
			indexed: 0,
			skipped: 0,
			failed: 0,
			current: "",
			ledgerTotal: 0
		};
		invokeSpy.mockResolvedValue(st);
		const result = await libindexStart();
		expect(invokeSpy).toHaveBeenCalledWith("libindex_start");
		expect(result).toBe(st);
	});

	it("libindexCancel 调用 libindex_cancel", async () => {
		invokeSpy.mockResolvedValue({
			running: false,
			total: 0,
			indexed: 0,
			skipped: 0,
			failed: 0,
			current: "",
			ledgerTotal: 0
		});
		await libindexCancel();
		expect(invokeSpy).toHaveBeenCalledWith("libindex_cancel");
	});

	it("libindexStatus 调用 libindex_status", async () => {
		invokeSpy.mockResolvedValue({
			running: false,
			total: 0,
			indexed: 0,
			skipped: 0,
			failed: 0,
			current: "",
			ledgerTotal: 3
		});
		const result = await libindexStatus();
		expect(invokeSpy).toHaveBeenCalledWith("libindex_status");
		expect(result.ledgerTotal).toBe(3);
	});
});

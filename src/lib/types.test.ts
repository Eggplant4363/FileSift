import { describe, expect, it } from "vitest";
import { flattenCategories, formatSize, formatTime, joinLibraryPath, type Category } from "./types";

describe("formatSize", () => {
	it("小于 1KB 显示字节", () => {
		expect(formatSize(0)).toBe("0 B");
		expect(formatSize(512)).toBe("512 B");
		expect(formatSize(1023)).toBe("1023 B");
	});

	it("KB / MB 保留一位小数", () => {
		expect(formatSize(1024)).toBe("1.0 KB");
		expect(formatSize(2048)).toBe("2.0 KB");
		expect(formatSize(5 * 1024 * 1024)).toBe("5.0 MB");
	});

	it("GB 保留两位小数", () => {
		expect(formatSize(1024 ** 3)).toBe("1.00 GB");
		expect(formatSize(3 * 1024 ** 3)).toBe("3.00 GB");
	});
});

describe("formatTime", () => {
	it("0 显示占位符", () => {
		expect(formatTime(0)).toBe("—");
	});

	it("格式化为本地日期时间（月日时分补零）", () => {
		const ms = new Date(2026, 11, 5, 9, 7).getTime();
		expect(formatTime(ms)).toBe("2026-12-05 09:07");
	});
});

describe("joinLibraryPath", () => {
	it("拼接库根与相对路径", () => {
		expect(joinLibraryPath("D:\\FileSift库", ["10-项目", "Basalt"])).toBe(
			"D:\\FileSift库\\10-项目\\Basalt"
		);
	});

	it("去掉库根尾部分隔符，避免双反斜杠", () => {
		expect(joinLibraryPath("D:\\FileSift库\\", ["A"])).toBe("D:\\FileSift库\\A");
		expect(joinLibraryPath("D:\\FileSift库\\\\", ["A"])).toBe("D:\\FileSift库\\A");
		expect(joinLibraryPath("D:/FileSift库/", ["A"])).toBe("D:\\FileSift库\\A");
	});

	it("盘符根目录拼接", () => {
		expect(joinLibraryPath("D:\\", ["A"])).toBe("D:\\A");
	});

	it("无子路径时返回库根本身", () => {
		expect(joinLibraryPath("D:\\FileSift库", [])).toBe("D:\\FileSift库");
	});
});

describe("flattenCategories", () => {
	const tree: Category[] = [
		{ name: "10-项目", children: [{ name: "Basalt", children: [] }] },
		{ name: "20-知识", children: [] },
		{ name: "90-归档", children: [{ name: "2026", children: [] }] }
	];

	it("扁平化为全部路径（含中间层级，先序遍历）", () => {
		expect(flattenCategories(tree)).toEqual([
			"10-项目",
			"10-项目/Basalt",
			"20-知识",
			"90-归档",
			"90-归档/2026"
		]);
	});

	it("空类目树返回空列表", () => {
		expect(flattenCategories([])).toEqual([]);
	});
});

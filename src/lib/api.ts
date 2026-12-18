// 前端调用 Rust 命令的统一封装。
import { invoke } from "@tauri-apps/api/core";
import type { AppConfig, FileEntry, LedgerRecord, PipelineStatus } from "./types";

export function getConfig(): Promise<AppConfig> {
	return invoke<AppConfig>("get_config");
}

export function saveConfig(config: AppConfig): Promise<void> {
	return invoke<void>("save_config", { config });
}

export function listFolder(path: string): Promise<FileEntry[]> {
	return invoke<FileEntry[]>("list_folder", { path });
}

export function readTextPreview(path: string, maxChars = 2000): Promise<string> {
	return invoke<string>("read_text_preview", { path, maxChars });
}

export function getPipelineStatus(): Promise<PipelineStatus> {
	return invoke<PipelineStatus>("pipeline_status");
}

export function getRecentRecords(limit = 50): Promise<LedgerRecord[]> {
	return invoke<LedgerRecord[]>("recent_records", { limit });
}
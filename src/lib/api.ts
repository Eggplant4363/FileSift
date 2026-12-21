// 前端调用 Rust 命令的统一封装。
import { invoke } from "@tauri-apps/api/core";
import type {
	ActivityEvent,
	AppConfig,
	FileEntry,
	LedgerRecord,
	LibraryIndexStatus,
	ModelTestResult,
	PipelineStatus
} from "./types";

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

export function listReviewQueue(limit = 50): Promise<LedgerRecord[]> {
	return invoke<LedgerRecord[]>("list_review_queue", { limit });
}

/** 采纳审核建议：按台账建议归档，可覆写类目、文件名与标签。返回归档路径。 */
export function approveReview(
	id: number,
	category?: string,
	newName?: string,
	tags?: string[]
): Promise<string> {
	return invoke<string>("approve_review", { id, category, newName, tags });
}

/** 留在收件箱：不移动文件。 */
export function rejectReview(id: number): Promise<void> {
	return invoke<void>("reject_review", { id });
}

/** 删除文件（审核队列）：收件箱文件移入回收站，台账标记已删除。 */
export function deleteReview(id: number): Promise<void> {
	return invoke<void>("delete_review", { id });
}

/** 撤销归档：把文件移回原路径。返回恢复后的路径。 */
export function undoArchive(id: number): Promise<string> {
	return invoke<string>("undo_archive", { id });
}

/** 探测本地模型是否在线。 */
export function checkModel(): Promise<boolean> {
	return invoke<boolean>("check_model");
}

/** 读取 API 密钥（Windows 凭据管理器；配置文件不含密钥）。 */
export function getApiKey(): Promise<string> {
	return invoke<string>("get_api_key");
}

/** 测试模型连接：发一个小补全请求，返回延迟与回复预览。 */
export function testModel(
	endpoint: string,
	model: string,
	apiKey: string
): Promise<ModelTestResult> {
	return invoke<ModelTestResult>("test_model", { endpoint, model, apiKey });
}

/** 读取 OpenViking API 密钥（Windows 凭据管理器；配置文件不含密钥）。 */
export function getOpenVikingApiKey(): Promise<string> {
	return invoke<string>("get_openviking_api_key");
}

/** 测试 OpenViking 服务连通性：健康检查 + 可选密钥校验。 */
export function testOpenViking(baseUrl: string, apiKey: string): Promise<ModelTestResult> {
	return invoke<ModelTestResult>("test_openviking", { baseUrl, apiKey });
}

/** 启动全库索引（把库根下已有文件索引进 OpenViking 作经验来源；后台执行）。 */
export function libindexStart(): Promise<LibraryIndexStatus> {
	return invoke<LibraryIndexStatus>("libindex_start");
}

/** 请求取消全库索引（文件之间检查；重跑断点续传）。 */
export function libindexCancel(): Promise<LibraryIndexStatus> {
	return invoke<LibraryIndexStatus>("libindex_cancel");
}

/** 轮询全库索引状态。 */
export function libindexStatus(): Promise<LibraryIndexStatus> {
	return invoke<LibraryIndexStatus>("libindex_status");
}

/** 活动日志（最新在前）。 */
export function listActivity(limit = 200): Promise<ActivityEvent[]> {
	return invoke<ActivityEvent[]>("list_activity", { limit });
}

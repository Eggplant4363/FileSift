// 与 src-tauri/src/config.rs、commands.rs 对应的类型定义。

export interface InboxFolder {
	path: string;
	enabled: boolean;
	/** 是否递归监视子目录。 */
	recursive: boolean;
	/** 扩展名白名单（不含点、大小写不敏感；空 = 不限制）。 */
	extensions: string[];
	/** 处理的最小文件大小（字节，0 = 不限制）。 */
	min_size: number;
	/** 处理的最大文件大小（字节，0 = 不限制）。 */
	max_size: number;
}

export interface Category {
	name: string;
	children: Category[];
}

export interface ModelConfig {
	endpoint: string;
	/** 模型名（/v1/models 返回的 id）。 */
	model: string;
	/** API 密钥（存 Windows 凭据管理器；get_config 不回传，由 get_api_key 单独读取）。 */
	api_key?: string;
	auto_threshold: number;
	max_batch: number;
	/** 允许大模型自动创建新类目（关闭时新类目建议进审核队列）。 */
	auto_create_categories: boolean;
}

/** 模型连通性测试结果（设置页「测试连接」）。 */
export interface ModelTestResult {
	/** 补全请求往返耗时（毫秒）。 */
	latency_ms: number;
	/** 模型回复预览。 */
	preview: string;
}

export interface OpenVikingConfig {
	base_url: string;
	/** API 密钥（存 Windows 凭据管理器；get_config 不回传，由 get_openviking_api_key 单独读取）。 */
	api_key?: string;
	/** 语义检索辅助分类（默认 true）：分类前检索相似文件注入类目；归档后索引。 */
	assist_classification: boolean;
}

/** 全库索引任务状态（v0.2.2 经验直投）。 */
export interface LibraryIndexStatus {
	running: boolean;
	total: number;
	indexed: number;
	skipped: number;
	failed: number;
	/** 当前正在处理的文件名。 */
	current: string;
	/** 台账累计条数（含历史运行）。 */
	ledgerTotal: number;
}

export interface AppConfig {
	library_root: string;
	inbox_folders: InboxFolder[];
	categories: Category[];
	model: ModelConfig;
	openviking: OpenVikingConfig;
	/** 监视启动/配置保存时是否扫描收件箱已有文件（默认 false，只处理新文件）。 */
	scan_existing: boolean;
}

export interface FileEntry {
	name: string;
	path: string;
	is_dir: boolean;
	size: number;
	modified_ms: number;
}

export function formatSize(n: number): string {
	if (n < 1024) return `${n} B`;
	if (n < 1024 * 1024) return `${(n / 1024).toFixed(1)} KB`;
	if (n < 1024 * 1024 * 1024) return `${(n / 1024 / 1024).toFixed(1)} MB`;
	return `${(n / 1024 / 1024 / 1024).toFixed(2)} GB`;
}

export function formatTime(ms: number): string {
	if (!ms) return "—";
	const d = new Date(ms);
	const p = (n: number) => String(n).padStart(2, "0");
	return `${d.getFullYear()}-${p(d.getMonth() + 1)}-${p(d.getDate())} ${p(d.getHours())}:${p(d.getMinutes())}`;
}

/** 拼接库内路径：统一为反斜杠分隔（Windows），并去掉库根尾部多余的分隔符。 */
export function joinLibraryPath(root: string, parts: string[]): string {
	const trimmed = root
		.trim()
		.replace(/[\\/]+$/, "")
		.replace(/\//g, "\\");
	return [trimmed, ...parts].filter(Boolean).join("\\");
}

/** 管线处理统计（与 Rust store::LedgerCounts 对应）。 */
export interface PipelineStatus {
	queued: number;
	extracted: number;
	/** 等待模型：模型离线或输出不合法，空闲时自动重试。 */
	waiting_model: number;
	/** 待审核（低置信度）。 */
	review: number;
	/** 已归档。 */
	archived: number;
	/** 归档已撤销。 */
	undone: number;
	error: number;
	total: number;
}

/** 单条台账记录（与 Rust store::LedgerRecord 对应）。 */
export interface LedgerRecord {
	id: number;
	source_path: string;
	source_name: string;
	inbox_path: string;
	sha256: string;
	ext: string;
	size: number;
	/** text = 已提取文本；metadata = 仅元数据。 */
	kind: string;
	excerpt: string | null;
	status: string;
	error: string | null;
	created_ms: number;
	updated_ms: number;
	// ---- M3：分类与归档 ----
	category: string;
	tags: string[];
	new_name: string | null;
	summary: string;
	confidence: number;
	reason: string;
	dest_path: string | null;
	archived_ms: number | null;
}

/** 活动日志条目（与 Rust activity::ActivityEvent 对应）。 */
export interface ActivityEvent {
	ms: number;
	/** 级别：info / ok / warn / error。 */
	level: string;
	/** 来源（管线 / 审核 / 设置 / 启动）。 */
	source: string;
	message: string;
}

/** 类目树扁平化为全部路径列表（含中间层级），供下拉选择。 */
export function flattenCategories(categories: Category[]): string[] {
	const out: string[] = [];
	const walk = (nodes: Category[], prefix: string) => {
		for (const n of nodes) {
			const p = prefix ? `${prefix}/${n.name}` : n.name;
			out.push(p);
			walk(n.children, p);
		}
	};
	walk(categories, "");
	return out;
}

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
	auto_threshold: number;
	max_batch: number;
}

export interface OpenVikingConfig {
	base_url: string;
}

export interface AppConfig {
	library_root: string;
	inbox_folders: InboxFolder[];
	categories: Category[];
	model: ModelConfig;
	openviking: OpenVikingConfig;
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
}
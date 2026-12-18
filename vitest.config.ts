import { defineConfig } from "vitest/config";
import { sveltekit } from "@sveltejs/kit/vite";

// 单元测试配置：逻辑层（types / api / app-state）用 vitest 覆盖。
// 组件渲染层的验证依赖 svelte-check 类型检查与 tauri dev 实际运行。
export default defineConfig({
	plugins: [sveltekit()],
	test: {
		environment: "node",
		include: ["src/**/*.test.ts"],
		coverage: {
			provider: "v8",
			include: ["src/lib/**/*.ts"],
			exclude: ["**/*.test.ts"],
			reporter: ["text"]
		}
	}
});
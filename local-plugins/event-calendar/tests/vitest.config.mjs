// 层 B 的独立 vitest 配置：复用仓库别名，只收录本目录的宿主运行时测试（不跑仓库其它测试）。
// 运行（仓库根目录）：pnpm exec vitest run --config local-plugins/event-calendar/tests/vitest.config.mjs
import path from "node:path";
import { fileURLToPath } from "node:url";
import { defineConfig } from "vitest/config";

const here = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(here, "../../..");

export default defineConfig({
  root: repoRoot,
  resolve: {
    alias: {
      "@openuidev/react-lang": path.resolve(repoRoot, "node_modules/@openuidev/react-lang/dist/index.native.mjs"),
      "@": path.resolve(repoRoot, "src"),
    },
  },
  test: {
    environment: "jsdom",
    include: [path.relative(repoRoot, path.join(here, "host-runtime.test.mjs")).split(path.sep).join("/")],
    env: { TZ: "Asia/Singapore" },
  },
});

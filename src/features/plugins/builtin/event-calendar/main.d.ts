/**
 * 类型桥接：同目录的 index.ts 以 TypeScript 引入本单文件 ESM 核心（main.js 不参与类型检查）。
 * TypeScript 只会为相对路径的 `./main.js` 查找同目录的 `main.d.ts`，所以声明放在核心旁边；运行时不加载。
 */

/** 插件入口：注册页签、侧栏、状态栏与更新收尾，返回统一清理函数；Web 远程前端（ctx.host.isWeb）直接返回 undefined。 */
export default function activate(ctx: unknown): (() => void) | undefined;

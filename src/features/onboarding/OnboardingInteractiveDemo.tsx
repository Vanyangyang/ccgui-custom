import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import Bell from "lucide-react/dist/esm/icons/bell";
import Check from "lucide-react/dist/esm/icons/check";
import FolderCode from "lucide-react/dist/esm/icons/folder-code";
import Pause from "lucide-react/dist/esm/icons/pause";
import Play from "lucide-react/dist/esm/icons/play";
import RefreshCw from "lucide-react/dist/esm/icons/refresh-cw";
import Sparkles from "lucide-react/dist/esm/icons/sparkles";
import { cx } from "@/utils/cx";
import type { OnboardingTopicId } from "./store";

interface OnboardingInteractiveDemoProps {
  topic: OnboardingTopicId;
  stepIndex: number;
  onTryFillComposer?: (text: string) => void;
}

const STAGE_COUNT = 3;
const AUTO_INTERVAL_MS = 2600;

export function OnboardingInteractiveDemo({
  topic,
  stepIndex,
  onTryFillComposer,
}: OnboardingInteractiveDemoProps) {
  const { i18n } = useTranslation();
  const isEn = i18n.language?.startsWith("en");

  const [stage, setStage] = useState(0);
  const [autoPlay, setAutoPlay] = useState(true);

  // Interactive states for hands-on sandbox controls
  const [proxyPreset, setProxyPreset] = useState<"7897" | "7890" | "10809">("7897");
  const [selfDevRemoveConsented, setSelfDevRemoveConsented] = useState(false);
  const [handoffMode, setHandoffMode] = useState<"smart" | "local" | "excerpt">("smart");
  const [iuiWorkers, setIuiWorkers] = useState(6);
  const [iuiStrategy, setIuiStrategy] = useState<"conservative" | "balanced" | "aggressive">("balanced");
  const [iuiApplied, setIuiApplied] = useState(false);

  // Reset stage when topic or stepIndex changes
  useEffect(() => {
    setStage(stepIndex % STAGE_COUNT);
    setAutoPlay(true);
    setIuiApplied(false);
    setSelfDevRemoveConsented(false);
  }, [topic, stepIndex]);

  // Auto-cycle stages (Option 2 advantage: effortless animated step-by-step demo)
  useEffect(() => {
    if (!autoPlay) return;
    if (
      typeof window !== "undefined" &&
      typeof window.matchMedia === "function" &&
      window.matchMedia("(prefers-reduced-motion: reduce)").matches
    ) {
      return;
    }
    const timer = window.setInterval(() => {
      setStage((prev) => {
        const next = (prev + 1) % STAGE_COUNT;
        if (topic === "intelligenceUi") {
          setIuiWorkers(next === 0 ? 4 : next === 1 ? 8 : 12);
          setIuiStrategy(
            next === 0 ? "conservative" : next === 1 ? "balanced" : "aggressive",
          );
        }
        if (topic === "handoff") {
          setHandoffMode(next === 0 ? "smart" : next === 1 ? "local" : "excerpt");
        }
        return next;
      });
    }, AUTO_INTERVAL_MS);
    return () => window.clearInterval(timer);
  }, [autoPlay, topic]);

  const handleManualStage = (idx: number) => {
    setAutoPlay(false);
    setStage(idx);
  };

  const stageLabels: Record<OnboardingTopicId, [string, string, string]> = isEn
    ? {
        proxy: ["1. Default Direct", "2. Optional Port", "3. Ask AI Screenshot"],
        selfUpdate: ["1. DIY Self-Dev Project", "2. AI Ready & Hot-Swap", "3. Removal Consent Guard"],
        handoff: ["1. Type /handoff", "2. Pick Summary", "3. Archive & Continue"],
        sidechat: ["1. Main Task Busy", "2. Split /sidechat", "3. Follow-up / Promote"],
        btw: ["1. Type /btw", "2. Instant Answer", "3. Zero Context Pollution"],
        assistantNotices: ["1. Task Done Bell", "2. AI Aside Card", "3. Insert to Draft"],
        intelligenceUi: ["1. AI Renders Controls", "2. Drag Sliders Live", "3. Apply Parameters"],
      }
    : {
        proxy: ["1. 默认直连无拦截", "2. 按需填端口/保护", "3. 截图发 AI 问配置"],
        selfUpdate: ["1. DIY 自开发项目", "2. AI 改码一键热更新", "3. 移除防误删确认"],
        handoff: ["1. 输入 /handoff", "2. 切换摘要与模型", "3. 归档并无缝接力"],
        sidechat: ["1. 主会话运行中", "2. 右侧开 /sidechat", "3. 多轮追问或转独立"],
        btw: ["1. 输入 /btw 提问", "2. 原地秒回小卡片", "3. 零上下文污染"],
        assistantNotices: ["1. 后台完成亮铃铛", "2. AI 主动旁白卡片", "3. 一键带入草稿"],
        intelligenceUi: ["1. 模型生成交互卡", "2. 拖动滑杆实时测算", "3. 参数带回草稿讨论"],
      };

  const labels = stageLabels[topic];

  return (
    <div
      data-testid="onboarding-interactive-demo"
      className="mt-3 overflow-hidden rounded-lg border border-border-secondary bg-bg-secondary/70"
    >
      {/* Top stage switcher + Auto/Interactive mode toggle */}
      <div className="flex items-center justify-between gap-1.5 border-b border-border-secondary bg-bg-primary/60 px-2.5 py-1.5">
        <div className="flex items-center gap-1 overflow-x-auto">
          {labels.map((label, idx) => {
            const active = stage === idx;
            return (
              <button
                key={label}
                type="button"
                data-testid={`onboarding-demo-stage-${idx}`}
                onClick={() => handleManualStage(idx)}
                className={cx(
                  "rounded px-1.5 py-0.5 text-[11px] font-medium whitespace-nowrap transition-colors duration-150 cursor-pointer",
                  active
                    ? "bg-bg-brand-secondary text-text-brand-secondary"
                    : "text-text-tertiary hover:bg-bg-primary_hover hover:text-text-secondary",
                )}
              >
                {label}
              </button>
            );
          })}
        </div>
        <button
          type="button"
          data-testid="onboarding-demo-autoplay-toggle"
          onClick={() => setAutoPlay((v) => !v)}
          title={
            autoPlay
              ? isEn
                ? "Auto-playing walkthrough (click to pause)"
                : "正在自动循环演练（点击可暂停手动操作）"
              : isEn
                ? "Interactive mode (click to resume auto-play)"
                : "手动交互模式（点击恢复自动循环演练）"
          }
          className="inline-flex shrink-0 items-center gap-1 rounded px-1.5 py-0.5 text-[11px] text-text-tertiary transition-colors duration-150 hover:bg-bg-primary_hover hover:text-text-primary cursor-pointer"
        >
          {autoPlay ? (
            <>
              <Pause className="size-3 text-fg-brand-primary" />
              <span>{isEn ? "Auto" : "自动演练"}</span>
            </>
          ) : (
            <>
              <Play className="size-3" />
              <span>{isEn ? "Manual" : "手动操作"}</span>
            </>
          )}
        </button>
      </div>

      {/* Interactive + Animated Stage Body */}
      <div className="p-2.5 text-xs">
        {topic === "proxy" && (
          <div className="space-y-2">
            <div className="flex items-center justify-between rounded-md border border-border-secondary bg-bg-primary px-2.5 py-1.5">
              <div className="flex items-center gap-2">
                <span
                  className={cx(
                    "inline-block size-2 rounded-full",
                    stage === 0 ? "bg-fg-success-primary" : "bg-fg-brand-primary",
                  )}
                />
                <span className="font-medium text-text-primary">
                  {stage === 0
                    ? isEn
                      ? "Default: No forced proxy gate"
                      : "默认状态：无强制代理拦截（直连可用）"
                    : stage === 1
                      ? isEn
                        ? `Custom Proxy: http://127.0.0.1:${proxyPreset}`
                        : `自定义代理：http://127.0.0.1:${proxyPreset}`
                      : isEn
                        ? "Screenshot → Ask Local AI"
                        : "截图当前页 + 代理软件 → 询问本机 AI"}
                </span>
              </div>
              <div className="flex items-center gap-1">
                {(["7897", "7890", "10809"] as const).map((port) => (
                  <button
                    key={port}
                    type="button"
                    onClick={() => {
                      setAutoPlay(false);
                      setStage(1);
                      setProxyPreset(port);
                    }}
                    className={cx(
                      "rounded px-1.5 py-0.5 font-mono text-[11px] transition-colors duration-150 cursor-pointer",
                      proxyPreset === port && stage === 1
                        ? "bg-bg-brand-solid text-text-white"
                        : "bg-bg-secondary text-text-secondary hover:text-text-primary",
                    )}
                  >
                    :{port}
                  </button>
                ))}
              </div>
            </div>
            {stage === 2 && (
              <div className="rounded-md border border-accent-300/40 bg-bg-brand-secondary/30 px-2.5 py-1.5 text-[11px] text-text-secondary">
                {isEn
                  ? 'AI Reply: "Your Clash mixed port is 7890 — enter http://127.0.0.1:7890 and click Save."'
                  : "🤖 本机 AI 回复示例：「看到你截图里的混合端口是 7890，在代理地址填入 http://127.0.0.1:7890 点击保存即可！」"}
              </div>
            )}
          </div>
        )}

        {topic === "selfUpdate" && (
          <div className="space-y-2">
            <div className="flex items-center justify-between rounded-md border border-status-purple-border/60 bg-status-purple-bg/20 px-2.5 py-1.5">
              <div className="flex items-center gap-2">
                <FolderCode className="size-4 text-status-purple-text" />
                <span className="font-medium text-text-primary">ccgui-custom</span>
                <span className="rounded-sm bg-status-purple-bg px-1.5 py-0.5 text-[10px] font-medium text-status-purple-text">
                  {isEn ? "Self-Dev" : "自开发"}
                </span>
              </div>
              <span className="text-[11px] text-text-tertiary">
                {stage === 0
                  ? isEn
                    ? "DIY & Self-Update Here"
                    : "DIY 改造客户端就用这个项目"
                  : stage === 1
                    ? isEn
                      ? "coordinate_self_update(ready)"
                      : "AI 验证后自动登记 待更新"
                    : isEn
                      ? "Removal Consent Guard"
                      : "防误删知情确认弹窗"}
              </span>
            </div>

            {stage !== 2 ? (
              <div className="flex items-center justify-between gap-2 rounded-md bg-bg-primary/70 px-2.5 py-1.5">
                <span className="text-[11px] text-text-secondary">
                  {stage === 0
                    ? isEn
                      ? "① Want to DIY new features or tweak CC GUI? Start a chat directly inside ccgui-custom [Self-Dev]!"
                      : "① 想自己 DIY 改造 CC GUI 并自更新？直接在侧栏 ccgui-custom [自开发] 新建会话让 AI 改代码！"
                    : isEn
                      ? "② AI verifies & registers ready → tell AI \"Update\" to hot-swap with automatic rollback protection."
                      : "② AI 验证后自动亮起「待更新」，对 AI 说「更新」即可无感热替换（异常自动回退）"}
                </span>
                <button
                  type="button"
                  onClick={() => {
                    setAutoPlay(false);
                    setStage((s) => (s + 1) % STAGE_COUNT);
                  }}
                  className="inline-flex shrink-0 items-center gap-1 rounded bg-bg-brand-secondary px-2 py-0.5 text-[11px] font-medium text-text-brand-secondary cursor-pointer"
                >
                  <RefreshCw className="size-3" />
                  {isEn ? "Simulate Next" : "演练下一步"}
                </button>
              </div>
            ) : (
              <div
                data-testid="onboarding-demo-self-dev-remove-guard"
                className="space-y-1.5 rounded-md border border-status-purple-border bg-status-purple-bg/30 p-2"
              >
                <div className="text-[11px] font-medium text-status-purple-text">
                  {isEn
                    ? "🛡️ Notice when removing: Dedicated DIY self-dev directory (disk files stay intact; reopen anytime in Settings → Workspaces)."
                    : "🛡️ 移除时弹出紫色「须知」：这是 CC GUI 专属 DIY 自开发工程目录（不删磁盘文件，下次可在「设置 → 工作区」重新打开）。"}
                </div>
                <div className="flex items-center justify-between gap-2 pt-0.5">
                  <label className="flex cursor-pointer select-none items-center gap-1.5 text-[11px] text-text-primary">
                    <input
                      type="checkbox"
                      checked={selfDevRemoveConsented}
                      onChange={(e) => {
                        setAutoPlay(false);
                        setSelfDevRemoveConsented(e.target.checked);
                      }}
                      className="size-3.5 rounded accent-brand-primary"
                    />
                    <span>
                      {isEn
                        ? "I understand & confirm removal (try checking)"
                        : "必须勾选「我已知悉…」才解锁移除（可点击体验）"}
                    </span>
                  </label>
                  <span
                    className={cx(
                      "shrink-0 rounded px-2 py-0.5 text-[10px] font-semibold transition-opacity duration-150",
                      selfDevRemoveConsented
                        ? "bg-bg-error-solid text-text-white opacity-100"
                        : "bg-bg-error-solid/40 text-text-white/60 opacity-60",
                    )}
                  >
                    {isEn ? "Confirm removal" : "确认移除"}
                  </span>
                </div>
              </div>
            )}
          </div>
        )}

        {topic === "handoff" && (
          <div className="space-y-2">
            <div className="flex items-center justify-between rounded-md border border-border-secondary bg-bg-primary px-2.5 py-1.5">
              <code className="font-mono text-[11px] text-fg-brand-primary">
                /handoff {isEn ? "continue implementing UI" : "继续实现下阶段功能"}
              </code>
              {onTryFillComposer && (
                <button
                  type="button"
                  onClick={() => onTryFillComposer("/handoff ")}
                  className="rounded bg-bg-brand-secondary px-1.5 py-0.5 text-[11px] font-medium text-text-brand-secondary cursor-pointer"
                >
                  {isEn ? "Fill Input" : "填入输入框"}
                </button>
              )}
            </div>
            <div className="rounded-md border border-border-secondary bg-bg-primary p-2">
              <div className="mb-1.5 flex items-center justify-between">
                <span className="text-[11px] font-medium text-text-primary">
                  {isEn ? "Handoff Summary Mode (Click to try):" : "接管摘要模式（可点击切换体验）："}
                </span>
                <div className="flex items-center gap-1">
                  {(
                    [
                      ["smart", isEn ? "Smart Compress" : "智能压缩"],
                      ["local", isEn ? "Local Summary" : "本地结论"],
                      ["excerpt", isEn ? "Excerpts" : "多轮摘录"],
                    ] as const
                  ).map(([id, label]) => (
                    <button
                      key={id}
                      type="button"
                      onClick={() => {
                        setAutoPlay(false);
                        setHandoffMode(id);
                      }}
                      className={cx(
                        "rounded px-1.5 py-0.5 text-[10px] font-medium transition-colors duration-150 cursor-pointer",
                        handoffMode === id
                          ? "bg-bg-brand-solid text-text-white"
                          : "bg-bg-secondary text-text-secondary hover:text-text-primary",
                      )}
                    >
                      {label}
                    </button>
                  ))}
                </div>
              </div>
              <p className="text-[11px] text-text-secondary">
                {handoffMode === "smart"
                  ? isEn
                    ? "Distills core decisions, modified files, and next steps into a compact brief."
                    : "自动提炼原会话核心结论、已改文件与待办事项，告别长上下文降智。"
                  : handoffMode === "local"
                    ? isEn
                      ? "Instant local conclusion extraction without extra model calls."
                      : "零模型调用，毫秒级提取最近结论与任务目标，即刻开聊。"
                    : isEn
                      ? "Preserves verbatim recent turns for detailed code handoff."
                      : "保留最近多轮关键对话原文，适合接力贴合度高的代码细节。"}
              </p>
            </div>
          </div>
        )}

        {topic === "sidechat" && (
          <div className="grid grid-cols-2 gap-2">
            <div className="rounded-md border border-border-secondary bg-bg-primary p-2">
              <div className="flex items-center gap-1.5 text-[11px] font-medium text-text-primary">
                <span className="inline-block size-2 rounded-full bg-fg-brand-primary" />
                {isEn ? "Main Chat (Running)" : "主对话（正在执行重任）"}
              </div>
              <p className="mt-1 text-[11px] text-text-tertiary">
                {isEn
                  ? "Refactoring 8 files... context stays focused."
                  : "正在重构 8 个模块… 主线上下文保持纯粹不被打断。"}
              </p>
            </div>
            <div className="rounded-md border border-accent-300/60 bg-bg-brand-secondary/25 p-2">
              <div className="flex items-center justify-between text-[11px] font-medium text-text-brand-secondary">
                <span>{isEn ? "Right Sidechat Panel" : "右侧独立旁聊面板"}</span>
                {onTryFillComposer && (
                  <button
                    type="button"
                    onClick={() => onTryFillComposer("/sidechat ")}
                    className="underline cursor-pointer"
                  >
                    {isEn ? "Try" : "试一下"}
                  </button>
                )}
              </div>
              <p className="mt-1 text-[11px] text-text-secondary">
                {stage === 0
                  ? isEn
                    ? "Type /sidechat to open split panel."
                    : "输入 /sidechat 滑出右侧独立分栏"
                  : stage === 1
                    ? isEn
                      ? "Ask multi-turn follow-up questions freely."
                      : "支持多轮追问、贴图，独立停止不伤主线"
                    : isEn
                      ? "Insert answer back or promote to full chat."
                      : "结论可一键插回主输入框或提升为独立会话"}
              </p>
            </div>
          </div>
        )}

        {topic === "btw" && (
          <div className="space-y-1.5">
            <div className="flex items-center justify-between rounded-md border border-border-secondary bg-bg-primary px-2.5 py-1.5">
              <code className="font-mono text-[11px] text-fg-brand-primary">
                /btw {isEn ? "what is Rust PathBuf to String?" : "Rust 里 PathBuf 怎么转 String？"}
              </code>
              <span className="rounded bg-bg-secondary px-1.5 py-0.5 text-[10px] text-text-tertiary">
                {isEn ? "Main Context +0 tokens" : "主对话上下文 +0 token"}
              </span>
            </div>
            <div className="rounded-md border border-border-secondary bg-bg-primary px-2.5 py-1.5 text-[11px] text-text-secondary">
              {stage === 0
                ? isEn
                  ? "1. Ask a quick syntax or concept question with /btw."
                  : "① 写代码遇到小疑问，直接在输入框打 /btw <问题>"
                : stage === 1
                  ? isEn
                    ? "2. Instant pop-up answer: `path.to_string_lossy().into_owned()`"
                    : "② 原地弹出轻量卡片秒回：`path.to_string_lossy().into_owned()`"
                  : isEn
                    ? "3. Dismiss with one click — main conversation history stays 100% clean!"
                    : "③ 看完即关或一键复制，主对话历史 100% 干净不留痕！"}
            </div>
          </div>
        )}

        {topic === "assistantNotices" && (
          <div className="rounded-md border border-border-secondary bg-bg-primary p-2">
            <div className="flex items-center justify-between">
              <div className="flex items-center gap-1.5">
                <Bell className="size-3.5 text-fg-brand-primary" />
                <span className="text-[11px] font-semibold text-text-primary">
                  {stage === 0
                    ? isEn
                      ? "Completion Reminder · ccgui-custom"
                      : "任务完成提醒 · ccgui-custom"
                    : isEn
                      ? "AI Aside · Gemini 4 Argon · medium"
                      : "AI 主动旁白 · Gemini 4 Argon · medium"}
                </span>
              </div>
              <span className="rounded bg-bg-brand-secondary px-1.5 py-0.5 text-[10px] font-medium text-text-brand-secondary">
                {stage === 0 ? (isEn ? "Completed" : "已完成") : "18s"}
              </span>
            </div>
            <p className="mt-1 text-[11px] text-text-secondary">
              {stage === 0
                ? isEn
                  ? "Background session finished verification. Click to jump straight to source chat."
                  : "后台会话已完成构建与测试验证，点击卡片即可一键跳回来源会话。"
                : stage === 1
                  ? isEn
                    ? "Aside observation: Tri-state proxy setting verified; ready for self-update."
                    : "旁白观察：「已完成代理三态保持与引导改造，建议直接发起自更新验收。」"
                  : isEn
                    ? "Appended to composer draft without auto-sending!"
                    : "已将旁白建议追加到当前输入框草稿（不自动发送，由你把关）！"}
            </p>
          </div>
        )}

        {topic === "intelligenceUi" && (
          <div
            data-testid="onboarding-iui-sandbox"
            className="space-y-2 rounded-md border border-border-secondary bg-bg-primary p-2.5"
          >
            <div className="flex items-center justify-between">
              <span className="inline-flex items-center gap-1 text-[11px] font-semibold text-text-primary">
                <Sparkles className="size-3.5 text-fg-brand-primary" />
                {isEn
                  ? "Live Mini Intelligence UI (Try dragging!)"
                  : "迷你 Intelligence UI 交互卡（可直接拖动体验！）"}
              </span>
              <span className="font-mono text-[11px] text-fg-brand-primary">
                {isEn ? `Est. Speedup: ${(iuiWorkers * (iuiStrategy === "aggressive" ? 1.4 : iuiStrategy === "balanced" ? 1.15 : 0.9)).toFixed(1)}x` : `预计提速：${(iuiWorkers * (iuiStrategy === "aggressive" ? 1.4 : iuiStrategy === "balanced" ? 1.15 : 0.9)).toFixed(1)}x`}
              </span>
            </div>

            {/* Interactive slider */}
            <div className="flex items-center gap-2">
              <label
                htmlFor="onboarding-iui-slider"
                className="w-20 shrink-0 text-[11px] text-text-secondary"
              >
                {isEn ? `Workers: ${iuiWorkers}` : `并发数: ${iuiWorkers}`}
              </label>
              <input
                id="onboarding-iui-slider"
                data-testid="onboarding-iui-slider"
                type="range"
                min={1}
                max={16}
                value={iuiWorkers}
                onChange={(e) => {
                  setAutoPlay(false);
                  setIuiApplied(false);
                  setIuiWorkers(Number(e.target.value));
                }}
                className="h-1.5 flex-1 accent-fg-brand-primary cursor-pointer"
              />
            </div>

            {/* Interactive strategy pills + apply button */}
            <div className="flex items-center justify-between gap-2 pt-0.5">
              <div className="flex items-center gap-1">
                {(
                  [
                    ["conservative", isEn ? "Safe" : "保守"],
                    ["balanced", isEn ? "Balanced" : "均衡"],
                    ["aggressive", isEn ? "Fast" : "激进"],
                  ] as const
                ).map(([id, label]) => (
                  <button
                    key={id}
                    type="button"
                    onClick={() => {
                      setAutoPlay(false);
                      setIuiApplied(false);
                      setIuiStrategy(id);
                    }}
                    className={cx(
                      "rounded px-1.5 py-0.5 text-[10px] font-medium transition-colors duration-150 cursor-pointer",
                      iuiStrategy === id
                        ? "bg-bg-brand-solid text-text-white"
                        : "bg-bg-secondary text-text-secondary hover:text-text-primary",
                    )}
                  >
                    {label}
                  </button>
                ))}
              </div>
              <button
                type="button"
                data-testid="onboarding-iui-apply"
                onClick={() => {
                  setAutoPlay(false);
                  setIuiApplied(true);
                }}
                className="inline-flex items-center gap-1 rounded bg-bg-brand-secondary px-2 py-0.5 text-[10px] font-medium text-text-brand-secondary cursor-pointer"
              >
                {iuiApplied ? (
                  <>
                    <Check className="size-3" />
                    {isEn ? "Added to Draft!" : "已追加至草稿预览！"}
                  </>
                ) : isEn ? (
                  "Continue with Params"
                ) : (
                  "使用这些参数继续讨论"
                )}
              </button>
            </div>
          </div>
        )}
      </div>
    </div>
  );
}

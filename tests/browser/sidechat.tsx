import { createRoot } from "react-dom/client";
import { BtwOverlayCard } from "@/features/sidechat/BtwOverlayCard";
import { SidechatPanel } from "@/features/sidechat/SidechatPanel";
import { useSidechatStore } from "@/features/sidechat/store";
import { useChatStore } from "@/features/chat/store";
import { parseUsage } from "@/features/chat/usage";
import type { Message } from "@/lib/ipc";
import i18n from "@/lib/i18n";
import "@/index.css";

const params = new URLSearchParams(location.search);
const language = params.get("lang") === "en" ? "en" : "zh";
const state = params.get("state") ?? "complete";
document.documentElement.classList.toggle("dark", params.get("theme") === "dark");
await i18n.changeLanguage(language);
const key = "sidechat-browser-fixture";
const draft = "已有主会话草稿 / Existing draft 🙂";
const answer = "**旁聊答案 / Side answer** 🙂\n\n中文与 English 保持完整。\n\n- 保留已有草稿 / Keep existing draft\n- 不自动发送 / Never auto-send\n\n```ts\nconst greeting = '你好 🌏';\n```";
const streaming = state === "streaming";
const error = state === "error" ? "测试错误 / Fixture error: connection unavailable，稍后重试 🙂" : null;
const message = (seq: number, role: Message["role"], text: string, live = false): Message => ({seq,role,text,live,ts:null});
const usage = parseUsage({input_tokens:1200,output_tokens:300,cache_read_input_tokens:6400});
useChatStore.setState({drafts:{[key]:draft}});
useSidechatStore.setState({
  btwBySession:{[key]:{runId:"btw-fixture",sideSessionId:"side-fixture",engine:"claude",workspacePath:"C:/fixture",parentSessionId:"parent",
    question:"顺便解释这个结果 / Explain this result 🙂",answer:streaming ? "正在整理答案 / Preparing the answer 🙂" : error ? "" : answer,
    thinking:"正在核对结果 / Checking the result 🧠",tools:[{id:"read",name:"Read",status:streaming?"running":"done"}],streaming,error,usage,startedAt:Date.now()-4200,durationMs:streaming?null:4200}},
  sidechatBySession:{[key]:{open:true,engine:"claude",workspacePath:"C:/fixture",parentSessionId:"parent",sideSessionId:"side-fixture",runId:streaming?"sidechat-fixture":null,
    streaming,draft:"",messages:[message(1,"user","请核对旁聊 / Review the side answer 🙂"),message(2,"thinking","核对中 / Reviewing 🧠",streaming),message(3,"tool","Read"),
      ...(!error ? [message(4,"assistant",streaming?"增量回复 / Streaming reply 🙂":answer,streaming)] : [])],error,usage,startedAt:Date.now()-4200}},
});
Object.assign(window,{__sidechatFixture:{key,draft,answer,getDraft:()=>useChatStore.getState().drafts[key]}});

function Fixture() {
  const currentDraft = useChatStore(s=>s.drafts[key]);
  return <main className="flex min-h-dvh min-w-0 flex-col gap-3 bg-background-primary-default p-3 text-text-primary">
    <h1 className="text-body-medium">Sidechat fixture · {language} · {state}</h1>
    <div data-testid="layout" className="flex h-[760px] min-w-0 overflow-hidden rounded-xl border border-border-button-default max-md:flex-col">
      <div data-testid="main" className="flex min-h-0 min-w-0 flex-1 flex-col justify-end gap-3 overflow-y-auto p-2">
        <BtwOverlayCard sessionKey={key}/>
        <label className="text-caption-1-medium">主输入框 / Main draft
          <textarea data-testid="main-draft" readOnly value={currentDraft} className="mt-1 h-20 w-full resize-none rounded-lg border border-border-button-default bg-background-primary-default p-2 text-body-regular"/>
        </label>
      </div>
      <SidechatPanel active={null} sessionKey={key}/>
    </div>
  </main>;
}
createRoot(document.getElementById("fixture")!).render(<Fixture/>);

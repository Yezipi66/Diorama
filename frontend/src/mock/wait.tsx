/**
 * Mock 入口：各种「在等模型」的样子，供截图验收（2026-12-12）。
 * `?view=dialog | ideas | retry | note`。模型调用一律挂起不返回。
 */
import React, { useEffect } from "react";
import ReactDOM from "react-dom/client";
import "../index.css";
import { WaitDialog } from "../components/wait/WaitDialog";
import { Composer } from "../narrative/Composer";
import { RetryPanel } from "../narrative/RetryPanel";
import { ElapsedText } from "../components/wait/ElapsedText";

const never = () => new Promise(() => {});
const COMMANDS: Record<string, () => unknown> = {
  get_settings: () => ({ reply_autogen: true, reply_candidates: 3 }),
  reply_candidates: never,
  list_slash_commands: () => [],
};
(window as unknown as { __TAURI_INTERNALS__: unknown }).__TAURI_INTERNALS__ = {
  transformCallback: () => 0,
  unregisterCallback: () => {},
  convertFileSrc: (p: string) => p,
  async invoke(cmd: string) {
    const fn = COMMANDS[cmd];
    return fn ? fn() : null;
  },
};

function Ideas() {
  useEffect(() => {
    const t = setTimeout(() => document.querySelector<HTMLButtonElement>('[aria-label="帮我回复"]')?.click(), 50);
    return () => clearTimeout(t);
  }, []);
  return (
    <div style={{ height: "100dvh", display: "flex", flexDirection: "column", justifyContent: "flex-end" }}>
      <Composer onSend={async () => {}} onDraft={() => never() as Promise<string[]>} />
    </div>
  );
}

function Note() {
  return (
    <div className="p-4">
      <div className="w-full max-w-[680px] flex items-center justify-center gap-2 py-1 font-serif text-[11px] italic text-muted-foreground">
        <span className="dio-shimmer-text">…世界正在变化...</span>
        <span className="not-italic tabular-nums text-[10px] opacity-70">
          <ElapsedText />
        </span>
      </div>
      <div className="w-full text-center font-serif text-[11px] italic py-1 text-primary/80">⟡ 世界变化：林夏 受伤；林夏 来到 教室</div>
      <p className="font-serif text-[15.5px] leading-[1.85] mt-4">
        雨停了，街灯一盏盏亮起来<span className="dio-caret" aria-hidden="true" />
      </p>
    </div>
  );
}

const view = new URLSearchParams(location.search).get("view") ?? "dialog";
ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    {view === "dialog" ? (
      <WaitDialog open label="正在生成角色卡" onCancel={() => {}} />
    ) : view === "ideas" ? (
      <Ideas />
    ) : view === "retry" ? (
      <RetryPanel
        sessionId="story_00000001"
        target={{ turnId: "T-2", speaker: "陆迟", text: "进来吧，灶上还有热汤。" }}
        onClose={() => {}}
        onReplaced={() => {}}
      />
    ) : (
      <Note />
    )}
  </React.StrictMode>,
);

import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent } from "@testing-library/react";
import { RENDERED_RULES, kindsOf } from "./copyRules";

/**
 * 渲染后可见文案门禁。
 *
 * copyguard.test.ts 扫的是源码字符串，不等于用户看到的文字——动态拼接、
 * 条件渲染、组件属性都可能绕过它。这个测试渲染真实组件，dump 文本节点，
 * 再跑一遍同样的规则。两者互为补充：
 * - 源码门禁：覆盖所有分支（包括没被渲染到的）
 * - 渲染门禁：证明「用户此刻看到的」确实干净
 */

const getSettings = vi.fn();
const listPromptTemplates = vi.fn();
const listSessions = vi.fn();
const deleteSession = vi.fn();

vi.mock("./api", () => ({
  getSettings: () => getSettings(),
  listPromptTemplates: () => listPromptTemplates(),
  listSessions: () => listSessions(),
  deleteSession: (id: string, memories: boolean) => deleteSession(id, memories),
  saveSettings: () => Promise.resolve(),
  clearApiKey: () => Promise.resolve(),
  // 「连接与模型」页读端点清单；这里给一条，让卡片上的标签也进文案自检。
  listEndpoints: () =>
    Promise.resolve([
      {
        id: "ep1",
        name: "A 网关",
        base_url: "https://a.example/v1",
        api_key: "••••••••",
        models: ["gpt-4.1", "gpt-4.1-mini"],
      },
      // 立绘一路绑着它，「角色与立绘」页的工作流说明也进文案自检。
      {
        id: "ep2",
        name: "本地 ComfyUI",
        base_url: "http://127.0.0.1:8188",
        api_key: "",
        models: [],
        kind: "comfyui",
      },
    ]),
  saveLlmRouting: () => Promise.resolve(),
  probeEndpointModels: () => Promise.resolve([]),
  getStartupInfo: () =>
    Promise.resolve({
      cards_dir: "/cards",
      store: "/memory.db",
      config_dir: "/home/surfacepro7/.config/diorama",
      user_cards: [],
      characters: [],
    }),
}));

beforeEach(() => {
  getSettings.mockReset();
  getSettings.mockResolvedValue({
    chat_api_key: "",
    write_api_key: "",
    director_api_key: "",
    state_api_key: "",
    card_api_key: "",
    history_window: 20,
    history_records_per_turn: 10,
    delete_memories_with_session: false,
    self_write_rounds: 50,
    no_reply_notice: "此刻没有可回应的角色。",
card_tool_enabled: true,
portrait_endpoint: "http://127.0.0.1:8188",
portrait_workflow: "",
    portrait_model: "",
    portrait_timeout_secs: null,
    portrait_kind: "comfyui",
  });
  listPromptTemplates.mockReset();
  listPromptTemplates.mockResolvedValue([]);
  listSessions.mockReset();
  listSessions.mockResolvedValue([
    {
      session_id: "world_a",
      title: "江湖",
      turn_count: 12,
      last_user_message_at: 1_700_000_000_000,
      last_reply_at: 1_700_000_000_000,
    },
  ]);
  deleteSession.mockReset();
});

// 规则表只有一份，在 copyRules.ts。这一层唯一的不同是：只查可见文字，
// 并跳过只对源码有意义的规则（`JSX内裸模板`）——过滤在 RENDERED_RULES 里做。

/** dump 一个容器里所有可见文本节点（跳过 script/style）。 */
function visibleText(root: HTMLElement): string[] {
  const out: string[] = [];
  const walker = document.createTreeWalker(root, NodeFilter.SHOW_TEXT);
  while (walker.nextNode()) {
    const node = walker.currentNode as Text;
    const parent = node.parentElement;
    if (!parent) continue;
    const tag = parent.tagName.toLowerCase();
    if (tag === "script" || tag === "style") continue;
    const text = node.textContent?.trim() ?? "";
    if (text.length >= 2 && /[\u4e00-\u9fff]/.test(text)) out.push(text);
  }
  return out;
}

function violations(texts: string[]): string[] {
  return texts.flatMap((text) =>
    kindsOf(text, RENDERED_RULES).map((name) => `${name}: ${text}`),
  );
}

// 动态 import 设置页 + 全量渲染较重，全量套件并行跑时容易顶破 vitest
// 默认的 5s —— 那是负载超时，不是门禁松了。给足 20s，断言一个不减。
const GATE_TIMEOUT = 20_000;

describe("渲染后可见文案", () => {
  it("设置页各节的可见文字无违规", async () => {
    const { SettingsDialog } = await import("./settings/SettingsDialog");
    render(<SettingsDialog open onOpenChange={() => {}} />);
    await screen.findByRole("button", { name: "连接与模型" });

    // 默认页 + 每个导航页都要扫：控件文案分布在各页，只扫默认页会漏掉
    // 导演重试、状态重试、工具预算这些新接线的旋钮。
    const pages = ["连接与模型", "对话", "导演", "状态", "写入", "角色与立绘", "世界与数据"];
    const all: string[] = [];
    for (const page of pages) {
      fireEvent.click(screen.getByRole("button", { name: page }));
      all.push(...visibleText(screen.getByRole("dialog")));
    }
    expect(all.length).toBeGreaterThan(10);
    expect(violations(all)).toEqual([]);
  }, GATE_TIMEOUT);

  it("删除确认弹窗的可见文字无违规", async () => {
    const { SessionPicker } = await import("./sessions/SessionPicker");
    // 单独渲染确认弹窗的触发者，避免依赖 App 的全套 mock。
    render(<SessionPicker />);
    await screen.findByText("江湖");
    fireEvent.click(screen.getByLabelText("删除世界 江湖"));
    await screen.findByRole("alertdialog");
    const dialog = screen.getByRole("alertdialog");
    expect(visibleText(dialog).length).toBeGreaterThan(5);
    expect(violations(visibleText(dialog))).toEqual([]);
  }, GATE_TIMEOUT);
});

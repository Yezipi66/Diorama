import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, waitFor, fireEvent } from "@testing-library/react";

/**
 * 「进入世界」的二次确认。
 *
 * 裁决（#11 第 2 条）：**仅在角色正在生成回复时**二次确认。
 *
 * 这一条最容易被做错成「只要在跑就问」—— 那样用户每切一次世界都要
 * 多点一下，久了就成肌肉记忆地一路点过去，确认框就白设了。
 *
 * 判据是 **speaker-change**（有人被选中发言）→ **chat-output**（他说完了）。
 * 「进程在跑但正闲着」不该问。
 */

// jsdom 缺两样东西，而界面用得上：
// - `scrollIntoView`：叙事流滚到底用（`NarrativeStream` 的 bottomRef）。
// - `matchMedia`：sonner 的 Toaster 问「要不要减少动效」。
// 两个都是**环境**缺，不是代码错 —— 所以在这里补上，而不是改产品代码
// 去迁就测试环境。
if (!Element.prototype.scrollIntoView) {
  Element.prototype.scrollIntoView = function scrollIntoView() {};
}
if (typeof window.matchMedia !== "function") {
  Object.defineProperty(window, "matchMedia", {
    writable: true,
    configurable: true,
    value: (query: string) => ({
      media: query,
      matches: false,
      onchange: null,
      addEventListener: () => {},
      removeEventListener: () => {},
      addListener: () => {},
      removeListener: () => {},
      dispatchEvent: () => false,
    }),
  });
}

const getChatStatusMock = vi.fn();
const listSessionsMock = vi.fn();
const getSessionHistoryMock = vi.fn();
const groupTurnsMock = vi.fn();
const enterSessionMock = vi.fn();

vi.mock("./api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("./api")>();
  return {
    ...actual,
    getChatStatus: () => getChatStatusMock(),
    listSessions: () => listSessionsMock(),
    getSessionHistory: (id: string) => getSessionHistoryMock(id),
    getSessionHistoryPage: async (id: string) => ({
      messages: (await getSessionHistoryMock(id)) ?? [],
      hasMore: false,
      firstSeq: null,
    }),
    groupTurns: (id: string, limit: number) => groupTurnsMock(id, limit),
  };
});

vi.mock("./sessions/enterSession", () => ({
  enterSession: (session: unknown) => enterSessionMock(session),
}));

vi.mock("./sessions/WorldCreationWizard", () => ({
  WorldCreationWizard: ({
    open,
    onCreated,
  }: {
    open: boolean;
    onCreated: (sessionId: string) => void;
    onOpenLorebook: (sessionId: string) => void;
  }) =>
    open ? (
      <div data-testid="wizard">
        <button data-testid="stub-created" onClick={() => onCreated("story_00000099")}>
          创建完成
        </button>
      </div>
    ) : null,
}));

import App from "./App";

/** 后端推的事件：让 App 收到 speaker-change / chat-output。 */
type Handler = (payload: unknown) => void;
const listeners = new Map<string, Set<Handler>>();

vi.mock("@tauri-apps/api/event", () => ({
  listen: (event: string, handler: Handler) => {
    const set = listeners.get(event) ?? new Set<Handler>();
    set.add(handler);
    listeners.set(event, set);
    return Promise.resolve(() => set.delete(handler));
  },
}));

/**
 * 触发一条后端事件。
 *
 * 真 Tauri 的 `listen` 回调收到的是 `{ event, id, payload }`，handler 从
 * `payload` 里取数据。mock 必须照这个形状给 —— 直接把 payload 递给
 * handler 的话，订阅方（`useTauriEvent` 收到 `e.payload`）拿到的是
 * undefined。
 */
function emit(event: string, payload: unknown) {
  for (const handler of listeners.get(event) ?? []) {
    handler({ event, id: 0, payload });
  }
}

const SESSION = {
  session_id: "story_00000042",
  turn_count: 4,
  title: "云隐剑冢",
  last_user_message_at: 1_700_000_000_000,
  last_reply_at: 1_700_000_001_000,
};

describe("App：进入世界的二次确认", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    listeners.clear();
    getChatStatusMock.mockResolvedValue({
      running: true,
      session_id: "story_00000001",
      roster: [],
    });
    listSessionsMock.mockResolvedValue([SESSION]);
    getSessionHistoryMock.mockResolvedValue([]);
    groupTurnsMock.mockResolvedValue([]);
    enterSessionMock.mockResolvedValue({ ok: true, message: "已进入" });
  });

  /** 打开世界名下拉，点中那个会话（进只读预览）。 */
  async function openPreview() {
    const trigger = screen.getByLabelText("切换世界");
    fireEvent.click(trigger);
    const row = await screen.findByText("云隐剑冢");
    fireEvent.click(row);
    await waitFor(() => expect(screen.getByText("进入世界")).toBeTruthy());
  }

  it("空闲时进入世界：不问，直接切", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByLabelText("切换世界")).toBeTruthy());
    await openPreview();

    fireEvent.click(screen.getByText("进入世界"));

    await waitFor(() => expect(enterSessionMock).toHaveBeenCalledTimes(1));
    // 没有确认框：不该问。
    expect(screen.queryByText("现在切过去会打断正在生成的回答")).toBeNull();
  });

  it("角色正在生成回复时：先问确认", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByLabelText("切换世界")).toBeTruthy());

    // 有人被选中发言 —— 正在生成。
    emit("speaker-change", { character_id: "char_001", thought: null });
    await waitFor(() => {
      // 让 App 处理完这条事件
      expect(screen.getByLabelText("切换世界")).toBeTruthy();
    });

    await openPreview();
    fireEvent.click(screen.getByText("进入世界"));

    // 确认框出现了，而且**还没有**切。
    expect(
      await screen.findByText("现在切过去会打断正在生成的回答"),
    ).toBeTruthy();
    expect(enterSessionMock).not.toHaveBeenCalled();
  });

  it("确认之后才真的切", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByLabelText("切换世界")).toBeTruthy());

    emit("speaker-change", { character_id: "char_001", thought: null });
    await openPreview();
    fireEvent.click(screen.getByText("进入世界"));

    const confirm = await screen.findByText("切过去");
    fireEvent.click(confirm);

    await waitFor(() => expect(enterSessionMock).toHaveBeenCalledTimes(1));
    expect(enterSessionMock.mock.calls[0][0].session_id).toBe("story_00000042");
  });

  it("取消确认就不切", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByLabelText("切换世界")).toBeTruthy());

    emit("speaker-change", { character_id: "char_001", thought: null });
    await openPreview();
    fireEvent.click(screen.getByText("进入世界"));

    const cancel = await screen.findByText("先说完");
    fireEvent.click(cancel);

    await waitFor(() =>
      expect(screen.queryByText("现在切过去会打断正在生成的回答")).toBeNull(),
    );
    expect(enterSessionMock).not.toHaveBeenCalled();
  });

  it("角色说完了：又变成直接切，不问", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByLabelText("切换世界")).toBeTruthy());

    emit("speaker-change", { character_id: "char_001", thought: null });
    emit("chat-output", {
      text: "无妨。",
      character_name: "剑修",
      turn_id: "t1",
      speaker_id: "char_001",
    });

    await openPreview();
    fireEvent.click(screen.getByText("进入世界"));

    await waitFor(() => expect(enterSessionMock).toHaveBeenCalledTimes(1));
    expect(screen.queryByText("现在切过去会打断正在生成的回答")).toBeNull();
  });

  /** 下拉里的「新建世界」打开四步向导，不再走旧的启动后引导。 */
  it("下拉里的「新建世界」能打开四步向导", async () => {
    render(<App />);
    await waitFor(() => expect(screen.getByLabelText("切换世界")).toBeTruthy());

    fireEvent.click(screen.getByLabelText("切换世界"));
    const picker = await screen.findByText("新建世界", {
      selector: '[data-slot="session-picker"] button',
    });
    fireEvent.click(picker);

    await waitFor(() => expect(screen.getByTestId("wizard")).toBeTruthy());
  });
});

describe("App：新建世界完成", () => {
  it("创建成功后刷新状态，并且不再摆出旧的准备面板", async () => {
    getChatStatusMock.mockResolvedValue({ running: false, session_id: null, roster: [] });
    listSessionsMock.mockResolvedValue([]);
    render(<App />);
    await waitFor(() => expect(getChatStatusMock).toHaveBeenCalled());

    fireEvent.click(screen.getByLabelText("切换世界"));
    const picker = await screen.findByText("新建世界", {
      selector: '[data-slot="session-picker"] button',
    });
    fireEvent.click(picker);
    fireEvent.click(await screen.findByTestId("stub-created"));

    await waitFor(() => expect(getChatStatusMock.mock.calls.length).toBeGreaterThanOrEqual(2));
    expect(screen.queryByTestId("world-setup")).toBeNull();
    expect(screen.queryByText("进入世界前的准备")).toBeNull();
  });
});

import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { RetryPanel, stripSpeakerPrefix } from "./RetryPanel";

const getSettings = vi.fn();
const replyCandidates = vi.fn();
const candidatesFor = vi.fn();
const replaceReplyText = vi.fn();
const editLineText = vi.fn();

vi.mock("../api", () => ({
  getSettings: () => getSettings(),
  replyCandidates: (sessionId: string, turnId: string, count?: number, _callId?: string, speaker?: string) => {
    candidatesFor(speaker);
    return replyCandidates(sessionId, turnId, count);
  },
  replaceReplyText: (sessionId: string, turnId: string, text: string) =>
    replaceReplyText(sessionId, turnId, text),
  editLineText: (sessionId: string, turnId: string, text: string) => editLineText(sessionId, turnId, text),
  newCallId: () => "call-test",
  cancelLlmCall: () => Promise.resolve(),
  isCancelled: (e: unknown) => String(e).includes("已取消"),
}));
vi.mock("sonner", () => ({ toast: { success: vi.fn() } }));

const TARGET = { turnId: "t7", speaker: "苏晚", text: "我没事。" };

describe("stripSpeakerPrefix", () => {
  it("剥掉全角冒号的名字前缀（老数据把名字写进了正文）", () => {
    expect(stripSpeakerPrefix("米迦勒：（放慢半步）规矩我只说一遍", "米迦勒")).toBe(
      "（放慢半步）规矩我只说一遍",
    );
  });

  it("半角冒号也认", () => {
    expect(stripSpeakerPrefix("苏晚: 你来了", "苏晚")).toBe("你来了");
  });

  it("别人的前缀与没有前缀的正文都原样返回", () => {
    expect(stripSpeakerPrefix("加百列：我来了", "米迦勒")).toBe("加百列：我来了");
    expect(stripSpeakerPrefix("没有前缀的一句", "苏晚")).toBe("没有前缀的一句");
  });
});

const baseSettings = (over: Partial<{ reply_candidates: number; reply_autogen: boolean }> = {}) => ({
  reply_candidates: 3,
  reply_autogen: true,
  ...over,
});

function mount(onClose = vi.fn(), onReplaced = vi.fn()) {
  render(<RetryPanel sessionId="s1" target={TARGET} onClose={onClose} onReplaced={onReplaced} />);
  return { onClose, onReplaced };
}

beforeEach(() => {
  getSettings.mockReset();
  getSettings.mockResolvedValue(baseSettings());
  replyCandidates.mockReset();
  candidatesFor.mockReset();
  replyCandidates.mockResolvedValue(["我没事，真的。", "只是有点累。", "先走吧。"]);
  replaceReplyText.mockReset();
  replaceReplyText.mockResolvedValue({ cancelled: 1, kept: 1 });
  editLineText.mockReset();
  editLineText.mockResolvedValue({ cancelled: 0, kept: 0 });
});

describe("修改这句台词的面板", () => {
  it("打开就按设置的条数要候选", async () => {
    mount();
    await waitFor(() => expect(screen.getByText("只是有点累。")).toBeTruthy());

    // 条数传空 = 用设置里的数；一次请求出 N 句，不是 N 次请求。
    expect(replyCandidates).toHaveBeenCalledWith("s1", "t7", undefined);
    expect(screen.getByText("我没事，真的。")).toBeTruthy();
    expect(screen.getByText("先走吧。")).toBeTruthy();
  });

  it("自动生成关掉时一次请求都不发，只留一个「生成候选」", async () => {
    getSettings.mockResolvedValue(baseSettings({ reply_autogen: false }));
    mount();

    await waitFor(() => expect(screen.getByText(/暂无候选/)).toBeTruthy());
    expect(replyCandidates).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: /生成候选/ }));
    await waitFor(() => expect(replyCandidates).toHaveBeenCalledTimes(1));
    expect(await screen.findByText("只是有点累。")).toBeTruthy();
  });

  it("设置读不到时不猜「自动生成」——那是替用户付钱", async () => {
    getSettings.mockRejectedValue("读不到设置");
    mount();
    await waitFor(() => expect(screen.getByText(/暂无候选/)).toBeTruthy());
    expect(replyCandidates).not.toHaveBeenCalled();
  });

  it("挑一条候选 = 重新生成：走顶替那条路", async () => {
    const { onReplaced, onClose } = mount();
    await waitFor(() => expect(screen.getByText("只是有点累。")).toBeTruthy());

    fireEvent.click(screen.getByText("只是有点累。"));
    fireEvent.click(screen.getByRole("button", { name: "用这句" }));

    await waitFor(() => expect(replaceReplyText).toHaveBeenCalledWith("s1", "t7", "只是有点累。"));
    await waitFor(() => expect(onReplaced).toHaveBeenCalledWith({ cancelled: 1, kept: 1 }));
    expect(editLineText).not.toHaveBeenCalled();
    expect(onClose).toHaveBeenCalled();
  });

  it("手改文字 = 编辑：走留版本那条路，改字会清掉选中的候选", async () => {
    mount();
    await waitFor(() => expect(screen.getByText("只是有点累。")).toBeTruthy());
    const box = screen.getByLabelText("发言内容") as HTMLTextAreaElement;
    expect(box.value).toBe("我没事。");

    fireEvent.click(screen.getByText("只是有点累。"));
    fireEvent.change(box, { target: { value: "别担心。" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => expect(editLineText).toHaveBeenCalledWith("s1", "t7", "别担心。"));
    expect(replaceReplyText).not.toHaveBeenCalled();
  });

  it("玩家的话只有手改，不要候选", async () => {
    render(
      <RetryPanel
        sessionId="s1"
        target={{ ...TARGET, speaker: "我", role: "user" }}
        onClose={vi.fn()}
        onReplaced={vi.fn()}
      />,
    );
    await waitFor(() => expect(getSettings).toHaveBeenCalled());
    expect(screen.queryByRole("button", { name: /生成候选/ })).toBeNull();
    expect(replyCandidates).not.toHaveBeenCalled();
  });

  it("刷新只换那一条，别的不动", async () => {
    mount();
    await waitFor(() => expect(screen.getByText("先走吧。")).toBeTruthy());

    replyCandidates.mockResolvedValueOnce(["换过的一句。"]);
    const refreshButtons = screen.getAllByLabelText("重新生成该条");
    fireEvent.click(refreshButtons[1]);

    await waitFor(() => expect(screen.getByText("换过的一句。")).toBeTruthy());
    // 只请求一条，位置是第二条。
    expect(replyCandidates).toHaveBeenLastCalledWith("s1", "t7", 1);
    expect(screen.getByText("我没事，真的。")).toBeTruthy();
    expect(screen.queryByText("只是有点累。")).toBeNull();
  });

  it("保存失败时留在面板上并说明原因", async () => {
    replaceReplyText.mockRejectedValue("这句话已经被替换过一次");
    const { onClose } = mount();
    await waitFor(() => expect(screen.getByText("我没事，真的。")).toBeTruthy());

    fireEvent.click(screen.getByText("我没事，真的。"));
    fireEvent.click(screen.getByRole("button", { name: "用这句" }));
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("这句话已经被替换过一次"),
    );
    expect(onClose).not.toHaveBeenCalled();
  });

  it("六条候选时列表自己滚，面板高度有上限", async () => {
    // owner 问过「一次生成 6 条会自动调整高度吗」：整块面板跟着长，会把页脚的
    // 「替换」推出屏幕。上限在列表上，标题、自定义框与页脚都不动。
    replyCandidates.mockResolvedValue(
      Array.from({ length: 6 }, (_, i) => `第 ${i + 1} 句候选。`),
    );
    mount();
    await waitFor(() => expect(screen.getByText("第 6 句候选。")).toBeTruthy());

    // 中间区（原句 + 候选 + 自定义）自己滚，页脚固定 —— 否则「替换」会被推出屏幕。
    const body = document.querySelector('[data-slot="rewrite-body"]') as HTMLElement;
    expect(body.className).toContain("min-h-0");
    expect(body.className).toContain("overflow-y-auto");
  });

  it("没挑候选、文字也没改时不发请求", async () => {
    getSettings.mockResolvedValue(baseSettings({ reply_autogen: false }));
    mount();
    await waitFor(() => expect(screen.getByText(/暂无候选/)).toBeTruthy());
    const button = screen.getByRole("button", { name: "保存" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    fireEvent.click(button);
    expect(replaceReplyText).not.toHaveBeenCalled();
    expect(editLineText).not.toHaveBeenCalled();
  });

  it("换了说话人：旧候选作废，再生成按新说话人", async () => {
    render(
      <RetryPanel
        sessionId="s1"
        target={{ ...TARGET, role: "character", speakerId: "char_1" }}
        speakers={[
          { id: "char_1", name: "苏晚", present: true },
          { id: "char_2", name: "林夏", present: true },
        ]}
        onClose={vi.fn()}
        onReplaced={vi.fn()}
      />,
    );
    await waitFor(() => expect(screen.getByText("只是有点累。")).toBeTruthy());
    expect(candidatesFor).toHaveBeenLastCalledWith(undefined);

    fireEvent.change(screen.getByLabelText("角色"), { target: { value: "char_2" } });
    expect(screen.queryByText("只是有点累。")).toBeNull();
    //  换人本身不花钱：不自动再请求一次。
    expect(replyCandidates).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByText("生成候选"));
    await waitFor(() => expect(candidatesFor).toHaveBeenLastCalledWith("char_2"));
  });
});

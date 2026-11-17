import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { SessionPicker } from "./SessionPicker";
import { DELETE_MEMORIES_LABEL } from "../settings/sessionLabels";

/**
 * 删世界的入口（issue #54）。
 *
 * # 这个文件盯的是「用户点了之后会发生什么」，不是样式
 *
 * issue 点名的几条：
 *
 * | 要求 | 测试 |
 * |---|---|
 * | 确认弹窗出现，且文案提到记忆和角色卡 | `the_dialog_says_what_gets_deleted` |
 * | 取消 → 没删 | `cancelling_deletes_nothing` |
 * | 弹窗里显示开关的当前状态 | `the_dialog_shows_the_switch_as_it_stands_on` |
 * | 开关关着时弹窗说「只删名字」 | `with_the_switch_off_the_dialog_says_only_the_name_goes` |
 *
 * # 为什么要 mock 掉 api
 *
 * 真删一个世界要一个真实的库、真实的事务、真实的进程停止。那是
 * `dio_store` 的 `session_removal.rs` 和 Tauri 命令该管的事，已经在那边测了。
 * 这里要测的是**界面在这几种输入下给用户看什么、发什么请求**，所以把 api
 * 换成记录调用的桩。
 */

const sessions = [
  {
    session_id: "world_a",
    title: "江湖",
    turn_count: 12,
    last_user_message_at: 1_700_000_000_000,
    last_reply_at: 1_700_000_000_000,
  },
  {
    session_id: "world_b",
    title: "书院",
    turn_count: 3,
    last_user_message_at: null,
    last_reply_at: null,
  },
];

const deleteSession = vi.fn();
const getSettings = vi.fn();
const listSessions = vi.fn();

vi.mock("../api", () => ({
  listSessions: () => listSessions(),
  getSettings: () => getSettings(),
  deleteSession: (id: string, memories: boolean) =>
    deleteSession(id, memories),
}));

beforeEach(() => {
  deleteSession.mockReset();
  deleteSession.mockResolvedValue("已删除世界 world_a：台词 12 条、记忆 3 条");
  getSettings.mockReset();
  getSettings.mockResolvedValue({ delete_memories_with_session: true });
  listSessions.mockReset();
  listSessions.mockResolvedValue(sessions);
});

/** 点开某一行的删除按钮（它平时是 opacity-0，但还在 DOM 里）。 */
async function askToDelete(title: string) {
  render(<SessionPicker />);
  await screen.findByText(title);
  fireEvent.click(screen.getByLabelText(`删除世界 ${title}`));
  await screen.findByRole("alertdialog");
}

describe("删世界的入口", () => {
  it("confirmation dialog names the memories and reassures about cards", async () => {
    await askToDelete("江湖");

    const dialog = screen.getByRole("alertdialog");
    expect(dialog.textContent).toContain("发言记录、角色状态、记忆、修订与待写提案");
    expect(dialog.textContent).toContain("角色卡与世界设定不受影响");
    // 终态动作要说明白，否则用户以为能撤销。
    expect(dialog.textContent).toContain("无法撤销");
  });

  it("cancelling deletes nothing", async () => {
    await askToDelete("江湖");
    fireEvent.click(screen.getByRole("button", { name: "取消" }));

    // 弹窗关掉，且一次删除请求都没发出去。
    await waitFor(() =>
      expect(screen.queryByRole("alertdialog")).toBeNull(),
    );
    expect(deleteSession).not.toHaveBeenCalled();
  });

  it("confirming sends the id and the switch value from settings", async () => {
    await askToDelete("江湖");
    fireEvent.click(screen.getByRole("button", { name: "删除" }));

    await waitFor(() => expect(deleteSession).toHaveBeenCalledTimes(1));
    expect(deleteSession).toHaveBeenCalledWith("world_a", true);
  });

  it("the dialog shows the switch as it stands on", async () => {
    getSettings.mockResolvedValue({ delete_memories_with_session: true });
    await askToDelete("江湖");

    const dialog = screen.getByRole("alertdialog");
    expect(dialog.textContent).toContain("发言记录、角色状态、记忆、修订与待写提案");
    expect(dialog.textContent).not.toContain("仅移除该世界在列表中的条目");
  });

  it("with the switch off the dialog says only the name goes", async () => {
    getSettings.mockResolvedValue({ delete_memories_with_session: false });
    await askToDelete("江湖");

    const dialog = screen.getByRole("alertdialog");
    expect(dialog.textContent).toContain("仅移除该世界在列表中的条目");
    // 不能给出会一并删除记忆的印象——用户看到的就是他不会丢记忆。
    expect(dialog.textContent).not.toContain("本次删除将移除");
    // 设置项名字取自设置页常量，改名不会只改到这一半。
    expect(dialog.textContent).toContain(`「${DELETE_MEMORIES_LABEL}」未启用`);

    // 而且提交的是 false，不是猜的 true。
    fireEvent.click(screen.getByRole("button", { name: "删除" }));
    await waitFor(() => expect(deleteSession).toHaveBeenCalledWith("world_a", false));
  });

  it("when the switch cannot be read the dialog refuses to guess and offers a jump", async () => {
    getSettings.mockRejectedValue(new Error("boom"));
    const onOpenMemorySetting = vi.fn();
    render(<SessionPicker onOpenMemorySetting={onOpenMemorySetting} />);
    await screen.findByText("江湖");
    fireEvent.click(screen.getByLabelText("删除世界 江湖"));
    await screen.findByRole("alertdialog");

    const dialog = screen.getByRole("alertdialog");
    // 猜一个值等于在用户不知情时删掉（或留下）记忆。错误句里的设置项名字
    // 必须取自设置页的标签常量——写死的话改名就分叉。
    expect(dialog.textContent).toContain(
      `「${DELETE_MEMORIES_LABEL}」的设置状态读取失败，因此删除操作暂不可用`,
    );
    // **不用 jest-dom 的 `toBeDisabled`** —— 仓库里没有引它的 setup，
    // 所以断言直接看 DOM 属性（与 KeySection.test.tsx 同一做法）。
    const confirm = screen.getByRole("button", { name: "删除" }) as HTMLButtonElement;
    expect(confirm.disabled).toBe(true);

    // 跳转按钮：点它关掉确认弹窗并调用回调。按钮文字不写死节名——
    // 设置页那一节改名时，文案不会跟着分叉。
    fireEvent.click(screen.getByRole("button", { name: "打开删除设置" }));
    expect(onOpenMemorySetting).toHaveBeenCalledTimes(1);
    await waitFor(() => expect(screen.queryByRole("alertdialog")).toBeNull());
    expect(deleteSession).not.toHaveBeenCalled();
  });

  it("a failed delete keeps the dialog open and shows why", async () => {
    deleteSession.mockRejectedValue(new Error("数据库锁住了"));
    await askToDelete("江湖");
    fireEvent.click(screen.getByRole("button", { name: "删除" }));

    await waitFor(() =>
      expect(screen.getByRole("alertdialog").textContent).toContain(
        "数据库锁住了",
      ),
    );
    // 弹窗必须还开着 —— 关掉就等于告诉用户「删成功了」。
    expect(screen.getByRole("alertdialog")).toBeTruthy();
  });

  it("a successful delete tells the caller so it can leave the world", async () => {
    const onDeleted = vi.fn();
    render(<SessionPicker onDeleted={onDeleted} />);
    await screen.findByText("江湖");
    fireEvent.click(screen.getByLabelText("删除世界 江湖"));
    await screen.findByRole("alertdialog");
    fireEvent.click(screen.getByRole("button", { name: "删除" }));

    await waitFor(() => expect(onDeleted).toHaveBeenCalledWith("world_a"));
  });
});

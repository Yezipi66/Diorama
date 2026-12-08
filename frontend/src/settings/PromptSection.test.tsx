import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { PromptSection } from "./PromptSection";
import type { PromptTemplate } from "../api";

/**
 * 设置页第二节：Prompt 模板可编辑（内置默认 + 用户覆盖文件 + 恢复默认 + 高风险警告）。
 *
 * # 为什么不拦
 *
 * 所有者裁决（2026-10-21）：**提示词的每一部分都是用户的，包括输出格式**，
 * 一个改写永远不被拒绝。所以这里的做法是**把后果说清楚**，而不是拦。
 *
 * 拦会有两个坏处：用户改一句话被程序拒绝，他不知道为什么；或者程序默默
 * 接受了一个残缺的模板，模型从此按残缺的提示词工作，而界面上什么都没有。
 * **说清楚**至少让人知道自己在做什么。
 */

const builtin = "最多 {%max%} 个。\n封闭表：{%vocab%}\n只输出 JSON。";

function template(overrides: Partial<PromptTemplate> = {}): PromptTemplate {
  return {
    id: "write_judge",
    lane: "write",
    title: "记忆写入判定",
    active: builtin,
    source: "builtin",
    builtin,
    issues: [],
    ...overrides,
  };
}

/** `api` 模块的命令在测试里是假的 —— 记下调用，便于断言。 */
const saveMock = vi.fn();
const resetMock = vi.fn();

vi.mock("../api", async () => {
  const actual = await vi.importActual<typeof import("../api")>("../api");
  return {
    ...actual,
    savePromptTemplate: (...args: unknown[]) => saveMock(...args),
    resetPromptTemplate: (...args: unknown[]) => resetMock(...args),
  };
});

beforeEach(() => {
  saveMock.mockReset();
  resetMock.mockReset();
  saveMock.mockResolvedValue([]);
  resetMock.mockResolvedValue(undefined);
});

describe("Prompt 模板一节", () => {
  it("改写里少了变量时，说清少了哪一个", () => {
    // 少了 `{%vocab%}` = 封闭类目表没了 = 模型会自己编词，而程序拒收表外的词，
    // **带类目的候选记忆整条被丢掉，界面上没有任何提示**。这件事必须说出来。
    render(
      <PromptSection
        templates={[template()]}
        loading={false}
        onReload={() => {}}
      />,
    );

    const editor = screen.getByLabelText("编辑「记忆写入判定」的提示词");
    fireEvent.change(editor, { target: { value: "最多 {%max%} 个。" } });

    const alerts = screen.getAllByRole("alert").map((a) => a.textContent ?? "");
    expect(alerts.some((t) => t.includes("{%vocab%}"))).toBe(true);
  });

  it("变量名拼错了会说「不是这个提示词的变量」", () => {
    // 拼错的变量会**原样发给模型** —— 模型很可能照抄进输出。
    render(
      <PromptSection
        templates={[template()]}
        loading={false}
        onReload={() => {}}
      />,
    );

    const editor = screen.getByLabelText("编辑「记忆写入判定」的提示词");
    fireEvent.change(editor, { target: { value: "最多 {%max%} 个。{%vocb%}" } });

    const alerts = screen.getAllByRole("alert").map((a) => a.textContent ?? "");
    expect(alerts.some((t) => t.includes("{%vocb%}"))).toBe(true);
  });

  it("没改动就没有警告", () => {
    render(
      <PromptSection
        templates={[template()]}
        loading={false}
        onReload={() => {}}
      />,
    );
    expect(screen.queryAllByRole("alert")).toHaveLength(0);
  });

  it("保存把改写交给后端，并把后端返回的 issues 显示出来", async () => {
    saveMock.mockResolvedValue([
      { severity: "high", message: "删掉了 {%vocab%}（封闭类目表）。模型会自己编词…" },
    ]);

    render(
      <PromptSection
        templates={[template()]}
        loading={false}
        onReload={() => {}}
      />,
    );

    const editor = screen.getByLabelText("编辑「记忆写入判定」的提示词");
    fireEvent.change(editor, { target: { value: "我的改写" } });
    fireEvent.click(screen.getByRole("button", { name: "保存" }));

    await waitFor(() => {
      expect(saveMock).toHaveBeenCalledWith("write_judge", "我的改写");
    });
    // 后端给的才是权威结论 —— 它的措辞带着 `carries` / `if_missing`。
    await waitFor(() => {
      expect(document.body.textContent ?? "").toContain("封闭类目表");
    });
  });

  it("没有改动的模板不显示「恢复默认」（没什么可恢复的）", () => {
    // 「恢复默认」= 删掉 `<id>.txt`。没改写过就没有那个文件，按钮没有意义。
    render(
      <PromptSection
        templates={[template()]}
        loading={false}
        onReload={() => {}}
      />,
    );
    const reset = screen.getByRole("button", { name: /恢复默认/ }) as HTMLButtonElement;
    expect(reset.disabled).toBe(true);
  });

  it("已改写的模板能「恢复默认」，且要先确认", async () => {
    resetMock.mockResolvedValue(undefined);
    render(
      <PromptSection
        templates={[template({ source: "sha256:abc123", active: "我的改写" })]}
        loading={false}
        onReload={() => {}}
      />,
    );

    const reset = screen.getByRole("button", { name: /恢复默认/ }) as HTMLButtonElement;
    expect(reset.disabled).toBe(false);
    fireEvent.click(reset);

    // 先弹确认 —— 恢复默认会**删掉用户自己写的那一版**，找不回来。
    const dialog = await screen.findByRole("alertdialog");
    expect(dialog.textContent ?? "").toContain("无法恢复");
    expect(resetMock).not.toHaveBeenCalled();
  });

  it("「查看默认」能随时看到内置原文", () => {
    render(
      <PromptSection
        templates={[template()]}
        loading={false}
        onReload={() => {}}
      />,
    );

    const toggle = screen.getByRole("button", { name: "查看默认" });
    expect(toggle.getAttribute("aria-expanded")).toBe("false");
    fireEvent.click(toggle);
    expect(screen.getByRole("button", { name: "收起默认" }).getAttribute("aria-expanded")).toBe(
      "true",
    );
  });

  it("高风险警告说清「什么时候生效」", () => {
    // 模板是**读盘一次**的（`OnceLock`），所以改写不会影响正在跑的那局。
    // 这条如果不写，用户会以为改了就立刻变，然后去追一个没变的行为。
    render(
      <PromptSection
        templates={[template()]}
        loading={false}
        onReload={() => {}}
      />,
    );
    const text = document.body.textContent ?? "";
    expect(text).toContain("提示词直接决定模型如何判断");
    expect(text).toContain("生效");
  });
});

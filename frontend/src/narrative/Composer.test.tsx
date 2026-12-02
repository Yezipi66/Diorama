import { describe, it, expect, vi } from "vitest";
import { render, screen, fireEvent, act } from "@testing-library/react";
import { Composer } from "./Composer";

/**
 * 发送按钮的三个状态（#47）。
 *
 * 所有者原话：「LLM 在回复的时候右边的 → 变成转圈的图标，但是一旦有输入就
 * 立马变成 →（需要和普通的情况换个颜色）」。
 */

function arrow() {
  return screen.queryByTestId("send-arrow");
}

function spinner() {
  return screen.queryByTestId("send-spinner");
}

describe("Composer", () => {
  it("未开局时输入框禁用并显示原因", () => {
    render(
      <Composer onSend={async () => {}} disabled disabledReason="当前没有进行中的对话" />,
    );
    const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
    expect(textarea.disabled).toBe(true);
    expect(screen.getByText("当前没有进行中的对话")).toBeTruthy();
  });

  it("正常状态下输入框可用", () => {
    render(<Composer onSend={async () => {}} />);
    const textarea = screen.getByRole("textbox") as HTMLTextAreaElement;
    expect(textarea.disabled).toBe(false);
  });

  // ── #47 ──────────────────────────────────────────────────────────────────

  it("模型在回答、输入框是空的时候，箭头变成转圈", () => {
    render(<Composer onSend={async () => {}} generating />);
    expect(spinner()).toBeTruthy();
    expect(arrow()).toBeNull();
  });

  it("转圈时按钮不可点 —— 那时候没有东西可发", () => {
    render(<Composer onSend={async () => {}} generating />);
    const button = screen.getByRole("button", { name: "等待回复" }) as HTMLButtonElement;
    expect(button.disabled).toBe(true);
  });

  it("一旦有输入，立刻变回箭头 —— 即使模型还在回答", () => {
    render(<Composer onSend={async () => {}} generating />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "下一句" } });
    expect(spinner()).toBeNull();
    expect(arrow()).toBeTruthy();
  });

  it("回答中那个箭头是灰的，和普通状态的箭头颜色不同", () => {
    // 空闲 + 有字 → 普通箭头（text-primary）
    const idle = render(<Composer onSend={async () => {}} />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "一句话" } });
    const idleClass = arrow()!.getAttribute("class") ?? "";
    expect(idleClass).toContain("text-primary");
    idle.unmount();

    // 回答中 + 有字 → 灰箭头（text-muted-foreground）
    render(<Composer onSend={async () => {}} generating />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "一句话" } });
    const busyClass = arrow()!.getAttribute("class") ?? "";
    expect(busyClass).toContain("text-muted-foreground");
    expect(busyClass).not.toContain("text-primary");
  });

  it("回答中那句可以点，发出去（排队到这一轮之后）", async () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} generating />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "排队的一句" } });
    const button = screen.getByRole("button", { name: "发送" }) as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    fireEvent.click(button);
    expect(onSend).toHaveBeenCalledWith("排队的一句");
  });

  it("空闲、没有输入时是箭头，不是转圈", () => {
    render(<Composer onSend={async () => {}} />);
    expect(spinner()).toBeNull();
    expect(arrow()).toBeTruthy();
  });

  // ── IME 组字（fcitx5 + Linux + Tauri / WebKit2GTK）──────────────────────
  // 中文输入法确认候选词的那颗 Enter 不能把拼音半成品发出去，也不能清空输入框。

  it("组字中 isComposing=true 的 Enter 不发送", () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} />);
    const box = screen.getByRole("textbox") as HTMLTextAreaElement;
    fireEvent.change(box, { target: { value: "nihao" } });
    fireEvent.keyDown(box, { key: "Enter", isComposing: true });
    expect(onSend).not.toHaveBeenCalled();
    expect(box.value).toBe("nihao");
  });

  it("WebKit 提前发出的 keyCode=229 Enter 不发送", () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} />);
    const box = screen.getByRole("textbox");
    fireEvent.change(box, { target: { value: "nihao" } });
    fireEvent.keyDown(box, { key: "Enter", keyCode: 229 });
    expect(onSend).not.toHaveBeenCalled();
  });

  it("compositionend 同一轮里的 Enter 仍被拦住（WebKit 事件顺序相反）", () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} />);
    const box = screen.getByRole("textbox");
    fireEvent.change(box, { target: { value: "nihao" } });
    fireEvent.compositionStart(box);
    // 清标志被推迟到 setTimeout(0)，同步栈里这颗 Enter 仍算组字中。
    fireEvent.compositionEnd(box);
    fireEvent.keyDown(box, { key: "Enter", isComposing: false });
    expect(onSend).not.toHaveBeenCalled();
  });

  it("组字中途失焦会复位标志，之后的 Enter 正常发送", async () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} />);
    const box = screen.getByRole("textbox");
    fireEvent.change(box, { target: { value: "你好" } });
    fireEvent.compositionStart(box);
    fireEvent.focusOut(box);
    await act(async () => {
      fireEvent.keyDown(box, { key: "Enter" });
    });
    expect(onSend).toHaveBeenCalledWith("你好");
  });

  it("普通 Enter 依旧发送（守卫不误伤正常输入）", async () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} />);
    const box = screen.getByRole("textbox");
    fireEvent.change(box, { target: { value: "一句话" } });
    await act(async () => {
      fireEvent.keyDown(box, { key: "Enter" });
    });
    expect(onSend).toHaveBeenCalledWith("一句话");
  });
});

// ── 帮我回复（灯泡）─────────────────────────────────────────────────────
//
// 一个入口、一条明确边界：输入框为空时才可用。因此这里的用例不是「点了有没有
// 反应」，而是「它在不该出手的时候不出手」——覆盖用户已经写了一半的那句话，
// 比不给这个按钮更糟。

describe("Composer 的「帮我回复」", () => {
  const bulb = () => screen.queryByRole("button", { name: "帮我回复" });

  it("不传 onDraft 就不画灯泡（没有对话在跑时它没有意义）", () => {
    render(<Composer onSend={async () => {}} />);
    expect(bulb()).toBeNull();
  });

  it("灯泡在发送箭头左边", () => {
    render(<Composer onSend={async () => {}} onDraft={async () => "你的句子"} />);
    const icon = screen.getByTestId("draft-icon");
    const arrowNode = screen.getByTestId("send-arrow");
    // 同一个父容器里，灯泡在箭头之前 —— 位置是这次要求的，不是巧合。
    expect(icon.closest("button")!.parentElement).toBe(arrowNode.closest("button")!.parentElement);
    expect(
      icon.closest("button")!.compareDocumentPosition(arrowNode.closest("button")!) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("点了就把模型写的那句填进输入框", async () => {
    const onDraft = vi.fn(async () => "我跟你一起走。");
    render(<Composer onSend={async () => {}} onDraft={onDraft} />);
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    expect(onDraft).toHaveBeenCalledTimes(1);
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("我跟你一起走。");
  });

  it("等模型时灯泡转圈且不可点，连点不会发两次", async () => {
    let release: (value: string) => void = () => {};
    const onDraft = vi.fn(
      () =>
        new Promise<string>((resolve) => {
          release = resolve;
        }),
    );
    render(<Composer onSend={async () => {}} onDraft={onDraft} />);
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    expect(screen.getByTestId("draft-spinner")).toBeTruthy();
    const button = bulb() as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    await act(async () => {
      fireEvent.click(button);
      release("一句话");
    });
    expect(onDraft).toHaveBeenCalledTimes(1);
  });

  it("拿到空串时输入框保持原样（失败已经由上层显示）", async () => {
    render(<Composer onSend={async () => {}} onDraft={async () => ""} />);
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("");
  });

  it("输入框里已经有字时不可用 —— 那是「补完」，不是这个功能", () => {
    render(<Composer onSend={async () => {}} onDraft={async () => "一句"} />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "我已经写了半" } });
    const button = bulb() as HTMLButtonElement;
    expect(button.disabled).toBe(true);
    expect(button.getAttribute("title")).toContain("输入框为空时才可用");
  });

  it("未开局时也不可用", () => {
    render(<Composer onSend={async () => {}} onDraft={async () => "一句"} disabled />);
    expect((bulb() as HTMLButtonElement).disabled).toBe(true);
  });
});

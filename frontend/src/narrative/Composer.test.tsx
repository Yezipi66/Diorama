import { describe, it, expect, vi, beforeAll } from "vitest";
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

  it("传了 onStop 时转圈就是停止按钮，点一次后禁用直到回合结束", async () => {
    const onStop = vi.fn(async () => {});
    const { rerender } = render(<Composer onSend={async () => {}} generating onStop={onStop} />);
    const button = screen.getByRole("button", { name: "停止回复" }) as HTMLButtonElement;
    expect(button.disabled).toBe(false);
    expect(screen.getByTestId("stop-icon")).toBeTruthy();
    fireEvent.click(button);
    expect(onStop).toHaveBeenCalledTimes(1);
    const stopping = (await screen.findByRole("button", { name: "正在停止" })) as HTMLButtonElement;
    expect(stopping.disabled).toBe(true);
    // 回合结束：回到普通发送按钮；下一轮又能停。
    rerender(<Composer onSend={async () => {}} generating={false} onStop={onStop} />);
    rerender(<Composer onSend={async () => {}} generating onStop={onStop} />);
    expect((screen.getByRole("button", { name: "停止回复" }) as HTMLButtonElement).disabled).toBe(false);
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
    expect(onSend).toHaveBeenCalledWith("排队的一句", []);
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
    expect(onSend).toHaveBeenCalledWith("你好", []);
  });

  it("普通 Enter 依旧发送（守卫不误伤正常输入）", async () => {
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} />);
    const box = screen.getByRole("textbox");
    fireEvent.change(box, { target: { value: "一句话" } });
    await act(async () => {
      fireEvent.keyDown(box, { key: "Enter" });
    });
    expect(onSend).toHaveBeenCalledWith("一句话", []);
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
    render(<Composer onSend={async () => {}} onDraft={async () => ["你的句子"]} />);
    const icon = screen.getByTestId("draft-icon");
    const arrowNode = screen.getByTestId("send-arrow");
    expect(icon.closest("button")!.parentElement).toBe(arrowNode.closest("button")!.parentElement);
    expect(
      icon.closest("button")!.compareDocumentPosition(arrowNode.closest("button")!) &
        Node.DOCUMENT_POSITION_FOLLOWING,
    ).toBeTruthy();
  });

  it("等待时先摆三张转圈的占位，句子到了原位替换", async () => {
    let resolve: (lines: string[]) => void = () => {};
    const onDraft = vi.fn(() => new Promise<string[]>((r) => (resolve = r)));
    render(<Composer onSend={async () => {}} onDraft={onDraft} />);
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    expect(screen.getAllByTestId("idea-pending")).toHaveLength(3);
    expect(screen.queryByTestId("idea-card")).toBeNull();
    await act(async () => resolve(["一", "二", "三"]));
    expect(screen.queryByTestId("idea-pending")).toBeNull();
    expect(screen.getAllByTestId("idea-card")).toHaveLength(3);
  });

  it("点了摆出灵感卡片，点一张填进输入框", async () => {
    const onDraft = vi.fn(async () => ["我跟你一起走。", "你先说清楚。", "转身离开"]);
    render(<Composer onSend={async () => {}} onDraft={onDraft} />);
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    expect(onDraft).toHaveBeenCalledTimes(1);
    const cards = screen.getAllByTestId("idea-card");
    expect(cards).toHaveLength(3);
    fireEvent.click(cards[1]);
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("你先说清楚。");
    expect(screen.queryByTestId("idea-panel")).toBeNull();
  });

  it("换一批多出一页，可以翻回上一批；再点灯泡只是开合，不重新要", async () => {
    let n = 0;
    const onDraft = vi.fn(async () => {
      n += 1;
      return [`第${n}批`];
    });
    render(<Composer onSend={async () => {}} onDraft={onDraft} />);
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: /换一批/ }));
    });
    expect(screen.getByTestId("idea-pager").textContent).toBe("2 / 2");
    expect(screen.getByTestId("idea-card").textContent).toBe("第2批");
    fireEvent.click(screen.getByRole("button", { name: "上一批" }));
    expect(screen.getByTestId("idea-card").textContent).toBe("第1批");
    fireEvent.click(bulb()!);
    expect(screen.queryByTestId("idea-panel")).toBeNull();
    fireEvent.click(bulb()!);
    expect(screen.getByTestId("idea-panel")).toBeTruthy();
    expect(onDraft).toHaveBeenCalledTimes(2);
  });

  it("对话往前走了，攒下的灵感作废", async () => {
    const onDraft = vi.fn(async () => ["一句"]);
    const { rerender } = render(<Composer onSend={async () => {}} onDraft={onDraft} draftKey="m1" />);
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    rerender(<Composer onSend={async () => {}} onDraft={onDraft} draftKey="m2" />);
    expect(screen.queryByTestId("idea-panel")).toBeNull();
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    expect(onDraft).toHaveBeenCalledTimes(2);
  });

  it("等模型时灯泡转圈且不可点，连点不会发两次", async () => {
    let release: (value: string[]) => void = () => {};
    const onDraft = vi.fn(
      () =>
        new Promise<string[]>((resolve) => {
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
      release(["一句话"]);
    });
    expect(onDraft).toHaveBeenCalledTimes(1);
  });

  it("什么都没拿到时输入框保持原样、卡片不留（失败已经由上层显示）", async () => {
    render(<Composer onSend={async () => {}} onDraft={async () => []} />);
    await act(async () => {
      fireEvent.click(bulb()!);
    });
    expect((screen.getByRole("textbox") as HTMLTextAreaElement).value).toBe("");
    expect(screen.queryByTestId("idea-panel")).toBeNull();
  });

  it("输入框里已经有字时灯泡让位 —— 那是「补完」，不是这个功能", () => {
    render(<Composer onSend={async () => {}} onDraft={async () => ["一句"]} />);
    fireEvent.change(screen.getByRole("textbox"), { target: { value: "我已经写了半" } });
    expect(bulb()).toBeNull();
  });

  it("未开局时也不可用", () => {
    render(<Composer onSend={async () => {}} onDraft={async () => ["一句"]} disabled />);
    expect((bulb() as HTMLButtonElement).disabled).toBe(true);
  });
});

// ── 贴图 ────────────────────────────────────────────────────────────────
//
// 贴图是「先落盘、再随那句话发出」：缩略图在输入行上方，用户能确认贴的是哪张；
// 发送时把已落盘的元数据交给 onSend，图片本身不进文本通道。

describe("Composer 的贴图", () => {
  const addButton = () => screen.queryByRole("button", { name: "添加图片" });
  const png = () => new File([new Uint8Array([1, 2, 3])], "a.png", { type: "image/png" });

  beforeAll(() => {
    // jsdom 没有 createObjectURL；缩略图用本地预览，这里给一个哑实现。
    Object.defineProperty(globalThis.URL, "createObjectURL", {
      writable: true,
      value: () => "blob:preview",
    });
    Object.defineProperty(globalThis.URL, "revokeObjectURL", {
      writable: true,
      value: () => {},
    });
  });

  it("不传 onStageImage 就画不出贴图入口", () => {
    render(<Composer onSend={async () => {}} />);
    expect(addButton()).toBeNull();
  });

  it("选一张图：落盘一次、缩略图出现、发送时带上它", async () => {
    const onStageImage = vi.fn(async () => ({
      path: "attachments/s1/a.png",
      sha256: "sha-a",
      media_type: "image/png",
      width: 640,
      height: 480,
    }));
    const onSend = vi.fn(async () => {});
    render(<Composer onSend={onSend} onStageImage={onStageImage} />);

    await act(async () => {
      fireEvent.change(screen.getByTestId("image-input"), { target: { files: [png()] } });
    });

    expect(onStageImage).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId("pending-images")).toBeTruthy();

    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "发送" }));
    });
    expect(onSend).toHaveBeenCalledWith("", [
      expect.objectContaining({ path: "attachments/s1/a.png" }),
    ]);
  });

  it("只有图没有字也能发 —— 贴一张递过去是一句话", async () => {
    const onSend = vi.fn(async () => {});
    render(
      <Composer
        onSend={onSend}
        onStageImage={async () => ({
          path: "attachments/s1/a.png",
          sha256: "sha-a",
          media_type: "image/png",
          width: 640,
          height: 480,
        })}
      />,
    );
    await act(async () => {
      fireEvent.change(screen.getByTestId("image-input"), { target: { files: [png()] } });
    });
    const send = screen.getByRole("button", { name: "发送" }) as HTMLButtonElement;
    expect(send.disabled).toBe(false);
    await act(async () => {
      fireEvent.click(send);
    });
    expect(onSend).toHaveBeenCalled();
  });

  it("移除缩略图后就不再带它发送", async () => {
    const onSend = vi.fn(async () => {});
    render(
      <Composer
        onSend={onSend}
        onStageImage={async () => ({
          path: "attachments/s1/a.png",
          sha256: "sha-a",
          media_type: "image/png",
          width: 1,
          height: 1,
        })}
      />,
    );
    await act(async () => {
      fireEvent.change(screen.getByTestId("image-input"), { target: { files: [png()] } });
    });
    await act(async () => {
      fireEvent.click(screen.getByRole("button", { name: "移除这张图" }));
    });
    expect(screen.queryByTestId("pending-images")).toBeNull();
  });

  it("非图片文件被拒绝并说明原因", async () => {
    const onStageImage = vi.fn();
    render(<Composer onSend={async () => {}} onStageImage={onStageImage} />);
    const text = new File(["hello"], "a.txt", { type: "text/plain" });
    await act(async () => {
      fireEvent.change(screen.getByTestId("image-input"), { target: { files: [text] } });
    });
    expect(onStageImage).not.toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toContain("不是图片");
  });

  it("落盘失败时说清楚，且不会凭空出现缩略图", async () => {
    render(
      <Composer
        onSend={async () => {}}
        onStageImage={async () => {
          throw new Error("磁盘满了");
        }}
      />,
    );
    await act(async () => {
      fireEvent.change(screen.getByTestId("image-input"), { target: { files: [png()] } });
    });
    expect(screen.getByRole("alert").textContent).toContain("贴图失败");
    expect(screen.queryByTestId("pending-images")).toBeNull();
  });
});

import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import { Composer } from "./Composer";
import { rosterId } from "../utils/roster";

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
});

describe("思考点 id 对齐", () => {
  it("从 chat-output 的角色名解析出 character_id", () => {
    // speaker-change 给 char_001，chat-output 给「剑修 (char_001)」，
    // 靠 rosterId 把两边对上。
    expect(rosterId("剑修 (char_001)", -1)).toBe("char_001");
  });

  it("名字里没有 id 后缀时返回索引兜底值", () => {
    // 解析不到时不应该假装对上：返回的不是任何真实 character_id，
    // 所以思考点不会因为错误匹配而残留，下一次 speaker-change 会清掉。
    expect(rosterId("剑修", 3)).toBe("char_3");
  });
});

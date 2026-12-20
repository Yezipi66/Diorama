import { describe, it, expect } from "vitest";
import { MANAGER_TOKENS_CSS } from "./managerTokens";

/**
 * 管理页页头的两条硬约束。
 *
 * jsdom 不跑布局，量不出「折行没折行」—— 所以这里钉的是**规则本身**：
 * 手机断点下标题不许折行、字号降一档。删掉那段媒体查询，这条就红，
 * 而不是等真机上再看见一次两行标题。
 *
 * 只有一条判据值得这么钉：390px 宽的页头要同时排「返回 / 栏入口 / 状态 /
 * 放弃修改 / 保存」，16px 加字距的标题在那里必然折行 —— 这是 owner 在
 * 真机上点名过的观感事故，不是口味问题。
 */
function phoneBlock(): string {
  // 这一份样式里有两段 639px 媒体查询（标题一段、页头按钮一段），
  // 拼起来查：规则分散在哪一段不影响判据。
  const blocks = Array.from(
    MANAGER_TOKENS_CSS.matchAll(/@media \(max-width: 639px\) \{([\s\S]*?)\n\}/g),
  ).map((match) => match[1]);
  expect(blocks.length).toBeGreaterThanOrEqual(2);
  return blocks.join("\n");
}

describe("管理页页头的窄屏规则", () => {
  it("手机断点下页标题降一档、不折行", () => {
    const block = phoneBlock();
    const title = /\.cm-page-title \{([\s\S]*?)\}/.exec(block);
    expect(title).not.toBeNull();
    expect(title![1]).toContain("font-size: var(--text-body)");
    expect(title![1]).toContain("white-space: nowrap");
    expect(title![1]).toContain("letter-spacing: 0");
  });

  it("手机断点下页头按钮收紧内边距与字号", () => {
    const block = phoneBlock();
    const button = /\.cm-btn-page \{([\s\S]*?)\}/.exec(block);
    expect(button).not.toBeNull();
    expect(button![1]).toContain("font-size: var(--text-micro)");
    expect(button![1]).toContain("padding: 4px 7px");
  });

  it("桌面仍是 16px 加字距（窄屏规则没有外溢）", () => {
    const base = /\.cm-page-title \{([\s\S]*?)\}/.exec(MANAGER_TOKENS_CSS);
    expect(base).not.toBeNull();
    expect(base![1]).toContain("font-size: var(--text-base)");
    expect(base![1]).toContain("letter-spacing: 0.04em");
    // 基础规则里不写 white-space：桌面允许按容器宽度自然折行。
    expect(base![1]).not.toContain("nowrap");
  });
});

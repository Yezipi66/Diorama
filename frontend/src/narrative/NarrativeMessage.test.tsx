import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import { NarrativeMessage } from "./NarrativeMessage";

describe("NarrativeMessage", () => {
  it("角色台词把括号内容渲染为小字（括号色）", () => {
    render(
      <NarrativeMessage
        text="无妨。（按着左臂退开半步）皮外伤。"
        characterName="剑修 (char_001)"
        speakerId="char_001"
      />,
    );
    expect(screen.getByText("无妨。")).toBeTruthy();
    const small = screen.getByText("按着左臂退开半步");
    expect(small.className).toContain("text-unheard-paren");
    expect(screen.getByText("皮外伤。")).toBeTruthy();
  });

  it("切到别的角色视角时，括号内容不在 DOM 里", () => {
    render(
      <NarrativeMessage
        text="无妨。（心里其实很痛）"
        characterName="剑修 (char_001)"
        speakerId="char_001"
        perspectiveCharacterId="char_002"
      />,
    );
    expect(screen.getByText("无妨。")).toBeTruthy();
    expect(screen.queryByText("心里其实很痛")).toBeNull();
  });

  it("说话人自己的视角显示括号内容", () => {
    render(
      <NarrativeMessage
        text="无妨。（心里其实很痛）"
        characterName="剑修 (char_001)"
        speakerId="char_001"
        perspectiveCharacterId="char_001"
      />,
    );
    expect(screen.getByText("心里其实很痛")).toBeTruthy();
  });

  it("全知视角显示括号内容", () => {
    render(
      <NarrativeMessage
        text="无妨。（心里其实很痛）"
        characterName="剑修 (char_001)"
        speakerId="char_001"
        perspectiveCharacterId={null}
      />,
    );
    expect(screen.getByText("心里其实很痛")).toBeTruthy();
  });

  it("名牌显示去掉 id 后缀的角色名", () => {
    render(
      <NarrativeMessage text="说话" characterName="剑修 (char_001)" speakerId="char_001" />,
    );
    expect(screen.getByText("剑修")).toBeTruthy();
    expect(screen.queryByText("剑修 (char_001)")).toBeNull();
  });

  /**
   * Hark 阻塞项 3：角色卡查不到时 characterName 为 null 但 speakerId 有值。
   * 这条仍是角色台词 —— 不能画成用户输入，也不能把 id 当名字显示。
   */
  it("名字缺失但有 speakerId 时仍是角色台词，显示「未知角色」", () => {
    const { container } = render(
      <NarrativeMessage text="无妨。" characterName={null} speakerId="char_00000100" />,
    );
    expect(screen.getByText("未知角色")).toBeTruthy();
    // 绝不能把 id 当名字显示给用户。
    expect(screen.queryByText("char_00000100")).toBeNull();
    // 用户输入的 accent 左条不该出现（UI 第二守则 #1：连用户块也去彩框）。
    expect(container.querySelector(".border-l-2.border-primary")).toBeNull();
  });

  it("真的用户发言（无 speakerId 无名字）仍是用户样式", () => {
    const { container } = render(
      <NarrativeMessage text="这雨停得急。" characterName={null} speakerId={null} />,
    );
    // UI 第二守则 #1：用户块用底色 + 收窄宽度区分，不用彩条。
    expect(container.querySelector(".bg-muted\\/40.max-w-\\[90\\%\\]")).toBeTruthy();
  });

  /**
   * #6 第 4 条：星号必须去标记、换样式 —— 用户看到的裸 `*` 不是诚实，是没解析。
   * 颜色名是中性的（owner 裁决 A）：`--unheard-star`，不叫「动作」。
   */
  it("整行星号渲染成星号色的小字，且星号不出现在 DOM 里", () => {
    const { container } = render(
      <NarrativeMessage
        text={"*海风卷着潮气扑进来，铁门吱呀一声晃了两下。*"}
        characterName="苏晚"
        speakerId="char_00000001"
      />,
    );
    const line = screen.getByText("海风卷着潮气扑进来，铁门吱呀一声晃了两下。");
    expect(line.className).toContain("text-unheard-star");
    expect(container.textContent).not.toContain("*");
  });

  it("两种标记用不同颜色，其余样式完全相同", () => {
    const { container } = render(
      <NarrativeMessage
        text={"*海风从门缝挤进来*\n（我把提灯放低了些）"}
        characterName="苏晚"
        speakerId="char_00000001"
      />,
    );
    const star = screen.getByText("海风从门缝挤进来");
    const paren = screen.getByText("我把提灯放低了些");
    expect(star.className).toContain("text-unheard-star");
    expect(paren.className).toContain("text-unheard-paren");
    expect(star.className.replace("text-unheard-star", "")).toBe(
      paren.className.replace("text-unheard-paren", ""),
    );
    expect(container.textContent).not.toContain("*");
  });

  it("星号段不随视角隐藏（旁人看得见），括号段才隐藏", () => {
    render(
      <NarrativeMessage
        text={"*她侧耳听了听*\n（后院传来剑刃破空声）"}
        characterName="剑修"
        speakerId="char_001"
        perspectiveCharacterId="char_002"
      />,
    );
    expect(screen.getByText("她侧耳听了听")).toBeTruthy();
    expect(screen.queryByText("后院传来剑刃破空声")).toBeNull();
  });

  it("showHeader 为 false 时不渲染名牌（合并同一角色的连续发言用）", () => {
    render(
      <NarrativeMessage
        text="第二句。"
        characterName="剑修"
        speakerId="char_001"
        showHeader={false}
      />,
    );
    expect(screen.queryByText("剑修")).toBeNull();
    expect(screen.getByText("第二句。")).toBeTruthy();
  });

  /**
   * owner 裁决：用户输入走同一套解析 —— 用户自己敲的括号也是括号，上同样的色。
   * 不留第二条路径，否则同一段文字在两条路径上有两种渲染。
   */
  it("用户输入里的括号同样上色", () => {
    const { container } = render(
      <NarrativeMessage
        text="这是哪?唔...（捂住头）头好痛"
        characterName={null}
        speakerId={null}
      />,
    );
    expect(screen.getByText("这是哪?唔...")).toBeTruthy();
    expect(screen.getByText("捂住头").className).toContain("text-unheard-paren");
    expect(screen.getByText("头好痛")).toBeTruthy();
    // 用户气泡本身仍然保留（UI 第二守则 #1：底色块，不再是彩条）。
    expect(container.querySelector(".bg-muted\\/40.max-w-\\[90\\%\\]")).toBeTruthy();
  });

  it("用户输入里的星号同样上色，标记同样剥掉", () => {
    const { container } = render(
      <NarrativeMessage
        text={"*推门*\n我进来了。"}
        characterName={null}
        speakerId={null}
      />,
    );
    expect(screen.getByText("推门").className).toContain("text-unheard-star");
    expect(screen.getByText("我进来了。")).toBeTruthy();
    expect(container.textContent).not.toContain("*");
  });
});


/**
 * 间距由**容器**给，不在每条消息自己身上。
 *
 * 所有者 2026-10-22 真机验收：「两个用户的发言还是挤在一起了，没有修好」。
 *
 * 消息自己带边距的话，间距就成了「谁紧跟谁，谁就没有上边距」：
 * 第一个气泡有下边距、第二个没有上边距 —— 看着就是挤在一起。
 * 而同一个角色的连续发言**一点间距都没有**（`mb-4` 只挂在有名牌的那条上）。
 */
describe("间距", () => {
  it("消息自己不带下边距 —— 那是容器的事", () => {
    const { container } = render(
      <NarrativeMessage
        text="你好"
        characterName={null}
        speakerId={null}
      />,
    );
    const outer = container.firstElementChild as HTMLElement;
    expect(outer.className).not.toContain("mb-4");
  });

  it("角色消息也不带下边距", () => {
    const { container } = render(
      <NarrativeMessage
        text="（抬眼看你）"
        characterName="苏晚"
        speakerId="char_00000001"
      />,
    );
    const outer = container.firstElementChild as HTMLElement;
    expect(outer.className).not.toContain("mb-4");
  });
});

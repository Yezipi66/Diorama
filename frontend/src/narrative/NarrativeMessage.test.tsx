import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import { NarrativeMessage } from "./NarrativeMessage";

describe("NarrativeMessage", () => {
  it("用户消息不解析括号", () => {
    render(<NarrativeMessage text="他说（这样）不对" characterName={null} />);
    // 用户输入里的括号是用户自己写的，整段原样显示
    expect(screen.getByText("他说（这样）不对")).toBeTruthy();
  });

  it("角色台词把括号渲染为内心想法", () => {
    render(
      <NarrativeMessage
        text="无妨。（按着左臂退开半步）皮外伤。"
        characterName="剑修 (char_001)"
        speakerId="char_001"
      />,
    );
    expect(screen.getByText("无妨。")).toBeTruthy();
    expect(screen.getByText("按着左臂退开半步")).toBeTruthy();
    expect(screen.getByText("皮外伤。")).toBeTruthy();
  });

  it("切到别的角色视角时，别人的内心想法不在 DOM 里", () => {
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

  it("说话人自己的视角显示内心想法", () => {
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

  it("全知视角显示内心想法", () => {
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
    // 用户输入的 accent 左条不该出现。
    expect(container.querySelector(".border-l-2.border-primary")).toBeNull();
  });

  it("真的用户发言（无 speakerId 无名字）仍是用户样式", () => {
    const { container } = render(
      <NarrativeMessage text="这雨停得急。" characterName={null} speakerId={null} />,
    );
    expect(container.querySelector(".border-l-2.border-primary")).toBeTruthy();
  });

  /**
   * #6 第 4 条：星号环境描写必须去标记、换样式 —— 用户看到的裸 `*` 不是
   * 诚实，是没解析。
   */
  it("整行星号渲染成动作色的小字，且星号不出现在 DOM 里", () => {
    const { container } = render(
      <NarrativeMessage
        text={"*海风卷着潮气扑进来，铁门吱呀一声晃了两下。*"}
        characterName="苏晚"
        speakerId="char_00000001"
      />,
    );
    const line = screen.getByText("海风卷着潮气扑进来，铁门吱呀一声晃了两下。");
    expect(line.className).toContain("text-unheard-action");
    expect(screen.queryByText(/\*/)).toBeNull();
    expect(container.textContent).not.toContain("*");
  });

  it("括号内容用另一种颜色，与动作同一种小字样式", () => {
    const { container } = render(
      <NarrativeMessage
        text={"*海风从门缝挤进来*\n（我把提灯放低了些）"}
        characterName="苏晚"
        speakerId="char_00000001"
      />,
    );
    const action = screen.getByText("海风从门缝挤进来");
    const thought = screen.getByText("我把提灯放低了些");
    expect(action.className).toContain("text-unheard-action");
    expect(thought.className).toContain("text-unheard-thought");
    // 同一种小字样式：除了颜色，两行的 class 完全一致。
    expect(action.className.replace("text-unheard-action", "")).toBe(
      thought.className.replace("text-unheard-thought", ""),
    );
    expect(container.textContent).not.toContain("*");
  });

  it("动作与旁白不随视角隐藏（旁人看得见），内心想法才隐藏", () => {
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
});

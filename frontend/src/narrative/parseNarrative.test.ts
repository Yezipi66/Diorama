import { describe, it, expect } from "vitest";
import { parseNarrative } from "./parseNarrative";

describe("parseNarrative · 括号（原 parseInnerThought 的七条）", () => {
  it("把中文括号内容切成内心想法", () => {
    expect(parseNarrative("无妨。（按着左臂退开半步）皮外伤。")).toEqual([
      { kind: "spoken", text: "无妨。" },
      { kind: "thought", text: "按着左臂退开半步" },
      { kind: "spoken", text: "皮外伤。" },
    ]);
  });

  it("把英文括号内容切成内心想法", () => {
    expect(parseNarrative("No matter. (steps back) Just a scratch.")).toEqual([
      { kind: "spoken", text: "No matter. " },
      { kind: "thought", text: "steps back" },
      { kind: "spoken", text: " Just a scratch." },
    ]);
  });

  it("没有括号时整段都是说出来的话", () => {
    expect(parseNarrative("他的伤我来。")).toEqual([
      { kind: "spoken", text: "他的伤我来。" },
    ]);
  });

  it("括号在开头时没有前置的 spoken 段", () => {
    expect(parseNarrative("（叹气）算了。")).toEqual([
      { kind: "thought", text: "叹气" },
      { kind: "spoken", text: "算了。" },
    ]);
  });

  it("相邻的同类片段合并成一段", () => {
    expect(parseNarrative("（A）（B）说话")).toEqual([
      { kind: "thought", text: "AB" },
      { kind: "spoken", text: "说话" },
    ]);
  });

  it("空括号不产出 thought 段，也不切断前后文", () => {
    expect(parseNarrative("说话（）继续")).toEqual([
      { kind: "spoken", text: "说话继续" },
    ]);
  });

  it("空字符串产出空数组", () => {
    expect(parseNarrative("")).toEqual([]);
  });
});

describe("parseNarrative · 星号（#6 第 4 条）", () => {
  it("整行星号是动作/环境描写，标记剥掉", () => {
    expect(parseNarrative("*海风卷着潮气扑进来，铁门吱呀一声晃了两下。*")).toEqual([
      { kind: "action", text: "海风卷着潮气扑进来，铁门吱呀一声晃了两下。" },
    ]);
  });

  it("星号里再套方括号也是动作 —— 那两个标记都剥掉", () => {
    expect(parseNarrative("*[把熊孩塞回怀里，压低声音]*")).toEqual([
      { kind: "action", text: "把熊孩塞回怀里，压低声音" },
    ]);
  });

  it("行内 *[…] * 是动作，两侧正文各自成段", () => {
    expect(
      parseNarrative('"熊？" *[扯开兽皮衣襟]* "这是阿狼去年冬捕的白熊幼崽。"'),
    ).toEqual([
      { kind: "spoken", text: '"熊？" ' },
      { kind: "action", text: "扯开兽皮衣襟" },
      { kind: "spoken", text: ' "这是阿狼去年冬捕的白熊幼崽。"' },
    ]);
  });

  it("行内 *词* 是强调：剥标记、词留在原处，不拆段", () => {
    expect(parseNarrative("我在等一个*愿意*把自己故事说出口的鬼魂。")).toEqual([
      { kind: "spoken", text: "我在等一个愿意把自己故事说出口的鬼魂。" },
    ]);
  });

  it("没有闭合的星号是普通文字，不吞掉后面的内容", () => {
    expect(parseNarrative("半径 = 2 * 3 米")).toEqual([
      { kind: "spoken", text: "半径 = 2 * 3 米" },
    ]);
  });

  it("动作段落与括号、正文按出现顺序排列", () => {
    expect(
      parseNarrative(
        "*海风卷着潮气扑进来，铁门吱呀一声晃了两下。*\n（我提着灯快步走过去）\n灯塔镇，镇口的值班小屋。",
      ),
    ).toEqual([
      { kind: "action", text: "海风卷着潮气扑进来，铁门吱呀一声晃了两下。" },
      { kind: "thought", text: "我提着灯快步走过去" },
      { kind: "spoken", text: "灯塔镇，镇口的值班小屋。" },
    ]);
  });
});

describe("parseNarrative · 空行（#6 第 8 条）", () => {
  it("段首尾的换行剥掉：斜体行后不再多出一个空行", () => {
    expect(parseNarrative("（动作）\n\n正文。")).toEqual([
      { kind: "thought", text: "动作" },
      { kind: "spoken", text: "正文。" },
    ]);
  });

  it("段内部的换行保留：那是模型写的分段", () => {
    expect(parseNarrative("第一行\n第二行")).toEqual([
      { kind: "spoken", text: "第一行\n第二行" },
    ]);
  });

  it("纯空白的段不产出", () => {
    expect(parseNarrative("*动作*\n\n\n*另一个动作*")).toEqual([
      { kind: "action", text: "动作" },
      { kind: "action", text: "另一个动作" },
    ]);
  });
});

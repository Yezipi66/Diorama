import { describe, it, expect } from "vitest";
import { parseNarrative } from "./parseNarrative";

describe("parseNarrative · 括号", () => {
  it("把中文括号内容切成一段", () => {
    expect(parseNarrative("无妨。（按着左臂退开半步）皮外伤。")).toEqual([
      { kind: "spoken", text: "无妨。" },
      { kind: "paren", text: "按着左臂退开半步" },
      { kind: "spoken", text: "皮外伤。" },
    ]);
  });

  it("把英文括号内容切成一段", () => {
    expect(parseNarrative("No matter. (steps back) Just a scratch.")).toEqual([
      { kind: "spoken", text: "No matter. " },
      { kind: "paren", text: "steps back" },
      { kind: "spoken", text: " Just a scratch." },
    ]);
  });

  it("没有标记时整段都是说出来的话", () => {
    expect(parseNarrative("他的伤我来。")).toEqual([
      { kind: "spoken", text: "他的伤我来。" },
    ]);
  });

  it("括号在开头时没有前置的 spoken 段", () => {
    expect(parseNarrative("（叹气）算了。")).toEqual([
      { kind: "paren", text: "叹气" },
      { kind: "spoken", text: "算了。" },
    ]);
  });

  it("相邻的同类片段合并成一段", () => {
    expect(parseNarrative("（A）（B）说话")).toEqual([
      { kind: "paren", text: "AB" },
      { kind: "spoken", text: "说话" },
    ]);
  });

  it("空括号不产出段，也不切断前后文", () => {
    expect(parseNarrative("说话（）继续")).toEqual([
      { kind: "spoken", text: "说话继续" },
    ]);
  });

  it("空字符串产出空数组", () => {
    expect(parseNarrative("")).toEqual([]);
  });
});

describe("parseNarrative · 星号（#6 第 4 条）", () => {
  it("整行星号是一段，标记剥掉", () => {
    expect(parseNarrative("*海风卷着潮气扑进来，铁门吱呀一声晃了两下。*")).toEqual([
      { kind: "star", text: "海风卷着潮气扑进来，铁门吱呀一声晃了两下。" },
    ]);
  });

  /** owner 裁决：外层标记是星号，内容里的方括号是模型自己的引用，两个都剥。 */
  it("星号里套方括号归星号，两个标记都剥掉", () => {
    expect(parseNarrative("*[把熊孩塞回怀里，压低声音]*")).toEqual([
      { kind: "star", text: "把熊孩塞回怀里，压低声音" },
    ]);
  });

  it("行内 *[…] * 归星号，两侧正文各自成段", () => {
    expect(
      parseNarrative('"熊？" *[扯开兽皮衣襟]* "这是阿狼去年冬捕的白熊幼崽。"'),
    ).toEqual([
      { kind: "spoken", text: '"熊？" ' },
      { kind: "star", text: "扯开兽皮衣襟" },
      { kind: "spoken", text: ' "这是阿狼去年冬捕的白熊幼崽。"' },
    ]);
  });

  it("行内 *词* 是强调：剥标记、词留在原处，不拆段", () => {
    expect(parseNarrative("我在等一个*愿意*把自己故事说出口的鬼魂。")).toEqual([
      { kind: "spoken", text: "我在等一个愿意把自己故事说出口的鬼魂。" },
    ]);
  });

  it("行首的 *词*（后面还有字）是独立段：环境描写不能被混进正文", () => {
    // 所有者 2026-10-22 真机验收报的：`*看了看周围*坐哪？`
    // 星号后面**还有字**，所以它不是「独占一行」—— 按老规则走「强调」分支：
    // 星号被剥掉、词混进正文，用户看到的是一整句白字，**那个青绿小字段
    // 根本没有出现** —— 也就是说模型写的环境描写**没被渲染出来**。
    //
    // 判据是**行首**（星号前面只有空白），不是「整行」——
    // 「独占一行」与「行首但后面还有字」是两种形状，都该是独立段。
    expect(parseNarrative("*看了看周围*坐哪？")).toEqual([
      { kind: "star", text: "看了看周围" },
      { kind: "spoken", text: "坐哪？" },
    ]);
  });

  it("行首的星号段后面跟着正文，正文照样是正文", () => {
    expect(parseNarrative("*海风卷着潮气扑进来*\n灯塔镇。")).toEqual([
      { kind: "star", text: "海风卷着潮气扑进来" },
      { kind: "spoken", text: "灯塔镇。" },
    ]);
  });

  it("句中的星号仍然是强调，不拆段", () => {
    // 与上面那条的对照：句中的星号是**修饰**，拆开会把一句话切成三行。
    expect(parseNarrative("我在等一个*愿意*的鬼魂。")).toEqual([
      { kind: "spoken", text: "我在等一个愿意的鬼魂。" },
    ]);
  });

  it("没有闭合的星号是普通文字，不吞掉后面的内容", () => {
    expect(parseNarrative("半径 = 2 * 3 米")).toEqual([
      { kind: "spoken", text: "半径 = 2 * 3 米" },
    ]);
  });

  it("星号段、括号段、正文按出现顺序排列", () => {
    expect(
      parseNarrative(
        "*海风卷着潮气扑进来，铁门吱呀一声晃了两下。*\n（我提着灯快步走过去）\n灯塔镇，镇口的值班小屋。",
      ),
    ).toEqual([
      { kind: "star", text: "海风卷着潮气扑进来，铁门吱呀一声晃了两下。" },
      { kind: "paren", text: "我提着灯快步走过去" },
      { kind: "spoken", text: "灯塔镇，镇口的值班小屋。" },
    ]);
  });
});

describe("parseNarrative · 空行（#6 第 8 条）", () => {
  it("段首尾的换行剥掉：小字行后不再多出一个空行", () => {
    expect(parseNarrative("（动作）\n\n正文。")).toEqual([
      { kind: "paren", text: "动作" },
      { kind: "spoken", text: "正文。" },
    ]);
  });

  it("段内部的换行保留：那是模型写的分段", () => {
    expect(parseNarrative("第一行\n第二行")).toEqual([
      { kind: "spoken", text: "第一行\n第二行" },
    ]);
  });

  it("纯空白的段不产出", () => {
    expect(parseNarrative("*甲*\n\n\n*乙*")).toEqual([
      { kind: "star", text: "甲" },
      { kind: "star", text: "乙" },
    ]);
  });
});

/**
 * 真实库里的两个形状（story_00000027 与 T-1400）—— 解析器要能吃下它们，
 * 而不是只吃手造的样例。
 */
describe("parseNarrative · 真实数据形状", () => {
  it("story_00000027 苏晚的第一条回复", () => {
    const segments = parseNarrative(
      "*海风卷着潮气扑进来，铁门吱呀一声晃了两下。*\n" +
        "（我提着灯快步走过去，把罩子压低，光落在你脸上）\n" +
        "灯塔镇，镇口的值班小屋。\n" +
        "（伸手探你额上温度，指尖凉）能起来吗？",
    );
    expect(segments.map((s) => s.kind)).toEqual([
      "star",
      "paren",
      "spoken",
      "paren",
      "spoken",
    ]);
    expect(segments[0].text).toBe("海风卷着潮气扑进来，铁门吱呀一声晃了两下。");
    expect(segments[1].text).toBe("我提着灯快步走过去，把罩子压低，光落在你脸上");
    expect(segments[3].text).toBe("伸手探你额上温度，指尖凉");
  });

  it("T-1400：每行都写成星号的回复，段与段之间是空行", () => {
    const reply = "*暮色里，旅人走了几步。*\n\n*忽然停下。*\n\n*「……你不欠我酒。」*";
    expect(parseNarrative(reply)).toEqual([
      { kind: "star", text: "暮色里，旅人走了几步。" },
      { kind: "star", text: "忽然停下。" },
      { kind: "star", text: "「……你不欠我酒。」" },
    ]);
  });
});

/**
 * 占位符（`{{id:名字}}`）—— 清单第 7 项。
 *
 * 后端落库前存的是占位符**原文**，人看到名字是在渲染那一步做的。所以正常
 * 路径下前端看到的是**已经渲染好的名字**；这一层是**兜底**：旧数据或
 * 漏渲染时，不把 `{{` 露给用户。
 */
describe("parseNarrative · 占位符", () => {
  it("占位符在括号内心想法里：渲染出名字，且仍是内心想法样式", () => {
    expect(parseNarrative("（{{char_00000001:苏晚}}在说谎）")).toEqual([
      { kind: "paren", text: "苏晚在说谎" },
    ]);
  });

  it("占位符紧贴星号：环境描写样式，名字正确", () => {
    expect(parseNarrative("*{{char_00000003:鬼差}}从雾里走出来*")).toEqual([
      { kind: "star", text: "鬼差从雾里走出来" },
    ]);
  });

  it("正文里的占位符剥成名字，不切段", () => {
    expect(parseNarrative("（合上簿子）{{char_00000002:药师}}抬眼看了你一眼。")).toEqual([
      { kind: "paren", text: "合上簿子" },
      { kind: "spoken", text: "药师抬眼看了你一眼。" },
    ]);
  });

  it("用户的占位符也剥成名字", () => {
    expect(parseNarrative("{{char_00000001:苏晚}}，你说呢？")).toEqual([
      { kind: "spoken", text: "苏晚，你说呢？" },
    ]);
  });

  it("旧写法的残片整段丢掉，不露出半个 char_", () => {
    const segments = parseNarrative("他来过。{{char:char_00000002}}");
    expect(segments).toEqual([{ kind: "spoken", text: "他来过。" }]);
    expect(segments[0].text).not.toContain("char_");
  });

  it("没有闭合的占位符：残片丢掉，后面的正文留着", () => {
    //  用户不能看见的是 `{{` 与那个 id 片段，不是后面那半句话。
    expect(parseNarrative("他说：{{char_00000001 走了。")).toEqual([
      { kind: "spoken", text: "他说： 走了。" },
    ]);
  });

  it("作者自己的双花括号不是引用：整段丢掉，不露 `{{`", () => {
    //  `{{不是引用}}` 里没有 id：不是引用的形状。它不是引用，所以没有名字
    //  可留 —— 整段丢掉，`{{` 绝不露给用户。
    expect(parseNarrative("他说 {{不是引用}} 而已")).toEqual([
      { kind: "spoken", text: "他说  而已" },
    ]);
  });

  it("占位符的名字里可以有括号，剥出来之后不再被当成标记", () => {
    expect(parseNarrative("{{char_00000001:苏晚（小姐）}}来了")).toEqual([
      { kind: "spoken", text: "苏晚（小姐）来了" },
    ]);
  });
});

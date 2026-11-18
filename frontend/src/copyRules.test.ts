import { describe, it, expect } from "vitest";
import { RULES, RENDERED_RULES, kindsOf } from "./copyRules";

/**
 * 规则表自己的测试 —— 门禁的门禁。
 *
 * 为什么需要这一层：`/\b吗\b/` 这种写法在中文上**永远不匹配**（JS 的 `\b`
 * 只认 `[A-Za-z0-9_]`，中文两侧都不是词边界）。八个别语气词、两个「你」和
 * 一个「它」因此全部空转，而门禁一直是绿的 —— 绿的理由是「没有规则」，
 * 那是门禁最坏的失败方式。
 *
 * 所以每条规则至少要有两个用例：**该抓的抓住**，**不该抓的别抓**。只写前者，
 * 规则退化成 `/./` 也能过。
 */

/** 该判为违规的句子，连同它该命中的规则名。 */
const SHOULD_FLAG: Array<[string, string]> = [
  // 语气词：跟在标点或行尾才是语气词。
  ["保存吧", "口语与语气词"],
  ["稍后呢？", "口语与语气词"],
  ["这样好嘛。", "口语与语气词"],
  ["算啦", "口语与语气词"],
  ["要不试试", "口语与语气词"],
  // 人称：第二人称一律不许出现在用户可见文字里。
  ["请你确认", "人称违规"],
  ["你们先走", "人称违规"],
  ["我的设置", "人称违规"],
  ["您好", "人称违规"],
  // 指代：代词不单独承担语义。
  ["它会自动保存", "指代不清"],
  ["这个开关控制上限", "指代不清"],
  ["移除这条关系", "指代不清"],
  // 含糊量词：规范第 2 节点名禁用的那一组。
  ["经过多少用户回合后退役", "疑问与含糊量词"],
  ["显示哪些字段", "疑问与含糊量词"],
  ["各自连一个地址", "疑问与含糊量词"],
  ["几个阶段", "疑问与含糊量词"],
  // 计数单位：「轮」必须带前缀。
  ["第三轮", "「轮」无前缀"],
  // 工程黑话。
  ["写入磁盘", "工程黑话"],
  ["由后端计算", "工程黑话"],
  // 命令式。
  ["请先选择世界", "命令与强制"],
  ["必须先保存", "命令与强制"],
  // 疑问句、破折号、口语动词、比喻。
  ["要保存吗？", "疑问句"],
  ["先保存——再关闭", "破折号转折"],
  ["把这条删掉", "口语动词"],
  ["内容会落盘", "比喻与拟人"],
  // 路径不完整。
  ["在设置里改", "路径不完整"],
];

/** 不该判为违规的句子：它们是正常产品文案，误报会让门禁失去可信度。 */
const SHOULD_PASS: string[] = [
  // 语气词出现在词里，不是语气词。
  "呢子大衣",
  "吗啡",
  // 「迷你」「其它」是词，不是第二人称与指代。
  "迷你地图",
  "其它角色",
  // 「申请」「邀请」里的请不是祈使。
  "提交申请",
  "邀请成员",
  // 规范定义的计数单位，带前缀就不算违规。
  "用户回合上限",
  "角色轮间隔",
  "角色发言数",
  // 正常说明文。
  "表示当前上下文的条数",
  "用于限制接续概率",
  "保存",
  "还原默认值",
  "API 密钥",
  "刷新",
];

/**
 * 已知误报：规则会亮，但文案本身没问题。
 *
 * 收在这里而不是放宽规则 —— 放宽会让「保存吧」这类真违规跟着漏掉。代价是
 * 写文案时不能以「酒吧」结尾，而这种句子在界面里没有理由出现。
 */
const KNOWN_FALSE_POSITIVES: Array<[string, string]> = [
  ["酒吧", "口语与语气词"],
];

describe("文案规则表", () => {
  it("该抓的都抓得住", () => {
    const missed = SHOULD_FLAG.filter(
      ([text, rule]) => !kindsOf(text).includes(rule),
    ).map(([text, rule]) => `${text} → 应命中「${rule}」，实际 ${JSON.stringify(kindsOf(text))}`);
    expect(missed).toEqual([]);
  });

  it("不该抓的不误报", () => {
    const noisy = SHOULD_PASS.filter((text) => kindsOf(text).length > 0).map(
      (text) => `${text} → ${kindsOf(text).join("+")}`,
    );
    expect(noisy).toEqual([]);
  });

  it("已知误报记在案，没有悄悄放宽规则", () => {
    const drifted = KNOWN_FALSE_POSITIVES.filter(
      ([text, rule]) => !kindsOf(text).includes(rule),
    ).map(([text, rule]) => `${text} → 不再命中「${rule}」`);
    expect(drifted).toEqual([]);
  });

  it("规则名不重复，且数量没有缩水", () => {
    // 空表会让两层门禁同时变绿。下限写在这里，删规则时必须显式改这一行。
    expect(RULES.length).toBeGreaterThanOrEqual(13);
    expect(new Set(RULES.map((rule) => rule.name)).size).toBe(RULES.length);
  });

  it("渲染层只少一条：JSX内裸模板", () => {
    const dropped = RULES.filter(
      (rule) => !RENDERED_RULES.some((kept) => kept.name === rule.name),
    ).map((rule) => rule.name);
    expect(dropped).toEqual(["JSX内裸模板"]);
  });
});

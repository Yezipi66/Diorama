/**
 * 把一条消息切成「说出来的话」和「听不到的」两段。
 *
 * 渲染只分两类：正常正文，与小字。小字的那一类**只有两种颜色**，而颜色由
 * 标记决定 —— 星号一色、括号一色。
 *
 * # 颜色名是中性的（owner 裁决 A）
 *
 * 这两个色叫 `--unheard-star` / `--unheard-paren`，不叫「动作」「内心」：
 * 设计契约里括号是内心/不被察觉的观察，但模型经常拿括号写动作
 * （`（伸手探你额上温度，指尖凉）`）。按语义命名等于把动作标成内心 ——
 * 名字会替模型说一句它没说的话。标记是代码唯一能保证的东西，命名就只声称
 * 标记。
 *
 * # 判定规则
 *
 * | 形态 | 结果 | 依据 |
 * |---|---|---|
 * | `（…）` / `(…)` | 括号段 | 括号是唯一的中文括号标记 |
 * | `*[…] *` | 星号段 | 外层标记是星号，内容里的方括号是模型自己的引用 |
 * | 整行 `*…*` | 星号段 | 真实库里 2831 段，都是整行 |
 * | 行内 `*词*` | 强调 | 只剥标记，词留在原处（owner 认可，不需要再问） |
 *
 * # 关于星号（`*…*`）
 *
 * 这里的星号**不是**后端标记，是模型写进正文的语法 —— 全仓库没有星号处理
 * 代码。以前这条注释主张「原样保留更诚实」，Hark 驳回了：用户看到的是裸
 * `*`，那不是诚实，是没解析。
 *
 * 统计原文（`/tmp/star_stats.py` 的逻辑，只读打开真实库）：1779 条 turn 里
 * 293 条正文含 `*`，共 3063 个星号段（整行 2831、行内非方括号 109、行内
 * `*[…] *` 123）。单条最多 92 段（`T-1400`，一条把每行都写成星号的回复）。
 * 星号里偶尔也有引号台词（同一 turn 的 `*「你欠我的酒。」*`）—— 它们同样
 * 走小字，因为裁决问的是标记，不是内容。
 *
 * # 空行
 *
 * 每段的**首尾换行**会被剥掉：`（动作）\n\n正文` 里那两个换行在
 * `whitespace-pre-wrap` 下会渲染成一个多余的空行（Hark 第 8 条）。段**内部**
 * 的换行保留 —— 那是模型写的分段，不是标记的残留。
 */

export type SegmentKind = "spoken" | "star" | "paren";

export interface Segment {
  /** 说出来的话 / 星号标记的 / 括号标记的。 */
  kind: SegmentKind;
  text: string;
}

/** 中文全角括号、英文半角括号。 */
const BRACKET_OPEN = new Map([
  ["（", "）"],
  ["(", ")"],
]);

/**
 * 把一条消息切成若干段。相邻的同类片段会合并，所以一段话最多产出交替的
 * 若干段，而不是每个字符一段。
 *
 * **用户输入走同一套解析**（owner 裁决）：用户自己敲的括号与星号也是标记，
 * 上同样的色。不给用户输入留一条特殊路径 —— 那会变成第二份真相。
 */
export function parseNarrative(text: string): Segment[] {
  const segments: Segment[] = [];
  /** 攒着的普通文字：正文，以及从强调里剥下来的词。 */
  let plain = "";
  let i = 0;

  const flushPlain = () => {
    if (plain.length > 0) {
      push(segments, "spoken", plain);
      plain = "";
    }
  };

  while (i < text.length) {
    const ch = text[i];

    const bracketClose = BRACKET_OPEN.get(ch);
    if (bracketClose !== undefined) {
      const end = text.indexOf(bracketClose, i + 1);
      if (end === -1) {
        // 没有闭合的括号是普通文字，不是标记。吞掉它会静默丢掉用户看得见的
        // 内容。
        plain += ch;
        i += 1;
        continue;
      }
      const inner = text.slice(i + 1, end);
      if (inner.trim().length > 0) {
        flushPlain();
        push(segments, "paren", inner);
      }
      // 空括号什么都不产出，也不切断前后文 —— `说话（）继续` 仍是一句话。
      i = end + 1;
      continue;
    }

    if (ch === "*") {
      const end = text.indexOf("*", i + 1);
      if (end === -1) {
        // 单个星号是普通文字（乘法、脚注……），不当作标记把它后面的全吞掉。
        plain += ch;
        i += 1;
        continue;
      }
      const inner = text.slice(i + 1, end);
      const bracketed = inner.trim().startsWith("[") && inner.trim().endsWith("]");
      if (bracketed || isWholeLine(text, i, end + 1)) {
        flushPlain();
        push(segments, "star", bracketed ? inner.trim().slice(1, -1) : inner);
      } else {
        // 强调：只剥标记，词留在原处。它在句子中间，拆成独立段落会把一句
        // 话切成三行。
        plain += inner;
      }
      i = end + 1;
      continue;
    }

    plain += ch;
    i += 1;
  }

  flushPlain();
  return segments
    .map((segment) => ({ ...segment, text: stripEdgeNewlines(segment.text) }))
    .filter((segment) => segment.text.length > 0);
}

/**
 * 星号跨的区间是不是独占一行（前后只有空白）。
 *
 * 这是「整行星号」与「行内星号」的分界：只有前者能拆成独立的小字段落而不
 * 破坏句子的连贯。
 */
function isWholeLine(text: string, start: number, endExclusive: number): boolean {
  const before = text.slice(0, start);
  const beforeBreak = before.lastIndexOf("\n");
  const beforeLine = before.slice(beforeBreak + 1);
  if (beforeLine.trim().length > 0) return false;

  const after = text.slice(endExclusive);
  const afterBreak = after.indexOf("\n");
  const afterLine = afterBreak === -1 ? after : after.slice(0, afterBreak);
  return afterLine.trim().length === 0;
}

/** 剥掉首尾换行（空格不动：它是一个断言里的既有事实）。 */
function stripEdgeNewlines(text: string): string {
  return text.replace(/^[\r\n]+/, "").replace(/[\r\n]+$/, "");
}

function push(segments: Segment[], kind: SegmentKind, text: string): void {
  const previous = segments[segments.length - 1];
  if (previous && previous.kind === kind) {
    previous.text += text;
  } else {
    segments.push({ kind, text });
  }
}

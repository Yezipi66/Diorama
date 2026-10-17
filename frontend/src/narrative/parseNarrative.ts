/**
 * 把一条台词切成三种**登记**：说出来的话 / 内心想法 / 动作。
 *
 * 这是渲染层唯一的分类依据 —— 渲染只分两类（说出来的话、听不到的），
 * 后两类都是「小字」，只用颜色区分，所以分类必须在这里就做干净。
 *
 * # 判定规则（按 #6 执法与 owner 裁决）
 *
 * | 形态 | 结果 | 依据 |
 * |---|---|---|
 * | `（…）` / `(…)` | 内心想法 | 括号=不被察觉的设计契约 |
 * | `*[…] *` | 动作 | 模型自己给动作加的方括号（真实库里 268 段） |
 * | 整行 `*…*` | 动作（环境描写 / 旁白） | 真实库里 2831 段，都是整行 |
 * | 行内 `*词*` | 强调 | 只剥标记，词留在原处 |
 *
 * 之所以按星号/括号分而不是按「动作 vs 内心」分：解析结果里没有「动作」
 * 这个类别，模型两种内容都可能写进括号（`（伸手探你额上温度）`）。裁决
 * 明确说不调 prompt、不强求模型区分 —— 所以能用的信号只有它自己写的标记。
 * 核对过真实库（1779 条 turn，293 条含 `*`）：动作与环境描写在星号里，
 * 内心在括号里。
 *
 * # 关于星号（`*…*`）
 *
 * 这里的星号**不是**后端标记，是模型写进正文的语法 —— 全仓库没有星号
 * 处理代码。以前这条注释主张「原样保留更诚实」，Hark 驳回了：用户看到的
 * 是裸 `*`，那不是诚实，是没解析。
 *
 * # 空行
 *
 * 每段的**首尾换行**会被剥掉：`（动作）\n\n正文` 里那两个换行在
 * `whitespace-pre-wrap` 下会渲染成一个多余的空行（Hark 第 8 条）。段**内部**
 * 的换行保留 —— 那是模型写的分段，不是标记的残留。
 */

export type SegmentKind = "spoken" | "thought" | "action";

export interface Segment {
  /** 说出来的话 / 内心想法 / 动作与旁白。 */
  kind: SegmentKind;
  text: string;
}

/** 中文全角括号、英文半角括号。 */
const BRACKET_OPEN = new Map([
  ["（", "）"],
  ["(", ")"],
]);

/**
 * 把一条台词切成若干段。相邻的同类片段会合并，所以一段话最多产出交替的
 * 若干段，而不是每个字符一段。
 *
 * 只作用于角色台词。用户输入里的括号和星号是用户自己写的，调用方不要对
 * 用户消息调这个函数。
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
        // 没有闭合的括号是普通文字，不是标记。吞掉它会静默丢掉用户看得见
        // 的内容。
        plain += ch;
        i += 1;
        continue;
      }
      const inner = text.slice(i + 1, end);
      if (inner.trim().length > 0) {
        flushPlain();
        push(segments, "thought", inner);
      }
      // 空括号什么都不产出，也不切断前后文 —— `说话（）继续` 仍是一句话。
      i = end + 1;
      continue;
    }

    if (ch === "*") {
      const end = text.indexOf("*", i + 1);
      if (end === -1) {
        // 单个星号是普通文字（乘法、脚注……），不当代价把它后面的全吞掉。
        plain += ch;
        i += 1;
        continue;
      }
      const inner = text.slice(i + 1, end);
      const bracketed = inner.trim().startsWith("[") && inner.trim().endsWith("]");
      if (bracketed || isWholeLine(text, i, end + 1)) {
        flushPlain();
        push(segments, "action", bracketed ? inner.trim().slice(1, -1) : inner);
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
 * 这是「整行星号 = 动作/环境」与「行内星号 = 强调」的分界：只有前者能拆成
 * 独立的小字段落而不破坏句子的连贯。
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

/** 剥掉首尾换行（空格不动：它是模型写的字距，也是一个断言里的既有事实）。 */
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

/**
 * 把一句台词切成「说出来的话」和「心里想的」两段。
 *
 * 内心想法唯一的来源是台词里的括号内容（中英文都认）。后端的
 * SpeakerChangeEvent.thought 是导演的选角理由，不是角色的内心，
 * 不能用它。
 *
 * 只作用于角色台词。用户输入里的括号是用户自己写的括号，不是内心想法，
 * 调用方不要对用户消息调这个函数。
 *
 * # 关于星号（`*动作*`）
 *
 * 真实 store 里 289 条 turn 的正文含 `*`，形如 `*[狼从肩头低吼一声]*`、
 * `*拍了拍肩头狼崽的脑袋*`。核对过：这是**模型自己写进台词的旁白语法**，
 * 不是后端未解析的标记 —— 全仓库 grep 不到任何星号处理代码。所以这里
 * 原样保留（把模型写的东西再加工一遍，比不加工更不诚实），
 * 除非将来定下旁白语法，那时在这里解析。
 */

export interface Segment {
  /** 这段话是说出来的还是心里想的。 */
  kind: "spoken" | "thought";
  text: string;
}

/** 中文全角括号、英文半角括号。 */
const BRACKET = /（[^）]*）|\([^)]*\)/g;

/**
 * 按括号切分文本。括号本身不进入结果，只保留里面的内容。
 *
 * 相邻的同类型片段会合并，所以一段话最多产出交替的若干段，
 * 而不是每个字符一段。
 */
export function parseInnerThought(text: string): Segment[] {
  const segments: Segment[] = [];
  let lastIndex = 0;

  for (const match of text.matchAll(BRACKET)) {
    const start = match.index ?? 0;
    const before = text.slice(lastIndex, start);
    if (before.length > 0) {
      push(segments, "spoken", before);
    }
    // 去掉包裹的括号，只留内容
    const inner = match[0].slice(1, -1);
    if (inner.length > 0) {
      push(segments, "thought", inner);
    }
    lastIndex = start + match[0].length;
  }

  const tail = text.slice(lastIndex);
  if (tail.length > 0) {
    push(segments, "spoken", tail);
  }

  return segments;
}

function push(segments: Segment[], kind: Segment["kind"], text: string): void {
  const previous = segments[segments.length - 1];
  if (previous && previous.kind === kind) {
    previous.text += text;
  } else {
    segments.push({ kind, text });
  }
}

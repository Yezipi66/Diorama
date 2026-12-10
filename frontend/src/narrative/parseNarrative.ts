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
 * | `{{id:名字}}` | **先**剥成名字 | 身份标记，边界是正文里不会自然出现的 `{{`/`}}` |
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
 * # 关于占位符（`{{id:名字}}`）
 *
 * ## 为什么先剥占位符、再解析排版
 *
 * 占位符是**身份标记**，它的边界是 `{{` / `}}` —— 正文里不会自然出现的
 * 字符。括号与星号是**排版**，它们的边界是作者随手打的符号。
 *
 * 顺序反了就会把占位符切碎：`（{{char_00000001:苏晚}}看着你）` 里，
 * 括号规则先走，整段（包括占位符）会被当成一个括号段 —— 而占位符一旦
 * 落在排版规则的**外面**，它的 `{{` 与 `}}` 就成了正文里两个孤零零的
 * 花括号，用户会看到它们。
 *
 * 所以实现是**两趟**：第一趟把占位符换成名字（或者丢掉坏残片），第二趟
 * 才按括号与星号切段。
 *
 * ## 这一层到底做什么（后端已经渲染过一遍的情况下）
 *
 * 后端落库前存的是占位符**原文**，人看到名字是在渲染那一步做的，所以
 * **后端已经渲染好的正文里没有 `{{`** —— 正常路径下这个函数对占位符是
 * 无操作的。
 *
 * 但它**不能是个空壳**，因为有两条路会漏：
 *
 * 1. **旧数据**：清单 2 之前的库里躺着 `{{char:char_00000002}}` 这种旧写法，
 *    后端的新渲染读不懂它（`scan` 直接报错），原文会原样到前端；
 * 2. **后端漏渲染**：某个路径（第三方工具、导入的旧会话）绕过了渲染。
 *
 * 这两种情况下用户看到的是裸 `{{` —— 那正是这个模块存在的理由（它自己
 * 的注释写着「以前这条注释主张原样保留更诚实，Hark 驳回了」）。
 *
 * 所以这一层做的是**兜底降级**：把还剩下的、看起来像引用的东西剥成**名字**
 * （`{{char_00000001:苏晚}}` → `苏晚`），剥不出来的整段丢掉，绝不把
 * `{{` 露给用户。渲染是**单向**的（渲染过的东西不会再被解析），所以这里
 * 剥完就是剥完，不需要把 id 存起来。
 *
 * # 空行
 *
 * 每段的**首尾换行**会被剥掉：`（动作）\n\n正文` 里那两个换行在
 * `whitespace-pre-wrap` 下会渲染成一个多余的空行（Hark 第 8 条）。段**内部**
 * 的换行保留 —— 那是模型写的分段，不是标记的残留。
 */

export type SegmentKind = "spoken" | "star" | "paren" | "inner";

export interface Segment {
  /** 说出来的话 / 星号标记的 / 括号标记的 / 心声（`#…#`，只在玩家发言里解析）。 */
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
 *
 * # 心声（`#…#` / `＃…＃`）
 *
 * 唯一的例外是心声，而它的例外来自后端：心声是**玩家**的记号
 * （`dio_core::memory::privacy`），角色台词里的 `#` 后端不当心声处理、旁人
 * 照样听得见 —— 把它画成心声就是在界面上说一句不真的话。所以只有
 * `innerVoice: true`（玩家发言）才解析。
 *
 * 配对规则与后端 `inner_voice_parts` 逐字一致：半角、全角井号互相配对；
 * 落单的最后一个井号原样留作文字；心声里的括号、星号不再解析（整段是一句
 * 没说出口的话）。心声先于括号与星号切出来 —— 后端剥心声时不看括号，界面
 * 画出来的「旁人听不到的那段」必须和后端剥掉的是同一段。井号本身不显示，
 * 与星号、括号的处理一致：标记换成样式。
 */
export function parseNarrative(
  text: string,
  options: { innerVoice?: boolean } = {},
): Segment[] {
  //  第一趟：占位符 → 名字。**在排版之前**（规格定的顺序）。
  //
  //  名字先放进一个占位记号而不是直接进正文：名字里可能有括号或星号
  //  （「苏晚（小姐）」），直接放进去会被第二趟的排版规则切开。
  const { text: withoutReferences, names } = resolveReferences(text);

  const segments: Segment[] = [];
  let cursor = 0;
  for (const [start, end] of options.innerVoice ? innerVoiceRanges(withoutReferences) : []) {
    parseRange(withoutReferences, cursor, start, segments);
    const inner = withoutReferences.slice(start + 1, end - 1);
    //  空心声（`##`）后端也算心声，但画出来是一段空白 —— 不画。
    if (inner.trim().length > 0) push(segments, "inner", inner);
    cursor = end;
  }
  parseRange(withoutReferences, cursor, withoutReferences.length, segments);

  return segments
    .map((segment) => ({
      ...segment,
      text: restoreNames(stripEdgeNewlines(segment.text), names),
    }))
    .filter((segment) => segment.text.length > 0);
}

/**
 * 心声区间 `[开头井号, 收尾井号之后)`，按出现顺序。与后端 `inner_voice_parts`
 * 同一套配对：从左往右，一个井号找下一个井号（半角全角不分），找不到就是落单。
 */
function innerVoiceRanges(text: string): Array<[number, number]> {
  const ranges: Array<[number, number]> = [];
  const isMark = (c: string) => c === "#" || c === "＃";
  let open = -1;
  for (let i = 0; i < text.length; i++) {
    if (!isMark(text[i])) continue;
    if (open === -1) {
      open = i;
    } else {
      ranges.push([open, i + 1]);
      open = -1;
    }
  }
  return ranges;
}

/**
 * 在 `[from, to)` 里按括号与星号切段，追加到 `segments`。
 *
 * 闭合标记只在区间内找：区间外是心声，括号不能跨过一段心声去配对。行首 /
 * 整行的判断看**整条**正文，所以心声后面紧跟的星号不会被误当成行首。
 */
function parseRange(text: string, from: number, to: number, segments: Segment[]): void {
  const find = (needle: string, start: number) => {
    const at = text.indexOf(needle, start);
    return at === -1 || at >= to ? -1 : at;
  };
  /** 攒着的普通文字：正文，以及从强调里剥下来的词。 */
  let plain = "";
  let i = from;

  const flushPlain = () => {
    if (plain.length > 0) {
      push(segments, "spoken", plain);
      plain = "";
    }
  };

  while (i < to) {
    const ch = text[i];

    const bracketClose = BRACKET_OPEN.get(ch);
    if (bracketClose !== undefined) {
      const end = find(bracketClose, i + 1);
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
      const end = find("*", i + 1);
      if (end === -1) {
        // 单个星号是普通文字（乘法、脚注……），不当作标记把它后面的全吞掉。
        plain += ch;
        i += 1;
        continue;
      }
      const inner = text.slice(i + 1, end);
      const bracketed = inner.trim().startsWith("[") && inner.trim().endsWith("]");
      //  三种星号形态，三种去处：
      //
      //  ① `*[…]*`（星号包着方括号）—— 一律是独立段。
      //  ② **独占一行** —— 独立段（环境描写的常规写法）。
      //  ③ **行首**（星号前面只有行首/空白）—— 独立段。
      //
      //  ③ 是 2026-10-22 所有者验收时补的：`*看了看周围*坐哪？` 这种
      //  「环境描写 + 提问」—— 星号后面**还有字**，所以不是「独占一行」，
      //  但它显然是环境描写，不是强调。按老规则它会走「强调」分支：星号被
      //  剥掉、词混进正文，用户看到的是一整句白字，**那个青绿小字段没有
      //  出现** —— 也就是说模型写的环境描写**根本没被渲染出来**。
      //
      //  ④ 句**中**的 `*词*` —— 强调：只剥标记，词留在原处。
      //
      //  为什么 ③ 与 ④ 要分开：句中的星号是**修饰**（「一个*愿意*的鬼魂」），
      //  拆开会把一句话切成三行；行首的星号是**另起一段叙述**
      //  （环境描写），那是作者要读者单独看的一行。
      if (
        bracketed ||
        isWholeLine(text, i, end + 1) ||
        isAtLineStart(text, i)
      ) {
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
}

/**
 * 第一趟：把占位符换成名字。
 *
 * 返回替换后的正文，和**按出现顺序**的名字表。名字在正文里先写成
 * `\uE000<序号>\uE001` 这样的记号，等排版切完段再换回去 —— 否则一个
 * 名字里带括号的角色会在第二趟被切开。
 *
 * 坏残片（不闭合的 `{{`、旧写法、id 不合法）**整段丢掉**：用户永远不该
 * 看到 `{{`。这与后端落库前的处置一致。
 */
function resolveReferences(text: string): { text: string; names: string[] } {
  const names: string[] = [];
  let out = "";
  let cursor = 0;
  while (cursor < text.length) {
    const open = text.indexOf("{{", cursor);
    if (open === -1) {
      out += text.slice(cursor);
      break;
    }
    out += text.slice(cursor, open);
    const close = text.indexOf("}}", open + 2);
    if (close === -1) {
      //  不闭合的残片：**只**吃掉残片本身（`{{` 后面那一段 id 形状的字），
      //  后面的正文留着。
      //
      //  整段丢掉会吞掉用户看得见的话（「走了。」），而用户真正不能看的是
      //  `{{` 本身 —— 残片里的 id 片段对读者也没有意义。后端落库前的处置
      //  是同一套规则（见 `repair_span_at`）。
      const afterOpen = text.slice(open + 2);
      const wordEnd = afterOpen.search(/[\s，。！？；、,.!?;]/);
      const eaten = wordEnd === -1 ? afterOpen.length : wordEnd;
      cursor = open + 2 + eaten;
      continue;
    }
    const inner = text.slice(open + 2, close);
    const name = referenceName(inner);
    if (name !== null) {
      out += `\uE000${names.length}\uE001`;
      names.push(name);
    }
    // name 为 null（坏残片）：整段丢掉，不留任何 `{{`。
    cursor = close + 2;
  }
  return { text: out, names };
}

/**
 * 一个引用残片能给出的名字；给不出就是 `null`（整段丢掉）。
 *
 * 只认新写法 `{{id:名字}}` —— id 在前，名字在后。名字是**快照**，后端
 * 的 cast 已经用它纠正过了，所以这里直接用写下来的名字。
 *
 * 旧写法 `{{char:ID}}` 里没有名字，而它的 id 片段对用户没有意义 —— 所以
 * 旧写法**整段丢掉**，不露出半个 `char_`。
 */
function referenceName(inner: string): string | null {
  const colon = inner.indexOf(":");
  if (colon === -1) return null;
  const id = inner.slice(0, colon).trim();
  const name = inner.slice(colon + 1).trim();
  if (!id || !name) return null;
  // id 长得像角色 id 才算引用：`{{不是引用}}` 是作者自己的括号。
  if (!/^(char|user)_[0-9A-HJKMNP-TV-Z]{8}$/.test(id)) return null;
  return name;
}

/** 把名字记号换回名字。 */
function restoreNames(text: string, names: string[]): string {
  let out = text;
  for (let i = 0; i < names.length; i++) {
    out = out.replace(`\uE000${i}\uE001`, names[i]);
  }
  return out;
}

/**
 * 星号跨的区间是不是独占一行（前后只有空白）。
 *
 * 这是「整行星号」与「行内星号」的分界：只有前者能拆成独立的小字段落而不
 * 破坏句子的连贯。
 */
/// 星号是不是在**行首**（它前面只有空白）。
///
/// 行首的星号是「另起一段叙述」——环境描写的常规写法；句中的星号是强调。
/// 两者要分开：拆开会切碎一句话，不拆会丢掉一整段环境描写。
///
/// 判据是**这一行**在星号之前有没有别的字 —— 不是「整行」：`Env*描述*后面还有字`
/// 里的星号既不独占一行，但它在行首。
function isAtLineStart(text: string, start: number): boolean {
  const before = text.slice(0, start);
  const beforeBreak = before.lastIndexOf("\n");
  return before.slice(beforeBreak + 1).trim().length === 0;
}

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

/**
 * 文案门禁的**唯一**规则表。
 *
 * 两层测试都从这里取规则：`copyguard.test.ts` 查源码里的字符串字面量与 JSX
 * 文本节点，`renderedCopy.test.tsx` 查组件渲染之后真正显示出来的文字。
 * 两层查的是同一套词，差别只在**看哪一份文本**，不在规则本身。
 *
 * 为什么要收成一份：这四个字以前抄在四个地方（两个测试 + target 下的两个
 * 脚本），已经分叉过一次 —— 渲染层少一条 `JSX内裸模板`、多一个 `告诉自己`，
 * 而它头上那句注释还写着「与 copyguard 同一套规则」。抄四份的规则表，等于
 * 四处真相，早晚各说各话。
 *
 * 新增一条规则只改这里。改完两层同时生效，不需要记得还有第二个文件。
 *
 * `appliesToRendered`：只有 `JSX内裸模板` 是 false。它查的是源码里
 * `\`…\`` 模板字符串写没写进 JSX 花括号，渲染之后的文本里不存在这种写法，
 * 拿它去查可见文字只会空转。
 *
 * 本文件自身不进扫描：它每一行都是规则字面量，被自己的正则扫一遍会全中。
 * 排除表在 `copyguard.test.ts` 的 `walk()` 里。
 */
export interface CopyRule {
  /** 违规类型名，测试失败时点名的就是它。 */
  name: string;
  pattern: RegExp;
  /** 是否也适用于渲染后的可见文字。缺省为 true。 */
  appliesToRendered?: boolean;
}

/** 「轮」是项目定义的计数单位（用户回合 / 角色轮 / 角色发言），带前缀不算违规。 */
export const PREFIXED_ROUND = /用户回合|角色轮|角色发言/;

export const RULES: CopyRule[] = [
  { name: "人称违规", pattern: /您|\b你\b|你们|你的|我的|我们/ },
  {
    name: "口语与语气词",
    pattern:
      /\b吗\b|\b呢\b|\b吧\b|\b嘛\b|\b啊\b|\b呀\b|\b哦\b|\b啦\b|啥|咋|搞定|试试|看看|马上|赶紧|其实|反正|就别|只需|即可|一键|请勿|想彻底|想连|请到|请先/,
  },
  {
    name: "工程黑话",
    pattern:
      /后端|前端|盘上|写回|契约|DTO|payload|注入|版本链|事件|emit|组件|渲染|state|token|拉取|推送|对照组|槽/,
  },
  { name: "「轮」无前缀", pattern: /轮/ },
  {
    name: "指代不清",
    pattern: /\b它\b|这个开关|这一项|这个|那个|这些|那些/,
  },
  { name: "疑问句", pattern: /[？?]\s*$/ },
  { name: "破折号转折", pattern: /——|--/ },
  {
    name: "口语动词",
    pattern: /摘掉|删掉|清掉|留着|一起消失|打包|冒出|兜底|拦住|卡住|拎/,
  },
  { name: "命令与强制", pattern: /不能|不要|请勿|请\b|得先|先去|必须/ },
  {
    name: "比喻与拟人",
    pattern: /烤好|落盘|消失|照顾|记住|懂|假装|告诉/,
  },
  { name: "路径不完整", pattern: /设置里|设置中|需启用「|需先启用「/ },
  {
    name: "JSX内裸模板",
    pattern: /`|\\$\\{/,
    appliesToRendered: false,
  },
];

/**
 * 一段文字命中了哪些规则。
 *
 * 两层共用这一个判定，包括「轮」的前缀豁免 —— 从前它抄在两边，改一处另
 * 一处不会跟着变。
 */
export function kindsOf(text: string, rules: CopyRule[] = RULES): string[] {
  return rules
    .filter(({ name, pattern }) => {
      if (!pattern.test(text)) return false;
      if (name === "「轮」无前缀" && PREFIXED_ROUND.test(text)) return false;
      return true;
    })
    .map(({ name }) => name);
}

/** 渲染层适用的规则：去掉只对源码有意义的那几条。 */
export const RENDERED_RULES: CopyRule[] = RULES.filter(
  (rule) => rule.appliesToRendered !== false,
);

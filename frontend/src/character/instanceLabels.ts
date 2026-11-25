/**
 * 会话卡实例弹窗里那两句状态说明。
 *
 * 抽成常量不是为了复用好看，是因为它们各有两个读者：组件负责显示，测试负责
 * 断言。文案改过一次（「base 版本」改成「基础版本」），测试还在等旧字符串，
 * 于是 suite 红在那里——两个读者各持一份字面量，就必然各说各话。
 */
export const INSTANCE_IN_SYNC_HINT = "内容与基础版本一致";

export const INSTANCE_DETACHED_HINT =
  "内容已偏离基础版本";

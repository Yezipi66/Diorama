/**
 * 多选工具条的计数文案。
 *
 * 完整句子作为一个模板输出，不把「已选」「条」当碎片拼：中文竖排是因为
 * flex 挤压下 min-content 只有一个字宽，而翻译角度英文语序是
 * "{count} selected"——拆成片段就拼不回去。将来接 i18n 时整句替换。
 */
export function selectedTurnsCopy(count: number): string {
  return `已选 ${count} 条`;
}

/** 统一记忆多选的计数：同一套句子结构，尾缀带目的地。 */
export function selectedMemoriesCopy(count: number): string {
  return `已选 ${count} 条统一记忆`;
}

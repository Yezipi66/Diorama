/**
 * 提示词里的变量：`{%name%}`。
 *
 * # 为什么前端要自己扫一遍
 *
 * 保存之前就得说出「你删掉了 {%vocab%}」，而 `list_prompt_templates` 只回
 * `id / title / active / source / builtin / issues` —— **没有 slots**
 * （`carries` / `if_missing` 那两句在后端 `Slot` 上，不在 DTO 里）。
 * 所以「哪些变量是这个提示词要填的」只能从**默认文本**里读出来：
 * 内置默认里出现过的 `{%…%}`，就是这一段提示词的全部变量。
 *
 * 算法照抄 `crates/dio_llm/src/template.rs` 的 `slots_in`：找 `{%`，
 * 再往找 `%}`，中间就是名字；`{%` 没有配套的 `%}` 就此打住。两边算法
 * 必须一致，否则界面上说「你删掉了 x」而后端不这么认为（或反过来），
 * 用户看到的是两套互相矛盾的警告。
 *
 * 保存**之后**的权威结论仍然来自后端：`save_prompt_template` 返回的
 * issues 里带着 `carries` / `if_missing` 那两句（「模型会自己编词，程序
 * 拒收表外的词…」）。前端这套只负责**保存前**的提醒。
 */

/** 一段文本里所有 `{%name%}`，按出现顺序，不去重。 */
export function slotsIn(text: string): string[] {
  const found: string[] = [];
  let rest = text;
  for (;;) {
    const start = rest.indexOf("{%");
    if (start < 0) break;
    const after = rest.slice(start + 2);
    const end = after.indexOf("%}");
    if (end < 0) break;
    found.push(after.slice(0, end));
    rest = after.slice(end + 2);
  }
  return found;
}

/** 默认里有、改写里没了的变量（后端 `TemplateIssue::MissingSlot`）。 */
export function droppedSlots(builtin: string, draft: string): string[] {
  const present = new Set(slotsIn(draft));
  return [...new Set(slotsIn(builtin))].filter((name) => !present.has(name));
}

/** 改写里有、这个提示词却不认识的变量（后端 `TemplateIssue::UnknownSlot`）。 */
export function unknownSlots(builtin: string, draft: string): string[] {
  const known = new Set(slotsIn(builtin));
  const seen = new Set<string>();
  const out: string[] = [];
  for (const name of slotsIn(draft)) {
    if (!known.has(name) && !seen.has(name)) {
      seen.add(name);
      out.push(name);
    }
  }
  return out;
}

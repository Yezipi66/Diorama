import type { DeleteTurnsReportDto } from "../api";

/** 删除时撤回的设置：全撤 / 位置保持 / 关。 */
export type RetractMode = "all" | "keep-place" | "off";

/**
 * 删除确认框的说明：一句话说清「删了会怎样」。
 *
 * UI 第二守则 #2/#5（真机 2026-12-31）：原来把撤回的记账范围逐类念了一遍
 * （130 字），没人读得完。分类清单是内部的记账事实，不是用户要做对一件事
 * 所必需的；旧发言没有记录这条由完成后的提示（deleteToast）如实交代。
 */
export function deleteConfirmCopy(mode: RetractMode): string {
  if (mode === "off") {
    return "只删除所选发言；角色状态与世界数据保持现在的样子。";
  }
  return mode === "all"
    ? "删除后一并撤回所选发言带来的状态与世界变化。"
    : "删除后一并撤回所选发言带来的状态与世界变化，位置保持不变。";
}

/** 删除完成后的提示。 */
export function deleteToast(report: DeleteTurnsReportDto): string {
  const head = "已删除 " + report.deleted + " 条";
  if (report.retract_enabled === false) return head + "，角色状态保持现在的样子";
  if (report.state_restored) return head + "，已撤回所删发言带来的变化";
  if (report.unjournaled) return head + "；所删发言没有变化记录，角色状态保持现在的样子";
  return head + "；所删发言带来的变化已被之后的修改覆盖，角色状态保持现在的样子";
}

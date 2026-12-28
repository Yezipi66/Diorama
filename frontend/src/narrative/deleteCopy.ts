import type { DeleteTurnsReportDto } from "../api";

/** 删除时撤回的设置：全撤 / 位置保持 / 关。 */
export type RetractMode = "all" | "keep-place" | "off";

/** 删除确认框的说明：按高级设置说清会撤回哪些变化。 */
export function deleteConfirmCopy(mode: RetractMode): string {
  if (mode === "off") {
    return "只删除所选发言；删除时撤回已关闭，角色状态、记忆、角色卡与世界数据保持现在的样子。";
  }
  const scope =
    mode === "all"
      ? "删除后一并撤回所选发言带来的变化：健康、位置、心情、关系、内在、记忆与角色卡改动，以及世界结算、世界时钟、幕、地图、章节、设定集的改动和待审提议。"
      : "删除后一并撤回所选发言带来的变化：健康、心情、关系、内在、记忆与角色卡改动，以及世界结算、世界时钟、幕、地图、章节、设定集的改动和待审提议，位置保持不变。";
  return (
    scope +
    "之后另有发言或手动修改改过的项，以最后一次修改为准。一次改动依据的发言里只要有一条被删，整次改动撤回；依据已删发言、晚到的后台结果直接作废。撤回功能启用之前的旧发言没有变化记录，删除后状态保持不变。"
  );
}

/** 删除完成后的提示。 */
export function deleteToast(report: DeleteTurnsReportDto): string {
  const head = "已删除 " + report.deleted + " 条";
  if (report.retract_enabled === false) return head + "，角色状态保持现在的样子";
  if (report.state_restored) return head + "，已撤回所删发言带来的变化";
  if (report.unjournaled) return head + "；所删发言没有变化记录，角色状态保持现在的样子";
  return head + "；所删发言带来的变化已被之后的修改覆盖，角色状态保持现在的样子";
}

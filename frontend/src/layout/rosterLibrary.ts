/**
 * 角色库的纯逻辑（#72）：灯、搜索、排序、位置文本。
 *
 * 全部纯函数 —— 灯的语义、过滤规则、排序规则都可以被测试钉住，组件只管画。
 *
 * # 灯的健康语义（所有者 2026-10-26 定稿）
 *
 * 状态**叫什么不重要，类型才重要**——能不能说话、能不能行动：
 *
 * | 灯 | 类型 | `HealthStatus` |
 * |---|---|---|
 * | 绿 | 正常 | `Normal` |
 * | 黄 | 异常（中毒也好、断臂也好，**还能说还能动**） | `Injured` |
 * | 红 | 无法行动（昏迷、沉睡——**说不了也动不了**） | `Unconscious` `Sleeping` |
 * | 灰 | 死亡 | `Dead` |
 */

/** 灯色：tailwind 类，渲染和测试读同一份。 */
export function healthLampClass(health: string): string {
  switch (health) {
    case "Normal":
      return "bg-emerald-500";
    case "Injured":
      return "bg-amber-500";
    case "Unconscious":
    case "Sleeping":
      return "bg-destructive";
    case "Dead":
      return "bg-muted-foreground/50";
    default:
      return "bg-muted-foreground/50";
  }
}

export interface RosterRow {
  id: string;
  name: string | null;
  realm: string;
  zone: string;
  scene: string;
  detail: string;
}

/** 搜索：名字和 id 同时匹配（大小写不敏感子串）。空查询 = 全过。 */
export function filterRoster<T extends { id: string; name: string | null }>(
  rows: T[],
  query: string,
): T[] {
  const q = query.trim().toLowerCase();
  if (!q) return rows;
  return rows.filter(
    (r) =>
      r.id.toLowerCase().includes(q) ||
      (r.name ?? "").toLowerCase().includes(q),
  );
}

/** 四层位置的行内文本：「界 › 地 › 场 › 处」，处为空则省略。 */
export function positionText(p: {
  realm: string;
  zone: string;
  scene: string;
  detail: string;
}): string {
  const head = [p.realm, p.zone, p.scene].filter(Boolean).join(" › ");
  return p.detail ? `${head} › ${p.detail}` : head;
}

/**
 * 排序：**同场的置顶**（四层一致的更前），其余按名字。
 *
 * 锚点是用户的角色位置；判定复用在场判定的同一条规则（不另写一份）。
 * 位置不可信的行沉底 —— 它们连「在不在场」都说不出。
 */
export function sortRoster<T extends RosterRow>(
  rows: T[],
  anchor: RosterRow | null,
): T[] {
  const rank = (r: T): number => {
    if (!anchor) return 2;
    if (
      r.realm === anchor.realm &&
      r.zone === anchor.zone &&
      r.scene === anchor.scene &&
      r.detail === anchor.detail
    ) {
      return 0;
    }
    if (
      r.realm === anchor.realm &&
      r.zone === anchor.zone &&
      r.scene === anchor.scene
    ) {
      return 1;
    }
    return 2;
  };
  return [...rows].sort((a, b) => {
    const ra = rank(a);
    const rb = rank(b);
    if (ra !== rb) return ra - rb;
    return (a.name ?? a.id).localeCompare(b.name ?? b.id, "zh");
  });
}

/**
 * 在场判定（#72）：谁「确定在场」，分两档。
 *
 * # 锚点
 *
 * 以**用户的角色位置**为锚（所有者裁决：user 与角色同构，位置同样入库）。
 * 现在的实现里 user 的位置行已随会话种子化，`/move` 也能移它。
 *
 * # 「确定在场」的字面意思
 *
 * 位置数据本身可信才算。开局占位符（`realm/zone/scene` 这组硬编码值）或
 * 全空的行**不参与判定** —— 一个从没被结算过的位置不是「在场」，是「没数」。
 *
 * # 两档
 *
 * | 档 | 判定 | 含义 |
 * |---|---|---|
 * | `near` | 四层全部一致 | 就在身边（同场同处） |
 * | `sameScene` | 前三层一致、处不同 | 同一个场，隔着一段 |
 *
 * 锚点本人不出现在任何一档里 —— 「在场的名单」是相对于锚点而言的。
 */

export interface Placement {
  id: string;
  realm: string;
  zone: string;
  scene: string;
  detail: string;
}

/** 开局占位符：绑定后从未结算过位置的行长这样。 */
const SEED = { realm: "realm", zone: "zone", scene: "scene" };

/** 位置是否可信（不是占位符、不是全空）。不可信的不参与在场判定。 */
export function isDefinite(p: Placement): boolean {
  const empty = !p.realm && !p.zone && !p.scene;
  const seeded = p.realm === SEED.realm && p.zone === SEED.zone && p.scene === SEED.scene;
  return !empty && !seeded;
}

function sameScene(a: Placement, b: Placement): boolean {
  return a.realm === b.realm && a.zone === b.zone && a.scene === b.scene;
}

function sameSpot(a: Placement, b: Placement): boolean {
  return sameScene(a, b) && a.detail === b.detail;
}

export interface PresenceTiers {
  /** 四层全部一致（不含锚点本人）。 */
  near: Placement[];
  /** 前三层一致、处不同。 */
  sameScene: Placement[];
  /** 提供的名单里有多少人被判定为「位置不可信」而跳过。 */
  skippedNoPosition: number;
}

/**
 * 判定在场。`anchor` 是用户的角色位置；`others` 是本世界里其余的人
 * （调用方保证不含锚点本人，函数里也会再滤一遍）。
 */
export function judgePresence(anchor: Placement, others: Placement[]): PresenceTiers {
  const nearList: Placement[] = [];
  const sameSceneList: Placement[] = [];
  let skippedNoPosition = 0;

  for (const p of others) {
    if (p.id === anchor.id) continue;
    if (!isDefinite(p) || !isDefinite(anchor)) {
      skippedNoPosition += 1;
      continue;
    }
    if (sameSpot(anchor, p)) nearList.push(p);
    else if (sameScene(anchor, p)) sameSceneList.push(p);
  }

  return { near: nearList, sameScene: sameSceneList, skippedNoPosition };
}

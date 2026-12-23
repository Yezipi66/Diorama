import type { SlashArgMeta } from "../../api";
import type { SlashData } from "./useSlashData";

/** 候选列表的一行。 */
export interface Candidate {
  key: string;
  /** 主文字：名字、选项、地点名。 */
  label: string;
  /** 小字：id、说明。 */
  sub?: string;
  /** 右侧标签：所在场景、当前所在。 */
  tag?: string;
  /** 分段标题（同段连续）。 */
  section?: string;
  /** 头像用的角色 id。 */
  avatarId?: string;
  /** 选中后写入这一参数位的文字。 */
  value: string;
  /** 选中后补空格进下一位；`false` = 还停在这一位（位置往下一层）。 */
  close: boolean;
}

function matches(q: string, ...fields: (string | null | undefined)[]): boolean {
  if (!q) return true;
  const needle = q.toLowerCase();
  return fields.some((f) => (f ?? "").toLowerCase().includes(needle));
}

/** 名册 + 名字表合起来：名册有位置，名字表补名册里没有名字的人。 */
function people(data: SlashData, names: Record<string, string>) {
  const seen = new Map<string, { id: string; name: string; realm: string; zone: string; scene: string }>();
  for (const r of data.roster) {
    seen.set(r.character_id, {
      id: r.character_id,
      name: r.name ?? names[r.character_id] ?? r.character_id,
      realm: r.realm,
      zone: r.zone,
      scene: r.scene,
    });
  }
  for (const [id, name] of Object.entries(names)) {
    if (!seen.has(id)) seen.set(id, { id, name, realm: "", zone: "", scene: "" });
  }
  return [...seen.values()];
}

export function buildCandidates(
  spec: SlashArgMeta,
  query: string,
  data: SlashData,
  names: Record<string, string>,
): Candidate[] {
  switch (spec.kind) {
    case "character":
    case "player": {
      const all = people(data, names).filter((p) => spec.kind !== "player" || p.id.startsWith("user_"));
      const me = all.find((p) => p.id.startsWith("user_") && p.scene);
      const here = (p: { realm: string; zone: string; scene: string }) =>
        !!me && !!p.scene && p.realm === me.realm && p.zone === me.zone && p.scene === me.scene;
      const rows = all
        .filter((p) => matches(query, p.name, p.id))
        .map((p) => ({ p, near: here(p) }))
        .sort((a, b) => Number(b.near) - Number(a.near));
      const sectioned = rows.some((r) => r.near) && rows.some((r) => !r.near);
      return rows.map(({ p, near }) => ({
        key: p.id,
        label: p.name,
        sub: p.id,
        tag: p.scene || p.zone || undefined,
        section: sectioned ? (near ? "当前场景" : "其他") : undefined,
        avatarId: p.id,
        value: p.id,
        close: true,
      }));
    }
    case "health":
    case "choice":
      return spec.choices
        .filter((c) => matches(query, c))
        .map((c) => ({ key: c, label: c, value: c, close: true }));
    case "map_change":
      return data.pending
        .filter((c) => matches(query, String(c.id), c.name, c.action, c.reason))
        .map((c) => ({
          key: String(c.id),
          label: `#${c.id} ${c.action} ${c.name}`,
          sub: c.reason || undefined,
          value: String(c.id),
          close: true,
        }));
    case "location":
      return locationCandidates(query, data);
    default:
      return [];
  }
}

/** 位置：已敲的 `界:域:` 定出父节点，列它的子节点；最后一段是搜索词。 */
function locationCandidates(query: string, data: SlashData): Candidate[] {
  const nodes = data.scenes?.nodes ?? [];
  //  地图是正本，但站位常常走在登记前面：状态结算把人切到了地图上还没有
  //  的场景（「天堂/天界内/父神殿门口」），树不画，/move 的候选就残了层。
  //  这里把名册的实际站位补成候选节点：地图节点优先，站位只补缺、标出来源。
  const merged = new Map<
    string,
    { name: string; level: number; parent: string | null; fromRoster: boolean }
  >();
  for (const n of nodes) {
    merged.set(n.node_id, {
      name: n.name,
      level: n.level,
      parent: n.parent_id ?? null,
      fromRoster: false,
    });
  }
  for (const r of data.roster) {
    const realm = r.realm.trim();
    const zone = r.zone.trim();
    const scene = r.scene.trim();
    if (!realm) continue;
    if (!merged.has(realm))
      merged.set(realm, { name: realm, level: 1, parent: null, fromRoster: true });
    if (!zone) continue;
    const zoneId = `${realm}/${zone}`;
    if (!merged.has(zoneId))
      merged.set(zoneId, { name: zone, level: 2, parent: realm, fromRoster: true });
    if (!scene) continue;
    const sceneId = `${realm}/${zone}/${scene}`;
    if (!merged.has(sceneId))
      merged.set(sceneId, { name: scene, level: 3, parent: zoneId, fromRoster: true });
  }
  const all = [...merged.entries()].sort(([a], [b]) => (a < b ? -1 : a > b ? 1 : 0));
  const parts = query.split(":");
  const q = parts.pop() ?? "";
  const segs = parts;
  const parentId = segs.length ? segs.join("/") : null;
  const current = new Set<string>();
  const cur = data.scenes?.current_path ?? [];
  for (let i = 1; i <= cur.length; i++) current.add(cur.slice(0, i).join("/"));

  const out: Candidate[] = [];
  if (segs.length && !q) {
    out.push({
      key: "__here",
      label: `停在 ${segs[segs.length - 1]}`,
      sub: segs.join(" › "),
      value: segs.join(":"),
      close: true,
    });
  }
  for (const [id, n] of all) {
    if (n.parent !== parentId) continue;
    if (!matches(q, n.name)) continue;
    const hasChildren = n.level < 4 && all.some(([, c]) => c.parent === id);
    const path = [...segs, n.name].join(":");
    out.push({
      key: id,
      label: n.name,
      tag: current.has(id)
        ? "当前所在"
        : hasChildren
          ? "›"
          : n.fromRoster
            ? "站位"
            : undefined,
      value: hasChildren ? `${path}:` : path,
      close: !hasChildren,
    });
  }
  return out;
}

/** 预览：已填的参数译回人话（id → 名字，`界:域:场` → `界 › 域 › 场`）。 */
export function previewToken(spec: SlashArgMeta, token: string, names: Record<string, string>): string {
  if (spec.kind === "character" || spec.kind === "player") return names[token] ?? token;
  if (spec.kind === "location") return token.split(":").filter(Boolean).join(" › ");
  if (spec.kind === "map_change") return `#${token}`;
  return token;
}

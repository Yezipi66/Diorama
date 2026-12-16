import type { SessionRosterEntryDto } from "../api";

/** 编辑台词时可换成的说话人。 */
export interface SpeakerChoice {
  id: string;
  name: string;
  /** 和玩家在同一个场景（界/域/场都相同）。 */
  present: boolean;
}

const placeOf = (r: SessionRosterEntryDto) =>
  r.realm && r.zone && r.scene ? `${r.realm}/${r.zone}/${r.scene}` : "";

/**
 * 这个世界的全部角色（不含玩家），在场的排前面。
 *
 * 「在场」按玩家此刻的场景判：玩家没有位置、或这个世界只有玩家没有位置可比时，
 * 全部算在场。后端换说话人时另按那句话当时的场景轨迹判「说话人知不知情」，
 * 这里只决定列表怎么分组。
 */
export function speakerChoices(placements: SessionRosterEntryDto[]): SpeakerChoice[] {
  const user = placements.find((r) => r.character_id.startsWith("user_"));
  const here = user ? placeOf(user) : "";
  const out = placements
    .filter((r) => !r.character_id.startsWith("user_"))
    .map((r) => ({
      id: r.character_id,
      name: r.name || r.character_id,
      present: here === "" || placeOf(r) === here,
    }));
  return [...out.filter((c) => c.present), ...out.filter((c) => !c.present)];
}

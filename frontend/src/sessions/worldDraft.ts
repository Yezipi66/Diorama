/**
 * 新建世界向导的内存草稿。
 *
 * 点「创建世界」之前，名字、角色选单、设定与场景都只活在这份结构里，
 * 不写任何后端存储。这样就不会出现一个只占位、内容全空的沉默世界。
 *
 * 提交时按固定顺序落盘：先带名字和角色位置开会话，再用返回的会话 id
 * 写设定集。两步都成功才算创建完成；中间失败时草稿不清，可以重试。
 */

/** 一条四层位置。与开局表单的 `PositionDraft` 同形。 */
export interface PositionDraft {
  realm: string;
  zone: string;
  scene: string;
  detail: string;
}

export const EMPTY_POSITION: PositionDraft = {
  realm: "",
  zone: "",
  scene: "",
  detail: "",
};

/** 设定集里的一条：名称 + 正文 + 关键词（一行一个）。 */
export interface LoreEntryDraft {
  /** 本地稳定 key；提交时后端按 id 发号，草稿阶段还没有 id。 */
  key: string;
  name: string;
  content: string;
  /** 关键词原文，一行一个。提交时才拆成数组。 */
  keysText: string;
}

/** 设定集的一章。章 → 条目两层，与 `LorebookManager` 同构。 */
export interface LoreChapterDraft {
  key: string;
  title: string;
  entries: LoreEntryDraft[];
}

/** 设定集草稿：整棵章节树 + 是否写过 / 是否跳过。 */
export interface LoreDraft {
  chapters: LoreChapterDraft[];
  /** 用户在编辑器里点过「保存并返回」且至少有一条内容。 */
  written: boolean;
  skipped: boolean;
}

/**
 * 场景树的一个节点（草稿阶段还没有后端 id）。
 *
 * `path` 是本节点的完整名字路径，用 `/` 连接，例如 `雾港/码头`。它与提交后
 * `SceneTreeDto.node_id` 同一形状，所以拖拽落位能直接用路径比对。
 * 四层：界（世界名根）/ 域 / 场 / 处。
 */
export interface SceneNodeDraft {
  path: string;
  level: 1 | 2 | 3 | 4;
  name: string;
  parentPath: string | null;
  /** 拖到这个节点上的角色 id（决定他们的出场场景）。 */
  characterIds: string[];
}

/** 场景草稿：一棵树 + 哪个角色站在哪个节点。 */
export interface SceneDraft {
  nodes: SceneNodeDraft[];
  skipped: boolean;
}

export interface WorldDraft {
  name: string;
  playerId: string;
  /**
   * 第 2 步选中的出场角色。与位置分开存：
   * 选中只表示这个人加入世界，位置是第 3 步场景编辑时才产生的。
   * 数组顺序就是出场顺序。
   */
  selectedCast: string[];
  lore: LoreDraft;
  scene: SceneDraft;
  step: 1 | 2 | 3 | 4;
  /**
   * AI 方案提议的角色（第 1 步「AI 创建世界」回填）。手动路径恒为空。
   *
   * 复用现有卡的直接勾选；其余是**意图**，第 2 步由作者逐个点「生成」交给
   * 车卡链路 —— 回填本身不花一次模型调用。
   */
  aiCast: AiCastIntent[];
  /** AI 方案的一两句世界概述；手动路径为空。 */
  aiSummary: string;
}

/** AI 方案里的一名角色。 */
export interface AiCastIntent {
  key: string;
  name: string;
  intent: string;
  species: string;
  importance: "one_shot" | "minor" | "major" | "protagonist";
  isPlayer: boolean;
  /** 出场地点：草稿场景树上的路径。 */
  location: string | null;
  /** 已对上的卡 id：方案复用的现有卡，或生成之后按名字 / 新增对上的卡。 */
  cardId: string | null;
}

export function createDraft(playerId: string): WorldDraft {
  return {
    name: "",
    playerId,
    selectedCast: [],
    lore: { chapters: [], written: false, skipped: false },
    scene: { nodes: [], skipped: false },
    step: 1,
    aiCast: [],
    aiSummary: "",
  };
}

/** 留空时交给后端自动分配，返回空串。 */
export function effectiveName(draft: WorldDraft): string {
  return draft.name.trim();
}

/**
 * 名字校验。空串表示可用。
 *
 * 重名检查用的是打开向导时读到的一批世界标题，提交前还会重读一次，
 * 防止编辑期间另有世界占用了这个名字。
 */
export function nameError(name: string, existingTitles: string[]): string {
  const trimmed = name.trim();
  if (trimmed.length === 0) return "";
  if (trimmed.length > 20) return "名称不超过 20 个字符。";
  if (existingTitles.includes(trimmed)) return "已有同名世界。";
  return "";
}

/** 第 2 步选中的出场角色 id。 */
export function castIds(draft: WorldDraft): string[] {
  return draft.selectedCast;
}

/** 勾选或取消一个出场角色；取消时也清掉它在场景树上的落位。 */
export function toggleCast(draft: WorldDraft, id: string): WorldDraft {
  const selected = draft.selectedCast.includes(id);
  if (!selected) {
    return { ...draft, selectedCast: [...draft.selectedCast, id] };
  }
  return {
    ...draft,
    selectedCast: draft.selectedCast.filter((item) => item !== id),
    scene: {
      ...draft.scene,
      nodes: draft.scene.nodes.map((node) =>
        node.characterIds.includes(id)
          ? { ...node, characterIds: node.characterIds.filter((c) => c !== id) }
          : node,
      ),
    },
  };
}

// ─── 设定集：章 → 条目 ───

/** 新增一章，返回新草稿；`key` 由调用方生成以保证纯函数可测。 */
export function addChapter(
  draft: WorldDraft,
  key: string,
  title = "",
): WorldDraft {
  return {
    ...draft,
    lore: {
      ...draft.lore,
      chapters: [...draft.lore.chapters, { key, title, entries: [] }],
    },
  };
}

/** 在指定章里新增一条，返回新草稿。 */
export function addEntry(
  draft: WorldDraft,
  chapterKey: string,
  key: string,
  name = "",
): WorldDraft {
  return {
    ...draft,
    lore: {
      ...draft.lore,
      chapters: draft.lore.chapters.map((chapter) =>
        chapter.key === chapterKey
          ? {
              ...chapter,
              entries: [
                ...chapter.entries,
                { key, name, content: "", keysText: "" },
              ],
            }
          : chapter,
      ),
    },
  };
}

/** 改一章的标题。 */
export function renameChapter(
  draft: WorldDraft,
  chapterKey: string,
  title: string,
): WorldDraft {
  return {
    ...draft,
    lore: {
      ...draft.lore,
      chapters: draft.lore.chapters.map((chapter) =>
        chapter.key === chapterKey ? { ...chapter, title } : chapter,
      ),
    },
  };
}

/** 改一条的字段（名称 / 正文 / 关键词）。 */
export function updateEntry(
  draft: WorldDraft,
  chapterKey: string,
  entryKey: string,
  patch: Partial<Pick<LoreEntryDraft, "name" | "content" | "keysText">>,
): WorldDraft {
  return {
    ...draft,
    lore: {
      ...draft.lore,
      chapters: draft.lore.chapters.map((chapter) =>
        chapter.key === chapterKey
          ? {
              ...chapter,
              entries: chapter.entries.map((entry) =>
                entry.key === entryKey ? { ...entry, ...patch } : entry,
              ),
            }
          : chapter,
      ),
    },
  };
}

/** 删一章。 */
export function removeChapter(draft: WorldDraft, chapterKey: string): WorldDraft {
  return {
    ...draft,
    lore: {
      ...draft.lore,
      chapters: draft.lore.chapters.filter((chapter) => chapter.key !== chapterKey),
    },
  };
}

/** 删一条。 */
export function removeEntry(
  draft: WorldDraft,
  chapterKey: string,
  entryKey: string,
): WorldDraft {
  return {
    ...draft,
    lore: {
      ...draft.lore,
      chapters: draft.lore.chapters.map((chapter) =>
        chapter.key === chapterKey
          ? {
              ...chapter,
              entries: chapter.entries.filter((entry) => entry.key !== entryKey),
            }
          : chapter,
      ),
    },
  };
}

/**
 * 整棵章节树是否至少有一条带正文的条目。
 *
 * 后端 `save_world` 在 `lore.is_empty()` 时拒写（空设定集与从未写过在提示词里
 * 完全一样）。所以「写过了」的唯一判据就是这里 —— 不是「点过保存」。
 */
export function loreHasContent(draft: WorldDraft): boolean {
  return draft.lore.chapters.some((chapter) =>
    chapter.entries.some((entry) => entry.content.trim() !== ""),
  );
}

// ─── 场景树：节点 + 角色落位 ───
//
// 场景依附于世界：这里的界/域/场/处都只活在这次要创建的会话里，跟世界标题没有
// 关系。节点路径是世界内的绝对路径，从第一级的「界」开始（仙界 / 人界 / 妖界），
// 所以草稿里没有「合成出来的根」这种东西 —— 界就是用户亲手建的节点。

/** 一个节点名字的深度：第 1 层是界，第 4 层是处。名字按 `/` 切。 */
export function nodeLevel(path: string): 1 | 2 | 3 | 4 {
  const depth = path.split("/").filter(Boolean).length;
  return Math.min(4, Math.max(1, depth)) as 1 | 2 | 3 | 4;
}

/** 树上的全部节点：界在前，同层按加入顺序。 */
export function sceneNodes(draft: WorldDraft): SceneNodeDraft[] {
  return [...draft.scene.nodes].sort((a, b) => a.level - b.level);
}

/** 某个父节点下的直接子节点；`null` = 顶层，也就是各个界。 */
export function childrenOf(
  draft: WorldDraft,
  parentPath: string | null,
): SceneNodeDraft[] {
  return draft.scene.nodes.filter((node) => node.parentPath === parentPath);
}

/**
 * 新建一个节点。`parentPath` 为 `null` = 新建一个**界**（第 1 层）；
 * 其余情况在父节点下加深一层，最深到第 4 层「处」。
 *
 * 同级重名直接拒绝（返回 null）：同一个父节点下不允许两个同名子节点，
 * 否则角色位置按名字找会命中哪一个都不确定。
 */
export function addSceneNode(
  draft: WorldDraft,
  parentPath: string | null,
  name: string,
): WorldDraft | null {
  const trimmed = name.trim();
  if (!trimmed) return null;
  const level = parentPath === null ? 1 : nodeLevel(parentPath) + 1;
  if (level > 4) return null;
  const path = parentPath === null ? trimmed : `${parentPath}/${trimmed}`;
  if (draft.scene.nodes.some((node) => node.path === path)) return null;
  const node: SceneNodeDraft = {
    path,
    level: level as 1 | 2 | 3 | 4,
    name: trimmed,
    parentPath,
    characterIds: [],
  };
  return { ...draft, scene: { ...draft.scene, nodes: [...draft.scene.nodes, node] } };
}

/**
 * 把一个角色拖到某个节点上。
 *
 * 一个角色只能站在一个地方：先把它从所有节点上摘掉，再挂到目标节点。
 * 目标为空表示移出场景（角色没有位置）。
 *
 * 四层节点都能落位，不挑层级。位置按节点路径逐级填（界/域/场/处）；
 * 站在界或域上时后两级为空，后端 `is_placed()` 会按「不知道站在哪」处理 ——
 * 这是后端的既有语义，界面在角色卡片上如实显示它落在第几层。
 */
export function placeCharacter(
  draft: WorldDraft,
  characterId: string,
  targetPath: string | null,
): WorldDraft {
  // 目标必须是树里真实存在的节点。不替笔误的路径编一个节点。
  if (
    targetPath !== null &&
    !draft.scene.nodes.some((node) => node.path === targetPath)
  ) {
    return draft;
  }

  const nodes = draft.scene.nodes.map((node) => {
    const without = node.characterIds.filter((id) => id !== characterId);
    return node.path === targetPath
      ? { ...node, characterIds: [...without, characterId] }
      : { ...node, characterIds: without };
  });

  return { ...draft, scene: { ...draft.scene, nodes } };
}

/** 某角色当前站在哪个节点（不在任何节点上返回 null）。 */
export function placementOf(draft: WorldDraft, characterId: string): string | null {
  const node = draft.scene.nodes.find((item) => item.characterIds.includes(characterId));
  return node?.path ?? null;
}

/** 还没有落位的出场角色（拖拽面板里显示为「待安排」）。 */
export function unplacedCast(draft: WorldDraft): string[] {
  const placed = new Set(
    draft.scene.nodes.flatMap((node) => node.characterIds),
  );
  return draft.selectedCast.filter((id) => !placed.has(id));
}

/**
 * 节点处的四层位置：路径的四段就是界/域/场/处。
 *
 * 站在第 1–3 层上时，后面几级为空 —— 位置就是「只到那里」，不替它编一个更深
 * 的名字。后端 `is_placed()` 要求三级齐全，所以站在界或域上的角色不会被当成
 * 有位置；卡片上如实显示它落在第几层。
 */
export function positionAt(path: string | null): PositionDraft {
  if (!path) return { ...EMPTY_POSITION };
  const parts = path.split("/").filter(Boolean);
  return {
    realm: parts[0] ?? "",
    zone: parts[1] ?? "",
    scene: parts[2] ?? "",
    detail: parts[3] ?? "",
  };
}

/** 四层位置拼成 `realm:zone:scene:detail`；全空时返回空串。 */
export function formatPosition(position: PositionDraft): string {
  const parts = [position.realm, position.zone, position.scene, position.detail];
  if (parts.every((part) => part.trim() === "")) return "";
  return parts.map((part) => part.trim()).join(":");
}

/** 一个角色与位置拼成 `start_chat` 接受的一项。 */
export function characterSpec(id: string, position: PositionDraft): string {
  const positionText = formatPosition(position);
  return positionText === "" ? id : `${id}@${positionText}`;
}

/** 一个角色按它在树上的落位拼成开局参数。 */
export function specFor(draft: WorldDraft, id: string): string {
  return characterSpec(id, positionAt(placementOf(draft, id)));
}

/** 确认页上的设定集摘要。 */
export function loreStatus(draft: WorldDraft): string {
  if (draft.lore.written) {
    const count = draft.lore.chapters.reduce((n, chapter) => n + chapter.entries.length, 0);
    return count > 0 ? `已写 ${draft.lore.chapters.length} 章 ${count} 条` : "已写设定";
  }
  if (draft.lore.skipped) return "已跳过，使用默认";
  return "尚未写设定";
}

/** 确认页上的场景摘要。 */
export function sceneStatus(draft: WorldDraft): string {
  if (draft.scene.skipped) return "已跳过，使用默认";
  const placed = draft.scene.nodes.reduce((n, node) => n + node.characterIds.length, 0);
  const count = draft.scene.nodes.length;
  if (placed === 0 && count === 0) return "未安排位置";
  const parts: string[] = [];
  if (count > 0) parts.push(`${count} 个地点`);
  if (placed > 0) parts.push(`${placed} 名角色已落位`);
  return parts.join("，");
}

// ─── AI 创建世界：方案回填 ───

/** 回填只用到的方案形状（与 `WorldPlanDto` 同形，这里不依赖 api 模块）。 */
export interface WorldPlanInput {
  world_name: string;
  summary: string;
  characters: Array<{
    name: string;
    intent: string;
    species?: string | null;
    importance: AiCastIntent["importance"];
    is_player: boolean;
    existing_id?: string | null;
    location?: string | null;
  }>;
  scenes: string[];
  lore: Array<{ title: string; entries: Array<{ name: string; content: string; keys: string[] }> }>;
}

/** 角色清单：第 2 步的两列。 */
export interface CardLists {
  characters: Array<{ character_id: string; name: string }>;
  user_cards: Array<{ character_id: string; name: string }>;
}

/**
 * 把 AI 方案回填成一份新草稿。
 *
 * 名字、场景、设定、出场角色整份换成方案里的；只有方案没对上玩家卡时沿用
 * 原来的玩家。复用的卡在对应清单里真的存在才勾选（清单可能在方案生成之后
 * 变过）。场景按方案顺序建（父节点在前），已勾选角色按方案落位。
 * `makeKey` 由调用方给，保证纯函数可测。
 */
export function applyWorldPlan(
  draft: WorldDraft,
  plan: WorldPlanInput,
  cards: CardLists,
  makeKey: () => string,
): WorldDraft {
  let next: WorldDraft = {
    ...createDraft(draft.playerId),
    step: draft.step,
    name: plan.world_name.trim().slice(0, 20),
    aiSummary: plan.summary.trim(),
  };

  for (const path of plan.scenes) {
    const parts = path.split("/").filter(Boolean);
    if (parts.length === 0) continue;
    const parentPath = parts.length > 1 ? parts.slice(0, -1).join("/") : null;
    next = addSceneNode(next, parentPath, parts[parts.length - 1]) ?? next;
  }

  const chapters: LoreChapterDraft[] = plan.lore
    .map((chapter) => ({
      key: makeKey(),
      title: chapter.title,
      entries: chapter.entries
        .filter((entry) => entry.content.trim() !== "")
        .map((entry) => ({
          key: makeKey(),
          name: entry.name,
          content: entry.content,
          keysText: entry.keys.join("\n"),
        })),
    }))
    .filter((chapter) => chapter.entries.length > 0);
  next = { ...next, lore: { chapters, written: false, skipped: false } };
  next = { ...next, lore: { ...next.lore, written: loreHasContent(next) } };

  const aiCast: AiCastIntent[] = plan.characters.map((character) => {
    const list = character.is_player ? cards.user_cards : cards.characters;
    const id = character.existing_id ?? null;
    const valid = id !== null && list.some((card) => card.character_id === id);
    const location =
      character.location && next.scene.nodes.some((node) => node.path === character.location)
        ? character.location
        : null;
    return {
      key: makeKey(),
      name: character.name,
      intent: character.intent,
      species: character.species ?? "",
      importance: character.importance,
      isPlayer: character.is_player,
      location,
      cardId: valid ? id : null,
    };
  });
  next = { ...next, aiCast };
  for (const intent of aiCast) {
    if (intent.cardId) next = selectIntentCard(next, intent, intent.cardId);
  }
  return next;
}

/** 一名 AI 角色对上了卡：玩家设为玩家，其余勾选并按方案落位。 */
function selectIntentCard(draft: WorldDraft, intent: AiCastIntent, cardId: string): WorldDraft {
  let next: WorldDraft = {
    ...draft,
    aiCast: draft.aiCast.map((item) => (item.key === intent.key ? { ...item, cardId } : item)),
  };
  if (intent.isPlayer) return { ...next, playerId: cardId };
  if (!next.selectedCast.includes(cardId)) next = toggleCast(next, cardId);
  if (intent.location && placementOf(next, cardId) === null) {
    next = placeCharacter(next, cardId, intent.location);
  }
  return next;
}

/** 还没对上卡的 AI 角色（第 2 步显示「生成」按钮的那几名）。 */
export function pendingAiCast(draft: WorldDraft): AiCastIntent[] {
  return draft.aiCast.filter((intent) => intent.cardId === null);
}

/** 作者不要某名 AI 角色：从提议里移除（已勾选的卡不受影响）。 */
export function dismissAiCast(draft: WorldDraft, key: string): WorldDraft {
  return { ...draft, aiCast: draft.aiCast.filter((intent) => intent.key !== key) };
}

/**
 * 从角色管理页回来之后对账：新出现的卡自动勾选，AI 角色按名字对上卡。
 *
 * - `before` 是离开向导时两列卡 id 的快照；`null` = 没有快照，不做自动勾选。
 * - `forIntent` 是这次离开是为了生成哪名 AI 角色：新卡里同类的第一张归它，
 *   即使模型给它起了别的名字。
 * - 新的角色卡勾选；新的玩家卡设为玩家（作者刚为这个世界建的）。
 * - 其余没对上的 AI 角色按名字与清单精确匹配。
 */
export function reconcileCards(
  draft: WorldDraft,
  cards: CardLists,
  before: Set<string> | null,
  forIntent: string | null = null,
): WorldDraft {
  let next = draft;
  const newChars = before
    ? cards.characters.map((c) => c.character_id).filter((id) => !before.has(id))
    : [];
  const newUsers = before
    ? cards.user_cards.map((c) => c.character_id).filter((id) => !before.has(id))
    : [];

  const target = forIntent ? next.aiCast.find((item) => item.key === forIntent) : undefined;
  if (target && target.cardId === null) {
    const id = target.isPlayer ? newUsers[0] : newChars[0];
    if (id) next = selectIntentCard(next, target, id);
  }

  for (const id of newChars) {
    if (!next.selectedCast.includes(id)) next = toggleCast(next, id);
  }
  if (newUsers.length > 0) next = { ...next, playerId: newUsers[newUsers.length - 1] };

  const claimed = new Set(next.aiCast.map((item) => item.cardId).filter(Boolean) as string[]);
  for (const intent of next.aiCast) {
    if (intent.cardId !== null) continue;
    const list = intent.isPlayer ? cards.user_cards : cards.characters;
    const hit = list.find((card) => card.name === intent.name && !claimed.has(card.character_id));
    if (hit) {
      claimed.add(hit.character_id);
      next = selectIntentCard(next, intent, hit.character_id);
    }
  }
  return next;
}

/** 两列卡 id 的快照（离开向导去建角色之前拍一次）。 */
export function cardSnapshot(cards: CardLists): Set<string> {
  return new Set([
    ...cards.characters.map((c) => c.character_id),
    ...cards.user_cards.map((c) => c.character_id),
  ]);
}

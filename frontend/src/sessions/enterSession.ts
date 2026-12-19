import {
  getSessionRoster,
  getSpeakerStats,
  getStartupInfo,
  startChat,
  stopChat,
  type SessionRosterEntryDto,
  type SessionSummaryDto,
  type StartupInfoDto,
  type StartChatParams,
} from "../api";

/**
 * 「进入这个会话」= 切换世界。
 *
 * 裁决（#11 第 2 条）：
 * - **停当前子进程再切**；
 * - **仅在角色正在生成回复时**二次确认。
 *
 * 这个文件只管**怎么做**，不管**要不要问** —— 二次确认由 App 决定
 * （它知道有没有角色正在生成）。
 *
 * # 为什么切之前一定要停子进程
 *
 * 一个世界在跑的时候切到另一个世界，旧进程的 stdout 还在往同一个
 * `chat-output` 事件里灌，而界面已经显示新世界 —— 两段历史混在一起，
 * 而且新世界的输入框会把话发给旧世界的进程（`send_message` 写的是
 * `state.chat_process` 的 stdin，那是**当前**那个进程）。所以顺序是
 * 死的：**先停，再起**。
 *
 * # 角色名册从哪来
 *
 * `start_chat` 要 `--characters`（谁在这个世界里）。名册来自
 * **`get_session_roster(session_id)`** —— 后端读 `character_states` 表，
 * 也就是这个世界自己记着的「谁在里面」。
 *
 * **之前这里用的是 `get_speaker_stats`，那是错的近似。** 发言统计回答的是
 * 「最近一段窗口里谁说过话」：很久没说话的角色会掉出那个窗口，于是
 * 切进那个世界时他就被**悄悄丢掉了** —— 用户看到的是「他怎么不见了」，
 * 而界面上没有任何地方说明这件事。现在读的是名册表：这个世界的谁在里面，
 * 它就答谁在里面。
 *
 * 名册读不到时（后端没这条命令、库读不开）**退回发言统计** —— 那是个
 * 不完整的答案，但比「只带磁盘上的第一个角色卡」好。后者会让整个世界
 * 只剩一个人能说话，而界面上看不出为什么。
 *
 * 兜底的结果会在返回的 `message` 里**明说**：带的是谁、依据是什么。
 * 静悄悄地少带一个人，比明说糟糕得多。
 */

export interface EnterSessionDeps {
  stopChat: () => Promise<unknown>;
  getStartupInfo: () => Promise<StartupInfoDto>;
  /** 名册：这个世界的全部角色。 */
  getSessionRoster: (sessionId: string) => Promise<SessionRosterEntryDto[]>;
  /** 发言统计：名册读不到时的退路。 */
  getSpeakerStats: (
    sessionId: string | null,
    limit: number,
  ) => Promise<{ character_id: string; count: number }[]>;
  startChat: (params: StartChatParams) => Promise<string>;
}

/** 默认依赖：真的后端。 */
export const realDeps: EnterSessionDeps = {
  stopChat,
  getStartupInfo,
  getSessionRoster,
  getSpeakerStats,
  startChat,
};

/** 查说话人时取多长的窗口。够覆盖绝大多数故事，又不至于把整库读一遍。 */
const SPEAKER_WINDOW = 200;

export interface EnterSessionResult {
  ok: boolean;
  /** 成功时是这次带进世界的角色 id 列表（给人看）；失败时是原因。 */
  message: string;
  /** 这次带的角色名（id → 名字），界面上可以报给人。 */
  castNames?: string[];
  /** 名册是怎么来的：`roster` = 名册表；`speakers` = 发言统计（退路）；`fallback` = 兜底。 */
  castSource?: "roster" | "speakers" | "fallback";
}

/**
 * 进入一个会话：停掉当前子进程，然后用 `--session` 把它起回来。
 */
export async function enterSession(
  session: SessionSummaryDto,
  deps: EnterSessionDeps = realDeps,
): Promise<EnterSessionResult> {
  let info: StartupInfoDto;
  try {
    info = await deps.getStartupInfo();
  } catch (e) {
    return { ok: false, message: `读取角色卡失败：${String(e)}` };
  }

  // 先停 —— 顺序不能反。停了之后再失败，旧世界也已经停了：那种情况下
  // 用户看到的是「切不过去」，而不是「切到一半两个世界都在跑」。
  try {
    await deps.stopChat();
  } catch (e) {
    return { ok: false, message: `停不掉当前对话：${String(e)}` };
  }

  const cardIds = new Set(info.characters.map((c) => c.character_id));
  const nameOf = new Map(info.characters.map((c) => [c.character_id, c.name]));

  // 名册优先：这个世界自己记着谁在里面。
  let cast: string[] = [];
  let castSource: "roster" | "speakers" | "fallback" = "roster";

  try {
    const roster = await deps.getSessionRoster(session.session_id);
    for (const entry of roster) {
      const id = entry.character_id;
      // 只有磁盘上有卡的才能进世界：CLI 遇到没有卡的 id 会直接报错退出。
      if (!cardIds.has(id)) continue;
      if (cast.includes(id)) continue;
      // 名册里的名字优先（它来自那张卡本身）；查不到就用启动信息里的。
      if (entry.name) nameOf.set(id, entry.name);
      cast.push(id);
    }
  } catch {
    // 名册读不到就退到发言统计 —— 下面再兜底。
    castSource = "speakers";
  }

  if (cast.length === 0 && castSource === "speakers") {
    try {
      const stats = await deps.getSpeakerStats(session.session_id, SPEAKER_WINDOW);
      const seen = new Set<string>();
      for (const stat of stats) {
        const id = stat.character_id;
        if (seen.has(id)) continue;
        if (!cardIds.has(id)) continue;
        seen.add(id);
        cast.push(id);
      }
    } catch {
      // 读不到发言统计时不该把整个切换判死 —— 后面还有兜底。
    }
  }

  if (cast.length === 0) {
    // 这个会话的名册是空的（或者读不到）：带磁盘上的第一个角色卡，
    // 并在结果里说明这次是兜底 —— 静悄悄地开一个空世界更糟。
    const first = info.characters[0];
    if (!first) {
      return { ok: false, message: "角色卡目录中没有可用角色卡，无法开启世界。" };
    }
    cast = [first.character_id];
    castSource = "fallback";
  }

  const userId = info.user_cards?.[0]?.character_id;
  if (!userId) {
    return {
      ok: false,
      message: "未找到玩家角色卡（user_ 前缀），无法以玩家身份进入世界。",
    };
  }

  try {
    await deps.startChat({
      store: info.store,
      session: session.session_id,
      user: userId,
      characters: cast,
      cards_dir: info.cards_dir,
      // 不传 window：窗口是设置项（设置 › 对话 › 上下文窗口），后端读
      // `Settings.history_window`。写死 20 在这里会让设置页那个控件对
      // 「进入会话」这条路径完全失效，只对 CLI 有效。
    });
  } catch (e) {
    return { ok: false, message: `进入世界失败：${String(e)}` };
  }

  const names = cast.map((id) => nameOf.get(id) ?? id);
  const who = names.join("、");
  if (castSource === "fallback") {
    return {
      ok: true,
      message: `已进入「${session.title}」。未读取到角色名册，本次带入：${who}。`,
      castNames: names,
      castSource,
    };
  }
  if (castSource === "speakers") {
    return {
      ok: true,
      message: `已进入「${session.title}」，世界里的角色：${who}。（名册读取失败，名单来自发言记录，可能不完整。）`,
      castNames: names,
      castSource,
    };
  }
  return {
    ok: true,
    message: `已进入「${session.title}」，世界里的角色：${who}。`,
    castNames: names,
    castSource,
  };
}

import { useCallback, useEffect, useState, type CSSProperties } from "react";
import "./index.css";
import { Toaster } from "./components/ui/sonner";
import { NarrativeStream } from "./narrative/NarrativeStream";
import { WorldCreationWizard, type WizardCharacterRequest } from "./sessions/WorldCreationWizard";
import { useSquareAvatarMap, useExpressionAvatarMap } from "./character/useSquareAvatar";
import {
  getChatStatus,
  getSessionRoster,
  getCharacterRuntimeState,
  type SessionRosterEntryDto,
  listSessions,
  type ChatStatusDto,
  type SessionSummaryDto,
} from "./api";
import { useTauriEvent } from "./hooks/useTauriEvent";
import type { ChatOutputEvent, SpeakerChangeEvent } from "./types/TauriEvents";
import { TitleBar } from "./layout/TitleBar";
import { ThreeColumn } from "./layout/ThreeColumn";
import { LeftPanel, LeftRailAvatars } from "./layout/LeftPanel";
import { RightPanel, RightRailIcon } from "./layout/RightPanel";
import { MapApprovalPanel } from "./layout/MapApprovalPanel";
import { StateApprovalPanel } from "./layout/StateApprovalPanel";
import { HeartbeatLanes } from "./layout/HeartbeatLanes";
import { CharacterManager, type CharacterManagerInitialAction } from "./layout/CharacterManager";
import { applyTheme, useAppearancePrefs } from "./layout/appearancePrefs";
import { LorebookManager } from "./layout/LorebookManager";
import { SceneManager } from "./layout/SceneManager";
import { WorldManager } from "./world/WorldManager";
import { SessionInstanceDialog } from "./character/SessionInstanceDialog";
import { SessionPicker } from "./sessions/SessionPicker";
import { SessionView } from "./sessions/SessionView";
import { enterSession } from "./sessions/enterSession";
import { SettingsDialog } from "./settings/SettingsDialog";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "./components/ui/alert-dialog";
import { toast } from "sonner";

/**
 * 三个管理页（角色 / 世界设定 / 场景）的遮罩。内边距让出系统栏与软键盘，
 * 面板高度按 `100%` 取剩下的区域 —— 用 `vh` 的话键盘弹起时面板不缩，
 * 下半截（保存按钮、正在编辑的字段）被键盘盖住。
 */
const MANAGER_BACKDROP: CSSProperties = {
  background: "rgb(0 0 0 / 0.5)",
  paddingTop: "var(--safe-top)",
  paddingLeft: "var(--safe-left)",
  paddingRight: "var(--safe-right)",
  paddingBottom: "calc(var(--safe-bottom) + var(--ime-bottom))",
  boxSizing: "border-box",
};

/**
 * 应用入口。
 *
 * 会话 id 来自后端的 get_chat_status —— 不是猜 list_sessions 的第一个。
 * 界面显示的历史和发送进入的会话必须是同一个。
 * 名册也从它来：思考点要显示名字，而名字不能从消息回溯（开局第一个
 * 发言者还没说过话，回溯不到名字）。
 *
 * 除了开局时问一次，还**订阅** `chat-status`：`--new` 的会话 id 是子进程
 * 起的，横幅行什么时候到全看它。只问一次就会错过那个瞬间，从此以为没有
 * 会话 —— 那正是「世界已创建」但顶栏仍显示「未开局」的原因。
 *
 * 这一轮加上三栏（标题栏 + 左栏 + 中栏 + 右栏）与会话浏览。
 * 切换世界 = 切会话：**先停子进程再切**，且**仅在角色正在生成回复时**
 * 二次确认（裁决 #11 第 2 条）。
 */
export default function App() {
  const { prefs: appearance } = useAppearancePrefs();
  useEffect(() => {
    applyTheme(appearance.theme);
    if (appearance.theme !== "system") return;
    const media = window.matchMedia?.("(prefers-color-scheme: dark)");
    if (!media) return;
    const onChange = () => applyTheme("system");
    media.addEventListener?.("change", onChange);
    return () => media.removeEventListener?.("change", onChange);
  }, [appearance.theme]);

  const [sessionId, setSessionId] = useState<string | null>(null);
  const [running, setRunning] = useState<boolean | null>(null);
  const [roster, setRoster] = useState<Record<string, string>>({});
  const [emotionStates, setEmotionStates] = useState<Record<string, string | null>>({});
  const [emotionVersion, setEmotionVersion] = useState(0);
  useEffect(() => {
    let alive = true;
    void (async () => {
      if (!sessionId) { setEmotionStates({}); return; }
      const entries = await Promise.all(Object.keys(roster).map(async (id) => {
        try { return [id, (await getCharacterRuntimeState(sessionId, id)).emotional_state] as const; }
        catch { return [id, null] as const; }
      }));
      if (alive) setEmotionStates(Object.fromEntries(entries));
    })();
    return () => { alive = false; };
  }, [sessionId, roster, emotionVersion]);
  const expressionAvatarMap = useExpressionAvatarMap(emotionStates);
  // 名册里每个角色的取景好方形头像（卡目录），聊天气泡 / 左栏共用同一份。
  const baseAvatarMap = useSquareAvatarMap(Object.keys(roster));
  const avatarMap = { ...baseAvatarMap, ...expressionAvatarMap };
  const [worldName, setWorldName] = useState<string | null>(null);
  /** 正在预览的会话（只读）。null = 没在预览。 */
  const [preview, setPreview] = useState<SessionSummaryDto | null>(null);
  /**
   * 左栏显示的名册（角色 id → 名字）。
   *
   * 正在跑的那一局的名册来自 `get_chat_status`（`roster`）。但**只读预览**的
   * 那一局没在跑 —— 状态里没有它。左栏要显示「这个世界里有哪些人」，
   * 就得自己问那一个世界（`get_session_roster` 读的是 `character_states`，
   * 也就是**名册**本身）。
   *
   * 空 = 那个世界还没有名册（或者还没读出来）。左栏据此说「还不知道有哪些人」，
   * 而不是空着。
   */
  const [worldRoster, setWorldRoster] = useState<Record<string, string>>({});
  /** 名册读到了吗（区分「空名册」与「还没读」）。 */
  const [rosterLoaded, setRosterLoaded] = useState(false);
  /** 待确认的切换（生成中才需要确认）。 */
  const [pendingEnter, setPendingEnter] = useState<SessionSummaryDto | null>(null);
  /** 有角色正在生成回复吗 —— 只问一次：问在收到 speaker-change 之后。 */
  const [generating, setGenerating] = useState(false);
  /** 世界名下拉是否开着（受控：点「开新故事」时要先把它关上）。 */
  const [menuOpen, setMenuOpen] = useState(false);
  /** 设置页开着吗（清单第 11 项）。顶栏 ⚙️ 打开它。 */
  const [settingsOpen, setSettingsOpen] = useState(false);
  /** 设置页打开时定位到哪一节。顶栏入口不定位，删除弹窗的入口定位到「删除对话」。 */
  const [settingsFocus, setSettingsFocus] = useState<"session" | null>(null);
  /** 角色管理页开着吗。开启时中栏显示角色管理页面。 */
  const [characterManagerOpen, setCharacterManagerOpen] = useState(false);
  /** 角色管理页当前选中的角色。null = 标题入口进来的「不选人」。 */
  const [characterManagerSelected, setCharacterManagerSelected] = useState<string | null>(null);
  /** 从叙事流的提案暂停横幅进来时，角色管理页直接打开提案面板。 */
  const [characterManagerProposalsOpen, setCharacterManagerProposalsOpen] = useState(false);
  /** 世界设定管理页开着吗（左栏最上面的入口）。 */
  const [lorebookManagerOpen, setLorebookManagerOpen] = useState(false);
  /** 设定页要读哪一个世界；为空时读当前运行的世界。 */
  const [lorebookTarget, setLorebookTarget] = useState<string | null>(null);
  /** 场景管理页开着吗（左栏「场景」标题的入口，与角色库同一套）。 */
  const [sceneManagerOpen, setSceneManagerOpen] = useState(false);
  /** 场景页要看的世界（世界管理里点进来时）；空 = 正在跑的那个。 */
  const [sceneTarget, setSceneTarget] = useState<string | null>(null);
  /** 世界管理页正在看的世界；空 = 关着。 */
  const [worldManagerTarget, setWorldManagerTarget] = useState<string | null>(null);
  /** 新建世界四步向导是否开着。关闭时组件内的内存草稿随之丢弃。 */
  const [wizardOpen, setWizardOpen] = useState(false);
  /** 从向导内进入角色编辑时，角色管理页不绑定任何世界。 */
  const [editingFromWizard, setEditingFromWizard] = useState(false);
  /** 从向导第 2 步新建角色：角色管理页打开时立即开新卡或打开「生成角色」。 */
  const [characterManagerAction, setCharacterManagerAction] =
    useState<CharacterManagerInitialAction | null>(null);
  /** 会话卡实例弹窗当前打开的角色。null = 没开。 */
  const [sessionInstanceCharacter, setSessionInstanceCharacter] = useState<string | null>(null);
  /**
   * 两个入口共用一个开页动作：标题进来不选人，角色行进来直接是那个人。
   * 选择状态住在这里而不是页面里 —— 页面开着的时候再点左栏另一行，
   * 页内也要切过去。
   */
  const openCharacterManager = useCallback((id: string | null) => {
    setCharacterManagerSession(null);
    setCharacterManagerSelected(id);
    setCharacterManagerOpen(true);
  }, []);
  /** 角色页要看的世界（世界管理里点进来时）；空 = 正在进行的那个。 */
  const [characterManagerSession, setCharacterManagerSession] = useState<string | null>(null);
  /** 打开世界设定管理页（左栏最上面的入口）。 */
  const openLorebook = useCallback(() => {
    setLorebookTarget(null);
    setLorebookManagerOpen(true);
  }, []);

  /** 新建世界后设定集写入失败：直接打开那个世界的设定页。 */
  const openLorebookFor = useCallback((sessionId: string) => {
    setLorebookTarget(sessionId);
    setLorebookManagerOpen(true);
  }, []);
  /** 打开场景管理页（左栏「场景」标题的入口）。 */
  const openSceneManager = useCallback(() => {
    setSceneManagerOpen(true);
  }, []);
  /**
   * 左栏角色行上的「会话卡实例」图标 —— 打开这一局对该角色持有的副本。
   *
   * 和 `openCharacterManager` 分开：那个改的是所有会话共用的链上卡，这个看的是
   * 当前这一局的副本（可变基、可改字段）。
   */
  const openSessionInstance = useCallback((id: string) => {
    setSessionInstanceCharacter(id);
  }, []);

  const applyStatus = useCallback((status: ChatStatusDto) => {
    setRunning(status.running);
    setSessionId(status.session_id);
    const map: Record<string, string> = {};
    for (const entry of status.roster ?? []) {
      map[entry.character_id] = entry.name;
    }
    setRoster(map);
    // 没在跑了 → 没人正在生成。切世界时不该再问确认。
    if (!status.running) setGenerating(false);
  }, []);

  const refresh = useCallback(() => {
    void getChatStatus()
      .then(applyStatus)
      .catch(() => {
        // 状态查不到时按「没在跑」处理：输入框禁用并说明原因，
        // 而不是让用户以为消息发出去了。
        setRunning(false);
        setSessionId(null);
      });
  }, [applyStatus]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  /** 四步向导创建成功：刷新状态后直接进入这个世界。 */
  const handleWorldCreated = useCallback(
    (_sessionId: string) => {
      toast.success("世界已创建");
      refresh();
    },
    [refresh],
  );

  /**
   * 从向导的角色选单进入角色编辑：这一扇门不绑定任何世界。
   *
   * 编辑完回来要让向导重读角色清单 —— 否则名字或种族改了，选单里还是旧的，
   * 那个「编辑」按钮就等于没有。
   */
  const [characterEditToken, setCharacterEditToken] = useState(0);
  const openWizardCharacterEditor = useCallback((characterId: string) => {
    setEditingFromWizard(true);
    setCharacterManagerAction(null);
    setCharacterManagerSelected(characterId);
    setCharacterManagerOpen(true);
  }, []);
  /**
   * 从向导第 2 步新建角色：同一扇不绑定世界的门，打开时直接开新卡或打开
   * 「生成角色」对话框。关闭时与编辑一样自增 `characterEditToken`，向导据此
   * 重读清单、把新卡自动勾选。
   */
  const openWizardCharacterCreator = useCallback((request: WizardCharacterRequest) => {
    setEditingFromWizard(true);
    setCharacterManagerSelected(null);
    setCharacterManagerAction(request);
    setCharacterManagerOpen(true);
  }, []);

  // 后端主动推送：子进程报出会话 id（开局）、停止对话。
  useTauriEvent<ChatStatusDto>("chat-status", applyStatus);

  /** 本世界的全部角色与四层位置（`get_session_roster`，#72 在场判定用）。 */
  const [placements, setPlacements] = useState<SessionRosterEntryDto[]>([]);
  /** 名册版本：角色管理里手动改了位置或健康状态后加一，侧栏的场景树与在场信息据此重读。 */
  const [rosterVersion, setRosterVersion] = useState(0);
  /** 最近被选中说话的角色（在场 strip 的放大位）。 */
  const [lastSpeaker, setLastSpeaker] = useState<string | null>(null);

  // 谁正在说话 —— 决定切换世界时要不要二次确认。
  //
  // 裁决说「仅在角色正在生成回复时」二次确认，所以这里的判据是
  // **有人被选中发言**，不是「进程在跑」：进程在跑但正闲着的时候切世界
  // 不该拦人 —— 那是最常见的情形。
  useTauriEvent<SpeakerChangeEvent>("speaker-change", (event) => {
    setGenerating(true);
    setLastSpeaker(event.character_id);
  });
  useTauriEvent<ChatOutputEvent>("chat-output", () => {
    setEmotionVersion((v) => v + 1);
    // 回合末结算可能移动角色、改健康状态：侧栏的名册一并重读。
    setRosterVersion((v) => v + 1);
    setGenerating(false);
  });

  //  本世界的角色与位置（#72 在场判定）。预览与运行中两条路径共用：
  //  `get_session_roster` 读的是 character_states 本身，谁都能答。
  useEffect(() => {
    if (!sessionId) return;
    let cancelled = false;
    void getSessionRoster(sessionId)
      .then((rows) => {
        if (cancelled) return;
        setPlacements(rows);
        const map: Record<string, string> = {};
        for (const row of rows) {
          if (row.name) map[row.character_id] = row.name;
        }
        setWorldRoster((prev) => ({ ...prev, ...map }));
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [sessionId, rosterVersion]);

  // 世界名：从会话列表里按 id 查。查不到就不显示 —— 不拿会话 id 冒充世界名。
  useEffect(() => {
    let cancelled = false;
    void listSessions()
      .then((rows) => {
        if (cancelled) return;
        const match = rows.find((r) => r.session_id === sessionId);
        setWorldName(match ? match.title : null);
      })
      .catch(() => {
        if (!cancelled) setWorldName(null);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId]);

  /** 真正执行切换：停子进程 → 起新会话。 */
  const doEnter = useCallback(
    async (session: SessionSummaryDto) => {
      const result = await enterSession(session);
      if (result.ok) {
        toast.success(result.message);
        setPreview(null);
        // 起完新会话后重新问一次状态：会话 id 是子进程报的，不是我们填的。
        refresh();
      } else {
        toast.error(result.message);
      }
    },
    [refresh],
  );

  /**
   * 点「进入这个会话」：生成中要先确认，空闲时直接切。
   *
   * 确认框问的是「现在切过去会打断正在生成的回答」—— 让用户知道
   * 代价是什么。答案只有一个（切），确认框的作用是让人有机会反悔。
   */
  const requestEnter = useCallback(
    (session: SessionSummaryDto) => {
      if (generating) {
        setPendingEnter(session);
        return;
      }
      void doEnter(session);
    },
    [generating, doEnter],
  );

  /** 打开新建世界四步向导。 */
  const openNewStory = useCallback(() => {
    setMenuOpen(false);
    setWizardOpen(true);
  }, []);

  /**
   * 顶栏 ⚙️ 设置。
   *
   * 打开设置页（清单第 11 项）：密钥「留空 ≠ 清空」的说明 + Prompt 模板可编辑。
   * 顶栏那个按钮一直在这个位置，之前按下去只有一句「还没做」—— 现在它开的是
   * 真正的设置页。
   *
   * 为什么是对话框而不是一整页：窗口是无边框自绘标题栏的单窗口应用，
   * 设置只有两节，用不着一条会丢掉背后世界状态的路由。
   */
  const openSettings = useCallback(() => {
    setSettingsFocus(null);
    setSettingsOpen(true);
  }, []);

  /** 从删除确认弹窗跳到「删除对话」那一节。 */
  const openMemorySetting = useCallback(() => {
    setMenuOpen(false);
    setSettingsFocus("session");
    setSettingsOpen(true);
  }, []);

  return (
    <div className="h-full flex flex-col bg-background text-foreground">
      <TitleBar
        worldName={worldName}
        sessionId={sessionId}
        worldMenu={
          <SessionPicker
            onSelect={(session) => {
              setPreview(session);
              setMenuOpen(false);
              // 左栏要显示**那个世界**的名册 —— 那一局没在跑，状态里没有它。
              // 读的是 `character_states`（名册本身），不是「谁最近说过话」。
              setRosterLoaded(false);
              void getSessionRoster(session.session_id)
                .then((rows) => {
                  const map: Record<string, string> = {};
                  for (const row of rows) {
                    // 没有卡的角色（卡被删了）在名册上但报不出名字 —— 不编一个。
                    if (row.name) map[row.character_id] = row.name;
                  }
                  setWorldRoster(map);
                })
                .catch(() => {
                  // 读不到名册不是致命错误：左栏说「还不知道有哪些人」，
                  // 页面其余部分照常用。
                  setWorldRoster({});
                })
                .finally(() => setRosterLoaded(true));
            }}
            currentSessionId={sessionId}
            onNewStory={openNewStory}
            onOpenMemorySetting={openMemorySetting}
            onManage={(session) => {
              setMenuOpen(false);
              setWorldManagerTarget(session.session_id);
            }}
            /*
              一个世界被删掉之后（issue #54）。

              删的如果**正是当前这一局**，后端已经把对话进程停了、配置清空了
              —— 界面必须跟着退出来，否则输入框还连着一个不存在的世界。
              删的是别的世界时什么都不用做：当前这一局没被碰过。
            */
            onDeleted={(deleted) => {
              if (deleted !== sessionId) return;
              setSessionId(null);
              setPreview(null);
              setWorldRoster({});
              setRosterLoaded(false);
            }}
          />
        }
        worldMenuOpen={menuOpen}
        onWorldMenuOpenChange={setMenuOpen}
        onSettingsClick={openSettings}
      />

      <ThreeColumn
        left={
          <LeftPanel
            // 正在跑的那一局：名册来自 `get_chat_status`。
            // 只读预览的那一局：`App` 自己去问（`getSessionRoster`）。
            cast={
              preview
                ? Object.entries(worldRoster).map(([id, name]) => ({ id, name }))
                : Object.entries(roster).map(([id, name]) => ({ id, name }))
            }
            castLoaded={preview ? rosterLoaded : true}
            placements={placements}
            speakerId={lastSpeaker}
            onOpenCharacterManager={() => openCharacterManager(null)}
            onOpenLorebook={openLorebook}
            // 预览某一行时读那一行的设定集；否则读正在跑的世界。
            sessionId={preview?.session_id ?? sessionId}
            onOpenSceneManager={openSceneManager}
            onSelectCharacter={(id) => openCharacterManager(id)}
            onOpenSessionInstance={openSessionInstance}
          />
        }
        leftRail={
          <LeftRailAvatars
            characters={Object.entries(roster).map(([id, name]) => ({ id, name }))}
            avatars={avatarMap}
          />
        }
        right={
          <RightPanel
            hasSession={running === true}
            inbox={
              <>
                <MapApprovalPanel hasSession={running === true} />
                <StateApprovalPanel hasSession={running === true} />
              </>
            }
            heartbeat={<HeartbeatLanes active={running === true} />}
          />
        }
        rightRail={<RightRailIcon pendingCount={0} />}
        center={
          preview ? (
            <SessionView
              session={preview}
              onBack={() => {
                // 按钮叫「返回世界列表」，就得真的回到列表：只关掉预览会落回
                // 叙事流，用户点到的不是标签承诺的地方。
                setPreview(null);
                setMenuOpen(true);
              }}
              onEnter={requestEnter}
            />
          ) : (
            <NarrativeStream
              sessionId={sessionId}
              running={running}
              roster={roster}
              avatars={avatarMap}
              placements={placements}
              onSessionLost={refresh}
              onOpenCharacter={(id) => openCharacterManager(id)}
              onOpenProposals={() => {
                setCharacterManagerSelected(null);
                setCharacterManagerProposalsOpen(true);
                setCharacterManagerOpen(true);
              }}
            />
          )
        }
      />

      {/* 角色管理：横向面板卡（左 220px 列表 + 右 1fr 详情）。
          外层是整屏的 50% 黑遮罩；选中角色的立绘铺在右侧详情区当背景，
          贴右下角、向左渐隐，渐隐起点与不透明度在设置页「外观」里调。 */}
      {/* 世界管理：故事书、角色记忆、背景，以及设定集与场景的入口。放在角色页、
          设定集、场景之前：从这里点进去的那几页叠在上面。 */}
      {worldManagerTarget && (
        <div
          className="dio-scrim-enter fixed inset-0 z-50 flex items-center justify-center"
          style={MANAGER_BACKDROP}
        >
          <div
            className="dio-enter overflow-hidden rounded-xl relative"
            style={{
              width: "min(1180px, calc(100% - 1rem))",
              height: "min(860px, calc(100% - 1rem))",
              background: "var(--background)",
              border: "1px solid rgba(255,255,255,0.08)",
              boxShadow: "0 24px 80px rgb(0 0 0 / 0.6)",
            }}
          >
            <WorldManager
              sessionId={worldManagerTarget}
              currentSessionId={sessionId}
              onClose={() => setWorldManagerTarget(null)}
              onOpenLore={(id) => openLorebookFor(id)}
              onOpenScenes={(id) => {
                setSceneTarget(id);
                setSceneManagerOpen(true);
              }}
              onOpenCharacter={(id) => {
                openCharacterManager(id);
                setCharacterManagerSession(worldManagerTarget);
              }}
            />
          </div>
        </div>
      )}

      {characterManagerOpen && (
        <div
          className="dio-scrim-enter fixed inset-0 z-50 flex items-center justify-center"
          style={MANAGER_BACKDROP}
        >
          <div
            className="dio-enter overflow-hidden rounded-xl relative"
            style={{
              // 左列表 220，详情区占其余宽度。
              // 面板 1180 × 860：详情区按三列排字段时有富余。
              width: "min(1180px, calc(100% - 1rem))",
              height: "min(860px, calc(100% - 1rem))",
              background: "var(--background)",
              border: "1px solid rgba(255,255,255,0.08)",
              boxShadow: "0 24px 80px rgb(0 0 0 / 0.6)",
            }}
          >
            <CharacterManager
              sessionId={editingFromWizard ? null : (characterManagerSession ?? sessionId)}
              readOnlyState={characterManagerSession !== null && characterManagerSession !== sessionId}
              selectedId={characterManagerSelected}
              onSelect={setCharacterManagerSelected}
              initialProposalsOpen={characterManagerProposalsOpen}
              initialAction={characterManagerAction}
              onRosterChanged={() => setRosterVersion((v) => v + 1)}
              onClose={() => {
                setCharacterManagerAction(null);
                setCharacterManagerOpen(false);
                setCharacterManagerProposalsOpen(false);
                // 从向导进来的：回去后重读角色清单，让编辑结果可见。
                if (editingFromWizard) setCharacterEditToken((n) => n + 1);
                setEditingFromWizard(false);
              }}
            />
          </div>
        </div>
      )}

      {/* 世界设定：横向面板卡（左章节树 + 右详情），和角色管理同一套布局。
          居中，后面 50% 黑遮罩。设定集读的是运行配置里的 store，不需要会话 id。 */}
      {lorebookManagerOpen && (
        <div
          className="dio-scrim-enter fixed inset-0 z-50 flex items-center justify-center"
          style={MANAGER_BACKDROP}
        >
          <div
            className="dio-enter overflow-hidden rounded-xl relative"
            style={{
              width: "min(1180px, calc(100% - 1rem))",
              height: "min(860px, calc(100% - 1rem))",
              background: "var(--background)",
              border: "1px solid rgba(255,255,255,0.08)",
              boxShadow: "0 24px 80px rgb(0 0 0 / 0.6)",
            }}
          >
            <LorebookManager
              sessionId={lorebookTarget ?? sessionId}
              onClose={() => {
                setLorebookManagerOpen(false);
                setLorebookTarget(null);
              }}
            />
          </div>
        </div>
      )}

      {/* 场景：横向面板卡（左场景树 + 右详情），和角色库、世界设定同一套外壳。
          树来自 `get_scene_tree`（位置列的投影），改名的级联在后端一个事务里做完。 */}
      {sceneManagerOpen && (
        <div
          className="dio-scrim-enter fixed inset-0 z-50 flex items-center justify-center"
          style={MANAGER_BACKDROP}
        >
          <div
            className="dio-enter overflow-hidden rounded-xl relative"
            style={{
              width: "min(1180px, calc(100% - 1rem))",
              height: "min(860px, calc(100% - 1rem))",
              background: "var(--background)",
              border: "1px solid rgba(255,255,255,0.08)",
              boxShadow: "0 24px 80px rgb(0 0 0 / 0.6)",
            }}
          >
            <SceneManager
              names={preview ? worldRoster : roster}
              sessionId={sceneTarget ?? sessionId}
              onClose={() => {
                setSceneManagerOpen(false);
                setSceneTarget(null);
              }}
            />
          </div>
        </div>
      )}

      {/* 会话卡实例：这一局对该角色持有的工作副本（可变基、可改字段）。
          和上面的角色管理页是两扇门 —— 那扇改链，这扇改这一局。 */}
      {sessionInstanceCharacter && (
        <SessionInstanceDialog
          characterId={sessionInstanceCharacter}
          onClose={() => setSessionInstanceCharacter(null)}
        />
      )}

      <AlertDialog
        open={pendingEnter !== null}
        onOpenChange={(open) => {
          if (!open) setPendingEnter(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>现在切过去会打断正在生成的回答</AlertDialogTitle>
            <AlertDialogDescription>
              角色正在说话。切到「{pendingEnter?.title ?? ""}」会先停掉当前对话，
              这一句之后的内容就丢了。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>先说完</AlertDialogCancel>
            <AlertDialogAction
              onClick={() => {
                const target = pendingEnter;
                setPendingEnter(null);
                if (target) void doEnter(target);
              }}
            >
              切过去
            </AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>

      <WorldCreationWizard
        open={wizardOpen}
        onOpenChange={setWizardOpen}
        onEditCharacter={openWizardCharacterEditor}
        onCreateCharacter={openWizardCharacterCreator}
        onCreated={handleWorldCreated}
        onOpenLorebook={openLorebookFor}
        refreshToken={characterEditToken}
      />

      <SettingsDialog
        open={settingsOpen}
        onOpenChange={(next) => {
          setSettingsOpen(next);
          if (!next) setSettingsFocus(null);
        }}
        focusSection={settingsFocus ?? undefined}
      />

      <Toaster />
    </div>
  );
}

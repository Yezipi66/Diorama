import { useEffect, useRef, useState } from "react";
import { ChevronRight, Loader2, MapPinOff, Pencil, Plus, Sparkles, UserPlus, X } from "lucide-react";
import { Button } from "../components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../components/ui/dialog";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import { Textarea } from "../components/ui/textarea";
import {
  createSceneNode,
  getSceneTree,
  getStartupInfo,
  listSessions,
  saveWorldLorebook,
  startChat,
  type StartupInfoDto,
  type WorldChapterInputDto,
  type WorldPlanDto,
} from "../api";
import { WorldPlanForm } from "./WorldPlanForm";
import { toast } from "sonner";
import { useConfirm } from "../components/useConfirm";
import {
  addChapter,
  addEntry,
  addSceneNode,
  applyWorldPlan,
  cardSnapshot,
  castIds,
  dismissAiCast,
  pendingAiCast,
  reconcileCards,
  createDraft,
  effectiveName,
  loreHasContent,
  loreStatus,
  nameError,
  nodeLevel,
  placeCharacter,
  placementOf,
  removeChapter,
  removeEntry,
  renameChapter,
  childrenOf,
  sceneNodes,
  sceneStatus,
  specFor,
  toggleCast,
  updateEntry,
  type AiCastIntent,
  type WorldDraft,
} from "./worldDraft";
import { SkeletonBar } from "../components/skeleton/Skeleton";

/**
 * 新建世界四步向导。
 *
 * 草稿住在组件状态里，点「创建世界」之前不写盘。关闭对话框时草稿随之丢弃，
 * 不会留下一个只占位的沉默世界。提交时先带名字和角色位置开会话，再用返回的
 * 会话 id 写设定集；中间失败时草稿保留，可以重试。
 *
 * 两个子编辑器各自持有一份局部副本：只有「保存并返回」把副本写回草稿，
 * 取消 / Esc / 点遮罩一律丢弃 —— 与两个管理页的「草稿对基线」一致。
 */

/**
 * 从向导第 2 步去角色管理页新建角色。
 *
 * `manual`：打开角色管理页并直接开一张空白新卡。
 * `generate`：打开角色管理页的「生成角色」对话框，按给定值预填；生成走已有的
 * 车卡链路（角色卡进提案、批准后入库；玩家卡生成即入库）。
 */
export type WizardCharacterRequest =
  | { mode: "manual" }
  | {
      mode: "generate";
      kind: "character" | "user";
      intent?: string;
      nameHint?: string;
      speciesHint?: string;
      importance?: AiCastIntent["importance"];
    };

export interface WorldCreationWizardProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /** 从角色选单行进入角色编辑。草稿阶段还没有会话，传 null 给角色管理页。 */
  onEditCharacter: (characterId: string) => void;
  /**
   * 去角色管理页新建（或用 AI 生成）角色。回来时外层照样自增 `refreshToken`；
   * 向导对比离开前的清单，把新出现的卡自动勾选。不传时第 2 步不显示新建入口。
   */
  onCreateCharacter?: (request: WizardCharacterRequest) => void;
  /**
   * 角色编辑关闭后由外层自增。向导据此重读角色清单，
   * 新建 / 改了名字或种族回来就能看见，草稿本身不动。
   */
  refreshToken?: number;
  /** 世界创建成功，外层据此刷新会话状态。 */
  onCreated: (sessionId: string) => void;
  /** 设定集写入失败时跳转到该世界的设定页。 */
  onOpenLorebook: (sessionId: string) => void;
}

type Step = WorldDraft["step"];

const STEP_LABELS = ["命名", "角色", "设定与场景", "确认"] as const;

/** 场景四层。 */
const LEVEL_LABEL: Record<number, string> = { 1: "界", 2: "域", 3: "场", 4: "处" };

/**
 * 向导的统一尺寸标准。
 *
 * 四步共用同一组宽高与分区间距。内容多的一步只在内容区滚动，不把对话框
 * 撑大；切换步骤时标题条、步骤条与按钮条的位置保持不变。
 *
 * 宽度必须带 sm: 前缀：DialogContent 的基础类里有 sm:max-w-lg，非响应式的
 * max-w-none 在大屏会被它压回窄版。同变体相遇时由 cn 保留这里的值。
 */
const WIZARD_SHELL = {
  // 高度在手机上要减去系统栏：`90vh` 让对话框压在状态栏和手势条底下，
  // 而这个对话框**没有关闭按钮**（`showCloseButton={false}`），顶部一旦被
  // 盖住就只能靠返回键 —— 桌面没有返回键，手机有，但也不该逼用户去猜。
  //
  // 还减去键盘高度、并把手机上的位置改成顶端对齐（`top-*` / `translate-y-0`）：
  // 只减高度而不改锚点的话，矮下来的框会在窗口里重新居中，下半截照样被
  // 键盘盖住。桌面恢复居中那一套。
  content:
    "top-[calc(var(--safe-top)+0.75rem)] flex h-[calc(100dvh-var(--safe-top)-var(--safe-bottom)-var(--ime-bottom)-1.5rem)] translate-y-0 flex-col gap-0 overflow-hidden p-0 sm:top-[calc((100dvh-var(--ime-bottom))/2)] sm:h-[min(860px,calc(90dvh-var(--ime-bottom)))] sm:w-[min(1180px,94vw)] sm:max-w-none sm:translate-y-[-50%]",
  // 手机上左右各 32px 内边距会吃掉近六分之一的宽度，窄屏收到 20px，`sm:` 起不变。
  header: "shrink-0 px-5 pt-7 pb-4 sm:px-8",
  steps: "shrink-0 border-b border-border-hairline px-5 pb-5 sm:px-8",
  body: "min-h-0 flex-1 overflow-y-auto px-5 py-6 sm:px-8",
  footer: "shrink-0 border-t border-border-hairline px-5 py-5 sm:px-8",
} as const;

/** 步骤条：已完成节点可点击回退；当前与未完成节点不可点。 */
function Stepper({ step, onGoto }: { step: Step; onGoto: (step: Step) => void }) {
  return (
    <ol className="relative mt-5 grid grid-cols-4 gap-0" aria-label="创建步骤">
      <li
        aria-hidden="true"
        className="pointer-events-none absolute left-[12.5%] right-[12.5%] top-3 h-px bg-border"
      />
      <li
        aria-hidden="true"
        className="pointer-events-none absolute left-[12.5%] top-3 h-px bg-foreground"
        style={{ width: `${(step - 1) * 25}%` }}
      />
      {STEP_LABELS.map((label, index) => {
        const n = (index + 1) as Step;
        const done = n < step;
        const active = n === step;
        return (
          <li key={n} className="relative z-10 flex flex-col items-center">
            {done ? (
              <button
                type="button"
                onClick={() => onGoto(n)}
                aria-label={`返回第 ${n} 步：${label}`}
                className="flex size-6 items-center justify-center rounded-full bg-foreground text-caption text-background transition-[filter] hover:brightness-125 focus-visible:outline focus-visible:outline-1 focus-visible:outline-offset-2 focus-visible:outline-foreground"
              >
                ✓
              </button>
            ) : (
              <span
                className={`flex size-6 items-center justify-center rounded-full border text-caption ${
                  active
                    ? "border-foreground bg-foreground text-background"
                    : "border-border bg-background text-muted-foreground"
                }`}
              >
                {n}
              </span>
            )}
            <button
              type="button"
              disabled={!done}
              onClick={() => onGoto(n)}
              className={`mt-1 whitespace-nowrap rounded px-1 py-0.5 text-caption sm:px-2 sm:text-xs ${
                done
                  ? "bg-muted text-foreground hover:bg-border"
                  : active
                    ? "font-medium text-foreground"
                    : "text-muted-foreground"
              } disabled:cursor-default`}
            >
              {label}
            </button>
          </li>
        );
      })}
    </ol>
  );
}

/** 一行角色：只负责选中与进入角色编辑，位置留到第 3 步场景编辑。 */
function CastRow({
  id,
  name,
  species,
  selected,
  onToggle,
  onEdit,
}: {
  id: string;
  name: string;
  species: string;
  selected: boolean;
  onToggle: () => void;
  onEdit: () => void;
}) {
  return (
    <div className="flex items-center gap-2 rounded-lg border border-border-hairline px-2 py-1.5">
      <Button
        type="button"
        size="sm"
        variant={selected ? "default" : "outline"}
        onClick={onToggle}
        className="h-8 min-w-0 flex-1 shrink justify-start overflow-hidden"
      >
        {/* 按钮保持垂直居中；内层按基线排布，让小字贴角色名底部。
            名字与 id 都可截断（id 收缩得更快）：长 id 不再把名字挤没、撑出行外。 */}
        <span className="flex min-w-0 flex-1 items-baseline gap-1.5">
          <span className="min-w-0 truncate">{name}</span>
          <span className="min-w-0 shrink-[3] truncate text-micro opacity-60">{id}</span>
          <span className="ml-auto shrink-0 self-center text-micro opacity-60">{species}</span>
        </span>
      </Button>
      {/* 铅笔按钮固定宽度，不参与收缩，避免压到左侧文字上。 */}
      <Button type="button" size="sm" variant="ghost" onClick={onEdit} aria-label={`编辑 ${name}`} className="shrink-0">
        <Pencil className="size-3" />
      </Button>
    </div>
  );
}

export function WorldCreationWizard({
  open,
  onOpenChange,
  onEditCharacter,
  onCreateCharacter,
  onCreated,
  onOpenLorebook,
  refreshToken = 0,
}: WorldCreationWizardProps) {
  const [draft, setDraft] = useState<WorldDraft | null>(null);
  const [titles, setTitles] = useState<string[]>([]);
  const [info, setInfo] = useState<StartupInfoDto | null>(null);
  const [loading, setLoading] = useState(false);
  const [submitting, setSubmitting] = useState(false);
  const [loreEditorOpen, setLoreEditorOpen] = useState(false);
  const [sceneEditorOpen, setSceneEditorOpen] = useState(false);
  /** 第 1 步的「AI 创建世界」问卷是否展开。手动命名是默认路径。 */
  const [planOpen, setPlanOpen] = useState(false);
  /** 问卷的回答：收起再展开不丢，关闭向导时清空。 */
  const [planAnswers, setPlanAnswers] = useState<Record<string, string>>({});
  /**
   * 离开向导去角色管理页时拍下的两列卡 id。回来后新出现的卡就是刚建的，
   * 自动勾选。`null` = 没有离开过。
   */
  const snapshotRef = useRef<Set<string> | null>(null);
  /** 这次离开是为了生成哪名 AI 角色（`AiCastIntent.key`）。 */
  const pendingIntentRef = useRef<string | null>(null);

  useEffect(() => {
    if (!open) {
      setDraft(null);
      setLoreEditorOpen(false);
      setSceneEditorOpen(false);
      setPlanOpen(false);
      setPlanAnswers({});
      snapshotRef.current = null;
      pendingIntentRef.current = null;
      return;
    }
    let cancelled = false;
    setLoading(true);
    void Promise.all([listSessions(), getStartupInfo()])
      .then(([sessions, startup]) => {
        if (cancelled) return;
        setTitles(sessions.map((session) => session.title));
        setInfo(startup);
        setDraft(createDraft(startup.user_cards[0]?.character_id ?? ""));
      })
      .catch((error) => {
        console.error(error);
        if (!cancelled) toast.error("读取新建世界所需资料失败");
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [open]);

  // 角色编辑回来：重读清单，草稿只做对账（用户填了一半的名字、选好的角色都留着）。
  // 离开前拍过快照的话，新出现的卡自动勾选；AI 提议的角色按名字对上新卡。
  const firstRefresh = useRef(refreshToken);
  useEffect(() => {
    if (!open || refreshToken === firstRefresh.current) return;
    firstRefresh.current = refreshToken;
    const before = snapshotRef.current;
    const forIntent = pendingIntentRef.current;
    snapshotRef.current = null;
    pendingIntentRef.current = null;
    void Promise.all([listSessions(), getStartupInfo()])
      .then(([sessions, startup]) => {
        setTitles(sessions.map((session) => session.title));
        setInfo(startup);
        setDraft((prev) => (prev ? reconcileCards(prev, startup, before, forIntent) : prev));
      })
      .catch((error) => console.error(error));
  }, [open, refreshToken]);

  /** 去角色管理页之前拍一张清单快照，回来时据此找出新卡。 */
  const markLeaving = (intentKey: string | null = null) => {
    snapshotRef.current = info ? cardSnapshot(info) : null;
    pendingIntentRef.current = intentKey;
  };

  const editCharacter = (id: string) => {
    markLeaving();
    onEditCharacter(id);
  };

  const createCharacter = (request: WizardCharacterRequest, intentKey: string | null = null) => {
    if (!onCreateCharacter) return;
    markLeaving(intentKey);
    onCreateCharacter(request);
  };

  /** 为一名 AI 提议的角色走车卡链路：预填意图与名字，作者在角色管理页点「生成」。 */
  const generateIntent = (intent: AiCastIntent) =>
    createCharacter(
      {
        mode: "generate",
        kind: intent.isPlayer ? "user" : "character",
        intent: intent.intent,
        nameHint: intent.name,
        speciesHint: intent.species || undefined,
        importance: intent.importance,
      },
      intent.key,
    );

  const handlePlan = (plan: WorldPlanDto) => {
    if (!info) return;
    setDraft((prev) => (prev ? applyWorldPlan(prev, plan, info, localKey) : prev));
    setPlanOpen(false);
    toast.success("AI 方案已回填，逐步检查后创建");
  };

  const error = draft ? nameError(draft.name, titles) : "";
  const canAdvance =
    draft !== null && !error && (draft.step !== 2 || draft.playerId !== "");

  const goto = (step: Step) => setDraft((prev) => (prev ? { ...prev, step } : prev));

  const handleToggleCast = (id: string) => {
    setDraft((prev) => (prev ? toggleCast(prev, id) : prev));
  };

  const characterName = (id: string) =>
    info?.characters.find((item) => item.character_id === id)?.name ??
    info?.user_cards.find((item) => item.character_id === id)?.name ??
    id;

  const submit = async () => {
    if (!draft || !info || submitting) return;
    // 提交前重查一次，防止编辑期间另有世界占用了这个名字。
    try {
      const sessions = await listSessions();
      const fresh = sessions.map((session) => session.title);
      setTitles(fresh);
      const conflict = nameError(draft.name, fresh);
      if (conflict) {
        toast.error(conflict);
        goto(1);
        return;
      }
    } catch (error) {
      console.error(error);
      toast.error("复查世界名称失败");
      return;
    }
    if (!draft.playerId) {
      toast.error("先选一个玩家角色");
      goto(2);
      return;
    }

    setSubmitting(true);
    try {
      const sessionId = await startChat({
        store: info.store,
        session: "",
        user: draft.playerId,
        characters: castIds(draft).map((id) => specFor(draft, id)),
        cards_dir: info.cards_dir,
        world_name: effectiveName(draft) || null,
      });

      // 角色位置已经通过 startChat 落成地图节点；草稿里其余节点（用户画出来、
      // 但没拖角色上去的地点）按真实树补建。用 getSceneTree 的差异判断，而不是
      // 自己推算哪些「应该」存在 —— 开局可能一个节点都没建（没有角色的世界）。
      let sceneFailed = false;
      try {
        if (draft.scene.nodes.length > 0) {
          const tree = await getSceneTree(sessionId);
          const existing = new Set(tree.nodes.map((node) => node.node_id));

          // 草稿路径就是真实路径：界是用户起的名字，跟世界标题无关。
          // 按层级由浅到深补，父节点先落库。
          for (const node of sceneNodes(draft)) {
            if (existing.has(node.path)) continue;
            await createSceneNode(node.parentPath ?? "", node.name, sessionId);
            existing.add(node.path);
          }
        }
      } catch (error) {
        console.error(error);
        sceneFailed = true;
      }

      let loreFailed = false;
      if (draft.lore.written && loreHasContent(draft)) {
        const chapters: WorldChapterInputDto[] = draft.lore.chapters.map((chapter) => ({
          id: "",
          title: chapter.title.trim(),
          entries: chapter.entries.map((entry) => ({
            id: "",
            name: entry.name.trim(),
            content: entry.content,
            keys: entry.keysText
              .split("\n")
              .map((key) => key.trim())
              .filter(Boolean),
          })),
        }));
        try {
          await saveWorldLorebook(sessionId, chapters, "新建世界");
        } catch {
          loreFailed = true;
        }
      }

      onCreated(sessionId);
      onOpenChange(false);
      if (loreFailed) {
        toast.error("世界已创建，设定集写入失败", {
          action: { label: "编辑世界设定", onClick: () => onOpenLorebook(sessionId) },
        });
      } else if (sceneFailed) {
        toast.error("世界已创建，部分地点写入失败");
      }
    } catch (error) {
      console.error(error);
      toast.error("创建世界失败");
    } finally {
      setSubmitting(false);
    }
  };

  const renderStep = () => {
    if (!draft || !info) return null;
    if (draft.step === 1) {
      return (
        <div className="space-y-5">
          <h2 className="font-serif text-base">为新世界命名</h2>
          <p className="text-xs text-muted-foreground">
            名称只用于世界列表与切换世界。留空时由系统分配。
          </p>
          <div className="space-y-2 pt-3">
            <Label htmlFor="worldName">世界名称</Label>
            <Input
              id="worldName"
              maxLength={20}
              value={draft.name}
              onChange={(event) =>
                setDraft((prev) => (prev ? { ...prev, name: event.target.value } : prev))
              }
              placeholder="留空使用默认名称"
              aria-invalid={Boolean(error)}
            />
            <p className={`min-h-4 text-xs ${error ? "text-destructive" : "text-muted-foreground"}`}>
              {error}
            </p>
          </div>
          {draft.aiCast.length > 0 || draft.aiSummary ? (
            <div
              className="space-y-1.5 rounded-lg border border-border-hairline bg-muted/40 px-4 py-3"
              data-testid="world-plan-applied"
            >
              <div className="text-xs">AI 方案已回填</div>
              {draft.aiSummary ? (
                <p className="text-xs text-muted-foreground">{draft.aiSummary}</p>
              ) : null}
              <p className="text-xs text-muted-foreground">
                {draft.aiCast.length} 名角色（{pendingAiCast(draft).length} 名待生成），
                {draft.scene.nodes.length} 个地点，{loreStatus(draft)}。点「下一步」逐步检查。
              </p>
            </div>
          ) : null}
          <section className="space-y-3 rounded-lg border border-border-hairline p-4 sm:p-6">
            <div className="flex flex-wrap items-center justify-between gap-2">
              <div className="min-w-0">
                <h3 className="text-sm">AI 创建世界</h3>
                <p className="mt-1 text-xs text-muted-foreground">
                  回答几道问卷（可以全部留空），由 AI 生成名称、角色、场景与设定。
                </p>
              </div>
              {!planOpen ? (
                <Button type="button" size="sm" variant="outline" onClick={() => setPlanOpen(true)}>
                  <Sparkles className="size-3" />
                  {draft.aiCast.length > 0 ? "重新填写问卷" : "AI 创建世界"}
                </Button>
              ) : null}
            </div>
            {planOpen ? (
              <WorldPlanForm
                cardsDir={info.cards_dir}
                answers={planAnswers}
                onAnswersChange={setPlanAnswers}
                onPlan={handlePlan}
                onCancel={() => setPlanOpen(false)}
              />
            ) : null}
          </section>
        </div>
      );
    }

    if (draft.step === 2) {
      return (
        <div className="space-y-5">
          <h2 className="font-serif text-base">选择要加入的角色</h2>
          <p className="text-xs text-muted-foreground">
            玩家角色必选一名；出场角色可以暂不选择，进入世界后可以补充。
          </p>
          {draft.aiCast.length > 0 ? (
            <AiCastPanel
              draft={draft}
              characterName={characterName}
              canGenerate={Boolean(onCreateCharacter)}
              onGenerate={generateIntent}
              onDismiss={(key) => setDraft((prev) => (prev ? dismissAiCast(prev, key) : prev))}
            />
          ) : null}
          {/* 手机竖屏两列会把角色行挤到名字看不见：窄屏上下叠放，`sm:` 起恢复两列。 */}
          <div className="grid grid-cols-1 gap-6 pt-2 sm:grid-cols-2 sm:gap-8">
            <section className="min-w-0 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="text-caption uppercase tracking-wide text-muted-foreground">
                  我扮演
                </div>
                {onCreateCharacter ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    className="h-7 text-xs"
                    onClick={() => createCharacter({ mode: "generate", kind: "user" })}
                  >
                    <Sparkles className="size-3" />
                    AI 生成玩家角色
                  </Button>
                ) : null}
              </div>
              <div className="max-h-[460px] space-y-1.5 overflow-y-auto pr-2">
                {info.user_cards.map((character) => (
                  <div
                    key={character.character_id}
                    className="flex items-center gap-2 rounded-lg border border-border-hairline px-2 py-1.5"
                  >
                    <Button
                      type="button"
                      size="sm"
                      variant={
                        draft.playerId === character.character_id ? "default" : "outline"
                      }
                      onClick={() =>
                        setDraft((prev) =>
                          prev ? { ...prev, playerId: character.character_id } : prev,
                        )
                      }
                      className="h-8 min-w-0 flex-1 shrink justify-start overflow-hidden"
                    >
                      <span className="flex min-w-0 flex-1 items-baseline gap-1.5">
                        <span className="min-w-0 truncate">{character.name}</span>
                        <span className="min-w-0 shrink-[3] truncate text-micro opacity-60">
                          {character.character_id}
                        </span>
                        <span className="ml-auto shrink-0 self-center text-micro opacity-60">
                          {character.species}
                        </span>
                      </span>
                    </Button>
                  </div>
                ))}
                {info.user_cards.length === 0 ? (
                  <p className="text-xs text-muted-foreground">没有玩家角色卡</p>
                ) : null}
              </div>
            </section>
            <section className="min-w-0 space-y-3">
              <div className="flex flex-wrap items-center justify-between gap-2">
                <div className="text-caption uppercase tracking-wide text-muted-foreground">
                  加入角色 · 已选 {castIds(draft).length}
                </div>
                {onCreateCharacter ? (
                  <div className="flex flex-wrap gap-1">
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="h-7 text-xs"
                      onClick={() => createCharacter({ mode: "manual" })}
                    >
                      <UserPlus className="size-3" />
                      新建角色
                    </Button>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      className="h-7 text-xs"
                      onClick={() => createCharacter({ mode: "generate", kind: "character" })}
                    >
                      <Sparkles className="size-3" />
                      AI 生成角色
                    </Button>
                  </div>
                ) : null}
              </div>
              <div className="max-h-[460px] space-y-1.5 overflow-y-auto pr-2">
                {info.characters.map((character) => (
                  <CastRow
                    key={character.character_id}
                    id={character.character_id}
                    name={character.name}
                    species={character.species}
                    selected={draft.selectedCast.includes(character.character_id)}
                    onToggle={() => handleToggleCast(character.character_id)}
                    onEdit={() => editCharacter(character.character_id)}
                  />
                ))}
              </div>
              {info.characters.length === 0 ? (
                <p className="text-xs text-muted-foreground">没有可用的角色卡</p>
              ) : null}
            </section>
          </div>
        </div>
      );
    }

    if (draft.step === 3) {
      return (
        <div className="space-y-5">
          <h2 className="font-serif text-base">世界设定与场景</h2>
          <p className="text-xs text-muted-foreground">
            设定至少填写一条；场景可以留空。两项都可以在进入世界后修改。
          </p>
          {/* 窄屏两张卡并排时正文一字一行、按钮溢出卡外：上下叠放，`sm:` 起恢复并排。 */}
          <div className="grid grid-cols-1 gap-5 pt-1 sm:grid-cols-2">
            <div className="flex min-w-0 flex-col gap-5 rounded-lg border border-border-hairline p-4 sm:p-6">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <h3 className="text-sm">世界设定</h3>
                  <span className="rounded bg-muted px-1.5 py-0.5 text-micro text-muted-foreground">
                    可选
                  </span>
                </div>
                <p className="mt-2 text-xs text-muted-foreground">
                  按章与条目组织，供导演与角色读取。
                </p>
                <p className="mt-2 text-xs text-muted-foreground">{loreStatus(draft)}</p>
              </div>
              <div className="flex flex-wrap justify-end gap-2">
                <Button type="button" size="sm" variant="ghost" onClick={() => {
                  setDraft((prev) =>
                    prev ? { ...prev, lore: { ...prev.lore, skipped: true, written: false } } : prev,
                  );
                }}>
                  跳过
                </Button>
                <Button type="button" size="sm" onClick={() => setLoreEditorOpen(true)}>
                  编辑世界设定
                </Button>
              </div>
            </div>
            <div className="flex min-w-0 flex-col gap-5 rounded-lg border border-border-hairline p-4 sm:p-6">
              <div className="min-w-0">
                <div className="flex items-center gap-2">
                  <h3 className="text-sm">场景</h3>
                  <span className="rounded bg-muted px-1.5 py-0.5 text-micro text-muted-foreground">
                    可选
                  </span>
                </div>
                <p className="mt-2 text-xs text-muted-foreground">
                  场景属于当前世界。第一级是界，可建多个；也可以留空。
                </p>
                <p className="mt-2 text-xs text-muted-foreground">{sceneStatus(draft)}</p>
              </div>
              <div className="flex flex-wrap justify-end gap-2">
                <Button type="button" size="sm" variant="ghost" onClick={() => {
                  setDraft((prev) =>
                    prev ? { ...prev, scene: { nodes: [], skipped: true } } : prev,
                  );
                }}>
                  跳过
                </Button>
                <Button type="button" size="sm" onClick={() => setSceneEditorOpen(true)}>
                  编辑场景
                </Button>
              </div>
            </div>
          </div>
        </div>
      );
    }

    return (
      <div className="space-y-5">
        <h2 className="font-serif text-base">确认并创建</h2>
        <p className="text-xs text-muted-foreground">创建后写入世界列表，并进入世界。</p>
        <div className="mt-2 overflow-hidden rounded-lg border border-border-hairline">
          {[
            { key: "名称", value: effectiveName(draft) || "由系统分配", step: 1 as Step },
            {
              key: "角色",
              value:
                (castIds(draft).length
                  ? `${castIds(draft).length} 名出场角色`
                  : "未选择出场角色") +
                (pendingAiCast(draft).length
                  ? `，${pendingAiCast(draft).length} 名 AI 角色未生成`
                  : ""),
              step: 2 as Step,
            },
            { key: "世界设定", value: loreStatus(draft), step: 3 as Step },
            { key: "场景", value: sceneStatus(draft), step: 3 as Step },
          ].map((row) => (
            <div
              key={row.key}
              className="flex items-center gap-4 border-b border-border-hairline px-5 py-4 last:border-b-0"
            >
              <span className="w-24 shrink-0 text-xs text-muted-foreground">{row.key}</span>
              <span className="min-w-0 flex-1 truncate text-xs">{row.value}</span>
              <Button type="button" size="sm" variant="ghost" onClick={() => goto(row.step)}>
                修改
              </Button>
            </div>
          ))}
        </div>
        <p className="pt-2 text-xs text-muted-foreground">
          点「创建世界」之前，草稿不会写入世界列表。
        </p>
      </div>
    );
  };

  return (
    <>
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent className={WIZARD_SHELL.content} showCloseButton={false}>
          <DialogHeader className={WIZARD_SHELL.header}>
            <DialogTitle>新建世界</DialogTitle>
            <DialogDescription>
              草稿 · 未创建
            </DialogDescription>
          </DialogHeader>
          <div className={WIZARD_SHELL.steps}>
            <Stepper step={draft?.step ?? 1} onGoto={goto} />
          </div>
          <div className={WIZARD_SHELL.body}>
            {loading ? (
              <div role="status" aria-busy="true" aria-label="读取中" data-testid="world-wizard-skeleton" className="space-y-5">
                <SkeletonBar className="h-6 w-32" />
                <SkeletonBar className="h-4 w-2/3" />
                <div className="space-y-2 pt-3">
                  <SkeletonBar className="h-4 w-16" />
                  <SkeletonBar className="h-9 w-full" />
                </div>
              </div>
            ) : (
              renderStep()
            )}
          </div>
          <DialogFooter className={WIZARD_SHELL.footer}>
            <Button variant="ghost" onClick={() => onOpenChange(false)} disabled={submitting}>
              取消
            </Button>
            {draft && draft.step > 1 ? (
              <Button
                variant="outline"
                onClick={() => goto((draft.step - 1) as Step)}
                disabled={submitting}
              >
                上一步
              </Button>
            ) : null}
            {draft && draft.step < 4 ? (
              <Button onClick={() => goto((draft.step + 1) as Step)} disabled={!canAdvance}>
                下一步
              </Button>
            ) : (
              <Button onClick={() => void submit()} disabled={submitting || !canAdvance}>
                {submitting ? <Loader2 className="size-4 animate-spin" /> : <Plus className="size-4" />}
                创建世界
              </Button>
            )}
          </DialogFooter>
        </DialogContent>
      </Dialog>

      <LoreEditor
        open={loreEditorOpen}
        draft={draft}
        onCommit={(next) => setDraft(next)}
        onClose={() => setLoreEditorOpen(false)}
      />

      <SceneEditor
        open={sceneEditorOpen}
        draft={draft}
        characterName={characterName}
        onCommit={(next) => setDraft(next)}
        onClose={() => setSceneEditorOpen(false)}
      />
    </>
  );
}

/**
 * 第 2 步顶部：AI 方案提议的角色。
 *
 * 对上卡的显示卡名（已勾选或已设为玩家）；没对上的是意图，点「生成」去角色
 * 管理页走车卡链路 —— 由作者逐个点，回填方案本身不花模型调用。
 */
function AiCastPanel({
  draft,
  characterName,
  canGenerate,
  onGenerate,
  onDismiss,
}: {
  draft: WorldDraft;
  characterName: (id: string) => string;
  canGenerate: boolean;
  onGenerate: (intent: AiCastIntent) => void;
  onDismiss: (key: string) => void;
}) {
  return (
    <section className="space-y-2 rounded-lg border border-border-hairline p-3 sm:p-4" data-testid="ai-cast-panel">
      <div className="text-caption uppercase tracking-wide text-muted-foreground">
        AI 提议的角色 · 待生成 {pendingAiCast(draft).length}
      </div>
      <p className="text-xs text-muted-foreground">
        已有角色卡直接选用；其余点「生成」进入角色管理，角色卡生成后在「角色卡提案」中批准，返回后自动勾选。
      </p>
      <div className="space-y-1.5">
        {draft.aiCast.map((intent) => (
          <div
            key={intent.key}
            data-testid="ai-cast-row"
            data-name={intent.name}
            className="flex flex-wrap items-center gap-2 rounded-lg border border-border-hairline px-2 py-1.5 sm:flex-nowrap"
          >
            <div className="min-w-0 flex-1">
              <div className="flex min-w-0 items-baseline gap-1.5 text-xs">
                <span className="min-w-0 truncate">{intent.name}</span>
                <span className="shrink-0 rounded bg-muted px-1.5 py-0.5 text-micro text-muted-foreground">
                  {intent.isPlayer ? "玩家" : "角色"}
                </span>
              </div>
              <div className="truncate text-caption text-muted-foreground">
                {intent.cardId ? `已选用 ${characterName(intent.cardId)}` : intent.intent}
              </div>
            </div>
            {intent.cardId === null ? (
              <div className="flex shrink-0 gap-1">
                {canGenerate ? (
                  <Button
                    type="button"
                    size="sm"
                    variant="outline"
                    className="h-7 text-xs"
                    onClick={() => onGenerate(intent)}
                    aria-label={`生成${intent.name}`}
                  >
                    <Sparkles className="size-3" />
                    生成
                  </Button>
                ) : null}
                <Button
                  type="button"
                  size="sm"
                  variant="ghost"
                  className="h-7"
                  onClick={() => onDismiss(intent.key)}
                  aria-label={`移除${intent.name}`}
                  title={`移除${intent.name}`}
                >
                  <X className="size-3" />
                </Button>
              </div>
            ) : null}
          </div>
        ))}
      </div>
    </section>
  );
}

/** 一个稳定的本地 key（新章节 / 新条目用）。 */
function localKey(): string {
  return typeof crypto !== "undefined" && "randomUUID" in crypto
    ? crypto.randomUUID()
    : `k-${Date.now()}-${Math.random().toString(16).slice(2)}`;
}

/** 世界设定编辑器：左 = 章节 / 条目，右 = 选中项的编辑区。 */
function LoreEditor({
  open,
  draft,
  onCommit,
  onClose,
}: {
  open: boolean;
  draft: WorldDraft | null;
  onCommit: (next: WorldDraft) => void;
  onClose: () => void;
}) {
  const [local, setLocal] = useState<WorldDraft | null>(null);
  const [chapterKey, setChapterKey] = useState<string | null>(null);
  const [entryKey, setEntryKey] = useState<string | null>(null);
  const [confirm, confirmDialog] = useConfirm();

  useEffect(() => {
    if (open) {
      setLocal(draft);
      setChapterKey(null);
      setEntryKey(null);
    } else {
      setLocal(null);
    }
  }, [open, draft]);

  const apply = (fn: (prev: WorldDraft) => WorldDraft) =>
    setLocal((prev) => (prev ? fn(prev) : prev));

  const chapters = local?.lore.chapters ?? [];
  const chapter = chapters.find((item) => item.key === chapterKey) ?? null;
  const entry = chapter?.entries.find((item) => item.key === entryKey) ?? null;

  const save = () => {
    if (!local || !loreHasContent(local)) {
      toast.error("至少填写一条设定内容");
      return;
    }
    onCommit({ ...local, lore: { ...local.lore, written: true, skipped: false } });
    onClose();
  };

  const askRemoveChapter = async (key: string, name: string, entries: number) => {
    const ok = await confirm({
      title: `删除章节「${name || "未命名"}」`,
      detail: entries > 0 ? `章节里的 ${entries} 个条目一并删除。` : "删除后章节从草稿里移除。",
    });
    if (!ok) return;
    apply((prev) => removeChapter(prev, key));
    setChapterKey(null);
    setEntryKey(null);
  };
  const askRemoveEntry = async (chapter: string, key: string, name: string) => {
    const ok = await confirm({ title: `删除条目「${name || "未命名"}」`, detail: "删除后条目从草稿里移除。" });
    if (!ok) return;
    apply((prev) => removeEntry(prev, chapter, key));
    setEntryKey(null);
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <DialogContent
        className="top-[calc(var(--safe-top)+0.75rem)] flex h-[calc(100dvh-var(--safe-top)-var(--safe-bottom)-var(--ime-bottom)-1.5rem)] max-h-none translate-y-0 flex-col gap-0 p-0 sm:top-[calc((100dvh-var(--ime-bottom))/2)] sm:h-[min(680px,calc(90dvh-var(--ime-bottom)))] sm:max-w-4xl sm:translate-y-[-50%]"
        showCloseButton={false}
      >
        {confirmDialog}
        <DialogHeader className="shrink-0 px-6 pt-6 pb-4">
          <DialogTitle>编辑世界设定</DialogTitle>
          <DialogDescription>按章与条目组织；至少填写一条内容。</DialogDescription>
        </DialogHeader>

        <div data-split="two-col" className="grid min-h-0 flex-1 overflow-hidden border-y border-border-hairline" style={{ gridTemplateColumns: "240px minmax(0, 1fr)" }}>
          <aside className="flex min-h-0 flex-col overflow-hidden border-r border-border-hairline">
            <div className="flex shrink-0 items-center justify-between px-3 py-2 text-caption text-muted-foreground">
              章节
              <Button
                type="button"
                size="sm"
                variant="ghost"
                onClick={() => {
                  const key = localKey();
                  apply((prev) => addChapter(prev, key));
                  setChapterKey(key);
                  setEntryKey(null);
                }}
              >
                <Plus className="size-3" />新增章节
              </Button>
            </div>
            <div className="min-h-0 flex-1 overflow-y-auto pb-2">
              {chapters.length === 0 ? (
                <p className="px-3 py-3 text-xs text-muted-foreground">还没有章节。</p>
              ) : (
                chapters.map((item) => {
                  const activeChapter = item.key === chapterKey && !entryKey;
                  return (
                    <div key={item.key}>
                      <button
                        type="button"
                        onClick={() => {
                          setChapterKey(item.key);
                          setEntryKey(null);
                        }}
                        className={`flex w-full items-center gap-2 px-3 py-2 text-left text-xs ${
                          activeChapter ? "bg-muted" : "hover:bg-hover-surface"
                        }`}
                      >
                        <span className="min-w-0 flex-1 truncate">
                          {item.title.trim() || "（未命名章节）"}
                        </span>
                        <span className="shrink-0 text-micro text-muted-foreground">
                          {item.entries.length} 条
                        </span>
                      </button>
                      {item.entries.map((child) => (
                        <button
                          key={child.key}
                          type="button"
                          onClick={() => {
                            setChapterKey(item.key);
                            setEntryKey(child.key);
                          }}
                          className={`flex w-full items-center gap-2 py-1.5 pr-3 pl-7 text-left text-xs ${
                            entryKey === child.key ? "bg-muted" : "hover:bg-hover-surface"
                          }`}
                        >
                          <span className="min-w-0 flex-1 truncate">
                            {child.name.trim() || "（未命名条目）"}
                          </span>
                        </button>
                      ))}
                    </div>
                  );
                })
              )}
            </div>
          </aside>

          <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-y-auto p-6">
            {chapter === null ? (
              <p className="text-xs text-muted-foreground">新增章节后，在章节里添加条目。</p>
            ) : (
              <div className="space-y-4">
                <div className="flex items-center gap-2">
                  <Input
                    aria-label="章节标题"
                    placeholder="章节标题"
                    value={chapter.title}
                    onChange={(event) =>
                      apply((prev) => renameChapter(prev, chapter.key, event.target.value))
                    }
                  />
                  <Button
                    type="button"
                    size="sm"
                    onClick={() => {
                      const key = localKey();
                      apply((prev) => addEntry(prev, chapter.key, key));
                      setEntryKey(key);
                    }}
                  >
                    新增条目
                  </Button>
                  <Button
                    type="button"
                    size="sm"
                    variant="ghost"
                    onClick={() => void askRemoveChapter(chapter.key, chapter.title, chapter.entries.length)}
                  >
                    删除章节
                  </Button>
                </div>

                {chapter.entries.length === 0 ? (
                  <p className="text-xs text-muted-foreground">这一章还没有条目。</p>
                ) : entry === null ? (
                  <p className="text-xs text-muted-foreground">选择一条条目编辑内容。</p>
                ) : (
                  <div className="space-y-4 pt-2">
                    <div className="flex items-center gap-2">
                      <Label htmlFor="loreEntryName" className="shrink-0">
                        条目名称
                      </Label>
                      <Input
                        id="loreEntryName"
                        value={entry.name}
                        onChange={(event) =>
                          apply((prev) =>
                            updateEntry(prev, chapter.key, entry.key, { name: event.target.value }),
                          )
                        }
                      />
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        onClick={() => void askRemoveEntry(chapter.key, entry.key, entry.name)}
                      >
                        删除条目
                      </Button>
                    </div>
                    <div className="space-y-2">
                      <Label htmlFor="loreEntryKeys">关键词（每行一个）</Label>
                      <Textarea
                        id="loreEntryKeys"
                        rows={3}
                        value={entry.keysText}
                        onChange={(event) =>
                          apply((prev) =>
                            updateEntry(prev, chapter.key, entry.key, {
                              keysText: event.target.value,
                            }),
                          )
                        }
                      />
                    </div>
                    <div className="space-y-2">
                      <Label htmlFor="loreEntryContent">内容</Label>
                      <Textarea
                        id="loreEntryContent"
                        rows={9}
                        value={entry.content}
                        onChange={(event) =>
                          apply((prev) =>
                            updateEntry(prev, chapter.key, entry.key, {
                              content: event.target.value,
                            }),
                          )
                        }
                      />
                    </div>
                  </div>
                )}
              </div>
            )}
          </section>
        </div>

        <DialogFooter className="shrink-0 px-6 py-4">
          <Button variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button onClick={save}>保存并返回</Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/** 场景编辑器：左 = 可拖拽的出场角色，右 = 地点树（拖到节点上即落位）。 */
function SceneEditor({
  open,
  draft,
  characterName,
  onCommit,
  onClose,
}: {
  open: boolean;
  draft: WorldDraft | null;
  characterName: (id: string) => string;
  onCommit: (next: WorldDraft) => void;
  onClose: () => void;
}) {
  const [local, setLocal] = useState<WorldDraft | null>(null);
  /** 正在拖拽 / 已选中的角色；点节点或拖到节点上都会用它落位。 */
  const [picked, setPicked] = useState<string | null>(null);
  /**
   * 新建表单：`addOpen` 是否打开，`addParent` 挂在哪（`null` = 顶层，即新建界）。
   * 用两个状态而不是一个哨兵值，是因为「顶层」本身就是合法父级。
   */
  const [addOpen, setAddOpen] = useState(false);
  const [addParent, setAddParent] = useState<string | null>(null);
  const [addDraft, setAddDraft] = useState("");
  const [error, setError] = useState<string | null>(null);
  /**
   * 拖拽用指针事件自己实现，而不是 HTML5 draggable：
   * Tauri 窗口默认开 `dragDropEnabled`（窗口级文件拖放），它会吞掉页面内的
   * HTML5 拖拽 —— 表现就是「拖不动」。指针事件不经过那条通道。
   */
  const [dragPos, setDragPos] = useState<{ x: number; y: number } | null>(null);
  const dragRef = useRef<{ id: string; x: number; y: number; active: boolean } | null>(null);
  /** 拖拽结束会补一个 click，这里吃掉它，避免又把角色取消选中。 */
  const justDragged = useRef(false);

  useEffect(() => {
    if (open) {
      setLocal(draft);
      setPicked(null);
      setAddOpen(false);
      setAddParent(null);
      setAddDraft("");
      setError(null);
    } else {
      setLocal(null);
    }
  }, [open, draft]);

  const apply = (fn: (prev: WorldDraft) => WorldDraft) =>
    setLocal((prev) => (prev ? fn(prev) : prev));

  if (!local) return null;

  const nodes = sceneNodes(local);
  /** 顶层是各界；场景依附于世界，界由用户命名，与世界标题无关。 */
  const topNodes = childrenOf(local, null);
  const openAdd = (parent: string | null) => {
    setAddParent(parent);
    setAddDraft("");
    setAddOpen(true);
  };

  /** 落到哪个节点都行：位置按节点路径逐级填，不挑层级。 */
  const place = (characterId: string, path: string | null) => {
    apply((prev) => placeCharacter(prev, characterId, path));
    setPicked(null);
    setError(null);
  };

  const submitAdd = () => {
    if (!addOpen) return;
    const next = addSceneNode(local, addParent, addDraft.trim());
    if (!next) {
      setError("同级已有同名节点，或已到最深层。");
      return;
    }
    setLocal(next);
    setAddOpen(false);
    setAddDraft("");
    setError(null);
  };

  /** 新建表单：`nextLevel` 只用于占位文案，父级从 `addParent` 取。 */
  const addForm = (nextLevel: number) => (
    <div className="flex items-center gap-2 py-1.5 pr-2">
      <span className="block h-px w-3 bg-border" />
      <Input
        autoFocus
        className="h-7 w-32 text-xs"
        placeholder={`${LEVEL_LABEL[nextLevel] ?? ""}名称`}
        value={addDraft}
        onChange={(event) => setAddDraft(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") submitAdd();
          if (event.key === "Escape") setAddOpen(false);
        }}
      />
      <Button type="button" size="sm" onClick={submitAdd} disabled={!addDraft.trim()}>
        创建
      </Button>
      <Button type="button" size="sm" variant="ghost" onClick={() => setAddOpen(false)}>
        取消
      </Button>
    </div>
  );

  const Branch = ({ path }: { path: string }) => {
    const node = nodes.find((item) => item.path === path);
    if (!node) return null;
    const kids = childrenOf(local, node.path);
    const canAdd = node.level < 4;
    return (
      <div className="flex items-center">
        <button
          type="button"
          onDragOver={(event) => event.preventDefault()}
          onDrop={(event) => {
            event.preventDefault();
            if (picked) place(picked, node.path);
          }}
          onClick={() => {
            if (picked) place(picked, node.path);
          }}
          data-testid="wizard-scene-node"
          data-id={node.path}
          data-drop-path={node.path}
          className={`flex items-center gap-1.5 rounded-lg border px-2.5 py-1.5 text-xs ${
            picked
              ? "border-dashed border-foreground/50 hover:border-foreground"
              : "border-border-hairline"
          }`}
          title={LEVEL_LABEL[node.level] ?? ""}
        >
          <span>{node.name}</span>
          {node.characterIds.length > 0 ? (
            <span className="flex flex-wrap gap-1">
              {node.characterIds.map((id) => (
                <span
                  key={id}
                  className="rounded bg-muted px-1 py-0.5 text-micro text-muted-foreground"
                >
                  {characterName(id)}
                </span>
              ))}
            </span>
          ) : null}
          {kids.length > 0 ? <ChevronRight className="size-3 text-muted-foreground" /> : null}
        </button>
        {kids.length > 0 || canAdd ? (
          <div className="ml-3 flex flex-col border-l border-border-hairline">
            {kids.map((kid) => (
              <div key={kid.path} className="flex items-center py-1.5 pr-2">
                <span className="block h-px w-3 bg-border" />
                <Branch path={kid.path} />
              </div>
            ))}
            {canAdd ? (
              addOpen && addParent === node.path ? (
                addForm(node.level + 1)
              ) : (
                <div className="flex items-center py-1.5 pr-2">
                  <span className="block h-px w-3 bg-border" />
                  <button
                    type="button"
                    className="flex items-center gap-1 text-caption text-muted-foreground hover:text-foreground"
                    onClick={() => openAdd(node.path)}
                    data-testid="wizard-scene-add"
                    data-id={node.path}
                  >
                    <Plus className="size-3" />
                    {`添加${LEVEL_LABEL[node.level + 1] ?? "子节点"}`}
                  </button>
                </div>
              )
            ) : null}
          </div>
        ) : null}
      </div>
    );
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        if (!next) onClose();
      }}
    >
      <DialogContent
        className="top-[calc(var(--safe-top)+0.75rem)] flex h-[calc(100dvh-var(--safe-top)-var(--safe-bottom)-var(--ime-bottom)-1.5rem)] max-h-none translate-y-0 flex-col gap-0 p-0 sm:top-[calc((100dvh-var(--ime-bottom))/2)] sm:h-[min(680px,calc(90dvh-var(--ime-bottom)))] sm:max-w-4xl sm:translate-y-[-50%]"
        showCloseButton={false}
      >
        <DialogHeader className="shrink-0 px-6 pt-6 pb-4">
          <DialogTitle>编辑场景</DialogTitle>
          <DialogDescription>
            画出世界的域与场，把角色拖到场，决定谁从哪里出场。
          </DialogDescription>
        </DialogHeader>

        <div data-split="two-col" className="grid min-h-0 flex-1 grid-cols-[220px_minmax(0,1fr)] overflow-hidden border-y border-border-hairline">
          <aside className="flex min-h-0 flex-col overflow-hidden border-r border-border-hairline">
            <div className="shrink-0 px-3 py-2 text-caption text-muted-foreground">
              出场角色 · 拖到地点上
            </div>
            <div className="min-h-0 flex-1 space-y-2 overflow-y-auto px-3 pb-3">
              {castIds(local).length === 0 ? (
                <p className="text-xs text-muted-foreground">第 2 步还没有选择出场角色。</p>
              ) : null}
              {castIds(local).map((id) => {
                const at = placementOf(local, id);
                const active = picked === id;
                return (
                  <div
                    key={id}
                    data-testid="wizard-cast-chip"
                    data-id={id}
                    className={`cursor-grab touch-none rounded-lg border px-2.5 py-1.5 text-xs ${
                      active ? "border-foreground bg-muted" : "border-border-hairline"
                    }`}
                    onPointerDown={(event) => {
                      if (event.button !== 0) return;
                      dragRef.current = {
                        id,
                        x: event.clientX,
                        y: event.clientY,
                        active: false,
                      };
                      event.currentTarget.setPointerCapture?.(event.pointerId);
                    }}
                    onPointerMove={(event) => {
                      const drag = dragRef.current;
                      if (!drag || drag.id !== id) return;
                      if (
                        !drag.active &&
                        Math.hypot(event.clientX - drag.x, event.clientY - drag.y) > 4
                      ) {
                        drag.active = true;
                        setPicked(id);
                      }
                      if (drag.active) {
                        event.preventDefault();
                        setDragPos({ x: event.clientX, y: event.clientY });
                      }
                    }}
                    onPointerUp={(event) => {
                      const drag = dragRef.current;
                      dragRef.current = null;
                      setDragPos(null);
                      if (!drag?.active) return;
                      justDragged.current = true;
                      const hit = document
                        .elementFromPoint(event.clientX, event.clientY)
                        ?.closest("[data-drop-path]") as HTMLElement | null;
                      const path = hit?.dataset.dropPath ?? null;
                      if (path) place(id, path);
                      else setPicked(null);
                    }}
                    onPointerCancel={() => {
                      dragRef.current = null;
                      setDragPos(null);
                    }}
                    onClick={() => {
                      // 拖拽结束会补一个 click，别让它把刚放好的角色又取消掉。
                      if (justDragged.current) {
                        justDragged.current = false;
                        return;
                      }
                      setPicked(active ? null : id);
                    }}
                  >
                    <div className="truncate">{characterName(id)}</div>
                    {/* 图钉加斜杠表示取消位置，不写成文字链接；按钮固定在卡片右下角。 */}
                    <div className="mt-0.5 flex items-center justify-between gap-1.5 text-micro text-muted-foreground">
                      <span className="min-w-0 truncate">
                        {at ? `${LEVEL_LABEL[nodeLevel(at)] ?? ""} · ${at}` : "待安排"}
                      </span>
                      {at ? (
                        <button
                          type="button"
                          data-testid="wizard-cast-clear"
                          data-id={id}
                          aria-label={`移出${characterName(id)}的出场地点`}
                          title={`移出${characterName(id)}的出场地点`}
                          className="grid size-5 shrink-0 place-items-center rounded border border-border bg-transparent text-muted-foreground transition-colors hover:border-destructive/60 hover:bg-destructive-soft hover:text-destructive"
                          onPointerDown={(event) => {
                            // 别让按下冒泡到可拖拽的卡片：卡片会 setPointerCapture，
                            // 把后续 click 重定向到卡片，按钮的 onClick 就收不到。
                            event.stopPropagation();
                          }}
                          onPointerUp={(event) => event.stopPropagation()}
                          onClick={(event) => {
                            event.stopPropagation();
                            apply((prev) => placeCharacter(prev, id, null));
                          }}
                        >
                          <MapPinOff className="size-3" />
                        </button>
                      ) : null}
                    </div>
                  </div>
                );
              })}
            </div>
          </aside>

          <section className="flex min-h-0 min-w-0 flex-1 flex-col overflow-hidden">
            {error ? (
              <div className="shrink-0 px-4 py-2 text-xs text-destructive" role="alert">
                {error}
              </div>
            ) : null}
            {picked ? (
              <div className="shrink-0 px-4 py-2 text-caption text-muted-foreground">
                已选 {characterName(picked)}。点击任意节点，或把该角色拖到节点上。
              </div>
            ) : null}
            <div
              className="flex shrink-0 items-center justify-between px-4 pt-3 text-caption text-muted-foreground"
            >
              <span>界</span>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                onClick={() => openAdd(null)}
                data-testid="wizard-scene-add-realm"
                disabled={addOpen}
              >
                <Plus className="size-3" />新建界
              </Button>
            </div>
            <div className="min-h-0 flex-1 overflow-auto p-6">
              {topNodes.length === 0 && !addOpen ? (
                <div className="flex h-full flex-col items-center justify-center gap-3">
                  <p className="text-xs text-muted-foreground leading-[1.8]" >
                    还没有场景。场景可以留空，需要时再建。
                  </p>
                  <Button
                    type="button"
                    size="sm"
                    onClick={() => openAdd(null)}
                    data-testid="wizard-scene-add-first"
                  >
                    <Plus className="size-3" />新建界
                  </Button>
                </div>
              ) : (
                <div className="flex min-w-max flex-col gap-6">
                  {topNodes.map((node) => (
                    <Branch key={node.path} path={node.path} />
                  ))}
                  {addOpen && addParent === null ? addForm(1) : null}
                </div>
              )}
            </div>
          </section>
        </div>

        {/* 拖拽时跟随指针的幽灵块：指针事件没有系统拖影，要自己画一个。 */}
        {dragPos ? (
          <div
            aria-hidden="true"
            className="pointer-events-none fixed z-[80] -translate-x-1/2 -translate-y-1/2 rounded-lg border border-foreground bg-background px-2.5 py-1 text-xs shadow-lg"
            style={{ left: dragPos.x, top: dragPos.y }}
          >
            {picked ? characterName(picked) : ""}
          </div>
        ) : null}

        <DialogFooter className="shrink-0 px-6 py-4">
          <Button variant="ghost" onClick={onClose}>
            取消
          </Button>
          <Button
            onClick={() => {
              onCommit({ ...local, scene: { ...local.scene, skipped: false } });
              onClose();
            }}
          >
            保存并返回
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

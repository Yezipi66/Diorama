import { useCallback, useEffect, useRef, useState } from "react";
import { LaneSwitch } from "./LaneSwitch";
import { toast } from "sonner";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogHeader,
  DialogTitle,
} from "../components/ui/dialog";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import {
  getSettings,
  getStartupInfo,
  listPromptTemplates,
  saveSettings,
  type AppSettingsDto,
  type PromptTemplate,
} from "../api";
import { EndpointsSection } from "./EndpointsSection";
import { PortraitSection } from "./PortraitSection";
import { ContextSection, type ContextWindowValue } from "./ContextSection";
import { NumberFieldSection, type NumberField } from "./NumberFieldSection";
import { PromptSection } from "./PromptSection";
import { ReplyRewriteSection } from "./ReplyRewriteSection";
import { ImageReplaySection } from "./ImageReplaySection";
import { SemanticModelSection } from "./SemanticModelSection";
import { SessionSection } from "./SessionSection";
import { AppearanceSection } from "./AppearanceSection";
import { APPLIES_NEXT_HINT, DELETE_MEMORIES_LABEL } from "./sessionLabels";

/**
 * 导航按系统分，不按抽象的「UI 体验」分 —— 后者不是界面里的入口。
 * 五个系统页是「模型配置」这张表的五行，提示词收在模型配置页里（给模型的指令），
 * 世界与数据独立。与 demo `settings_panel_layout.html` 的 PAGES 对齐。
 */
type SettingsPage =
  | "overview"
  | "chat"
  | "director"
  | "state"
  | "write"
  | "card"
  | "session"
  | "favorites"
  | "semantic-model"
  | "advanced";

/**
 * 导航项。
 *
 * `available` 是「这一项在当前平台是否生成」的谓词，不是显示开关：
 * 返回 false 时**不生成节点**，而不是渲染一个点了没反应的入口。
 * 目前所有页在各平台都生成；语义召回的模型与运行时在各平台都由用户选装。
 */
interface SettingsPageItem {
  id: SettingsPage;
  label: string;
  group: string;
  child?: boolean;
  available?: () => boolean;
}

const SETTINGS_PAGES: ReadonlyArray<SettingsPageItem> = [
  { id: "favorites", label: "常用", group: "常用" },
  { id: "overview", label: "连接与模型", group: "模型与通道" },
  { id: "chat", label: "对话", group: "模型与通道", child: true },
  { id: "director", label: "导演", group: "模型与通道", child: true },
  { id: "state", label: "状态", group: "模型与通道", child: true },
  { id: "write", label: "写入", group: "模型与通道", child: true },
  { id: "card", label: "角色与立绘", group: "模型与通道", child: true },
  { id: "session", label: "世界与数据", group: "进阶" },
  { id: "semantic-model", label: "语义召回模型", group: "进阶", child: true },
  { id: "advanced", label: "提示词模板", group: "进阶" },
];

/** 当前平台真正会生成的导航项。 */
function visiblePages(): ReadonlyArray<SettingsPageItem> {
  return SETTINGS_PAGES.filter((page) => page.available?.() ?? true);
}

/**
 * 设置页：连接与模型、五个模型通道的调度参数与提示词、世界与数据、外观。
 *
 * 顶栏 ⚙️ 打开的就是它。提示词模板全部收在「高级」一页，按模型通道分组折叠，
 * 各通道页只放日常参数。
 *
 * # 打开时才读盘
 *
 * 两份数据（`get_settings` / `list_prompt_templates`）都是**每次打开重新读**，
 * 不是应用启动时读一次收着：设置页要回答的是「盘上现在是什么」，而密钥可以在
 * 外面被改（直接编辑 `keys.toml`），提示词也可以在别处被改。缓存一份只会在
 * 用户刚改完文件回来时显示一个已经不真的状态。
 *
 * # 保存的粒度
 *
 * 每一节有**自己的**保存按钮（Prompt 模板是每条自己的「保存改写」），因为它们
 * 改的是不同生命周期的东西：改密钥不该顺手把窗口也存了。三种保存都走
 * `saveSettings` 的整包回传 —— `getSettings` 拿到什么就交回什么，只覆盖本节
 * 那几个字段。原因在 `AppSettingsDto` 的注释里：后端反序列化缺一个字段就
 * 整体失败。
 */
export interface SettingsDialogProps {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  /**
   * 打开时把哪一节滚入视野。
   *
   * 从删除确认弹窗跳转过来时用「session」——用户要改的是那一个开关，
   * 不能让他自己在一屏设置里找。定位按 `data-slot` 查，不按标题文字，
   * 标题改名不会让跳转失效。
   */
  focusSection?: "session";
}

/** 切到「连接与模型」并把端点与分配那一块滚入视野。 */
function goToConnections() {
  const nav = document.querySelector<HTMLElement>('[data-settings-page="overview"]');
  nav?.click();
  // 导航切页之后才滚到稳定锚点；按 `data-slot` 定位，标题改名不影响跳转。
  window.setTimeout(() => {
    document
      .querySelector<HTMLElement>('[data-slot="settings-connections"]')
      ?.scrollIntoView({ block: "center" });
  }, 0);
}

/** 系统页顶部的只读引用：连接配置集中在「连接与模型」页，这里只指路，不重复画表单。 */
function ConnectionRef({ label }: { label: string }) {
  return (
    <div className="flex items-center justify-between gap-2 rounded-md border border-border-hairline bg-muted/30 px-3 py-2 text-xs text-muted-foreground">
      <span>{label}的端点与模型在「连接与模型」里分配。</span>
      <button
        type="button"
        className="shrink-0 text-foreground underline-offset-2 hover:underline"
        onClick={goToConnections}
      >
        查看连接与模型
      </button>
    </div>
  );
}

/**
 * 无人回应提示。空串是「不显示」的有效值，草稿用 `null` 表示「没动过」，
 * 不能靠空串判断，否则一保存就把用户关掉的提示又写回出厂文字。
 */
function NoticeField({
  settings,
  onSaved,
}: {
  settings: AppSettingsDto | null;
  onSaved: () => void;
}) {
  const [draft, setDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const current = settings?.no_reply_notice ?? "";
  const text = draft ?? current;
  const dirty = draft !== null && draft !== current;

  if (!settings) {
    // UI 第二守则 #10：骨架与真实结构一致——标题 + 标签 + 输入框。
    return (
      <section className="grid gap-2" aria-busy="true" data-testid="settings-loading-skeleton">
        <h3 className="font-serif text-sm font-semibold">无人回应提示</h3>
        <div className="h-4 w-16 animate-pulse rounded-md bg-muted" />
        <div className="h-9 w-full animate-pulse rounded-md bg-muted" />
      </section>
    );
  }

  return (
    <section data-slot="settings-notice" className="grid gap-2">
      <h3 className="font-serif text-sm font-semibold">无人回应提示</h3>
      <Label htmlFor="no-reply-notice" className="text-xs">
        提示文字
      </Label>
      <Input
        id="no-reply-notice"
        data-testid="field-no-reply-notice"
        value={text}
        onChange={(event) => setDraft(event.target.value)}
        placeholder="例如：此刻没有可回应的角色。"
      />
      <p className="text-caption text-muted-foreground">留空表示不显示提示。</p>
      <div className="flex items-center gap-2">
        <Button
          type="button"
          size="sm"
          data-testid="notice-save"
          disabled={!dirty || saving}
          onClick={() => {
            setSaving(true);
            setError(null);
            void saveSettings({ ...settings, no_reply_notice: text })
              .then(() => onSaved())
              .catch((e) => setError(String(e)))
              .finally(() => setSaving(false));
          }}
        >
          {saving ? "保存中…" : "保存"}
        </Button>
      </div>
      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}
    </section>
  );
}

/**
 * 各系统页的数值旋钮。只列有运行时读取点的字段：写死的步进阈值、刻意锁定
 * 的结算等待不出现在这里。标签自带单位，避免「20 轮」那种差五倍的误读。
 */
const CHAT_FIELDS: NumberField[] = [
  {
    key: "max_tool_calls_per_iteration",
    label: "单次工具调用上限（次）",
    hint: "模型单次回复可调用的工具数量上限。超出的调用被忽略，结果段会列出已回答的调用。",
    min: 1,
    testId: "field-max-tool-calls",
  },
  {
    key: "max_tool_iterations",
    label: "工具循环次数（次）",
    hint: "一次回复里最多连续调用工具的次数；用尽后强制收尾，输出台词。填写 0 时按最小值 2 计算。",
    min: 0,
    testId: "field-max-tool-iterations",
  },
];

const DIRECTOR_FIELDS: NumberField[] = [
  {
    key: "director_max_retries",
    label: "失败重试次数（次）",
    hint: "导演模型单次选角的失败重试上限；用尽后由内置规则决定下一位发言者。",
    min: 1,
    testId: "field-director-retries",
  },
  {
    key: "director_retry_delay_ms",
    label: "两次重试间隔（毫秒）",
    hint: "上一次调用失败后等待的时间，再发起下一次调用。首次调用不等待。",
    min: 0,
    testId: "field-director-delay",
  },
  {
    key: "hard_cap",
    label: "连续发言上限（角色发言）",
    hint: "一个角色在一次用户回合内连续说出的台词条数；达到上限后切换发言者。",
    min: 1,
    testId: "field-hard-cap",
  },
  {
    key: "decay_factor",
    label: "接续概率衰减系数",
    hint: "每多连续发言一次，同一角色继续发言的概率乘以该系数。",
    min: 0,
    decimal: true,
    testId: "field-decay-factor",
  },
  {
    key: "reply_order",
    label: "发言者选择策略",
    hint: "按名单顺序依次选下一位；优先发言少者从已有发言最少的角色中选。",
    min: 0,
    testId: "field-reply-order",
    // `list` 与 `natural` 在选角代码里完全相同，画成两项会是假旋钮。
    options: [
      { value: "natural", label: "按名单顺序" },
      { value: "auto", label: "优先发言少者" },
    ],
  },
];

const DIRECTOR_KIND_FIELDS: NumberField[] = [
  {
    key: "director_api_kind",
    label: "接口类型",
    hint: "决策模型只答固定题目、给出概率，响应快；端点与密钥沿用导演一路。「连接与模型」的导演一行也能切换。",
    min: 0,
    testId: "field-director-api-kind",
    options: [
      { value: "chat", label: "对话模型" },
      { value: "decision", label: "决策模型" },
    ],
  },
];

/** 决策模型的四个门槛。只在接口类型为决策模型时生效。 */
const DECIDER_FIELDS: NumberField[] = [
  {
    key: "director_decide_ratio",
    label: "选人倍数门槛",
    hint: "第一名的概率达到第二名的该倍数时直接由第一名发言；未达到时，在概率不低于第一名除以该倍数的角色里选发言最少者。最小为 1。",
    min: 1,
    decimal: true,
    testId: "field-director-decide-ratio",
  },
  {
    key: "director_named_threshold",
    max: 1,
    label: "点名判定门槛",
    hint: "玩家这句被判定为点名某角色的最低概率（0 到 1）。被点名的角色按点名先后依次先发言。",
    min: 0,
    decimal: true,
    testId: "field-director-named-threshold",
  },
  {
    key: "director_new_char_threshold",
    max: 1,
    label: "新角色判定门槛",
    hint: "判定需要新角色登场的最低概率（0 到 1）。门槛越高，新建越少。",
    min: 0,
    decimal: true,
    testId: "field-director-new-char-threshold",
  },
  {
    key: "director_new_char_cooldown",
    label: "新角色冷却（用户回合）",
    hint: "提出新角色或提案被拒之后，相隔该数目的用户回合才再次判定。",
    min: 0,
    testId: "field-director-new-char-cooldown",
  },
];

const STATE_FIELDS: NumberField[] = [
  {
    key: "state_max_retries",
    label: "失败重试次数（次）",
    hint: "状态结算的单次调用失败重试上限；用尽后任务搁置并保留，待下次启动重放。填写 0 表示失败后不重试。",
    min: 0,
    testId: "field-state-retries",
  },
  {
    key: "state_retry_delay_ms",
    label: "两次重试间隔（毫秒）",
    hint: "上一次状态结算失败后等待的时间，再发起下一次调用。首次调用不等待。",
    min: 0,
    testId: "field-state-delay",
  },
];

const WRITE_FIELDS: NumberField[] = [
  {
    key: "divergence_threshold",
    label: "立场重写阈值（次）",
    hint: "同一角色的单一设定字段连续偏离设定基线达到该观测次数后，重写角色立场；未偏离时计数归零。",
    min: 1,
    testId: "field-divergence",
  },
  {
    key: "self_write_rounds",
    label: "自动写入间隔（用户回合）",
    hint: "每个角色各记一份；只在该角色说过话的用户回合计数，连续没有写入记忆的用户回合达到该值后补写一次，写入后归零。默认与上下文窗口一致，与窗口相同时随窗口变化。最小为 1。",
    min: 1,
    testId: "field-self-write-rounds",
  },
  {
    key: "role_anchor_unlock_turn",
    label: "角色设定自改解锁（用户回合）",
    hint: "角色在设定的用户回合数之后可以自行修改角色设定。",
    min: 1,
    testId: "field-anchor-unlock",
  },
];

const SEMANTIC_FIELDS: NumberField[] = [
  {
    key: "semantic_recall_threshold",
    label: "记忆召回相似度门槛",
    hint: "只对 bge 模型生效。提高门槛使召回更保守，降低门槛会增加误召回。e5 模型沿用其独立门槛。",
    min: 0.3,
    decimal: true,
    testId: "field-semantic-recall-threshold",
  },
];

export function SettingsDialog({ open, onOpenChange, focusSection }: SettingsDialogProps) {
  const contentRef = useRef<HTMLDivElement | null>(null);
  const [settings, setSettings] = useState<AppSettingsDto | null>(null);
  const [templates, setTemplates] = useState<PromptTemplate[]>([]);
  /** 配置根的真实路径。便携包与 Windows 与 Linux 各不相同，不写死。 */
  const [configDir, setConfigDir] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [savingSession, setSavingSession] = useState(false);
  const [savingContext, setSavingContext] = useState(false);
  const [sessionError, setSessionError] = useState<string | null>(null);
  const [contextError, setContextError] = useState<string | null>(null);
  /** 当前导航页；从删除确认跳进来时直接落在「世界与数据」。 */
  const [activePage, setActivePage] = useState<SettingsPage>(focusSection === "session" ? "session" : "overview");
  /** 区分「刚打开」和「打开期间的重读」：草稿只在前者归零。 */
  const wasOpen = useRef(false);

  /**
   * 重新读盘。各页的草稿是**未提交**的编辑，不跟着这次读取重置 —— 保存一页
   * 不该把别的页输入到一半的东西抹掉。
   */
  const reload = useCallback(async () => {
    setLoading(true);
    try {
      const [nextSettings, nextTemplates, startup] = await Promise.all([
        getSettings(),
        listPromptTemplates(),
        // 路径只是提示语的一部分，取不到不该让整页失败。
        getStartupInfo().catch(() => null),
      ]);
      setSettings(nextSettings);
      setTemplates(nextTemplates);
      setConfigDir(startup?.config_dir ?? null);
    } catch (error) {
      // 读不到就把话说出来：一个空的设置页看起来像「什么都没配」，
      // 而真相可能是命令失败了。
      toast.error(`读取设置失败：${String(error)}`);
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    if (!open) {
      wasOpen.current = false;
      return;
    }
    if (!wasOpen.current) {
      wasOpen.current = true;
      setActivePage(focusSection === "session" ? "session" : "overview");
    }
    void reload();
  }, [open, reload, focusSection]);

  // 从别处跳转过来时定位到指定分区。等 loading 结束再滚：设置项在读到之前
  // 不渲染（ContextSection / SessionSection 都先显示「正在读取设置…」），
  // 早滚会停在还没长出来的位置。
  useEffect(() => {
    if (!open || !focusSection || loading) return;
    if (focusSection === "session") setActivePage("session");
    const target = contentRef.current?.querySelector<HTMLElement>(
      `[data-slot="settings-${focusSection}"]`,
    );
    target?.scrollIntoView({ block: "center" });
  }, [open, focusSection, loading]);


  /**
   * 保存「删对话时是否连记忆一起删」这个开关。
   *
   * 走的是 `saveSettings` 的整包回传 —— 后端反序列化缺一个字段就整体失败，
   * 所以必须把读到的 `settings` 原样交回，只覆盖这一个字段。
   */
  const saveDeleteMemories = useCallback(
    (next: boolean) => {
      if (!settings) return;
      setSavingSession(true);
      setSessionError(null);
      void saveSettings({ ...settings, delete_memories_with_session: next })
        .then(() => {
          setSettings({ ...settings, delete_memories_with_session: next });
          toast.success(
            next
              ? `已启用「${DELETE_MEMORIES_LABEL}」。`
              : `已停用「${DELETE_MEMORIES_LABEL}」。`,
          );
        })
        .catch((e) => setSessionError(String(e)))
        .finally(() => setSavingSession(false));
    },
    [settings],
  );

  /**
   * 保存上下文窗口与消息上限倍数。
   *
   * 两个字段一起交，因为它们是**同一个**上限的两个因式（见 `ContextSection`
   * 的注释）：只存窗口会让「记得更多」被旧的倍数截断，而截断之后界面上没有
   * 任何地方看得出这件事。
   *
   * 同样走整包回传 —— 只覆盖这两个字段。
   */
  const saveContext = useCallback(
    (next: ContextWindowValue) => {
      if (!settings) return;
      setSavingContext(true);
      setContextError(null);
      void saveSettings({
        ...settings,
        history_window: next.window,
        history_records_per_turn: next.multiplier,
      })
        .then(() => {
          setSettings({
            ...settings,
            history_window: next.window,
            history_records_per_turn: next.multiplier,
          });
          toast.success(
            next.window === 0
              ? "已保存：不携带历史发言。"
              : `已保存：每个角色至多保留 ${next.window} 条自身发言，至多 ${next.window * next.multiplier} 条消息。`,
          );
        })
        .catch((e) => setContextError(String(e)))
        .finally(() => setSavingContext(false));
    },
    [settings],
  );

  //  导航的两级结构：手机上顶级只露出分组（常用/模型与通道/进阶），组内的
  //  页面挪到正文顶部当子页签——十来个页名横排一条，看起来像有十几个独立
  //  设置项，这是要避免的观感。桌面侧栏仍展开整棵树，不受影响。
  const pages = visiblePages();
  const activeGroup = pages.find((page) => page.id === activePage)?.group;
  const activeGroupPages = pages.filter((page) => page.group === activeGroup);
  const topGroups = [...new Set(pages.map((page) => page.group))];

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent
        ref={contentRef}
        className="top-[calc(var(--safe-top)+0.75rem)] flex h-[calc(100dvh-var(--safe-top)-var(--safe-bottom)-var(--ime-bottom)-1.5rem)] max-w-none translate-y-0 flex-col gap-0 overflow-hidden p-0 sm:top-[calc((100dvh-var(--ime-bottom))/2)] sm:h-[min(860px,calc(90dvh-var(--ime-bottom)))] sm:w-[min(1180px,94vw)] sm:max-w-none sm:translate-y-[-50%]"
      >
        <DialogHeader className="shrink-0 border-b border-border-hairline px-6 py-4">
          <DialogTitle>设置</DialogTitle>
          {/*
            手机上整段居中、路径用等宽字体会折成三四行，把正文顶下去。
            窄屏只说「本机配置目录」、左对齐、用说明字号；完整路径留给桌面。
          */}
          <DialogDescription className="text-left text-caption sm:text-center sm:text-sm">
            模型连接、密钥、提示词与调度参数保存在
            {configDir ? (
              <>
                <span className="sm:hidden">本机配置目录</span>
                <code className="hidden break-all sm:inline">{configDir}</code>
              </>
            ) : (
              "本机配置目录"
            )}
            ；改动{APPLIES_NEXT_HINT}。
          </DialogDescription>
        </DialogHeader>

        {/*
          手机上导航不能占一列：390px 的屏幕放 200px 导航 + 190px 正文，
          正文比输入框还窄。窄屏改成「导航横排在顶上、正文占满」。
          `sm:` 之后恢复桌面那套，桌面一帧不变。
          列宽用 `minmax(0,1fr)` 而不是 `grid-cols-1`（= `minmax(auto,1fr)`）：
          后者会被一排不换行的页签撑宽到超出弹窗，横向滚动不生效、末尾页签被裁掉。
        */}
        <div className="grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)] grid-rows-[auto_minmax(0,1fr)] sm:grid-cols-[200px_minmax(0,1fr)] sm:grid-rows-1">
          <nav
            className="flex min-h-0 min-w-0 gap-1 overflow-x-auto border-b border-border-hairline px-3 py-2 sm:block sm:overflow-x-visible sm:overflow-y-auto sm:border-b-0 sm:border-r sm:py-4"
            aria-label="设置导航"
          >
            {/* 手机顶级：三个分组按钮。桌面隐藏，桌面用下面的整棵树。 */}
            <div className="flex gap-1 sm:hidden">
              {topGroups.map((group) => (
                <button
                  key={group}
                  type="button"
                  data-settings-group={group}
                  onClick={() => {
                    const first = pages.find((page) => page.group === group);
                    if (first) setActivePage(first.id);
                  }}
                  className={`shrink-0 whitespace-nowrap rounded-md px-3 py-1.5 text-xs transition-colors ${
                    pages.some(
                      (page) => page.group === group && page.id === activePage,
                    )
                      ? "bg-muted font-medium text-foreground"
                      : "text-muted-foreground hover:bg-hover-surface hover:text-foreground"
                  }`}
                >
                  {group}
                </button>
              ))}
            </div>
            {/* 桌面树：组标题 + 页按钮（页按钮只给桌面，手机不见）。 */}
            {topGroups.map((group) => (
              <div key={group} className="contents">
                <div className="hidden px-3 pb-1 pt-3 text-micro font-medium uppercase tracking-wide text-muted-foreground sm:block">
                  {group}
                </div>
                {pages
                  .filter((page) => page.group === group)
                  .map((page) => (
                    <button
                      key={page.id}
                      type="button"
                      data-settings-page={page.id}
                      aria-current={activePage === page.id ? "page" : undefined}
                      onClick={() => setActivePage(page.id)}
                      className={`mb-0.5 hidden w-full whitespace-normal rounded-md px-3 py-1.5 text-left text-xs transition-colors sm:block ${
                        page.child ? "sm:pl-7" : ""
                      } ${
                        activePage === page.id
                          ? "bg-muted font-medium text-foreground"
                          : "text-muted-foreground hover:bg-hover-surface hover:text-foreground"
                      }`}
                    >
                      {page.label}
                    </button>
                  ))}
              </div>
            ))}
          </nav>

          <div className="min-h-0 overflow-y-auto px-6 py-5">
            {/*
              手机二级页签：所在分组不止一页时，把这组的页面平铺在这里切。
              用 role=tab 而不是 button——桌面树里同名页按钮已占 button 这个
              可访问角色，重复会让按名字找按钮的测试与读屏各命中两个。
              常用组只有一页，不渲染。
            */}
            {activeGroupPages.length > 1 && (
              <div
                role="tablist"
                aria-label="设置分组页签"
                className="mb-4 flex gap-1 overflow-x-auto border-b border-border-hairline pb-2 sm:hidden"
              >
                {activeGroupPages.map((page) => (
                  <button
                    key={page.id}
                    type="button"
                    role="tab"
                    aria-selected={activePage === page.id}
                    data-settings-page={page.id}
                    onClick={() => setActivePage(page.id)}
                    className={`shrink-0 whitespace-nowrap rounded-md px-3 py-1.5 text-xs transition-colors ${
                      activePage === page.id
                        ? "bg-muted font-medium text-foreground"
                        : "text-muted-foreground hover:bg-hover-surface hover:text-foreground"
                    }`}
                  >
                    {page.label}
                  </button>
                ))}
              </div>
            )}
            {/* 九页都挂着，只切换可见性：切页卸载会丢掉输入到一半的草稿。
                Radix 关闭弹窗时整块内容卸载，草稿因此按设计在重开时归零。 */}
            <div data-testid={`settings-page-overview`} hidden={activePage !== "overview"} className="space-y-6">
              <EndpointsSection settings={settings} onSaved={reload} />
            </div>

            <div data-testid={`settings-page-chat`} hidden={activePage !== "chat"} className="space-y-5">
              <ConnectionRef label="对话" />
              <section>
                <h3 className="mb-3 text-sm font-medium">上下文窗口</h3>
                <ContextSection
                  value={
                    settings
                      ? {
                          window: settings.history_window,
                          multiplier: settings.history_records_per_turn,
                        }
                      : null
                  }
                  onSave={saveContext}
                  saving={savingContext}
                  error={contextError}
                />
              </section>
              <section className="border-t border-border-hairline pt-5">
                <NoticeField settings={settings} onSaved={reload} />
              </section>
              <section className="border-t border-border-hairline pt-5">
                <NumberFieldSection
                  title="工具预算"
                  fields={CHAT_FIELDS}
                  settings={settings}
                  onSaved={reload}
                />
              </section>
            </div>

            <div data-testid={`settings-page-director`} hidden={activePage !== "director"} className="space-y-5">
              <ConnectionRef label="导演" />
              {settings ? (
                <LaneSwitch
                  settings={settings}
                  field="director_enabled"
                  title="导演"
                  description="开启时由导演模型决定下一位发言者；关闭时按名单顺序发言。端点与模型的配置保留。"
                  onSaved={reload}
                />
              ) : null}
              <div className="space-y-1">
                <h3 className="text-sm font-medium">决策模型（导演接口）</h3>
                <p className="text-caption text-muted-foreground">
                  接入三步：① 在上方「连接」里给导演一路绑定端点与模型（密钥一起保存）；②
                  在下面「接口类型」里切成「决策模型」；③ 判定门槛在「高级 · 决策模型门槛」里调。
                  决策模型（如 Perplexity Decider）只回答固定题目并给出概率，响应快；端点、模型与密钥沿用导演一路的连接配置，
                  OpenRouter 端点自动换成决策接口地址。切成「决策模型」后，导演一路的
                  端点/模型列表只列决策模型（OpenRouter 按 decisions 模态扫描；扫不到的端点直接手填模型名）。
                  切回「对话模型」即恢复由模型自由判断选人。
                </p>
              </div>
              <NumberFieldSection
                title="接口类型"
                fields={DIRECTOR_KIND_FIELDS}
                settings={settings}
                onSaved={reload}
                saveTestId="director-kind-fields-save"
              />
              <NumberFieldSection
                title="调度参数"
                fields={DIRECTOR_FIELDS}
                settings={settings}
                onSaved={reload}
              />
              <details data-testid="director-advanced" className="rounded-md border p-3">
                <summary className="cursor-pointer text-sm">高级 · 决策模型门槛</summary>
                <div className="mt-3">
                  <NumberFieldSection
                    fields={DECIDER_FIELDS}
                    settings={settings}
                    onSaved={reload}
                    saveTestId="decider-fields-save"
                  />
                </div>
              </details>
            </div>

            <div data-testid={`settings-page-state`} hidden={activePage !== "state"} className="space-y-5">
              <ConnectionRef label="状态" />
              {settings ? (
                <LaneSwitch
                  settings={settings}
                  field="state_enabled"
                  title="状态结算"
                  description="开启时由状态模型定期结算角色的健康与位置；关闭时不结算，/heal 与 /move 照常可用。端点与模型的配置保留。"
                  onSaved={reload}
                />
              ) : null}
              <NumberFieldSection
                title="结算重试"
                fields={STATE_FIELDS}
                settings={settings}
                onSaved={reload}
              />
            </div>

            <div data-testid={`settings-page-write`} hidden={activePage !== "write"} className="space-y-5">
              <ConnectionRef label="写入" />
              <NumberFieldSection
                title="写入节奏"
                fields={WRITE_FIELDS}
                settings={settings}
                onSaved={reload}
              />
            </div>

            <div data-testid={`settings-page-card`} hidden={activePage !== "card"} className="space-y-5">
              <ConnectionRef label="角色卡" />
              <PortraitSection
                settings={settings}
                onSaved={reload}
                onManageEndpoints={goToConnections}
              />
            </div>

            <div data-testid={`settings-page-favorites`} hidden={activePage !== "favorites"} className="space-y-6">
              <section className="space-y-4">
                <h3 className="text-sm font-medium">外观</h3>
                <AppearanceSection />
              </section>
              <section className="space-y-4 border-t border-border-hairline pt-5">
                <h3 className="text-sm font-medium">回复生成</h3>
                <ReplyRewriteSection settings={settings} onSaved={reload} />
                <ImageReplaySection settings={settings} onSaved={reload} />
              </section>
              <section className="space-y-4 border-t border-border-hairline pt-5">
                <h3 className="text-sm font-medium">角色演变</h3>
                {settings ? (
                  <LaneSwitch
                    settings={settings}
                    field="note_slot_enabled"
                    title="角色演变"
                    label="角色自己记下变化"
                    description="开启时，角色每说完一句，顺手记下这一回合值得带走的事，以及对他人看法、自己心情的变化，之后开口时用得上；记下的内容只给运行时看，不出现在台词里。关闭后角色只在主动调用记忆工具时才记，多数模型很少这样做。"
                    onSaved={reload}
                  />
                ) : null}
              </section>
              <section className="space-y-4 border-t border-border-hairline pt-5">
                <h3 className="text-sm font-medium">代演</h3>
                {settings ? (
                  <LaneSwitch
                    settings={settings}
                    field="as_triggers_reply"
                    title="代演"
                    label="代演后立即让角色接话"
                    defaultOn={false}
                    description="开启时，用 /as 替角色写下一句后，导演立即安排下一位接话；关闭时只记下这句台词，等玩家下一句再继续。"
                    onSaved={reload}
                  />
                ) : null}
              </section>
              <section className="space-y-4 border-t border-border-hairline pt-5">
                <h3 className="text-sm font-medium">语音</h3>
                {settings ? (
                  <LaneSwitch
                    settings={settings}
                    field="tts_autoplay"
                    title="自动朗读"
                    label="新台词自动朗读"
                    defaultOn={false}
                    description="开启时，角色说完一句就用该角色的声音读出来；关闭时长按台词选「朗读」。先在「连接与模型」接好语音一路，并在角色页给角色配好声音。"
                    onSaved={reload}
                  />
                ) : null}
              </section>
            </div>

            <div data-testid={`settings-page-session`} hidden={activePage !== "session"} className="space-y-6">
              <SessionSection
                value={settings ? settings.delete_memories_with_session : null}
                onSave={saveDeleteMemories}
                saving={savingSession}
                error={sessionError}
              />
              <section data-slot="settings-retract" className="space-y-4">
                <h3 className="text-sm font-medium">删除与撤回</h3>
                {settings ? (
                  <>
                    <LaneSwitch
                      settings={settings}
                      field="retract_on_delete"
                      title="删除时撤回"
                      label="删除发言时撤回发言带来的变化"
                      effect="删除立即按新设置处理；重说最近一个用户回合从下次开始对话起按新设置处理。"
                      description="开启时，删除发言会一并撤回所删发言带来的变化：健康、位置、心情、关系与内在。之后另有发言或手动修改改过的项，以最后一次修改为准；手动修改本身不会因删除发言而撤回。重新生成同样按此处理。关闭后只删除发言，角色状态保持现在的样子。撤回功能启用之前的旧发言没有变化记录，删除后状态保持不变。"
                      onSaved={reload}
                    />
                    <LaneSwitch
                      settings={settings}
                      field="retract_positions"
                      title="位置撤回"
                      label="位置也一并撤回"
                      disabled={settings.retract_on_delete === false}
                      effect="删除立即按新设置处理；重说最近一个用户回合从下次开始对话起按新设置处理。"
                      description="关闭后撤回时跳过位置，角色停在现在的场景，其余照常撤回。追随者与寄宿者的位置跟随玩家，不单独撤回。仅在上一项开启时可用。"
                      onSaved={reload}
                    />
                  </>
                ) : null}
              </section>
            </div>

            <div data-testid={`settings-page-semantic-model`} hidden={activePage !== "semantic-model"} className="space-y-5">
              <section data-slot="settings-semantic-recall" className="grid gap-2">
                <h3 className="font-serif text-sm font-semibold">记忆召回</h3>
                <p className="text-xs text-muted-foreground">
                  查询与记忆分别编码为向量并做 L2 归一化，查询带 bge 指令前缀。两者用余弦相似度比较。
                </p>
                <p className="text-xs text-muted-foreground">
                  相似度达到门槛的记忆按相似度排序，最多 5 条进入对话。默认值 0.5 经五类角色扮演场景实测：正确召回 15 条，误召回 0 条。
                </p>
              </section>
              <SemanticModelSection active={activePage === "semantic-model"} />
              <NumberFieldSection
                title="召回门槛"
                fields={SEMANTIC_FIELDS}
                settings={settings}
                onSaved={reload}
              />
            </div>


            <div data-testid={`settings-page-advanced`} hidden={activePage !== "advanced"} className="space-y-5">
              <PromptSection
                configDir={configDir}
                templates={templates}
                loading={loading}
                onReload={reload}
              />
            </div>
          </div>
        </div>

        <div className="flex shrink-0 items-center gap-3 border-t border-border-hairline px-6 py-3 text-xs text-muted-foreground">
          <span>各节分别保存；外观改动立即生效。</span>
        </div>
      </DialogContent>
    </Dialog>

  );
}

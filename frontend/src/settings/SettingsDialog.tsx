import { useCallback, useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import {
  AlertDialog,
  AlertDialogAction,
  AlertDialogCancel,
  AlertDialogContent,
  AlertDialogDescription,
  AlertDialogFooter,
  AlertDialogHeader,
  AlertDialogTitle,
} from "../components/ui/alert-dialog";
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
  clearApiKey,
  getSettings,
  getStartupInfo,
  listPromptTemplates,
  saveSettings,
  type ApiKeyRole,
  type AppSettingsDto,
  type PromptTemplate,
} from "../api";
import { isAndroidPlatform } from "../layout/windowApi";
import { ConnectionSection } from "./ConnectionSection";
import { ContextSection, type ContextWindowValue } from "./ContextSection";
import { KeySection, KEY_ROLES } from "./KeySection";
import { NumberFieldSection, type NumberField } from "./NumberFieldSection";
import { PromptSection } from "./PromptSection";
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
  | "appearance"
  | "experimental"
  | "semantic-model";

/**
 * 导航项。
 *
 * `available` 是「这一项在当前平台是否生成」的谓词，不是显示开关：
 * 返回 false 时**不生成节点**，而不是渲染一个点了没反应的入口。
 * 实验性功能依赖可下载的 ONNX Runtime，安卓没有对应方案，
 * 所以那两项在安卓端连节点都不出现 —— 设置页其余各页照常可用。
 */
interface SettingsPageItem {
  id: SettingsPage;
  label: string;
  child?: boolean;
  available?: () => boolean;
}

const SETTINGS_PAGES: ReadonlyArray<SettingsPageItem> = [
  { id: "overview", label: "连接与模型" },
  { id: "chat", label: "对话", child: true },
  { id: "director", label: "导演", child: true },
  { id: "state", label: "状态", child: true },
  { id: "write", label: "写入", child: true },
  { id: "card", label: "角色卡", child: true },
  { id: "session", label: "世界与数据" },
  // 外观与上面五页不是同一族：它改的是界面怎么画，不写配置文件、不需要保存。
  // 排在「世界与数据」之后、「实验性功能」之前 —— 与「数据」相邻，但不属于它。
  { id: "appearance", label: "外观" },
  { id: "experimental", label: "实验性功能", available: () => !isAndroidPlatform() },
  { id: "semantic-model", label: "语义召回模型", child: true, available: () => !isAndroidPlatform() },
];

/** 当前平台真正会生成的导航项。 */
function visiblePages(): ReadonlyArray<SettingsPageItem> {
  return SETTINGS_PAGES.filter((page) => page.available?.() ?? true);
}

/**
 * 设置页：密钥、上下文窗口、删除对话、Prompt 模板。
 *
 * 顶栏 ⚙️ 打开的就是它。**只有这四节** —— 端点、模型、超时那些设置还没做，
 * 这里不假装有（一个显示出来却存不下去的输入框比没有更糟）。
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

const EMPTY_DRAFTS: Record<ApiKeyRole, string> = {
  chat: "",
  write: "",
  director: "",
  state: "",
  card: "",
};

/** 掩码之外的输入一律当作新密钥；掩码本身和空串都表示「没改」。 */
function draftsFrom(settings: AppSettingsDto): Record<ApiKeyRole, string> {
  const out: Record<ApiKeyRole, string> = { ...EMPTY_DRAFTS };
  for (const { role, valueField } of KEY_ROLES) {
    out[role] = settings[valueField];
  }
  return out;
}

/** 系统页顶部的只读引用：连接配置集中在「连接与模型」页，这里只指路，不重复画表单。 */
function ConnectionRef({ label }: { label: string }) {
  return (
    <div className="flex items-center justify-between gap-2 rounded-md border border-border/60 bg-muted/30 px-3 py-2 text-xs text-muted-foreground">
      <span>{label}使用独立的模型连接配置。</span>
      <button
        type="button"
        className="shrink-0 text-foreground underline-offset-2 hover:underline"
        onClick={() => {
          const nav = document.querySelector<HTMLElement>('[data-settings-page="overview"]');
          nav?.click();
          // 导航切页之后才滚到稳定锚点；按 `data-slot` 定位，标题改名不影响跳转。
          window.setTimeout(() => {
            document
              .querySelector<HTMLElement>('[data-slot="settings-connections"]')
              ?.scrollIntoView({ block: "center" });
          }, 0);
        }}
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
    return (
      <section className="grid gap-2">
        <h3 className="font-serif text-sm font-semibold">无人回应提示</h3>
        <p className="text-xs text-muted-foreground">正在读取设置…</p>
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
      <p className="text-[11px] text-muted-foreground">留空表示不显示提示。</p>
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
 * 角色卡页：生成调用开关与立绘配置。三项一起交整包，避免只存一项时把
 * 另一项在盘上的值抹掉。开关的「关」用 `false` 明确表达 —— 删键会读回默认开。
 */
function CardSettings({
  settings,
  onSaved,
}: {
  settings: AppSettingsDto | null;
  onSaved: () => void;
}) {
  const [enabledDraft, setEnabledDraft] = useState<boolean | null>(null);
  const [endpointDraft, setEndpointDraft] = useState<string | null>(null);
  const [workflowDraft, setWorkflowDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  if (!settings) {
    return (
      <section data-slot="settings-card" className="grid gap-3">
        <h3 className="font-serif text-sm font-semibold">角色卡生成</h3>
        <p className="text-xs text-muted-foreground">正在读取设置…</p>
      </section>
    );
  }

  const enabled = enabledDraft ?? settings.card_tool_enabled;
  const endpoint = endpointDraft ?? settings.portrait_endpoint;
  const workflow = workflowDraft ?? settings.portrait_workflow;
  const dirty =
    (enabledDraft !== null && enabledDraft !== settings.card_tool_enabled) ||
    (endpointDraft !== null && endpointDraft !== settings.portrait_endpoint) ||
    (workflowDraft !== null && workflowDraft !== settings.portrait_workflow);

  return (
    <section data-slot="settings-card" className="grid gap-3">
      <h3 className="font-serif text-sm font-semibold">角色卡生成</h3>
      <label className="flex items-start gap-2.5 rounded-md border p-3">
        <input
          type="checkbox"
          data-testid="field-card-tool-enabled"
          className="mt-0.5 size-4 shrink-0"
          checked={enabled}
          onChange={(event) => setEnabledDraft(event.target.checked)}
        />
        <span className="min-w-0">
          <span className="block text-sm">角色卡生成调用</span>
          <span className="mt-0.5 block text-xs text-muted-foreground">
            开启时对话模型可使用生成角色卡的调用；关闭时该调用不提供给模型。
          </span>
        </span>
      </label>
      <div className="grid gap-1.5">
        <Label htmlFor="portrait-endpoint" className="text-xs">
          立绘服务地址
        </Label>
        <Input
          id="portrait-endpoint"
          data-testid="field-portrait-endpoint"
          value={endpoint}
          onChange={(event) => setEndpointDraft(event.target.value)}
          placeholder="例如：http://127.0.0.1:8188"
        />
        <p className="text-[11px] text-muted-foreground">留空表示不生成立绘。</p>
      </div>
      <div className="grid gap-1.5">
        <Label htmlFor="portrait-workflow" className="text-xs">
          立绘工作流文件
        </Label>
        <Input
          id="portrait-workflow"
          data-testid="field-portrait-workflow"
          value={workflow}
          onChange={(event) => setWorkflowDraft(event.target.value)}
          placeholder="例如：/path/to/workflow.json"
        />
        <p className="text-[11px] text-muted-foreground">留空表示使用内置工作流。</p>
      </div>
      <div className="flex items-center gap-2">
        <Button
          type="button"
          size="sm"
          data-testid="card-settings-save"
          disabled={!dirty || saving}
          onClick={() => {
            setSaving(true);
            setError(null);
            void saveSettings({
              ...settings,
              card_tool_enabled: enabled,
              portrait_endpoint: endpoint,
              portrait_workflow: workflow,
            })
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
    hint: "每个角色各记一份；只在该角色说过话的用户回合计数，连续没有写入记忆的用户回合达到该值后补写一次，写入后归零。最小为 1。",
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
  const [drafts, setDrafts] = useState<Record<ApiKeyRole, string>>(EMPTY_DRAFTS);
  const [templates, setTemplates] = useState<PromptTemplate[]>([]);
  /** 配置根的真实路径。便携包与 Windows 与 Linux 各不相同，不写死。 */
  const [configDir, setConfigDir] = useState<string | null>(null);
  const [loading, setLoading] = useState(false);
  const [savingKeys, setSavingKeys] = useState(false);
  const [savingSession, setSavingSession] = useState(false);
  const [savingContext, setSavingContext] = useState(false);
  const [sessionError, setSessionError] = useState<string | null>(null);
  const [contextError, setContextError] = useState<string | null>(null);
  const [keyError, setKeyError] = useState<string | null>(null);
  /** 待确认的清除（点「清除」之后、真正调后端之前）。 */
  const [pendingClear, setPendingClear] = useState<ApiKeyRole | null>(null);
  /** 当前导航页；从删除确认跳进来时直接落在「世界与数据」。 */
  const [activePage, setActivePage] = useState<SettingsPage>(focusSection === "session" ? "session" : "overview");
  /** 区分「刚打开」和「打开期间的重读」：草稿只在前者归零。 */
  const wasOpen = useRef(false);

  /**
   * 重新读盘。各页的草稿是**未提交**的编辑，不跟着这次读取重置 —— 保存一页
   * 不该把别的页输入到一半的东西抹掉。只有密钥这一页自己保存/清除后才传
   * `resetKeyDrafts`，让它回到掩码。
   */
  const reload = useCallback(async (resetKeyDrafts = false) => {
    setLoading(true);
    try {
      const [nextSettings, nextTemplates, startup] = await Promise.all([
        getSettings(),
        listPromptTemplates(),
        // 路径只是提示语的一部分，取不到不该让整页失败。
        getStartupInfo().catch(() => null),
      ]);
      setSettings(nextSettings);
      if (resetKeyDrafts) setDrafts(draftsFrom(nextSettings));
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
      // 关闭时 Radix 卸载内容，各页本地草稿随之清空；弹窗本身一直挂着，
      // 提到这一层的密钥草稿要在这里显式归零。
      setDrafts(EMPTY_DRAFTS);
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

  const handleSaveKeys = useCallback(async () => {
    if (!settings) return;
    setSavingKeys(true);
    setKeyError(null);
    try {
      await saveSettings({
        ...settings,
        chat_api_key: drafts.chat,
        write_api_key: drafts.write,
        director_api_key: drafts.director,
        state_api_key: drafts.state,
        card_api_key: drafts.card,
      });
      toast.success(`密钥已保存，${APPLIES_NEXT_HINT}。`);
      await reload(true);
    } catch (error) {
      // 原样显示后端的话 —— 「missing field `chat_model`」比「保存失败」有用得多。
      setKeyError(String(error));
    } finally {
      setSavingKeys(false);
    }
  }, [drafts, reload, settings]);

  const handleClear = useCallback(async () => {
    const role = pendingClear;
    setPendingClear(null);
    if (!role) return;
    setKeyError(null);
    try {
      await clearApiKey(role);
      toast.success(`「${KEY_ROLES.find((entry) => entry.role === role)?.label ?? role}」密钥已清除，${APPLIES_NEXT_HINT}。`);
      await reload(true);
    } catch (error) {
      setKeyError(String(error));
    }
  }, [pendingClear, reload]);

  const clearingLabel = KEY_ROLES.find((entry) => entry.role === pendingClear)?.label ?? "";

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

  return (
    <>
      <Dialog open={open} onOpenChange={onOpenChange}>
        <DialogContent
          ref={contentRef}
          className="top-[calc(var(--safe-top)+0.75rem)] flex h-[calc(100dvh-var(--safe-top)-var(--safe-bottom)-var(--ime-bottom)-1.5rem)] max-w-none translate-y-0 flex-col gap-0 overflow-hidden p-0 sm:top-[50%] sm:h-[min(860px,90vh)] sm:w-[min(1180px,94vw)] sm:max-w-none sm:translate-y-[-50%]"
        >
          <DialogHeader className="shrink-0 border-b border-border/60 px-6 py-4">
            <DialogTitle>设置</DialogTitle>
            <DialogDescription>
              模型连接、密钥、提示词与调度参数保存在{configDir ? <code>{configDir}</code> : "本机配置目录"}；改动{APPLIES_NEXT_HINT}。
            </DialogDescription>
          </DialogHeader>

          {/*
            手机上导航不能占一列：390px 的屏幕放 200px 导航 + 190px 正文，
            正文比输入框还窄。窄屏改成「导航横排在顶上、正文占满」。
            `sm:` 之后恢复桌面那套，桌面一帧不变。
          */}
          <div className="grid min-h-0 flex-1 grid-cols-1 grid-rows-[auto_minmax(0,1fr)] sm:grid-cols-[200px_minmax(0,1fr)] sm:grid-rows-1">
            <nav
              className="flex min-h-0 gap-1 overflow-x-auto border-b border-border/60 px-3 py-2 sm:block sm:overflow-x-visible sm:overflow-y-auto sm:border-b-0 sm:border-r sm:py-4"
              aria-label="设置导航"
            >
              {visiblePages().map((page) => (
                <button
                  key={page.id}
                  type="button"
                  data-settings-page={page.id}
                  aria-current={activePage === page.id ? "page" : undefined}
                  onClick={() => setActivePage(page.id)}
                  className={`mb-0 shrink-0 whitespace-nowrap rounded-md px-3 py-1.5 text-xs transition-colors sm:mb-0.5 sm:w-full sm:whitespace-normal sm:text-left ${
                    page.child ? "sm:pl-7" : ""
                  } ${
                    activePage === page.id
                      ? "bg-muted font-medium text-foreground"
                      : "text-muted-foreground hover:bg-muted/50 hover:text-foreground"
                  }`}
                >
                  {page.label}
                </button>
              ))}
            </nav>

            <div className="min-h-0 overflow-y-auto px-6 py-5">
              {/* 九页都挂着，只切换可见性：切页卸载会丢掉输入到一半的草稿。
                  Radix 关闭弹窗时整块内容卸载，草稿因此按设计在重开时归零。 */}
              <div data-testid={`settings-page-overview`} hidden={activePage !== "overview"} className="space-y-6">
                <KeySection
                  configDir={configDir}
                  settings={settings}
                  drafts={drafts}
                  onDraft={(role, value) => setDrafts((prev) => ({ ...prev, [role]: value }))}
                  onClearRequest={setPendingClear}
                  onSave={() => void handleSaveKeys()}
                  saving={savingKeys}
                  error={keyError}
                />
                <section className="border-t border-border/60 pt-5">
                  <ConnectionSection settings={settings} onSaved={reload} />
                </section>
                <section className="border-t border-border/60 pt-5">
                  <h3 className="mb-3 text-sm font-medium">提示词模板</h3>
                  <PromptSection configDir={configDir} templates={templates} loading={loading} onReload={reload} />
                </section>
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
                <section className="border-t border-border/60 pt-5">
                  <NoticeField settings={settings} onSaved={reload} />
                </section>
                <section className="border-t border-border/60 pt-5">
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
                <NumberFieldSection
                  title="调度参数"
                  fields={DIRECTOR_FIELDS}
                  settings={settings}
                  onSaved={reload}
                />
              </div>

              <div data-testid={`settings-page-state`} hidden={activePage !== "state"} className="space-y-5">
                <ConnectionRef label="状态" />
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
                <CardSettings settings={settings} onSaved={reload} />
              </div>

              <div data-testid={`settings-page-session`} hidden={activePage !== "session"}>
                <SessionSection
                  value={settings ? settings.delete_memories_with_session : null}
                  onSave={saveDeleteMemories}
                  saving={savingSession}
                  error={sessionError}
                />
              </div>

              <div data-testid={`settings-page-appearance`} hidden={activePage !== "appearance"}>
                <AppearanceSection />
              </div>

              {!isAndroidPlatform() ? (
                <>
                  <div data-testid={`settings-page-experimental`} hidden={activePage !== "experimental"} className="space-y-5">
                    <section data-slot="settings-experimental" className="grid gap-2">
                      <h3 className="font-serif text-sm font-semibold">实验性功能</h3>
                      <p className="text-xs text-muted-foreground">
                        以下功能默认关闭，未安装时不影响现有行为。
                      </p>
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
                </>
              ) : null}
            </div>
          </div>

          <div className="flex shrink-0 items-center gap-3 border-t border-border/60 px-6 py-3 text-xs text-muted-foreground">
            <span>各节分别保存；外观改动立即生效。</span>
          </div>
        </DialogContent>
      </Dialog>

      {/*
        清除的二次确认。住在 Dialog **外面**（兄弟节点而不是子节点）：
        Radix 的 Dialog 会锁住背后的滚动与交互，把确认框塞在它里面，
        就得指望两层 portal 的焦点管理刚刚好 —— 而它坏掉的方式是静默的
        （按钮点了没反应）。
      */}
      <AlertDialog
        open={pendingClear !== null}
        onOpenChange={(next) => {
          if (!next) setPendingClear(null);
        }}
      >
        <AlertDialogContent>
          <AlertDialogHeader>
            <AlertDialogTitle>清除「{clearingLabel}」密钥</AlertDialogTitle>
            <AlertDialogDescription>
              此密钥将从本机删除，无法恢复。从下一次新建世界或切换世界起，
              「{clearingLabel}」相关的模型调用会失败，直到重新填写。
            </AlertDialogDescription>
          </AlertDialogHeader>
          <AlertDialogFooter>
            <AlertDialogCancel>取消</AlertDialogCancel>
            <AlertDialogAction onClick={() => void handleClear()}>清除</AlertDialogAction>
          </AlertDialogFooter>
        </AlertDialogContent>
      </AlertDialog>
    </>
  );
}

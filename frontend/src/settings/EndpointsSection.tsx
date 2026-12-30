import { Check, ChevronDown, Eye, EyeOff, Star } from "lucide-react";
import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import { Popover, PopoverContent, PopoverTrigger } from "../components/ui/popover";
import {
  listEndpoints,
  probeEndpointModels,
  saveLlmRouting,
  saveSettings,
  tryLane,
  type AppSettingsDto,
  type EndpointCardDto,
  type EndpointKind,
  type LaneId,
  type LaneSamplingDto,
  cancelLlmCall,
  isCancelled,
  newCallId,
} from "../api";
import { WaitInline } from "../components/wait/WaitInline";
import { useConfirm } from "../components/useConfirm";
import { APPLIES_NEXT_HINT } from "./sessionLabels";

/**
 * 「连接与模型」的编辑区：上面是端点清单，下面是各路（五路文字 + 立绘）各自的
 * 端点与模型。
 *
 * # 端点类型
 *
 * 文字五路只认 OpenAI 兼容接口；立绘一路（图像生成）还能接 ComfyUI 与
 * SD WebUI。类型是服务的属性，不是某一路的属性，所以记在端点上：同一台
 * ComfyUI 不管哪一路指向它都是 ComfyUI。每一路的下拉框只列它能用的类型。
 *
 * # 为什么端点是一个列表
 *
 * 引擎要的是五份「地址 + 模型 + 密钥」。同一条网关服务五个角色时，那五份是同一
 * 个地址抄五遍，换网关要改五个框，而且改到第四个时没人会发现漏了一个。所以编辑
 * 的形状换成「先登记网关，再让每一路选一个」：地址只出现一次，模型从该网关自己
 * 报出来的清单里选。
 *
 * 保存仍然落回五份（`env.conf` 的五路地址模型 + `keys.toml` 的五路密钥），这样
 * 运行时那条读取路径一个字都不用改。端点清单只是编辑层的正本。
 *
 * # 为什么只有一个保存按钮
 *
 * 端点、绑定、对话思考在同一张表单上，分成三个按钮会出现「端点存好了、绑定没写
 * 进去」这种半保存状态 —— 界面上的下拉框和实际生效的连接会指向两个网关。后端
 * `save_llm_routing` 因此是一个整包命令。
 *
 * # 探测不落盘
 *
 * 「获取模型列表」只改这一页的草稿（`models` 会随保存写进 `endpoints.json` 当
 * 缓存）。没有端点也能点：先填地址、探测、看见模型，再保存，比「先保存再探测」
 * 少一个来回。
 */

type ProbeState =
  | { kind: "idle" }
  | { kind: "running" }
  | { kind: "ok"; count: number }
  | { kind: "empty" }
  | { kind: "failed"; message: string };

interface EndpointDraft {
  id: string;
  name: string;
  base_url: string;
  /** 用户这次新敲进来的密钥；已保存的密钥留空，不把真值带回界面。 */
  api_key: string;
  /** 盘上已经有一条密钥。空输入框不能兼任「有」与「没有」。 */
  key_set: boolean;
  /** 密钥输入框是否暂时显示明文；默认遮住。 */
  reveal_key: boolean;
  /** 卡片是否展开。保存成功后收起，清单回到可扫读的状态。 */
  expanded: boolean;
  models: string[];
  probe: ProbeState;
  /** 保存时清掉这条端点的密钥。空输入框已经被「不改」占用了。 */
  clearKey: boolean;
  kind: EndpointKind;
}

/** 端点类型的选项。占位地址跟着类型走：三种服务的默认端口各不相同。 */
export const KIND_OPTIONS: ReadonlyArray<{
  value: EndpointKind;
  label: string;
  placeholder: string;
}> = [
  { value: "openai", label: "OpenAI 兼容（对话、语音、嵌入）", placeholder: "https://…/v1" },
  { value: "comfyui", label: "ComfyUI", placeholder: "http://127.0.0.1:8188" },
  { value: "sdwebui", label: "SD WebUI", placeholder: "http://127.0.0.1:7860" },
];

export function kindLabel(kind: EndpointKind | undefined): string {
  return KIND_OPTIONS.find((option) => option.value === (kind ?? "openai"))?.label ?? "OpenAI 兼容（对话、语音、嵌入）";
}

/** 这一路能不能用这种端点：文字五路只认 OpenAI 兼容，立绘一路三种都行。 */
export function laneAccepts(lane: LaneId, kind: EndpointKind | undefined): boolean {
  return lane === "portrait" || (kind ?? "openai") === "openai";
}

/**
 * 绑了端点之后要不要模型名。
 *
 * 文字五路都要。立绘一路只有 OpenAI 兼容接口要：ComfyUI 的工作流可以自带
 * checkpoint，SD WebUI 不指定时用已加载的那个。
 */
export function laneNeedsModel(lane: LaneId, kind: EndpointKind | undefined): boolean {
  //  语音一路按 voice 选声音（Aurivox 不需要模型名），模型可不填。
  if (lane === "tts") return false;
  return lane === "portrait" ? (kind ?? "openai") === "openai" : true;
}

export interface LaneMeta {
  id: LaneId;
  label: string;
  endpoint: keyof AppSettingsDto;
  model: keyof AppSettingsDto;
  timeout: keyof AppSettingsDto;
  /** 文字通道采样参数对象；立绘无此字段。 */
  sampling?: keyof AppSettingsDto;
  /** 这一路有思考开关时：开关的标签。 */
  thinking?: string;
}

/** 各路的名字与它们各自的设置项。顺序就是这一页的行序。 */
export const LANES: ReadonlyArray<LaneMeta> = [
  {
    id: "chat",
    label: "对话",
    endpoint: "chat_endpoint",
    model: "chat_model",
    timeout: "chat_timeout_secs",
    sampling: undefined,
    thinking: "对话思考",
  },
  {
    id: "write",
    label: "写入",
    endpoint: "write_endpoint",
    model: "write_model",
    timeout: "write_timeout_secs",
    sampling: "write_sampling",
  },
  {
    id: "director",
    label: "导演",
    endpoint: "director_endpoint",
    model: "director_model",
    timeout: "director_timeout_secs",
    sampling: "director_sampling",
  },
  {
    id: "state",
    label: "状态",
    endpoint: "state_endpoint",
    model: "state_model",
    timeout: "state_timeout_secs",
    sampling: "state_sampling",
  },
  {
    id: "card",
    label: "角色卡",
    endpoint: "card_endpoint",
    model: "card_model",
    timeout: "card_timeout_secs",
    sampling: "card_sampling",
    thinking: "角色卡思考",
  },
  {
    id: "portrait",
    label: "立绘",
    endpoint: "portrait_endpoint",
    model: "portrait_model",
    timeout: "portrait_timeout_secs",
    sampling: undefined,
  },
  {
    id: "tts",
    label: "语音",
    endpoint: "tts_endpoint",
    model: "tts_model",
    timeout: "tts_timeout_secs",
    sampling: undefined,
  },
];

export interface LaneDraft {
  endpointId: string;
  model: string;
  timeout: string;
  sampling: { temperature: string; top_p: string; max_tokens: string };
}

export const trimUrl = (url: string): string => url.trim().replace(/\/+$/, "");

/**
 * 刚新建、还没保存的端点的本地 id。
 *
 * 不能留空串 —— 那一串在「端点」下拉框里已经表示「不使用」，两行会撞成同一个
 * 值，新端点根本选不中。保存时整串换回空串，后端按接口地址认回已有记录或发号。
 */
const isNewId = (id: string): boolean => id.startsWith("new-");

function toDraft(card: EndpointCardDto, expanded = false): EndpointDraft {
  return {
    id: card.id,
    name: card.name,
    base_url: card.base_url,
    // 后端给的是掩码；界面不回填它。空输入框 + `key_set` 才说得清
    // 「已保存一条密钥，但这次不改」。
    api_key: "",
    key_set: card.api_key !== "",
    reveal_key: false,
    expanded,
    models: card.models,
    probe: { kind: "idle" },
    clearKey: false,
    kind: card.kind ?? "openai",
  };
}

/**
 * 把已保存的各路地址对回端点。
 *
 * 按地址对而不是按名字：地址是运行时真正读的东西，名字是给人看的标签。对不上
 * （端点被删掉、地址改了）就是这一路没有绑定 —— 界面显示「不使用」，与实际一致。
 */
export function laneFrom(
  lane: LaneMeta,
  settings: AppSettingsDto,
  cards: ReadonlyArray<{ id: string; base_url: string; kind?: EndpointKind }>,
): LaneDraft {
  const url = trimUrl(String(settings[lane.endpoint] ?? ""));
  const match =
    url === ""
      ? undefined
      : cards.find((c) => trimUrl(c.base_url) === url && laneAccepts(lane.id, c.kind));
  const timeout = settings[lane.timeout] as number | null | undefined;
  const sampling = lane.sampling ? (settings[lane.sampling] as LaneSamplingDto | undefined) : undefined;
  return {
    endpointId: match?.id ?? "",
    model: String(settings[lane.model] ?? ""),
    timeout: timeout === null || timeout === undefined ? "" : String(timeout),
    sampling: {
      temperature: sampling?.temperature == null ? "" : String(sampling.temperature),
      top_p: sampling?.top_p == null ? "" : String(sampling.top_p),
      max_tokens: sampling?.max_tokens == null ? "" : String(sampling.max_tokens),
    },
  };
}

function lanesFrom(
  settings: AppSettingsDto,
  cards: EndpointDraft[],
): Record<LaneId, LaneDraft> {
  const out = {} as Record<LaneId, LaneDraft>;
  for (const lane of LANES) {
    out[lane.id] = laneFrom(lane, settings, cards);
  }
  return out;
}

export function parseTimeout(raw: string): number | null {
  const trimmed = raw.trim();
  if (trimmed === "") return null;
  const value = Number.parseInt(trimmed, 10);
  return Number.isFinite(value) && value > 0 ? value : null;
}

export const timeoutInvalid = (raw: string): boolean => {
  const trimmed = raw.trim();
  if (trimmed === "") return false;
  const value = Number.parseInt(trimmed, 10);
  return !Number.isFinite(value) || value <= 0;
};

/** 留空 = 不发送该采样参数，沿用服务商默认。非法值由表单拦住。 */
function parseOptionalNumber(raw: string): number | null {
  const trimmed = raw.trim();
  if (!trimmed) return null;
  const value = Number(trimmed);
  return Number.isFinite(value) ? value : null;
}
function samplingInvalid(options: { temperature: string; top_p: string; max_tokens: string }): boolean {
  const temp = options.temperature.trim();
  if (temp !== "") {
    const n = Number(temp);
    if (!Number.isFinite(n) || n < 0 || n > 2) return true;
  }
  const p = options.top_p.trim();
  if (p !== "") {
    const n = Number(p);
    if (!Number.isFinite(n) || n < 0 || n > 1) return true;
  }
  const tokens = options.max_tokens.trim();
  if (tokens !== "") {
    const n = Number(tokens);
    if (!Number.isInteger(n) || n <= 0) return true;
  }
  return false;
}

function probeSummary(draft: EndpointDraft): string {
  switch (draft.probe.kind) {
    case "running":
      return "正在获取模型列表。";
    case "ok":
      return `${draft.probe.count} 个模型。`;
    case "empty":
      return "该服务没有提供模型列表，模型名可直接填写。";
    case "failed":
      return draft.probe.message;
    default:
      return draft.models.length > 0
        ? `已存 ${draft.models.length} 个模型。`
        : "尚未获取模型列表，模型名可直接填写。";
  }
}

/** 选模型弹层只要端点的这几项。 */
export interface PickerCard {
  id: string;
  name: string;
  base_url: string;
  kind: EndpointKind;
  models: string[];
}

interface LaneModelPickerProps {
  /** 只用它的名字拼无障碍标签。 */
  label: string;
  /** 调用方已按这一路能用的类型筛过。 */
  cards: ReadonlyArray<PickerCard>;
  endpointId: string;
  model: string;
  onPick: (endpointId: string, model: string) => void;
  /**
   * 导演路接口类型 = 决策模型：清单换成决策模型（OpenRouter
   * `models?output_modalities=decisions`），手填成为主入口。决策模型不走
   * chat/completions，普通模型清单在这里没有意义。
   */
  decisionMode?: boolean;
  /** 立绘页等已有完整表单的地方：渲染原来的小方块按钮，不占整行。 */
  compact?: boolean;
  /** 这一路模型可空（立绘的 ComfyUI/SD 端点）：列表里给「只绑端点」入口。 */
  modelOptional?: boolean;
}

/** 收藏一条「端点 + 模型」。存本机（localStorage）：常用是这台设备的使用习惯。 */
interface ModelFavorite {
  endpointId: string;
  model: string;
}

const FAVORITES_KEY = "diorama.model-favorites";

/** 决策清单条目：与普通模型条目同一套交互，来源是决策接口的清单探测。 */
function DecisionModelList({
  card,
  probe,
  endpointId,
  model,
  onPick,
  isFavorite,
  onToggleFavorite,
}: {
  card: PickerCard;
  probe: { state: "loading" | "done" | "failed"; models?: string[]; message?: string };
  endpointId: string;
  model: string;
  onPick: (card: PickerCard, picked: string) => void;
  isFavorite: (endpointId: string, model: string) => boolean;
  onToggleFavorite: (endpointId: string, model: string) => void;
}) {
  if (probe.state === "loading") {
    return (
      <p className="px-2 py-1.5 text-xs text-muted-foreground">正在获取决策模型清单…</p>
    );
  }
  if (probe.state === "failed") {
    return (
      <p className="px-2 py-1.5 text-xs text-muted-foreground">
        决策清单获取失败（{(probe.message ?? "").slice(0, 80)}），可直接手填模型名。
      </p>
    );
  }
  const models = probe.models ?? [];
  if (models.length === 0) {
    return (
      <p className="px-2 py-1.5 text-xs text-muted-foreground">
        此端点没扫到决策模型；模型名可直接手填。
      </p>
    );
  }
  const name = card.name || card.base_url || "未命名端点";
  return (
    <>
      {models.map((m) => {
        const selected = card.id === endpointId && m === model;
        const starred = isFavorite(card.id, m);
        return (
          <div key={m} className="flex items-center">
            <button
              type="button"
              role="option"
              aria-selected={selected}
              onClick={() => onPick(card, m)}
              className="flex min-h-9 min-w-0 flex-1 items-center gap-2 rounded-sm px-2 text-left text-xs hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent"
            >
              <span className="min-w-0 flex-1 break-all">{m}</span>
              {selected ? <Check className="size-3.5 shrink-0" /> : null}
            </button>
            <button
              type="button"
              aria-label={`${starred ? "取消收藏" : "收藏"} ${name}/${m}`}
              title={starred ? "取消收藏" : "收藏为常用模型"}
              onClick={() => onToggleFavorite(card.id, m)}
              className={`flex size-8 shrink-0 items-center justify-center hover:text-amber-600 ${
                starred ? "text-amber-500" : "text-muted-foreground"
              }`}
            >
              <Star className={`size-3.5 ${starred ? "fill-current" : ""}`} />
            </button>
          </div>
        );
      })}
    </>
  );
}

function loadFavorites(): ModelFavorite[] {
  try {
    const raw = localStorage.getItem(FAVORITES_KEY);
    const parsed: unknown = raw ? JSON.parse(raw) : [];
    if (!Array.isArray(parsed)) return [];
    return parsed.filter(
      (item): item is ModelFavorite =>
        !!item &&
        typeof item === "object" &&
        typeof (item as ModelFavorite).endpointId === "string" &&
        typeof (item as ModelFavorite).model === "string",
    );
  } catch {
    return [];
  }
}

function saveFavorites(list: ModelFavorite[]): void {
  try {
    localStorage.setItem(FAVORITES_KEY, JSON.stringify(list));
  } catch {
    // 收藏是本机便利，存不了就算了，不该因此挡住选模型。
  }
}

/**
 * 一路的「选已存模型」弹出列表。
 *
 * # 为什么不用 `<datalist>`
 *
 * 以前模型名框挂的是 `<datalist>`：桌面 WebView 会在框右侧画一个小三角，点开就是
 * 端点的模型清单。安卓 WebView 没有实现 datalist 的下拉 —— 三角照样画出来，点了
 * 没有任何反应，已存的模型在手机上根本选不到，只能一个字一个字敲。
 *
 * 换成一个真按钮 + Popover：点击由按钮自己处理，不依赖浏览器内建的下拉；列表
 * 经 Portal 挂到 body，不会被设置对话框的滚动容器裁掉。列表按端点分组列出所有
 * 已存模型，选一项同时定下这一路的端点与模型，省掉「先选端点、再选模型」两步。
 * 模型名框仍可手填 —— 有的网关不报模型清单。
 *
 * # 常用模型与默认折叠（owner 2026-12-24）
 *
 * OpenRouter 一类网关的清单几百条，全展开拉得看不到底。分组**默认全部折叠**，
 * 想用哪个端点再点开哪一节；最上面固定一节「常用模型」，放收藏过的
 * 「端点/模型」组合 —— 找常用的从这里一眼扫完。收藏存本机 localStorage，
 * 不进配置文件：它是这台设备的使用习惯，不是引擎要读的配置。
 *
 * `modal`：设置对话框本身锁了滚动，非模态的弹层挂在对话框外，手指在列表里滑不动；
 * 模态弹层自带一层滚动锁，长列表才能在手机上滚。
 */
export function LaneModelPicker({
  label,
  cards,
  endpointId,
  model,
  onPick,
  decisionMode = false,
  compact = false,
  modelOptional = false,
}: LaneModelPickerProps) {
  const [open, setOpen] = useState(false);
  const [manual, setManual] = useState("");
  const [favorites, setFavorites] = useState<ModelFavorite[]>(() => loadFavorites());
  /** 决策模型清单按端点懒加载：点开哪个端点才探测哪个，结果记在本轮弹层里。 */
  const [decisionLists, setDecisionLists] = useState<
    Record<string, { state: "loading" | "done" | "failed"; models?: string[]; message?: string }>
  >({});

  const currentCard = cards.find((card) => card.id === endpointId);
  const currentName = currentCard
    ? currentCard.name || currentCard.base_url || "未命名端点"
    : "";

  const pick = (card: PickerCard, picked: string) => {
    onPick(card.id, picked);
    setOpen(false);
  };

  const applyManual = () => {
    const value = manual.trim();
    if (!value || !currentCard) return;
    onPick(currentCard.id, value);
    setManual("");
    setOpen(false);
  };

  const loadDecision = (card: PickerCard) => {
    if (decisionLists[card.id]) return;
    setDecisionLists((prev) => ({ ...prev, [card.id]: { state: "loading" } }));
    probeEndpointModels(card.base_url, card.id || null, "", card.kind, undefined, "decision")
      .then((models) =>
        setDecisionLists((prev) => ({ ...prev, [card.id]: { state: "done", models } })),
      )
      .catch((e) =>
        setDecisionLists((prev) => ({
          ...prev,
          [card.id]: { state: "failed", message: String(e) },
        })),
      );
  };

  const toggleFavorite = (endpointIdOf: string, modelOf: string) => {
    setFavorites((prev) => {
      const next = prev.some((f) => f.endpointId === endpointIdOf && f.model === modelOf)
        ? prev.filter((f) => !(f.endpointId === endpointIdOf && f.model === modelOf))
        : [...prev, { endpointId: endpointIdOf, model: modelOf }];
      saveFavorites(next);
      return next;
    });
  };

  // 收藏按卡片现状过滤：端点删了、模型清单换了，收藏条目跟着失效。
  const cardById = new Map(cards.map((card) => [card.id, card]));
  const usableFavorites = favorites.filter(
    (f) => cardById.get(f.endpointId)?.models.includes(f.model),
  );
  const isFavorite = (endpointIdOf: string, modelOf: string) =>
    favorites.some((f) => f.endpointId === endpointIdOf && f.model === modelOf);

  return (
    <Popover open={open} onOpenChange={setOpen} modal>
      <PopoverTrigger asChild>
        <Button
          type="button"
          variant="outline"
          className={
            compact
              ? "size-8 shrink-0 p-0"
              : "flex h-8 w-full min-w-0 items-center justify-between gap-1 px-2 font-normal"
          }
          aria-label={`${label}端点与模型`}
          title={currentCard ? `${currentName}/${model}` : "选择端点与模型"}
          disabled={cards.length === 0 && endpointId === ""}
        >
          {compact ? (
            <ChevronDown className="size-3.5" />
          ) : currentCard ? (
            <span className="flex min-w-0 flex-1 items-baseline truncate text-left">
              <span className="truncate text-xs font-semibold text-foreground">{currentName}</span>
              {model ? (
                <span className="truncate text-caption text-muted-foreground">/{model}</span>
              ) : null}
            </span>
          ) : (
            <span className="min-w-0 flex-1 truncate text-left text-xs text-muted-foreground">
              不使用
            </span>
          )}
          {!compact ? <ChevronDown className="size-3.5 shrink-0 text-muted-foreground" /> : null}
        </Button>
      </PopoverTrigger>
      <PopoverContent
        align="end"
        collisionPadding={8}
        className="max-h-[min(60dvh,var(--radix-popover-content-available-height))] w-[min(20rem,calc(100vw-1rem))] overflow-y-auto overscroll-contain p-1"
      >
        <div role="listbox" aria-label={`${label}可选模型`}>
          {/* 手填是主入口之外的门：清单没报、决策模式扫不到，都得能直接敲。 */}
          <div
            role="group"
            aria-label={`${label}手填模型`}
            className="border-b border-border-hairline px-2 py-2"
          >
            <p className="text-micro text-muted-foreground">
              {decisionMode
                ? "决策模型不走对话模型清单；扫不到就直接填模型名。"
                : "网关没报清单时，直接填模型名。"}
            </p>
            <div className="mt-1 flex gap-1">
              <Input
                aria-label={`${label}模型名`}
                value={manual}
                onChange={(e) => setManual(e.target.value)}
                placeholder={currentCard ? "模型名" : "先在下面选一条端点"}
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                className="h-8 min-w-0 text-xs"
              />
              <Button
                type="button"
                size="sm"
                variant="outline"
                disabled={!manual.trim() || !currentCard}
                onClick={applyManual}
              >
                使用
              </Button>
            </div>
          </div>
          <button
            type="button"
            role="option"
            aria-selected={endpointId === ""}
            onClick={() => {
              onPick("", "");
              setOpen(false);
            }}
            className="mt-1 flex min-h-9 w-full items-center rounded-sm px-2 text-left text-xs text-muted-foreground hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent"
          >
            <span className="min-w-0 flex-1">不使用（这一路停用）</span>
            {endpointId === "" ? <Check className="size-3.5 shrink-0" /> : null}
          </button>
          {usableFavorites.length > 0 ? (
            <div role="group" aria-label="常用模型" className="pb-1">
              <p className="px-2 pb-1 pt-1.5 text-micro font-medium text-muted-foreground">常用模型</p>
              {usableFavorites.map((favorite) => {
                const card = cardById.get(favorite.endpointId);
                if (!card) return null;
                const name = card.name || card.base_url || "未命名端点";
                const selected = card.id === endpointId && favorite.model === model;
                return (
                  <div key={`${favorite.endpointId}|${favorite.model}`} className="flex items-center">
                    <button
                      type="button"
                      role="option"
                      aria-selected={selected}
                      onClick={() => pick(card, favorite.model)}
                      className="flex min-h-9 min-w-0 flex-1 items-center gap-1 rounded-sm px-2 text-left text-xs hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent"
                    >
                      <span className="truncate text-xs font-semibold text-foreground">{name}</span>
                      <span className="min-w-0 flex-1 truncate text-caption text-muted-foreground">
                        /{favorite.model}
                      </span>
                      {selected ? <Check className="size-3.5 shrink-0" /> : null}
                    </button>
                    <button
                      type="button"
                      aria-label={`取消收藏 ${name}/${favorite.model}`}
                      title="取消收藏"
                      onClick={() => toggleFavorite(favorite.endpointId, favorite.model)}
                      className="flex size-8 shrink-0 items-center justify-center text-amber-500 hover:text-amber-600"
                    >
                      <Star className="size-3.5 fill-current" />
                    </button>
                  </div>
                );
              })}
            </div>
          ) : null}
          {cards.map((card) => {
            const name = card.name || card.base_url || "未命名端点";
            return (
              <details
                key={card.id}
                role="group"
                aria-label={name}
                className="py-0.5"
                onToggle={(e) => {
                  if ((e.target as HTMLDetailsElement).open && decisionMode) loadDecision(card);
                }}
              >
                <summary className="cursor-pointer select-none truncate px-2 py-1.5 text-xs hover:bg-accent">
                  {name}
                  <span className="ml-1.5 text-micro text-muted-foreground">
                    {decisionMode
                      ? "决策模型"
                      : card.models.length > 0
                        ? `${card.models.length} 个模型`
                        : "未获取清单"}
                  </span>
                </summary>
                {decisionMode ? (
                  <DecisionModelList
                    card={card}
                    probe={decisionLists[card.id] ?? { state: "loading" }}
                    endpointId={endpointId}
                    model={model}
                    onPick={pick}
                    isFavorite={isFavorite}
                    onToggleFavorite={toggleFavorite}
                  />
                ) : (
                  <>
                    {/* 有清单的端点也允许先只绑端点：立绘这类模型可空的路常这么配。
                        原来的端点下拉换端点就清模型，这里保住同一个语义。 */}
                    {modelOptional && card.models.length > 0 ? (
                      <button
                        type="button"
                        role="option"
                        aria-selected={card.id === endpointId && model === ""}
                        onClick={() => pick(card, "")}
                        className="flex min-h-9 w-full items-center gap-2 rounded-sm px-2 text-left text-caption text-muted-foreground hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent"
                      >
                        <span className="min-w-0 flex-1">绑此端点，模型以后再选</span>
                        {card.id === endpointId && model === "" ? (
                          <Check className="size-3.5 shrink-0" />
                        ) : null}
                      </button>
                    ) : null}
                    {card.models.length > 0 ? (
                  card.models.map((m) => {
                    const selected = card.id === endpointId && m === model;
                    const starred = isFavorite(card.id, m);
                    return (
                      <div key={m} className="flex items-center">
                        <button
                          type="button"
                          role="option"
                          aria-selected={selected}
                          onClick={() => pick(card, m)}
                          className="flex min-h-9 min-w-0 flex-1 items-center gap-2 rounded-sm px-2 text-left text-xs hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent"
                        >
                          <span className="min-w-0 flex-1 break-all">{m}</span>
                          {selected ? <Check className="size-3.5 shrink-0" /> : null}
                        </button>
                        <button
                          type="button"
                          aria-label={`${starred ? "取消收藏" : "收藏"} ${name}/${m}`}
                          title={starred ? "取消收藏" : "收藏为常用模型"}
                          onClick={() => toggleFavorite(card.id, m)}
                          className={`flex size-8 shrink-0 items-center justify-center hover:text-amber-600 ${
                            starred ? "text-amber-500" : "text-muted-foreground"
                          }`}
                        >
                          <Star className={`size-3.5 ${starred ? "fill-current" : ""}`} />
                        </button>
                      </div>
                    );
                  })
                ) : (
                  <button
                    type="button"
                    role="option"
                    aria-selected={card.id === endpointId}
                    onClick={() => pick(card, card.id === endpointId ? model : "")}
                    className="flex min-h-9 w-full items-center gap-2 rounded-sm px-2 text-left text-xs text-muted-foreground hover:bg-accent focus-visible:bg-accent focus-visible:outline-none active:bg-accent"
                  >
                    <span className="min-w-0 flex-1">未获取模型列表，选此端点后手填模型名</span>
                    {card.id === endpointId ? <Check className="size-3.5 shrink-0" /> : null}
                  </button>
                )}
                  </>
                )}
              </details>
            );
          })}
        </div>
      </PopoverContent>
    </Popover>
  );
}

export interface EndpointsSectionProps {
  settings: AppSettingsDto | null;
  onSaved: () => void;
}

export function EndpointsSection({ settings, onSaved }: EndpointsSectionProps) {
  const [cards, setCards] = useState<EndpointDraft[] | null>(null);
  const [lanes, setLanes] = useState<Record<LaneId, LaneDraft> | null>(null);
  const [thinking, setThinking] = useState<{ chat: boolean; card: boolean }>({ chat: false, card: false });
  const [dirty, setDirty] = useState(false);
  const [chatOptions, setChatOptions] = useState({ streaming: false, temperature: "", top_p: "", max_tokens: "" });
  /** 本地临时 id 的序号，只在这张表单里有意义。 */
  const newSeq = useRef(0);
  /** 上一次按哪份设置对过各路绑定；只有设置换了一份（重读）才重新对。 */
  const syncedSettings = useRef<AppSettingsDto | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 每一路「测试连接」的结果；只在这一页里有意义。 */
  const [probes, setProbes] = useState<Partial<Record<LaneId, { busy: boolean; text: string; ok: boolean }>>>({});
  /** 语音一路试读用的声音名；空 = 后端默认（alloy）。 */
  const [probeVoice, setProbeVoice] = useState("");

  const runProbe = async (id: LaneId) => {
    setProbes((prev) => ({ ...prev, [id]: { busy: true, text: "正在测试连接…", ok: true } }));
    try {
      const result = await tryLane(id, id === "tts" ? probeVoice : undefined);
      const seconds = (result.millis / 1000).toFixed(1);
      setProbes((prev) => ({ ...prev, [id]: { busy: false, text: `${result.summary}（${seconds} 秒）`, ok: true } }));
      if (result.audio) void new Audio(result.audio).play().catch(() => {});
    } catch (e) {
      setProbes((prev) => ({ ...prev, [id]: { busy: false, text: String(e), ok: false } }));
    }
  };

  /** 导演用对话模型还是决策模型：选了就存（与「保存连接配置」分开，只改这一项）。 */
  const [directorKind, setDirectorKind] = useState<string>(settings?.director_api_kind ?? "chat");
  useEffect(() => {
    setDirectorKind(settings?.director_api_kind ?? "chat");
  }, [settings]);
  const changeDirectorKind = async (next: string) => {
    if (!settings) return;
    setDirectorKind(next);
    try {
      await saveSettings({ ...settings, director_api_kind: next });
      toast.success(next === "decision" ? "导演改用决策模型。下次开始对话起生效。" : "导演改用对话模型。下次开始对话起生效。");
      onSaved();
    } catch (e) {
      setDirectorKind(settings.director_api_kind ?? "chat");
      setError(String(e));
    }
  };

  const [confirm, confirmDialog] = useConfirm();

  // 端点清单：打开这一页时读一次。后端在清单为空时会把五路地址收成端点，
  // 所以第一次进来看到的是现有配置，而不是一张白纸。
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const list = await listEndpoints();
        if (!cancelled) setCards(list.map((card) => toDraft(card)));
      } catch (e) {
        if (!cancelled) {
          setError(String(e));
          setCards([]);
        }
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!settings || cards === null) return;
    // 保存后的重读只刷新已保存的值；未提交的编辑不跟着重置。没有未提交的编辑时
    // 按最新设置重新对一遍：「角色与立绘」页可以单独改立绘一路，不重对的话这里
    // 留着旧绑定，下一次保存会把那边的改动改回去。
    const fresh = syncedSettings.current !== settings;
    syncedSettings.current = settings;
    setLanes((prev) => (prev && (dirty || !fresh) ? prev : lanesFrom(settings, cards)));
    setThinking((prev) =>
      dirty ? prev : { chat: settings.chat_thinking, card: settings.card_thinking ?? false },
    );
    setChatOptions((prev) => dirty ? prev : {
      streaming: settings.chat_streaming ?? false,
      temperature: settings.chat_temperature == null ? "" : String(settings.chat_temperature),
      top_p: settings.chat_top_p == null ? "" : String(settings.chat_top_p),
      max_tokens: settings.chat_max_tokens == null ? "" : String(settings.chat_max_tokens),
    });
  }, [settings, cards, dirty]);

  const change = (index: number, patch: Partial<EndpointDraft>) => {
    setCards((prev) =>
      (prev ?? []).map((card, i) => (i === index ? { ...card, ...patch } : card)),
    );
    setDirty(true);
  };

  /** 展开/收起与显示密钥只是这一页的视图状态，不算未保存的配置。 */
  const toggleView = (
    index: number,
    patch: Partial<Pick<EndpointDraft, "expanded" | "reveal_key">>,
  ) => {
    setCards((prev) =>
      (prev ?? []).map((card, i) => (i === index ? { ...card, ...patch } : card)),
    );
  };

  const changeLane = (id: LaneId, patch: Partial<LaneDraft>) => {
    setLanes((prev) => (prev ? { ...prev, [id]: { ...prev[id], ...patch } } : prev));
    setDirty(true);
  };

  const addCard = () => {
    newSeq.current += 1;
    setCards((prev) => [
      ...(prev ?? []),
      {
        id: `new-${newSeq.current}`,
        name: "",
        base_url: "",
        api_key: "",
        key_set: false,
        reveal_key: false,
        expanded: true,
        models: [],
        probe: { kind: "idle" },
        clearKey: false,
        kind: "openai",
      },
    ]);
    setDirty(true);
  };

  /** 删除前先确认，并说清楚哪几路会因此回到「不使用」。 */
  const askRemoveCard = async (index: number) => {
    const card = (cards ?? [])[index];
    if (!card) return;
    const name = card.name || card.base_url || "未命名端点";
    const bound = lanes ? LANES.filter((lane) => lanes[lane.id].endpointId === card.id).map((lane) => lane.label) : [];
    const ok = await confirm({
      title: `删除端点「${name}」`,
      detail:
        bound.length > 0
          ? `${bound.join("、")}正在用该端点，删除后上述各路回到「不使用」。保存后生效，地址与密钥一并清除。`
          : "删除后该端点的地址与密钥一并清除，保存后生效。",
    });
    if (ok) removeCard(index);
  };

  const removeCard = (index: number) => {
    // 绑在这条端点上的路跟着回到「不使用」：保存时后端会把它们的地址与密钥删掉，
    // 界面上先如实显示，不留一个指向已删除端点的下拉框。
    const gone = (cards ?? [])[index];
    setCards((prev) => (prev ?? []).filter((_, i) => i !== index));
    if (gone) {
      setLanes((prev) => {
        if (!prev) return prev;
        const next = { ...prev };
        for (const lane of LANES) {
          if (next[lane.id].endpointId === gone.id) {
            next[lane.id] = { ...next[lane.id], endpointId: "" };
          }
        }
        return next;
      });
    }
    setDirty(true);
  };

  /**
   * 换端点类型。旧类型探测到的模型清单在新协议下没有意义，一并清空；不再能用
   * 这条端点的路回到「不使用」，立绘一路换了协议则清空模型名。
   */
  const changeKind = (index: number, kind: EndpointKind) => {
    const card = (cards ?? [])[index];
    if (!card || card.kind === kind) return;
    change(index, { kind, models: [], probe: { kind: "idle" } });
    setLanes((prev) => {
      if (!prev) return prev;
      const next = { ...prev };
      for (const lane of LANES) {
        if (next[lane.id].endpointId !== card.id) continue;
        next[lane.id] = laneAccepts(lane.id, kind)
          ? { ...next[lane.id], model: "" }
          : { ...next[lane.id], endpointId: "", model: "" };
      }
      return next;
    });
  };

  /** 进行中的「获取模型列表」：哪一张卡、哪一次调用。 */
  const [probeCall, setProbeCall] = useState<{ index: number; callId: string } | null>(null);
  const probeCallRef = useRef<string | null>(null);

  const probe = async (index: number) => {
    const card = (cards ?? [])[index];
    if (!card) return;
    if (trimUrl(card.base_url) === "") {
      change(index, { probe: { kind: "failed", message: "未填接口地址。" } });
      return;
    }
    change(index, { probe: { kind: "running" } });
    const callId = newCallId();
    setProbeCall({ index, callId });
    probeCallRef.current = callId;
    const live = () => probeCallRef.current === callId;
    try {
      const models = await probeEndpointModels(
        card.base_url,
        isNewId(card.id) ? null : card.id,
        card.api_key,
        card.kind,
        callId,
      );
      if (!live()) return;
      change(index, {
        models,
        probe: models.length === 0 ? { kind: "empty" } : { kind: "ok", count: models.length },
      });
    } catch (e) {
      if (!live() || isCancelled(e)) return;
      change(index, { probe: { kind: "failed", message: String(e) } });
    } finally {
      if (live()) {
        probeCallRef.current = null;
        setProbeCall(null);
      }
    }
  };

  /** 等待弹窗的「停止」：作废这次获取，回到未获取状态。 */
  const cancelProbe = () => {
    const current = probeCall;
    probeCallRef.current = null;
    setProbeCall(null);
    if (!current) return;
    void cancelLlmCall(current.callId).catch(() => {});
    change(current.index, { probe: { kind: "idle" } });
  };

  const save = async () => {
    if (!settings || !cards || !lanes) return;
    setSaving(true);
    setError(null);
    try {
      await saveLlmRouting({
        endpoints: cards.map((card) => ({
          id: isNewId(card.id) ? "" : card.id,
          name: card.name,
          base_url: card.base_url,
          api_key: card.clearKey ? "" : card.api_key,
          models: card.models,
          kind: card.kind,
        })),
        lanes: LANES.map((lane) => ({
          lane: lane.id,
          endpoint_id: lanes[lane.id].endpointId,
          model: lanes[lane.id].model,
          timeout_secs: parseTimeout(lanes[lane.id].timeout),
          sampling: lane.sampling ? {
            temperature: parseOptionalNumber(lanes[lane.id].sampling.temperature),
            top_p: parseOptionalNumber(lanes[lane.id].sampling.top_p),
            max_tokens: parseOptionalNumber(lanes[lane.id].sampling.max_tokens),
          } : undefined,
        })),
        chat_thinking: thinking.chat,
        chat_streaming: chatOptions.streaming,
        chat_temperature: parseOptionalNumber(chatOptions.temperature),
        chat_top_p: parseOptionalNumber(chatOptions.top_p),
        chat_max_tokens: parseOptionalNumber(chatOptions.max_tokens),
        card_thinking: thinking.card,
        clear_keys: cards
          .filter((card) => card.clearKey && !isNewId(card.id))
          .map((card) => card.id),
      });
      setDirty(false);
      // 重读：新端点这次才拿到 id，密钥也变成了后端的掩码。
      const list = await listEndpoints();
      // 保存成功后收起：清单先给「存了什么」的摘要，下次编辑再展开。
      const fresh = list.map((card) => toDraft(card, false));
      setCards(fresh);
      // 刚加进来的端点提交时 id 是空的，只有重读之后才知道它叫什么；绑定按
      // 地址对回去，否则「新建端点 + 同一帧里把它绑给对话」保存完会显示成
      // 「不使用」，而盘上已经绑好了。
      setLanes((prev) => {
        if (!prev) return prev;
        const next = { ...prev };
        for (const lane of LANES) {
          const bound = (cards ?? []).find((card) => card.id === prev[lane.id].endpointId);
          if (!bound) continue;
          const saved = fresh.find((card) => trimUrl(card.base_url) === trimUrl(bound.base_url));
          if (saved) next[lane.id] = { ...next[lane.id], endpointId: saved.id };
        }
        return next;
      });
      onSaved();
      toast.success("连接配置已保存。");
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const addressMissing = (cards ?? []).some((card) => trimUrl(card.base_url) === "");
  const modelMissing = (cards ?? []).length > 0 && !!lanes &&
    LANES.some((lane) => {
      const draft = lanes[lane.id];
      if (draft.endpointId === "" || draft.model.trim() !== "") return false;
      const bound = (cards ?? []).find((card) => card.id === draft.endpointId);
      return laneNeedsModel(lane.id, bound?.kind);
    });
  const timeoutBad = !!lanes && LANES.some((lane) => timeoutInvalid(lanes[lane.id].timeout));
  const chatSamplingBad = samplingInvalid(chatOptions);
  const laneSamplingBad = !!lanes && LANES.some((lane) => lane.sampling && samplingInvalid(lanes[lane.id].sampling));
  const invalid = addressMissing || modelMissing || timeoutBad || chatSamplingBad || laneSamplingBad;

  return (
    <section data-slot="settings-connections" className="space-y-5">
      {/* UI 第二守则 #3：弹窗内不弹窗——长任务用内联进度条。 */}
      <WaitInline open={probeCall !== null} label="正在获取模型列表" onCancel={cancelProbe} />
      {confirmDialog}
      <div className="flex items-start justify-between gap-3">
        <h3 className="text-sm font-medium">端点</h3>
        <Button type="button" size="sm" variant="outline" onClick={addCard}>
          新建端点
        </Button>
      </div>

      {cards === null ? (
        // UI 第二守则 #10：骨架与真实结构一致——折叠端点卡的摘要行。
        <div className="space-y-2" aria-busy="true" data-testid="settings-loading-skeleton">
          {[0, 1].map((i) => (
            <div key={i} className="rounded-md border p-2">
              <div className="h-4 w-40 animate-pulse rounded-md bg-muted" />
              <div className="mt-1 h-3 w-56 animate-pulse rounded-md bg-muted" />
            </div>
          ))}
        </div>
      ) : cards.length === 0 ? (
        <p className="text-xs text-muted-foreground" data-testid="endpoints-empty">
          还没有端点。新建端点并填入接口地址后，模型分配出现可选项。
        </p>
      ) : (
        <div className="space-y-3">
          {cards.map((card, index) => {
            const models = card.models;
            const bound = lanes
              ? LANES.filter((lane) => lanes[lane.id].endpointId === card.id).map(
                  (lane) => lane.label,
                )
              : [];
            const keyText = card.clearKey
              ? "保存后清除密钥"
              : card.key_set
                ? "密钥已保存"
                : card.api_key !== ""
                  ? "密钥待保存"
                  : "未设置密钥";
            return (
              <div
                key={card.id}
                data-testid={`endpoint-card-${index}`}
                className="space-y-2 rounded-lg border border-border-hairline p-3"
              >
                {card.expanded ? (
                  <div className="flex items-center justify-between gap-2">
                    <span className="text-caption text-muted-foreground">端点 {index + 1}</span>
                    <Button
                      type="button"
                      size="sm"
                      variant="ghost"
                      aria-label={`收起端点 ${index + 1}`}
                      onClick={() => toggleView(index, { expanded: false })}
                    >
                      收起
                    </Button>
                  </div>
                ) : (
                  /* UI 第二守则 #8：整卡可点展开；「编辑」降级为视觉提示。
                      删除等破坏性动作只在展开态，不受影响。 */
                  <div
                    className="group -m-1 flex cursor-pointer items-start justify-between gap-2 rounded-md p-1 hover:bg-hover-surface"
                    role="button"
                    tabIndex={0}
                    aria-label={`展开端点 ${index + 1}`}
                    onClick={() => toggleView(index, { expanded: true })}
                    onKeyDown={(e) => {
                      if (e.key === "Enter" || e.key === " ") {
                        e.preventDefault();
                        toggleView(index, { expanded: true });
                      }
                    }}
                  >
                    <div className="min-w-0">
                      <p className="truncate text-xs font-medium">
                        {card.name || "未命名端点"}
                        <span className="ml-2 text-micro font-normal text-muted-foreground">
                          {card.base_url || "未填接口地址"}
                        </span>
                      </p>
                      <p className="mt-0.5 text-micro text-muted-foreground">
                        {kindLabel(card.kind)} · {keyText}
                        {bound.length > 0 ? ` · 已绑定：${bound.join("、")}` : " · 未绑定通道"}
                      </p>
                    </div>
                    <span
                      aria-hidden="true"
                      className="shrink-0 text-xs text-muted-foreground underline-offset-2 group-hover:underline"
                    >
                      编辑
                    </span>
                  </div>
                )}

                {card.expanded ? (
                  <>
                    {/* 手机与平板竖屏：名称与类型一行，接口地址独占一行。设置正文在 `sm`
                        时只有三百多像素宽，三项挤一行会把地址框压成一小截，所以到
                        `lg:` 才合成一行。 */}
                    <div className="grid grid-cols-2 items-end gap-2 lg:grid-cols-[10rem_8.5rem_minmax(0,1fr)]">
                      <div className="min-w-0 space-y-1">
                        <Label className="text-micro text-muted-foreground">名称</Label>
                        <Input
                          aria-label={`端点 ${index + 1} 名称`}
                          value={card.name}
                          onChange={(e) => change(index, { name: e.target.value })}
                          placeholder="OpenAI 官方"
                          className="h-8 text-xs"
                        />
                      </div>
                      <div className="min-w-0 space-y-1">
                        <Label className="text-micro text-muted-foreground">类型</Label>
                        <select
                          aria-label={`端点 ${index + 1} 类型`}
                          value={card.kind}
                          onChange={(e) => changeKind(index, e.target.value as EndpointKind)}
                          className="h-8 w-full rounded-md border border-border bg-background px-2 text-xs text-foreground"
                        >
                          {KIND_OPTIONS.map((option) => (
                            <option key={option.value} value={option.value}>
                              {option.label}
                            </option>
                          ))}
                        </select>
                      </div>
                      <div className="col-span-2 min-w-0 space-y-1 lg:col-span-1">
                        <Label className="text-micro text-muted-foreground">接口地址</Label>
                        <Input
                          aria-label={`端点 ${index + 1} 接口地址`}
                          value={card.base_url}
                          onChange={(e) => change(index, { base_url: e.target.value })}
                          placeholder={
                            KIND_OPTIONS.find((option) => option.value === card.kind)?.placeholder ??
                            "https://…/v1"
                          }
                          className="h-8 text-xs"
                        />
                      </div>
                    </div>

                    {/* 密钥框独占一行占满整宽（owner 2026-12-24）：原来和「获取模型
                        列表」「删除端点」挤一行，手机上被压到只剩几个字，敲进去的
                        密钥自己都看不全。按钮与状态挪到下面一行。 */}
                    <div className="space-y-1">
                      <Label className="text-micro text-muted-foreground">密钥</Label>
                      <div className="flex items-center gap-1">
                        <Input
                          aria-label={`端点 ${index + 1} 密钥`}
                          type={card.reveal_key ? "text" : "password"}
                          autoComplete="off"
                          spellCheck={false}
                          value={card.api_key}
                          onChange={(e) =>
                            change(index, { api_key: e.target.value, clearKey: false })
                          }
                          disabled={card.clearKey}
                          placeholder={
                            card.clearKey
                              ? "保存后清除"
                              : card.key_set
                                ? "已保存密钥，留空表示不改"
                                : "本地服务可留空"
                          }
                          className="h-8 min-w-0 flex-1 text-xs"
                        />
                        {card.api_key !== "" ? (
                          <Button
                            type="button"
                            size="sm"
                            variant="ghost"
                            className="size-8 shrink-0 p-0"
                            aria-label={`${card.reveal_key ? "隐藏" : "显示"}端点 ${index + 1} 密钥`}
                            onClick={() => toggleView(index, { reveal_key: !card.reveal_key })}
                          >
                            {card.reveal_key ? (
                              <EyeOff className="size-3.5" />
                            ) : (
                              <Eye className="size-3.5" />
                            )}
                          </Button>
                        ) : null}
                      </div>
                    </div>

                    <div className="flex flex-wrap items-center gap-x-3 gap-y-2">
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        onClick={() => void probe(index)}
                        disabled={card.probe.kind === "running"}
                      >
                        {card.probe.kind === "running" ? "获取中…" : "获取模型列表"}
                      </Button>
                      <Button
                        type="button"
                        size="sm"
                        variant="ghost"
                        onClick={() => void askRemoveCard(index)}
                      >
                        删除端点
                      </Button>
                      {card.key_set || card.api_key !== "" || card.clearKey ? (
                        <label className="flex shrink-0 items-center gap-1.5 text-caption text-muted-foreground">
                          <input
                            type="checkbox"
                            aria-label={`端点 ${index + 1} 清除密钥`}
                            checked={card.clearKey}
                            onChange={(e) => change(index, { clearKey: e.target.checked })}
                            className="size-3 accent-primary"
                          />
                          清除已保存的密钥
                        </label>
                      ) : null}
                      <p className="ml-auto text-caption text-muted-foreground" role="status">
                        {probeSummary(card)}
                      </p>
                    </div>

                    {/* 网关动辄上百个模型，默认收起；选模型用「模型分配」里的选择器。 */}
                    {models.length > 0 ? (
                      <details className="text-caption text-muted-foreground">
                        <summary className="cursor-pointer select-none">查看全部 {models.length} 个模型</summary>
                        <p className="mt-1 break-words">{models.join("、")}</p>
                      </details>
                    ) : null}
                  </>
                ) : null}
              </div>
            );
          })}
        </div>
      )}

      {lanes === null ? null : (
        <div className="space-y-2">
          <div>
            <h3 className="text-sm font-medium">模型分配</h3>
            <p className="mt-1 text-caption text-muted-foreground">
              每一路绑定一条端点与一个模型，未绑定的一路不启用；立绘一路未绑定时不生成立绘，文字照常。
            </p>
          </div>
        </div>
      )}

      {lanes === null ? null : (
        <div className="space-y-2">
          {LANES.map((lane) => {
              const draft = lanes[lane.id];
              const usable = (cards ?? []).filter((card) => laneAccepts(lane.id, card.kind));
              // 手机竖屏放不下一行五格：端点被截成半个字、模型名缩成小方块。
              // 窄屏改成「路名独占一行做标题，字段两两一行」；`sm:` 起恢复单行网格。
              // 真机 2026-12-30：「试一下」独占一行不像样，按钮挪进路名那一行，
              // 字段网格去掉路名占的那列，端点/模型拿回完整宽度。
              const rowClass = lane.thinking
                ? "grid grid-cols-2 items-end gap-2 sm:grid-cols-[minmax(0,1fr)_72px_84px]"
                : "grid grid-cols-2 items-end gap-2 sm:grid-cols-[minmax(0,1fr)_72px]";
              return (
                <div key={lane.id} className="space-y-2 rounded-lg border border-border-hairline p-3">
                  <div className="flex flex-wrap items-center gap-x-3 gap-y-1">
                    <span className="text-xs text-muted-foreground">{lane.label}</span>
                    {lane.id === "tts" ? (
                      <Input
                        aria-label="测试用的声音"
                        value={probeVoice}
                        onChange={(e) => setProbeVoice(e.target.value)}
                        placeholder="声音名，默认 alloy"
                        className="h-7 w-40 text-xs"
                      />
                    ) : null}
                    {probes[lane.id] ? (
                      <span
                        role="status"
                        data-testid={`routing-${lane.id}-try-result`}
                        className={`min-w-0 flex-1 basis-48 break-all text-caption ${
                          probes[lane.id]?.ok ? "text-muted-foreground" : "text-destructive"
                        }`}
                      >
                        {probes[lane.id]?.text}
                      </span>
                    ) : null}
                    {lane.id !== "portrait" ? (
                      <Button
                        type="button"
                        size="sm"
                        variant="outline"
                        className="ml-auto h-7 px-2 text-xs"
                        data-testid={`routing-${lane.id}-try`}
                        disabled={dirty || probes[lane.id]?.busy || !draft.endpointId}
                        title={dirty ? "先保存连接配置再测试" : !draft.endpointId ? "这一路还没有绑端点" : undefined}
                        onClick={() => void runProbe(lane.id)}
                      >
                        测试连接
                      </Button>
                    ) : null}
                  </div>
                <div className={rowClass}>
                  <div className="col-span-2 min-w-0 space-y-1 sm:col-span-1">
                    <Label className="whitespace-nowrap text-micro text-muted-foreground">
                      端点/模型
                    </Label>
                    <LaneModelPicker
                      label={lane.label}
                      cards={usable}
                      endpointId={draft.endpointId}
                      model={draft.model}
                      decisionMode={lane.id === "director" && directorKind === "decision"}
                      // 立绘绑 ComfyUI/SD 端点时模型可空：列表里给「先绑端点」的入口。
                      modelOptional={lane.id === "portrait" || lane.id === "tts"}
                      onPick={(endpointId, model) => changeLane(lane.id, { endpointId, model })}
                    />
                  </div>
                  <div className="min-w-0 space-y-1">
                    <Label className="whitespace-nowrap text-micro text-muted-foreground">超时（秒）</Label>
                    <Input
                      aria-label={`${lane.label}超时`}
                      value={draft.timeout}
                      onChange={(e) => changeLane(lane.id, { timeout: e.target.value })}
                      inputMode="numeric"
                      placeholder="默认"
                      className="h-8 text-xs"
                    />
                  </div>
                  {lane.sampling ? (
                    <div className="col-span-2 grid grid-cols-3 gap-2 sm:col-span-1">
                      {([["temperature","温度"], ["top_p","Top P"], ["max_tokens","最大输出"]] as const).map(([key,label]) => (
                        <div key={key} className="min-w-0 space-y-1">
                          <Label className="whitespace-nowrap text-micro text-muted-foreground">{label}</Label>
                          <Input
                            aria-label={`${lane.label}${label}`}
                            value={draft.sampling[key]}
                            onChange={(e) => changeLane(lane.id, { sampling: { ...draft.sampling, [key]: e.target.value } })}
                            inputMode="decimal"
                            placeholder="默认"
                            className="h-8 min-w-0 text-xs"
                          />
                        </div>
                      ))}
                    </div>
                  ) : null}
                  {lane.thinking ? (
                    <div className="min-w-0 space-y-1">
                      <Label htmlFor={`routing-${lane.id}-thinking`} className="whitespace-nowrap text-micro text-muted-foreground">
                        {lane.thinking}
                      </Label>
                      <input
                        id={`routing-${lane.id}-thinking`}
                        type="checkbox"
                        checked={lane.id === "card" ? thinking.card : thinking.chat}
                        onChange={(e) => {
                          const on = e.target.checked;
                          setThinking((prev) => (lane.id === "card" ? { ...prev, card: on } : { ...prev, chat: on }));
                          setDirty(true);
                        }}
                        className="h-8 w-4 accent-primary"
                      />
                    </div>
                  ) : null}
                  {lane.id === "director" ? (
                    <div className="col-span-2 flex flex-wrap items-center gap-2 sm:col-span-full">
                      <Label htmlFor="routing-director-kind" className="whitespace-nowrap text-micro text-muted-foreground">
                        导演用
                      </Label>
                      <select
                        id="routing-director-kind"
                        data-testid="routing-director-kind"
                        className="cm-form-input h-8 w-auto text-xs"
                        value={directorKind}
                        onChange={(e) => void changeDirectorKind(e.target.value)}
                      >
                        <option value="chat">对话模型</option>
                        <option value="decision">决策模型</option>
                      </select>
                      <span className="text-caption text-muted-foreground">
                        {directorKind === "decision"
                          ? "只答固定题目、给出概率，响应快；端点与密钥沿用这一路，OpenRouter 自动换成决策接口地址。"
                          : "按提示词判断谁接话。"}
                      </span>
                    </div>
                  ) : null}
                  {lane.id === "chat" ? (
                    // 对话的流式与采样参数放在「对话」这一路里，和其他几路的采样同处一格。
                    <div className="col-span-2 space-y-2 sm:col-span-full">
                      <label className="flex items-center gap-2 text-xs">
                        <input type="checkbox" aria-label="对话流式输出" checked={chatOptions.streaming}
                          onChange={(e) => { setChatOptions((p) => ({ ...p, streaming: e.target.checked })); setDirty(true); }}
                          className="size-3.5 accent-primary" />
                        <span>流式输出</span>
                        <span className="text-caption text-muted-foreground">边生成边显示；不支持时退回完整回复</span>
                      </label>
                      <div className="grid grid-cols-3 gap-2 sm:max-w-sm">
                        {([["conversationTemperature", "temperature", "温度"], ["conversationTopP", "top_p", "Top P"], ["conversationMaxTokens", "max_tokens", "最大输出"]] as const).map(([id, key, label]) => (
                          <div key={id} className="min-w-0 space-y-1">
                            <Label htmlFor={id} className="whitespace-nowrap text-micro text-muted-foreground">{label}</Label>
                            <Input id={id} aria-label={`对话${label}`} inputMode="decimal" placeholder="默认" value={chatOptions[key]}
                              onChange={(e) => { setChatOptions((p) => ({ ...p, [key]: e.target.value })); setDirty(true); }} className="h-8 min-w-0 text-xs" />
                          </div>
                        ))}
                      </div>
                    </div>
                  ) : null}
                </div>
                </div>
              );
            })}
          <p className="text-caption text-muted-foreground">采样与超时留空就不发送，用服务商默认；思考开关开启时由服务端决定。</p>
        </div>
      )}

      {addressMissing ? (
        <p role="alert" className="text-xs text-destructive">
          有端点未填接口地址。
        </p>
      ) : null}
      {modelMissing ? (
        <p role="alert" className="text-xs text-destructive">
          有一路已绑定端点但未填模型名。
        </p>
      ) : null}
      {timeoutBad ? (
        <p role="alert" className="text-xs text-destructive">
          超时须为正整数（秒）。
        </p>
      ) : null}
      {laneSamplingBad ? (
        <p role="alert" className="text-xs text-destructive">
          各通道温度须在 0–2，Top P 须在 0–1，最大输出须为正整数；留空表示不发送。
        </p>
      ) : null}
      {chatSamplingBad ? (
        <p role="alert" className="text-xs text-destructive">
          温度须在 0–2，Top P 须在 0–1，最大输出须为正整数；留空表示不发送。
        </p>
      ) : null}
      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}

      <div className="flex items-center gap-3">
        <Button
          type="button"
          size="sm"
          onClick={() => void save()}
          disabled={!dirty || saving || invalid || cards === null}
        >
          {saving ? "保存中…" : "保存连接配置"}
        </Button>
        <span className="text-caption text-muted-foreground">{APPLIES_NEXT_HINT}</span>
      </div>
    </section>
  );
}

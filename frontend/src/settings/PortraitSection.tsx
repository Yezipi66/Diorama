import { useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import {
  listEndpoints,
  probeEndpointModels,
  saveLlmRouting,
  saveSettings,
  type AppSettingsDto,
  type EndpointCardDto,
  cancelLlmCall,
  isCancelled,
  newCallId,
} from "../api";
import { WaitInline } from "../components/wait/WaitInline";
import {
  LANES,
  LaneModelPicker,
  kindLabel,
  laneAccepts,
  laneFrom,
  laneNeedsModel,
  parseTimeout,
  timeoutInvalid,
  type LaneDraft,
} from "./EndpointsSection";
import { SkeletonBar } from "../components/skeleton/Skeleton";

/**
 * 「角色与立绘」页的正文：角色卡生成开关 + 立绘一路。
 *
 * # 为什么立绘一路在这里也能改
 *
 * 立绘只为生成角色卡服务，配它的人是在想「生成的角色要不要带图、用哪台服务
 * 画」，而不是在排五路文字模型。所以这一路的端点、模型、超时与 ComfyUI 工作流
 * 文件放在同一张表里，和角色卡开关一起保存；「连接与模型」的模型分配里同样
 * 列着立绘一路，两边改的是同一份配置。
 *
 * # 两条保存路径，一个按钮
 *
 * 开关与工作流文件走 `saveSettings` 的整包回传；立绘一路走 `saveLlmRouting`，
 * 只交这一路（后端不碰没交的路，对话思考开关也不交）。先存设置再存绑定：
 * 整包回传带着读到的旧立绘地址，后存的绑定才是最终值。
 *
 * # 端点在哪里建
 *
 * 端点（地址、类型、密钥）仍在「连接与模型」里新建与编辑。这里只选一条，
 * 交回去的端点清单就是读到的那份，密钥交空串表示不改。
 */

const PORTRAIT_LANE = LANES.find((lane) => lane.id === "portrait")!;

type ProbeState =
  | { kind: "idle" }
  | { kind: "running" }
  | { kind: "done"; message: string };

const MODEL_PLACEHOLDER: Record<string, string> = {
  openai: "例如：gpt-image-1",
  comfyui: "checkpoint 文件名，可留空",
  sdwebui: "checkpoint 名称，留空时用已加载的模型",
};

export interface PortraitSectionProps {
  settings: AppSettingsDto | null;
  onSaved: () => void;
  /** 跳到「连接与模型」并定位端点清单。 */
  onManageEndpoints: () => void;
}

export function PortraitSection({ settings, onSaved, onManageEndpoints }: PortraitSectionProps) {
  const [cards, setCards] = useState<EndpointCardDto[] | null>(null);
  const [enabledDraft, setEnabledDraft] = useState<boolean | null>(null);
  const [workflowDraft, setWorkflowDraft] = useState<string | null>(null);
  const [laneDraft, setLaneDraft] = useState<LaneDraft | null>(null);
  /** 本页探测过模型清单的端点：保存时连同清单一起交，作为缓存。 */
  const [probedIds, setProbedIds] = useState<string[]>([]);
  const [probe, setProbe] = useState<ProbeState>({ kind: "idle" });
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  /** 进行中的「获取模型列表」调用；取消时清空，迟到的结果据此丢弃。 */
  const probeCallRef = useRef<string | null>(null);
  const dirtyRef = useRef(false);

  // 端点清单跟着设置的每次重读一起重读：「连接与模型」里新建或改了端点，
  // 回到这一页时下拉框要看得见。有未保存的编辑时不重读，免得清单在手下变动。
  useEffect(() => {
    if (!settings || dirtyRef.current) return;
    let cancelled = false;
    void (async () => {
      try {
        const list = await listEndpoints();
        if (!cancelled) setCards(list);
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
  }, [settings]);

  if (!settings) {
    return (
      <section data-slot="settings-card" className="grid gap-3" aria-busy="true" data-testid="settings-loading-skeleton">
        <h3 className="font-serif text-sm font-semibold">角色卡生成</h3>
        {[0, 1].map((i) => (
          <div key={i} className="grid gap-1.5">
            <SkeletonBar className="h-4 w-20" />
            <SkeletonBar className="h-9 w-full" />
          </div>
        ))}
      </section>
    );
  }

  const usable = (cards ?? []).filter((card) => laneAccepts("portrait", card.kind));
  const saved = laneFrom(PORTRAIT_LANE, settings, usable);
  const lane = laneDraft ?? saved;
  const bound = usable.find((card) => card.id === lane.endpointId);
  const kind = bound?.kind ?? "openai";

  const enabled = enabledDraft ?? settings.card_tool_enabled;
  const workflow = workflowDraft ?? settings.portrait_workflow;
  const settingsDirty =
    (enabledDraft !== null && enabledDraft !== settings.card_tool_enabled) ||
    (workflowDraft !== null && workflowDraft !== settings.portrait_workflow);
  const laneDirty =
    probedIds.length > 0 ||
    lane.endpointId !== saved.endpointId ||
    lane.model.trim() !== saved.model.trim() ||
    lane.timeout.trim() !== saved.timeout.trim();
  const dirty = settingsDirty || laneDirty;
  dirtyRef.current = dirty;

  const modelMissing =
    !!bound && lane.model.trim() === "" && laneNeedsModel("portrait", bound.kind);
  const timeoutBad = timeoutInvalid(lane.timeout);
  const invalid = modelMissing || timeoutBad || cards === null;

  const changeLane = (patch: Partial<LaneDraft>) => setLaneDraft({ ...lane, ...patch });

  const runProbe = async () => {
    if (!bound) return;
    setProbe({ kind: "running" });
    const callId = newCallId();
    probeCallRef.current = callId;
    try {
      const models = await probeEndpointModels(bound.base_url, bound.id, "", bound.kind ?? "openai", callId);
      if (probeCallRef.current !== callId) return;
      setCards((prev) =>
        (prev ?? []).map((card) => (card.id === bound.id ? { ...card, models } : card)),
      );
      setProbedIds((prev) => (prev.includes(bound.id) ? prev : [...prev, bound.id]));
      setProbe({
        kind: "done",
        message:
          models.length > 0
            ? `${models.length} 个模型。`
            : "该服务没有提供模型列表，模型名可直接填写。",
      });
    } catch (e) {
      if (probeCallRef.current !== callId || isCancelled(e)) return;
      setProbe({ kind: "done", message: String(e) });
    } finally {
      if (probeCallRef.current === callId) probeCallRef.current = null;
    }
  };

  /** 等待弹窗的「取消」：作废这次获取。 */
  const cancelProbe = () => {
    const callId = probeCallRef.current;
    probeCallRef.current = null;
    setProbe({ kind: "idle" });
    if (callId) void cancelLlmCall(callId).catch(() => {});
  };

  const save = async () => {
    setSaving(true);
    setError(null);
    try {
      if (settingsDirty) {
        await saveSettings({
          ...settings,
          card_tool_enabled: enabled,
          portrait_workflow: workflow,
        });
      }
      if (laneDirty && cards) {
        await saveLlmRouting({
          endpoints: cards.map((card) => ({
            id: card.id,
            name: card.name,
            base_url: card.base_url,
            // 空串 = 不改已保存的密钥。
            api_key: "",
            models: card.models,
            kind: card.kind ?? "openai",
          })),
          lanes: [
            {
              lane: "portrait",
              endpoint_id: lane.endpointId,
              model: lane.endpointId === "" ? "" : lane.model.trim(),
              timeout_secs: parseTimeout(lane.timeout),
            },
          ],
          clear_keys: [],
        });
      }
      setEnabledDraft(null);
      setWorkflowDraft(null);
      setLaneDraft(null);
      setProbedIds([]);
      dirtyRef.current = false;
      onSaved();
      toast.success("角色与立绘设置已保存。");
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  return (
    <div className="space-y-5">
      {/* UI 第二守则 #3：弹窗内不弹窗。 */}
      <WaitInline open={probe.kind === "running"} label="正在获取模型列表" onCancel={cancelProbe} />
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
      </section>

      <section data-slot="settings-portrait" className="grid gap-3 border-t border-border-hairline pt-5">
        <div>
          <h3 className="font-serif text-sm font-semibold">立绘</h3>
          <p className="mt-1 text-xs text-muted-foreground">
            生成角色卡时按外貌描述生成一张立绘。立绘端点支持 OpenAI 兼容图像接口、ComfyUI 与 SD WebUI；未绑定端点时不生成立绘，角色卡文字照常生成。
          </p>
        </div>

        {/* 手机竖屏：三项各占一行。`md:` 起三项一行（`sm` 时正文只有三百多像素，
            端点名会被截断）。 */}
        <div className="grid grid-cols-1 items-end gap-2 md:grid-cols-[minmax(0,1fr)_minmax(0,1fr)_88px]">
          <div className="min-w-0 space-y-1">
            <Label htmlFor="portrait-lane-endpoint" className="text-xs">
              端点
            </Label>
            <select
              id="portrait-lane-endpoint"
              data-testid="field-portrait-endpoint"
              aria-label="立绘服务端点"
              value={lane.endpointId}
              onChange={(e) => {
                // 换端点时清空模型：上一台服务的模型名在新服务里没有意义。
                changeLane({ endpointId: e.target.value, model: "" });
                setProbe({ kind: "idle" });
              }}
              disabled={cards === null}
              className="h-9 w-full rounded-md border border-border bg-background px-2 text-sm text-foreground"
            >
              <option value="">不使用</option>
              {usable.map((card) => (
                <option key={card.id} value={card.id}>
                  {`${card.name || card.base_url || "未命名端点"}（${kindLabel(card.kind)}）`}
                </option>
              ))}
            </select>
          </div>
          <div className="min-w-0 space-y-1">
            <Label htmlFor="portrait-lane-model" className="text-xs">
              模型
            </Label>
            <div className="flex items-center gap-1">
              <Input
                id="portrait-lane-model"
                data-testid="field-portrait-model"
                aria-label="立绘服务模型"
                value={lane.model}
                onChange={(e) => changeLane({ model: e.target.value })}
                disabled={!bound}
                placeholder={bound ? MODEL_PLACEHOLDER[kind] : "未绑定端点"}
                autoCapitalize="none"
                autoCorrect="off"
                spellCheck={false}
                className="min-w-0"
              />
              <LaneModelPicker
                label="立绘服务"
                compact
                cards={(bound ? [bound] : usable).map((card) => ({
                  ...card,
                  kind: card.kind ?? "openai",
                }))}
                endpointId={lane.endpointId}
                model={lane.model}
                onPick={(endpointId, model) => changeLane({ endpointId, model })}
              />
            </div>
          </div>
          <div className="min-w-0 space-y-1">
            <Label htmlFor="portrait-lane-timeout" className="text-xs">
              超时（秒）
            </Label>
            <Input
              id="portrait-lane-timeout"
              data-testid="field-portrait-timeout"
              aria-label="立绘服务超时"
              value={lane.timeout}
              onChange={(e) => changeLane({ timeout: e.target.value })}
              inputMode="numeric"
              placeholder="默认 120"
            />
          </div>
        </div>

        <div className="flex flex-wrap items-center gap-2">
          <Button
            type="button"
            size="sm"
            variant="outline"
            onClick={() => void runProbe()}
            disabled={!bound || probe.kind === "running"}
          >
            {probe.kind === "running" ? "获取中…" : "获取立绘模型列表"}
          </Button>
          <Button type="button" size="sm" variant="ghost" onClick={onManageEndpoints}>
            在「连接与模型」里管理端点
          </Button>
        </div>
        {probe.kind === "done" ? (
          <p className="text-caption text-muted-foreground" role="status">
            {probe.message}
          </p>
        ) : null}
        {cards !== null && usable.length === 0 ? (
          <p className="text-caption text-muted-foreground" data-testid="portrait-no-endpoints">
            还没有端点。在「连接与模型」里新建端点并选择类型后，此处出现可选项。
          </p>
        ) : null}

        {kind === "comfyui" && bound ? (
          <div className="grid gap-1.5">
            <Label htmlFor="portrait-workflow" className="text-xs">
              ComfyUI 工作流文件
            </Label>
            <Input
              id="portrait-workflow"
              data-testid="field-portrait-workflow"
              value={workflow}
              onChange={(event) => setWorkflowDraft(event.target.value)}
              placeholder="例如：/path/to/workflow.json"
            />
            <p className="text-caption text-muted-foreground">
              留空表示使用内置工作流。工作流中可写占位符，例如 {"{{prompt}}"}、{"{{seed}}"}、{"{{ckpt_name}}"}。
            </p>
          </div>
        ) : null}
      </section>

      {modelMissing ? (
        <p role="alert" className="text-xs text-destructive">
          OpenAI 兼容图像接口需填写模型名。
        </p>
      ) : null}
      {timeoutBad ? (
        <p role="alert" className="text-xs text-destructive">
          超时须为正整数（秒）。
        </p>
      ) : null}
      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}

      <div className="flex items-center gap-2">
        <Button
          type="button"
          size="sm"
          data-testid="card-settings-save"
          disabled={!dirty || saving || invalid}
          onClick={() => void save()}
        >
          {saving ? "保存中…" : "保存"}
        </Button>
      </div>
    </div>
  );
}

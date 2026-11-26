import { AlertTriangle } from "lucide-react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import type { ApiKeyRole, AppSettingsDto } from "../api";
import { APPLIES_NEXT_HINT } from "./sessionLabels";

/**
 * 设置页第一节：每路 LLM 一份 API 密钥，以及「留空 ≠ 清空」这件事本身。
 *
 * 五路：对话 / 写入 / 导演 / 状态 / 角色卡。角色卡那一路是后加的，用来说明
 * 「一个角色一份密钥」不是四条固定槽位，而是按 `Role::new` 的名字来（后端
 * `keys.toml` 是 `role = "key"` 的映射，加一路不需要改解析器）。
 *
 * # 这一节存在的理由
 *
 * 后端的规则是裁决过的：`get_settings` 出去的永远是**掩码**（`••••••••`），
 * `save_settings` 把「空串」和「掩码」都读成**保持原值**
 * （`resolve_submitted_key`）。这条规则对了也不报错 —— 它错了会把真实密钥
 * 发到界面上，或者一次「保存」就把所有人的密钥写没。所以这一节把三件事
 * 说清楚，并且各自给出明确的控件：
 *
 * 1. **留空 = 保持原值不变**（不是清空）—— 写在四个输入框上方。
 * 2. **当前是否已设置** —— 后端的 `*_key_set` 四个布尔值，显示成「已设置 /
 *    未设置」。界面不去解析掩码判断「配没配」。
 * 3. **想清空 → 「清除」按钮** —— 一个独立的、要确认的删除动作（
 *    `clear_api_key`）。**不让空输入框兼任「清空」**：那正是这个规格要消除的
 *    歧义 —— 一个空框既可能表示「这次不改」也可能表示「删掉它」，而这两件事
 *    的后果完全不同（一个留着密钥，一个下次开局就没密钥了）。
 */

export const KEY_ROLES: readonly {
  role: ApiKeyRole;
  label: string;
  /** 后端 `AppSettings` 里的密钥字段名。 */
  valueField:
    | "chat_api_key"
    | "write_api_key"
    | "director_api_key"
    | "state_api_key"
    | "card_api_key";
  /** 后端 `AppSettings` 里「配好了没有」的布尔字段名。 */
  setField:
    | "chat_key_set"
    | "write_key_set"
    | "director_key_set"
    | "state_key_set"
    | "card_key_set";
  /** 这一路写在 `keys.toml` / 环境变量里的名字。 */
  envName: string;
}[] = [
  {
    role: "chat",
    label: "对话",
    valueField: "chat_api_key",
    setField: "chat_key_set",
    envName: "DIORAMA_KEY_CHAT",
  },
  {
    role: "write",
    label: "写入",
    valueField: "write_api_key",
    setField: "write_key_set",
    envName: "DIORAMA_KEY_WRITE",
  },
  {
    role: "director",
    label: "导演",
    valueField: "director_api_key",
    setField: "director_key_set",
    envName: "DIORAMA_KEY_DIRECTOR",
  },
  {
    role: "state",
    label: "状态",
    valueField: "state_api_key",
    setField: "state_key_set",
    envName: "DIORAMA_KEY_STATE",
  },
  {
    role: "card",
    label: "角色卡",
    valueField: "card_api_key",
    setField: "card_key_set",
    envName: "DIORAMA_KEY_CARD",
  },
];

export interface KeySectionProps {
  /** 配置根的真实路径；null = 还没取到，此时不显示具体路径。 */
  configDir?: string | null;
  /** `get_settings` 的结果；null = 还没读到（表单先空着，不清空任何东西）。 */
  settings: AppSettingsDto | null;
  /** 每路输入框里正在显示的值（读到设置时初始化成掩码或空串）。 */
  drafts: Record<ApiKeyRole, string>;
  onDraft: (role: ApiKeyRole, value: string) => void;
  /** 用户点了某一路的「清除」—— 由外层去确认后调 `clear_api_key`。 */
  onClearRequest: (role: ApiKeyRole) => void;
  /** 「保存密钥」。 */
  onSave: () => void;
  saving: boolean;
  /** 保存失败的原因（原样显示，不改写成「操作失败」这种没信息的话）。 */
  error: string | null;
}

export function KeySection({
  configDir,
  settings,
  drafts,
  onDraft,
  onClearRequest,
  onSave,
  saving,
  error,
}: KeySectionProps) {
  return (
    <section aria-labelledby="keys-heading" className="grid gap-3">
      <h3 id="keys-heading" className="font-serif text-sm font-semibold">
        API 密钥
      </h3>

      <p className="text-xs leading-relaxed text-muted-foreground">
        <strong className="text-foreground">输入框留空时点「保存密钥」，原有密钥保持不变。</strong>
        框里的圆点只是遮挡显示，不是真实密钥。要删除密钥，用右侧的「清除」；确认后即删除，之后需要重新填写。
      </p>
      <p className="text-[11px] text-muted-foreground">
        密钥保存在{configDir ? <code>{configDir}/keys.toml</code> : "本机配置目录"}，仅当前用户可读。
      </p>
      <p className="text-xs text-foreground">
        保存或清除的结果{APPLIES_NEXT_HINT}，当前对话不受影响。
      </p>

      <ul className="grid gap-4">
        {KEY_ROLES.map(({ role, label, setField, envName }) => {
          const isSet = settings?.[setField] ?? false;
          return (
            <li key={role} className="grid gap-1.5">
              <div className="flex items-center gap-2">
                <Label htmlFor={`key-${role}`} className="text-xs">
                  {label}
                </Label>
                <span
                  data-testid={`key-state-${role}`}
                  className={
                    isSet
                      ? "rounded border px-1.5 py-0.5 text-[10px] text-foreground"
                      : "rounded border border-dashed px-1.5 py-0.5 text-[10px] text-muted-foreground"
                  }
                >
                  {isSet ? "已设置" : "未设置"}
                </span>
                <code className="ml-auto text-[10px] text-muted-foreground">{envName}</code>
              </div>
              <div className="flex items-center gap-2">
                <Input
                  id={`key-${role}`}
                  type="password"
                  autoComplete="off"
                  value={drafts[role]}
                  placeholder={isSet ? "••••••••" : "输入密钥"}
                  onChange={(event) => onDraft(role, event.target.value)}
                  aria-describedby={`key-hint-${role}`}
                />
                <Button
                  type="button"
                  variant="outline"
                  size="sm"
                  disabled={!isSet || saving}
                  onClick={() => onClearRequest(role)}
                >
                  清除
                </Button>
              </div>
              <p id={`key-hint-${role}`} className="text-[11px] text-muted-foreground">
                {isSet
                  ? "已设置。输入框留空时，保存后仍使用此密钥。"
                  : "未设置。填写后点「保存密钥」。"}
              </p>
            </li>
          );
        })}
      </ul>

      {error ? (
        <p
          role="alert"
          className="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive/10 px-3 py-2 text-xs text-destructive"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
          <span>{error}</span>
        </p>
      ) : null}

      <div>
        <Button type="button" size="sm" onClick={onSave} disabled={saving || settings === null}>
          {saving ? "保存中…" : "保存密钥"}
        </Button>
      </div>
    </section>
  );
}

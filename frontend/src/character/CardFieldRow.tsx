/**
 * 一张卡的**一行字段**：标签 + 控件（或只读值）。
 *
 * 这一个是全站唯一的一处实现，角色管理页与「角色卡提案」面板都渲染它。
 * 为什么不各写一份：两处编辑的是同一批字段、同一份校验（`CARD_FIELDS` 的 `write`
 * 与后端的 `set_card_field_value`），如果控件各写一份，就一定会有一处悄悄跟不上
 * ——「管理页能改、预览页改不动」这类毛病都是这么来的。
 *
 * IME：编辑态用**非受控** textarea。webkit2gtk 会在重渲染或受控 value 回写时打断
 * 中文输入法合成，所以合成期间不触发上层 onChange（用 ref 判断，不用 state）。
 * 上层因此看到的仍是「每次按键一次回调」，只是合成中的那几次不发。
 */
import { useLayoutEffect, useRef } from "react";
import { DASH, type CardFieldSpec, type CharacterCardData } from "./types";

/** 随内容行数自动撑高（不再固定 1 行被截断）。 */
function autoGrow(el: HTMLTextAreaElement | null, minRows = 1, maxRows = 12) {
  if (!el) return;
  el.style.height = "auto";
  const lineH = parseFloat(getComputedStyle(el).lineHeight) || 18;
  const pad =
    parseFloat(getComputedStyle(el).paddingTop) +
    parseFloat(getComputedStyle(el).paddingBottom);
  const border =
    parseFloat(getComputedStyle(el).borderTopWidth) +
    parseFloat(getComputedStyle(el).borderBottomWidth);
  const minH = lineH * minRows + pad + border;
  const maxH = lineH * maxRows + pad + border;
  el.style.height = `${Math.min(maxH, Math.max(minH, el.scrollHeight))}px`;
}

export function AutoTextarea(props: React.TextareaHTMLAttributes<HTMLTextAreaElement>) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    autoGrow(ref.current);
  });
  return (
    <textarea
      ref={ref}
      rows={props.rows ?? 1}
      {...props}
      style={{ resize: "vertical", overflow: "hidden", ...props.style }}
    />
  );
}

/**
 * 开场设定的过期策略：三选一，其中一项要再填一个次数。
 *
 * 界面只认点号写法（`manual` / `after_turns:5`），卡里存的是外部标记枚举，
 * 互转在 `types.ts` 的 `readExpiryPolicy` 与后端的 `set_card_field_value`。
 */
export function ExpiryEditor({
  value,
  onChange,
}: {
  value: string;
  onChange: (next: string) => void;
}) {
  const isTurns = value.startsWith("after_turns:");
  const mode = isTurns ? "after_turns" : value;
  const turns = isTurns ? value.slice("after_turns:".length) : "5";
  return (
    <div className="flex items-center gap-1.5 flex-1">
      <select
        value={mode}
        onChange={(e) => {
          const next = e.target.value;
          onChange(next === "after_turns" ? `after_turns:${turns || "5"}` : next);
        }}
        className="cm-input cm-select flex-1"
        style={{ padding: "4px 8px", fontSize: "var(--text-caption)" }}
      >
        <option value="manual">手动（不自动停用）</option>
        <option value="after_turns">指定角色发言次数后停用</option>
        <option value="on_first_relationship_memory">首次关系记忆后停用</option>
      </select>
      {mode === "after_turns" && (
        <input
          type="text"
          inputMode="numeric"
          pattern="[0-9]*"
          value={turns}
          onChange={(e) => onChange(`after_turns:${e.target.value.replace(/[^0-9]/g, "")}`)}
          onBlur={() => {
            // 清空时给个可用默认，别把 `after_turns:`（空数字）写进卡里。
            if (!turns) onChange("after_turns:5");
          }}
          className="cm-input"
          style={{ width: 64, padding: "4px 8px", fontSize: "var(--text-caption)" }}
          title="停用前的角色发言次数"
        />
      )}
    </div>
  );
}

/** 过期策略的读法，与 `ExpiryEditor` 的选项同一套说法。 */
function expiryLabel(value: string): string {
  if (value === "manual") return "手动（不自动停用）";
  if (value === "on_first_relationship_memory") return "首次关系记忆后停用";
  if (value.startsWith("after_turns:")) return `角色发言 ${value.slice("after_turns:".length)} 次后停用`;
  return value;
}

/** 只读时显示给人看的值：闭集字段显示选项名，不显示 `true` / `manual` 这类原值。 */
function displayValue(spec: CardFieldSpec, value: string): string {
  if (spec.path === "cold_start.expiry_policy") return expiryLabel(value);
  const choice = spec.choices?.find((c) => c.value === value);
  if (choice) return choice.label;
  if (value === "true") return "是";
  if (value === "false") return "否";
  return value;
}

/** 多行散文：列表字段本来就 2 行；开场三问与默认情绪是整句，也给 2 行。 */
const MULTILINE_PATHS = new Set([
  "core.core_personality",
  "core.core_principles",
  "core.role_anchors",
  "core.long_term_goals",
]);

export interface CardFieldRowProps {
  spec: CardFieldSpec;
  /** 卡体原值从这里读：变更高亮比的就是「当前输入 vs 卡里现在写的」。 */
  card: CharacterCardData;
  /** 当前输入（编辑态）。没有这一项时按卡体原值显示。 */
  value?: string;
  editing: boolean;
  onChange: (path: string, value: string) => void;
  /** 换一个人 / 换一张卡时重建输入框，别把上一个人的输入留在框里。 */
  keyPrefix: string;
  /** 右侧一句边界说明，和控件同一行、不换行。 */
  rightHint?: string | null;
  /** 标签列宽。管理页 72，提案面板 84。 */
  labelWidth?: number;
  /**
   * 闭集字段选中时的边框色。管理页跟着这个人的主题色走，提案面板没有主题色，
   * 用 `--primary`。
   */
  accentColor?: string | null;
}

export function CardFieldRow({
  spec,
  card,
  value,
  editing,
  onChange,
  keyPrefix,
  rightHint = null,
  labelWidth = 72,
  accentColor = null,
}: CardFieldRowProps) {
  const composingRef = useRef(false);
  const original = spec.read(card);
  const current = editing ? (value ?? original) : original;
  // 直接比输入与卡体原值，不绕 diff state —— 更稳，改过即亮。
  const changed = editing && current !== original;
  // 这一段是多行散文：列表字段本来就 2 行；开场三问与默认情绪是整句，也给 2 行。
  const isList =
    MULTILINE_PATHS.has(spec.path) ||
    spec.path.startsWith("cold_start.") ||
    spec.path.startsWith("adaptive.");

  return (
    <div className="cm-row" style={isList ? { alignItems: "center" } : undefined}>
      <span style={{ fontSize: "var(--text-xs)", color: "var(--muted-foreground)", minWidth: labelWidth }}>
        {spec.label}
      </span>
      {editing ? (
        // 闭集字段用分段按钮（原生 select 的深色箭头在暗色下几乎看不见）。
        spec.choices ? (
          <div className={`flex flex-wrap gap-1${rightHint ? "" : " flex-1"}`}>
            {spec.choices.map((choice) => {
              const active = current === choice.value;
              return (
                <button
                  key={choice.value}
                  onClick={() => onChange(spec.path, choice.value)}
                  className="rounded-md transition-colors"
                  style={{
                    padding: "3px 9px",
                    fontSize: "var(--text-caption)",
                    border: `1px solid ${active ? (accentColor ?? "var(--primary)") : "var(--border)"}`,
                    background: active ? "var(--secondary)" : "transparent",
                    color: active ? "var(--foreground)" : "var(--subtle-foreground)",
                  }}
                >
                  {choice.label}
                </button>
              );
            })}
          </div>
        ) : spec.path === "cold_start.expiry_policy" ? (
          <ExpiryEditor value={current} onChange={(next) => onChange(spec.path, next)} />
        ) : (
          <textarea
            key={`${keyPrefix}:${spec.path}`}
            defaultValue={current}
            onChange={(e) => {
              if (composingRef.current) return;
              onChange(spec.path, e.target.value);
            }}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={(e) => {
              composingRef.current = false;
              onChange(spec.path, e.currentTarget.value);
            }}
            rows={isList ? 2 : 1}
            className={`cm-input flex-1 resize-none${changed ? " is-changed" : ""}`}
            style={{ padding: "5px 8px", fontSize: "var(--text-body)", fontFamily: "var(--font-serif)" }}
          />
        )
      ) : (
        <span
          className={rightHint ? "" : "flex-1"}
          style={{ fontSize: "var(--text-body)", color: "var(--foreground)", fontFamily: "var(--font-serif)" }}
        >
          {displayValue(spec, current) || DASH}
        </span>
      )}
      {rightHint && (
        //  窄屏上一行放不下：允许换行、靠右，不再横着溢出面板。
        <span
          className="min-w-0 text-right"
          style={{
            marginLeft: "auto",
            fontSize: "var(--text-micro)",
            color: "var(--subtle-foreground)",
          }}
        >
          {rightHint}
        </span>
      )}
    </div>
  );
}

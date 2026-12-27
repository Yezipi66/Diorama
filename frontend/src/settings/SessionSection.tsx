import { useState } from "react";
import { Button } from "../components/ui/button";
import { DELETE_MEMORIES_LABEL, SESSION_SECTION_TITLE } from "./sessionLabels";

/**
 * 设置页第三节：删除对话时要不要连该世界的记忆一起删（issue #54）。
 *
 * # 为什么是一个独立小节而不是塞进密钥那一节
 *
 * 它和密钥没有关系，而且它的语义是**数据处置**而不是连接配置 —— 混在一堆
 * 端点/密钥中间，用户读到「删除」两个字时已经在想别的事了。
 *
 * # 为什么改了要单独保存
 *
 * 密钥那一节的保存按钮交回整个 `AppSettings`，但它只覆盖四个密钥字段
 * （见 `SettingsDialog` 的注释）。这个开关不是密钥，所以它有自己的「保存」
 * —— 和 Prompt 模板一样：每种设置有自己的生命周期，塞进别人的按钮里，用户
 * 就分不清「我刚才那一下到底存了什么」。
 *
 * # 开关的当前状态必须能被看见
 *
 * 删世界的确认弹窗会显示这个开关的当前值（「会连记忆一起删」／「只删名字」），
 * 但用户得先在**这里**决定它。两处显示的是同一个后端字段
 * （`DIORAMA_DELETE_MEMORIES_WITH_SESSION`），所以不会各自说各话。
 */
export interface SessionSectionProps {
  /** 当前值。`null` = 还没读到（不给按钮，避免用户按下一个不知道会存什么的键）。 */
  value: boolean | null;
  /** 用户点了保存。 */
  onSave: (next: boolean) => void;
  /** 正在保存。 */
  saving: boolean;
  /** 保存失败的原因。 */
  error?: string | null;
}

export function SessionSection({
  value,
  onSave,
  saving,
  error,
}: SessionSectionProps) {
  // 草稿值和已存值分开：改完没按保存就关掉设置页，盘上不该变。
  const [draft, setDraft] = useState<boolean | null>(null);
  const shown = draft ?? value;
  const dirty = draft !== null && draft !== value;

  return (
    <section data-slot="settings-session" className="space-y-3">
      <div>
        <h3 className="text-sm font-medium">{SESSION_SECTION_TITLE}</h3>
        <p className="mt-1 text-xs text-muted-foreground">
          删除世界时，默认一并清除该世界的记忆。
        </p>
      </div>

      {shown === null ? (
        // UI 第二守则 #10：骨架与真实结构一致——一个带边框的开关行。
        <div
          aria-busy="true"
          data-testid="settings-loading-skeleton"
          className="flex items-center gap-2.5 rounded-md border p-3"
        >
          <div className="size-4 shrink-0 animate-pulse rounded-sm bg-muted" />
          <div className="h-4 w-2/3 animate-pulse rounded-md bg-muted" />
        </div>
      ) : (
        <>
          <label className="flex items-start gap-2.5 rounded-md border p-3">
            <input
              type="checkbox"
              data-slot="delete-memories-switch"
              className="mt-0.5 size-4 shrink-0"
              checked={shown}
              onChange={(e) => setDraft(e.target.checked)}
            />
            <span className="min-w-0">
              <span className="block text-sm">{DELETE_MEMORIES_LABEL}</span>
              <span className="mt-0.5 block text-xs text-muted-foreground">
                {shown
                  ? "删除世界将一并清除该世界的发言记录、角色状态、记忆、修订与待写提案。角色卡不受影响。"
                  : "删除世界仅移除该世界在列表中的条目；发言记录与记忆保留。启用该设置后，删除世界将一并清除记忆。"}
              </span>
            </span>
          </label>

          <div className="flex items-center gap-2">
            <Button
              size="sm"
              disabled={!dirty || saving}
              onClick={() => {
                if (draft !== null) onSave(draft);
              }}
            >
              {saving ? "保存中…" : "保存"}
            </Button>
            {dirty ? (
              <span className="text-xs text-muted-foreground">
                还没保存
              </span>
            ) : null}
          </div>

          {error ? (
            <p className="text-xs text-destructive">{error}</p>
          ) : null}
        </>
      )}
    </section>
  );
}

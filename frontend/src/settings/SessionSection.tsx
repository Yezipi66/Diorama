import { useState } from "react";
import { Button } from "../components/ui/button";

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
        <h3 className="text-sm font-medium">删除对话</h3>
        <p className="mt-1 text-xs text-muted-foreground">
          删掉一个世界时，默认连它记得的东西一起删。
        </p>
      </div>

      {shown === null ? (
        <p className="text-xs text-muted-foreground">正在读取设置…</p>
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
              <span className="block text-sm">
                删除对话时一并删除该世界的记忆
              </span>
              <span className="mt-0.5 block text-xs text-muted-foreground">
                {shown
                  ? "删掉世界时，它会连自己的台词、角色状态、记忆和修订、待写提案一起消失。角色卡不受影响。"
                  : "删掉世界时只摘掉它在列表里的名字；台词和记忆都留着。想彻底清掉请打开这个开关。"}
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
              {saving ? "正在保存…" : "保存"}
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

import { useRef, useState } from "react";
import { ArrowRight, LoaderCircle } from "lucide-react";
import { Button } from "../components/ui/button";
import { Textarea } from "../components/ui/textarea";

/**
 * 输入区：输入框 + 发送按钮。
 *
 * 不做快捷芯片 —— 后端只认斜杠命令，芯片插入的 *动作 / (OOC) / ⟨回忆⟩
 * 这些语法后端不认，插了等于骗用户。OOC 同理，等后端有输入侧语法再说。
 *
 * # 发送按钮的三个状态（#47）
 *
 * 所有者 2026-10-22 原话：「LLM 在回复的时候右边的 → 变成转圈的图标，但是
 * 一旦有输入就立马变成 →（需要和普通的情况换个颜色）」。
 *
 * 于是：
 *
 * | 模型 | 输入框 | 按钮 |
 * |---|---|---|
 * | 空闲 | 有字 | `→`，`text-primary` —— 普通状态 |
 * | 回答中 | 空 | 转圈（`LoaderCircle` + `animate-spin`），灰的，不可点 |
 * | 回答中 | 有字 | `→`，`text-muted-foreground` —— **灰的**，这就是「换个颜色」 |
 *
 * 灰箭头那一格是这套设计的重点：它不是「普通状态的 →」，而是「模型还在忙，
 * 但你可以先把下一句排上」。转圈和灰箭头同色，是因为它们表示同一件事（模型
 * 在忙），一套规则两个形态，比三个互不相干的颜色好记。
 *
 * # 「排上」是排队，不是插队
 *
 * 回答中点下去，那句话会在**整轮结束后**才被回答。这不是前端的选择：后端的
 * `send_message` 只往子进程 stdin 写一行就返回（不等 ack），而 chat 循环一个
 * 回合读一行 —— 所以那句话必然排在这一轮之后。按钮的提示语按这个说法写，
 * 不写成「立即发送」。
 */

export interface ComposerProps {
  onSend: (text: string) => Promise<void>;
  /** 未开局（后端没有对话在跑）时禁用，并说明原因。 */
  disabled?: boolean;
  /** 禁用原因，显示在输入框下方。 */
  disabledReason?: string | null;
  /** 这一回合正在被回答（`chat-busy` 事件，#47）。 */
  generating?: boolean;
}

export function Composer({
  onSend,
  disabled = false,
  disabledReason = null,
  generating = false,
}: ComposerProps) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  const hasText = text.trim().length > 0;
  // 输入框只在「发送中」那一刻锁住，等 ack 回来就解锁 —— 模型回答期间**不
  // 锁**：所有者要的就是「一旦有输入就立马变回 →」，锁住就没有「有输入」
  // 这回事了。
  const canSend = !disabled && !sending && hasText;

  // 模型在忙、输入框是空的 —— 「没东西可发，正在等它写完」。一旦有字就回到
  // 箭头（灰色），因为用户确实有东西要发。
  const showSpinner = generating && !hasText && !sending;
  const busyTint = generating || sending;

  const submit = async () => {
    if (!canSend) return;
    const body = text;
    setText("");
    setSending(true);
    try {
      await onSend(body);
    } finally {
      setSending(false);
      textareaRef.current?.focus();
    }
  };

  return (
    <div className="border-t px-6 py-3.5">
      <div className="max-w-[680px] mx-auto">
        <div className="flex items-end gap-2.5 rounded-lg border bg-muted/30 p-2 pl-3">
          <Textarea
            ref={textareaRef}
            value={text}
            onChange={(e) => setText(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void submit();
              }
            }}
            disabled={disabled || sending}
            placeholder={disabled ? "当前没有进行中的对话" : "输入消息，Enter 发送 · Shift+Enter 换行"}
            rows={1}
            className="flex-1 resize-none border-0 bg-transparent shadow-none focus-visible:ring-0 min-h-6"
          />
          <Button
            size="icon"
            onClick={() => void submit()}
            disabled={!canSend}
            aria-label={showSpinner ? "等待回复" : "发送"}
            // 回答中按下是排队，不是插队 —— 提示语按这个说法写。
            title={generating && hasText ? "排队到这一轮之后发送" : undefined}
          >
            {showSpinner ? (
              <LoaderCircle
                className="h-4 w-4 animate-spin text-muted-foreground"
                data-testid="send-spinner"
              />
            ) : (
              <ArrowRight
                className={`h-4 w-4 ${busyTint ? "text-muted-foreground" : "text-primary-foreground"}`}
                data-testid="send-arrow"
              />
            )}
          </Button>
        </div>
        {disabled && disabledReason ? (
          <p className="text-xs text-destructive mt-1.5">{disabledReason}</p>
        ) : null}
      </div>
    </div>
  );
}

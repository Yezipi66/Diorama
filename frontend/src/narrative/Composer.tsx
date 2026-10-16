import { useRef, useState } from "react";
import { Button } from "../components/ui/button";
import { Textarea } from "../components/ui/textarea";

/**
 * 输入区：输入框 + 发送按钮。
 *
 * 不做快捷芯片 —— 后端只认斜杠命令，芯片插入的 *动作 / (OOC) / ⟨回忆⟩
 * 这些语法后端不认，插了等于骗用户。OOC 同理，等后端有输入侧语法再说。
 */

export interface ComposerProps {
  onSend: (text: string) => Promise<void>;
  /** 未开局（后端没有对话在跑）时禁用，并说明原因。 */
  disabled?: boolean;
  /** 禁用原因，显示在输入框下方。 */
  disabledReason?: string | null;
}

export function Composer({ onSend, disabled = false, disabledReason = null }: ComposerProps) {
  const [text, setText] = useState("");
  const [sending, setSending] = useState(false);
  const textareaRef = useRef<HTMLTextAreaElement>(null);

  const canSend = !disabled && !sending && text.trim().length > 0;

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
          <Button size="icon" onClick={() => void submit()} disabled={!canSend} aria-label="发送">
            <svg viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" className="h-4 w-4">
              <path d="M5 12h14M12 5l7 7-7 7" />
            </svg>
          </Button>
        </div>
        {disabled && disabledReason ? (
          <p className="text-xs text-destructive mt-1.5">{disabledReason}</p>
        ) : null}
      </div>
    </div>
  );
}

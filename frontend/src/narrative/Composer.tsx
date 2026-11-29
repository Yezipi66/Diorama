import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { ArrowRight, LoaderCircle, TerminalSquare } from "lucide-react";
import { Button } from "../components/ui/button";
import { Textarea } from "../components/ui/textarea";
import { listSlashCommands, type SlashCommandMeta } from "../api";
import { isAndroidPlatform } from "../layout/windowApi";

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
  /**
   * IME 组字标志（fcitx5 / ibus 等，Linux + Tauri 走 WebKit2GTK）。
   * 中文输入法确认候选词的那颗 Enter 也会到达 onKeyDown；若不拦住，拼音
   * 半成品会被当成消息发出去，输入框还会被清空。详见 onKeyDown 处的守卫。
   */
  const composingRef = useRef(false);

  // ── slash 命令补全菜单 ────────────────────────────────────────────
  // 读后端单一事实源（dio_app::slash::all()），加新命令前端自动跟上。
  const [commands, setCommands] = useState<SlashCommandMeta[]>([]);
  const [menuOpen, setMenuOpen] = useState(false);
  const menuRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    let cancelled = false;
    listSlashCommands()
      .then((rows) => {
        if (!cancelled) setCommands(rows ?? []);
      })
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);

  // 菜单点开时，点外 / Esc 关闭。
  useEffect(() => {
    if (!menuOpen) return;
    const onDown = (e: MouseEvent) => {
      if (menuRef.current && !menuRef.current.contains(e.target as Node)) {
        setMenuOpen(false);
      }
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") setMenuOpen(false);
    };
    document.addEventListener("mousedown", onDown);
    document.addEventListener("keydown", onKey);
    return () => {
      document.removeEventListener("mousedown", onDown);
      document.removeEventListener("keydown", onKey);
    };
  }, [menuOpen]);

  // 输入行以 `/` 开头时，按前缀过滤匹配的命令（命令字面本身 + 说明）。
  const slashMatches = useMemo(() => {
    const first = text.split(/\s+/)[0] ?? "";
    if (!first.startsWith("/")) return [];
    const prefix = first.toLowerCase();
    return commands.filter(
      (c) => c.command.toLowerCase().startsWith(prefix) || c.summary.includes(first.slice(1)),
    );
  }, [text, commands]);

  const openMenu = useCallback(() => {
    setMenuOpen(true);
  }, []);

  const applyCommand = useCallback(
    (cmd: SlashCommandMeta) => {
      // 把输入行的命令词补成完整命令 + 一个空格（模板占位留在提示里）。
      const rest = text.slice(text.indexOf(" ") + 1) || "";
      const base = cmd.command.endsWith(" ") ? cmd.command : `${cmd.command} `;
      setText(base + rest.trimStart());
      setMenuOpen(false);
      textareaRef.current?.focus();
    },
    [text],
  );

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
      <div className="max-w-[680px] mx-auto relative">
        {/* slash 命令菜单：absolute 浮层，盖在聊天历史上、不占文档流 —— 输入框行黑框纹丝不动 */}
        {menuOpen && slashMatches.length > 0 && (
          <div
            ref={menuRef}
            className="absolute left-0 right-0 bottom-full mb-1.5 max-h-[min(56vh,14rem)] overflow-y-auto rounded-lg border border-border bg-popover shadow-lg"
          >
            <div className="flex items-center gap-1.5 px-3 py-1.5 text-[11px] text-muted-foreground">
              <TerminalSquare className="h-3.5 w-3.5" />
              聊天命令
            </div>
            <ul className="max-h-48 overflow-y-auto px-3 pb-1">
              {slashMatches.map((c) => (
                <li key={c.command}>
                  <button
                    onClick={() => applyCommand(c)}
                    className="flex w-full flex-col gap-0.5 py-1.5 text-left transition-colors hover:bg-accent rounded-md px-1"
                  >
                    <span className="flex items-center gap-2 text-[13px] font-medium">
                      {/* 命令字面用亮色 foreground（深色主题下清晰可读） */}
                      <code className="font-mono text-foreground">{c.command}</code>
                      <span className="text-xs text-muted-foreground">{c.summary}</span>
                    </span>
                    <span className="text-[11px] font-mono text-muted-foreground/70">
                      {c.usage}
                    </span>
                  </button>
                </li>
              ))}
            </ul>
          </div>
        )}
        <div className="flex items-end gap-2.5 rounded-lg border bg-muted/30 p-2 pl-3">
          <Textarea
            ref={textareaRef}
            value={text}
            onChange={(e) => {
              const v = e.target.value;
              setText(v);
              // 输入以 / 开头时自动弹命令菜单；删到不带 / 就收起。
              if (v.split(/\s+/)[0]?.startsWith("/")) openMenu();
              else setMenuOpen(false);
            }}
            onKeyDown={(e) => {
              // ── IME 组字守卫 ──────────────────────────────────────────
              // 中/日/韩输入法在 composition 期间按 Enter 是「确认候选词」，
              // 不是「发送消息」。三个信号都要看，缺一不可：
              //  1. isComposing —— Chromium 上确认候选的那颗 Enter 仍带 true；
              //  2. keyCode === 229 —— WebKit（Tauri Linux 的 WebKit2GTK）会在
              //     React 能观察到 isComposing 之前就发出 229 的 Enter keydown；
              //  3. composingRef —— WebKit/Safari 的事件顺序相反：compositionend
              //     先到，随后的 Enter 已经 isComposing=false。标志延后到下一个
              //     宏任务再清，才能把这颗 Enter 也拦住。
              // 只靠 229 会在部分移动端键盘上误伤普通 Enter，只靠 isComposing
              // 会在 WebKit 上漏；三者组合在两端都安全。
              if (
                e.nativeEvent.isComposing ||
                composingRef.current ||
                e.nativeEvent.keyCode === 229
              ) {
                return;
              }
              if (menuOpen && e.key === "Tab") {
                // Tab 补全首条匹配
                e.preventDefault();
                if (slashMatches.length > 0) applyCommand(slashMatches[0]);
                return;
              }
              if (e.key === "Enter" && !e.shiftKey) {
                e.preventDefault();
                void submit();
              }
            }}
            onCompositionStart={() => {
              composingRef.current = true;
            }}
            onCompositionEnd={() => {
              // compositionend 与「确认候选的 Enter」常排在同一轮事件里；
              // 立刻清标志会让那颗 Enter 漏出去，推迟到下一轮再清。
              window.setTimeout(() => {
                composingRef.current = false;
              }, 0);
            }}
            onBlur={() => {
              // 组字中途失焦（切输入法 / 切窗口）可能收不到 compositionend，
              // 不复位会让之后的 Enter 一直发不出去。
              composingRef.current = false;
            }}
            disabled={disabled || sending}
            placeholder={
              disabled
                ? "还没有进入世界"
                : isAndroidPlatform()
                  ? // 手机键盘没有 Shift，「Shift+Enter 换行」在这里是句假话。
                    "输入消息"
                  : "输入消息，Enter 发送 · Shift+Enter 换行"
            }
            /*
              手机软键盘的回车键画成什么：`send` 让系统把右下角那颗键画成
              发送。不写这一条时安卓给的是「换行」，用户在键盘上找不到发送 ——
              得先收起键盘再去点输入框右边那颗箭头。
            */
            enterKeyHint="send"
            rows={1}
            className="flex-1 resize-none border-0 bg-transparent shadow-none focus-visible:ring-0 min-h-6"
          />
          <Button
            size="icon"
            onClick={() => void submit()}
            disabled={!canSend}
            aria-label={showSpinner ? "等待回复" : "发送"}
            // 回答中按下是排队，不是插队 —— 提示语按这个说法写。
            title={generating && hasText ? "当前回复结束后发送" : undefined}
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

import { useRef } from "react";
import { TerminalSquare } from "lucide-react";
import type { SlashCommandMeta } from "../../api";
import type { Candidate } from "./candidates";
import { groupCommands } from "./slashState";

/**
 * slash 命令浮层：命令菜单 / 参数候选二选一，盖在输入框正上方。
 *
 * 命令菜单两种样子：只输了 `/` 时按模块分段，顶上一行段名标签（五个都是
 * 两三个字，一行放得下，不横向滑动），点标签跳到那一段；再往下敲就收起
 * 标签，跨段平铺过滤，每条右侧小字标所属段。
 */
export function CommandMenu({
  query,
  commands,
  highlight,
  onPick,
}: {
  query: string;
  commands: SlashCommandMeta[];
  highlight: number;
  onPick: (c: SlashCommandMeta) => void;
}) {
  const listRef = useRef<HTMLDivElement>(null);
  const sectionRefs = useRef<Record<string, HTMLDivElement | null>>({});
  const grouped = query === "/";
  const groups = groupCommands(commands);
  let flatIndex = -1;

  const row = (c: SlashCommandMeta, showGroup: boolean) => {
    flatIndex += 1;
    const hi = flatIndex === highlight;
    return (
      <li key={c.command}>
        <button
          type="button"
          data-highlighted={hi || undefined}
          onMouseDown={(e) => e.preventDefault()}
          onClick={() => onPick(c)}
          className={`flex w-full items-baseline gap-2 rounded-md px-1.5 py-1.5 text-left transition-colors hover:bg-accent ${hi ? "bg-accent" : ""}`}
        >
          <code className="min-w-[4.5rem] font-mono text-body font-medium text-foreground">{c.command}</code>
          <span className="truncate text-xs text-muted-foreground">{c.summary}</span>
          {showGroup ? (
            <span className="ml-auto shrink-0 rounded border border-border px-1 text-micro text-muted-foreground">
              {c.group}
            </span>
          ) : null}
        </button>
      </li>
    );
  };

  return (
    <div data-testid="slash-commands">
      {grouped ? (
        <div className="flex gap-1 border-b border-border px-2 pb-1.5 pt-2" role="tablist">
          {groups.map((g) => (
            <button
              key={g.group}
              type="button"
              role="tab"
              onMouseDown={(e) => e.preventDefault()}
              onClick={() => {
                const el = sectionRefs.current[g.group];
                if (el && listRef.current) listRef.current.scrollTop = el.offsetTop - listRef.current.offsetTop;
              }}
              className="flex-1 rounded-full bg-muted px-1 py-1 text-center text-xs text-muted-foreground hover:bg-accent hover:text-foreground"
            >
              {g.group}
            </button>
          ))}
        </div>
      ) : (
        <div className="flex items-center gap-1.5 px-3 pt-1.5 text-caption text-muted-foreground">
          <TerminalSquare className="h-3.5 w-3.5" />
          聊天命令
        </div>
      )}
      <div ref={listRef} className="relative max-h-[min(34dvh,16rem)] overflow-y-auto px-2 pb-1.5">
        {grouped
          ? groups.map((g) => (
              <div key={g.group} ref={(el) => {
                sectionRefs.current[g.group] = el;
              }}>
                <div className="px-1 pb-0.5 pt-2 text-caption text-muted-foreground">{g.group}</div>
                <ul>{g.items.map((c) => row(c, false))}</ul>
              </div>
            ))
          : <ul className="pt-1">{commands.map((c) => row(c, true))}</ul>}
      </div>
    </div>
  );
}

/** 参数候选：顶上一行用法（当前位高亮），下面是候选。 */
export function ArgPicker({
  command,
  index,
  candidates,
  highlight,
  avatars,
  onPick,
}: {
  command: SlashCommandMeta;
  index: number;
  candidates: Candidate[];
  highlight: number;
  avatars?: Record<string, string>;
  onPick: (c: Candidate) => void;
}) {
  let lastSection: string | undefined;
  return (
    <div data-testid="slash-args">
      <div className="flex flex-wrap gap-x-1.5 border-b border-border px-3 py-1.5 font-mono text-xs text-muted-foreground">
        <span>{command.command}</span>
        {command.args.map((a, i) => (
          <span
            key={`${a.name}-${i}`}
            className={i === index ? "rounded bg-muted px-1 text-foreground" : undefined}
          >
            {a.optional ? `[${a.name}]` : `<${a.name}>`}
          </span>
        ))}
      </div>
      {candidates.length > 0 ? (
        <ul className="max-h-[min(34dvh,16rem)] overflow-y-auto px-2 pb-1.5 pt-1">
          {candidates.map((c, i) => {
            const header = c.section && c.section !== lastSection ? c.section : null;
            lastSection = c.section;
            const hi = i === highlight;
            return (
              <li key={c.key}>
                {header ? (
                  <div className="px-1 pb-0.5 pt-1.5 text-caption text-muted-foreground">{header}</div>
                ) : null}
                <button
                  type="button"
                  data-highlighted={hi || undefined}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => onPick(c)}
                  className={`flex w-full items-center gap-2.5 rounded-md px-1.5 py-1.5 text-left transition-colors hover:bg-accent ${hi ? "bg-accent" : ""}`}
                >
                  {c.avatarId ? (
                    avatars?.[c.avatarId] ? (
                      <img src={avatars[c.avatarId]} alt="" className="size-7 shrink-0 rounded-full object-cover" />
                    ) : (
                      <span className="flex size-7 shrink-0 items-center justify-center rounded-full bg-muted text-xs">
                        {c.label.slice(0, 1)}
                      </span>
                    )
                  ) : null}
                  <span className="min-w-0">
                    <span className="block truncate text-body text-foreground">{c.label}</span>
                    {c.sub ? (
                      <span className="block truncate font-mono text-caption text-muted-foreground">{c.sub}</span>
                    ) : null}
                  </span>
                  {c.tag ? <span className="ml-auto shrink-0 text-caption text-muted-foreground">{c.tag}</span> : null}
                </button>
              </li>
            );
          })}
        </ul>
      ) : null}
    </div>
  );
}

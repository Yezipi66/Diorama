import { useState } from "react";
import { AlertTriangle } from "lucide-react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";

/**
 * 设置页第二节：上下文窗口与消息上限。
 *
 * # 为什么这两个数在同一节、共用一个「保存」
 *
 * 它们共同定义**一个**东西：一轮对话最多带多少条记录。窗口单独存没有意义
 * ——用户把窗口从 20 改到 40，期望的是「记得更多」，如果消息上限还留在
 * 200，他得到的是「记得更多但被截断在 200」。分成两个保存按钮，就会出现
 * 「只存了一半」的中间态，而那个中间态看起来完全正常。
 *
 * # 为什么「倍数」是一个单独的框，而不是把 200 写进说明
 *
 * 写死的 200 会随窗口一起失真：窗口改成 40，说明里的 200 就是假标签。倍数
 * 由用户给出，上限由两者相乘算出并**实时显示**在下面一行——算出来的数不会
 * 和控件打架，写死的数会。
 *
 * # 标题叫「上下文窗口」，第一个框叫「窗口长度」
 *
 * 两处都写「上下文窗口」等于同一句话抄两遍：小标题下面第一行再写一遍同样的
 * 四个字，读者要多读一遍才能确认这是同一件事。标题给这件事命名，标签给它的量
 * 与单位（角色轮），换算行再用「窗口 × 倍数」把两个因式的关系摆出来。
 *
 * # 两个零的含义不同，界面必须分开表达
 *
 * - 窗口 `0` 合法：后端读作「不要历史」，是量测「历史到底买到了什么」的对照组。
 * - 倍数 `0` 非法：它会乘出空窗口，而后端遇到 0 会回落到默认值 10 —— 于是框里
 *   写着 0、实际跑的是 10。所以这里**不允许保存 0**，把冲突挡在提交之前。
 *
 * # 说明文字一行一句，不要手工折行
 *
 * JSX 会把段落里的换行与缩进折成一个空格，于是「不决定／发送量」这种句子中间
 * 的折行会在界面上变成「不决定 发送量」。中文里词中间多一个空格，读者会以为
 * 是两个词。所以三段说明都写成整行，折行交给浏览器。
 */
export interface ContextWindowValue {
  /** 每个角色保留的自身发言条数。0 合法，表示不留历史。 */
  window: number;
  /** 一个角色轮最多携带多少条消息。 */
  multiplier: number;
}

export interface ContextSectionProps {
  /** 当前值。`null` = 还没读到（不给保存按钮，避免存下一个不知道是什么的值）。 */
  value: ContextWindowValue | null;
  onSave: (next: ContextWindowValue) => void;
  saving: boolean;
  /** 保存失败的原因（原样显示，不改写成「操作失败」）。 */
  error?: string | null;
}

/** 解析一个不小于 `min` 的整数；不合法返回 `null` 而不是 0，两者要能分开。 */
function wholeNumber(raw: string, min: number): number | null {
  const text = raw.trim();
  if (!/^\d+$/.test(text)) return null;
  const parsed = Number(text);
  return parsed >= min ? parsed : null;
}

export function ContextSection({
  value,
  onSave,
  saving,
  error,
}: ContextSectionProps) {
  // 草稿值与已存值分开：改完没按保存就关掉设置页，盘上不该变。
  const [windowDraft, setWindowDraft] = useState<string | null>(null);
  const [multiplierDraft, setMultiplierDraft] = useState<string | null>(null);

  const windowText = windowDraft ?? (value ? String(value.window) : "");
  const multiplierText =
    multiplierDraft ?? (value ? String(value.multiplier) : "");

  const window = wholeNumber(windowText, 0);
  const multiplier = wholeNumber(multiplierText, 1);
  const next = window !== null && multiplier !== null ? { window, multiplier } : null;
  const dirty =
    next !== null &&
    value !== null &&
    (next.window !== value.window || next.multiplier !== value.multiplier);

  // 哪个框错了就说哪个，不合并成一句「输入有误」。
  const problem =
    windowText.trim() === ""
      ? "窗口须填写数值。"
      : window === null
        ? "窗口须为不小于 0 的整数。"
        : multiplierText.trim() === ""
          ? "倍数须填写数值。"
          : multiplier === null
            ? "倍数须为不小于 1 的整数。"
            : null;

  // 还没读到就不给控件：一个空输入框会被当成「当前值是空的」，
  // 而用户按下保存时交出去的会是一个他自己都没看见过的数。
  if (value === null) {
    // UI 第二守则 #10：骨架与真实结构一致——标题、说明、两个带标签的字段。
    return (
      <section
        aria-labelledby="context-heading"
        className="grid gap-3"
        aria-busy="true"
        data-testid="settings-loading-skeleton"
      >
        <h3 id="context-heading" className="font-serif text-sm font-semibold">
          上下文窗口
        </h3>
        <div className="h-4 w-3/4 animate-pulse rounded-md bg-muted" />
        <div className="grid gap-1.5">
          <div className="h-4 w-20 animate-pulse rounded-md bg-muted" />
          <div className="h-9 w-32 animate-pulse rounded-md bg-muted" />
        </div>
        <div className="grid gap-1.5">
          <div className="h-4 w-20 animate-pulse rounded-md bg-muted" />
          <div className="h-9 w-32 animate-pulse rounded-md bg-muted" />
        </div>
      </section>
    );
  }

  return (
    <section aria-labelledby="context-heading" className="grid gap-3">
      <h3 id="context-heading" className="font-serif text-sm font-semibold">
        上下文窗口
      </h3>

      <p className="text-xs leading-relaxed text-muted-foreground">
        每个角色独立计算，取三段里最短的一段：该角色自身发言所在的用户回合、不少于 10 个用户回合、以及「窗口 × 倍数」条消息。区间内的记录只有该角色当时在场时听得见的才计入。
      </p>

      <ul className="grid gap-4">
        <li className="grid gap-1.5">
          <Label htmlFor="context-window" className="text-xs">
            窗口长度（角色轮）
          </Label>
          <Input
            id="context-window"
            data-testid="context-window-input"
            inputMode="numeric"
            autoComplete="off"
            value={windowText}
            onChange={(event) => setWindowDraft(event.target.value)}
            aria-describedby="context-window-hint"
          />
          <p id="context-window-hint" className="text-caption text-muted-foreground">
            该角色保留的自身发言条数。0 表示不留历史。长期不发言时逐级下降：每静默 20 个用户回合减 1 条，最低 1 条。
          </p>
        </li>

        <li className="grid gap-1.5">
          <Label htmlFor="context-multiplier" className="text-xs">
            消息上限倍数（条／角色轮）
          </Label>
          <Input
            id="context-multiplier"
            data-testid="context-multiplier-input"
            inputMode="numeric"
            autoComplete="off"
            value={multiplierText}
            onChange={(event) => setMultiplierDraft(event.target.value)}
            aria-describedby="context-multiplier-hint"
          />
          <p id="context-multiplier-hint" className="text-caption text-muted-foreground">
            前两个上限按用户回合计算，用户回合本身不决定发送量：20 个用户回合，在用户与一个角色在场时对应 40 条记录，在一个角色回合有 16 条发言时对应 320 条。消息上限倍数决定实际发送量的上限。该值须为不小于 1 的整数；0 不予保存。
          </p>
        </li>
      </ul>

      <p className="text-xs text-muted-foreground" data-testid="context-ceiling">
        {next
          ? `消息上限 ${next.window * next.multiplier} 条（${next.window} × ${next.multiplier}）。`
          : "窗口与倍数都填成整数后，此处显示换算出的消息上限。"}
      </p>

      {problem ? (
        <p
          role="alert"
          className="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive-soft px-3 py-2 text-xs text-destructive"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
          <span>{problem}</span>
        </p>
      ) : null}

      <div className="flex items-center gap-2">
        <Button
          type="button"
          size="sm"
          data-testid="context-save"
          disabled={!dirty || saving || problem !== null}
          onClick={() => {
            if (next !== null) onSave(next);
          }}
        >
          {saving ? "保存中…" : "保存"}
        </Button>
        {dirty && problem === null ? (
          <span className="text-xs text-muted-foreground">还没保存</span>
        ) : null}
      </div>

      {error ? (
        <p
          role="alert"
          className="flex items-start gap-2 rounded-md border border-destructive/40 bg-destructive-soft px-3 py-2 text-xs text-destructive"
        >
          <AlertTriangle className="mt-0.5 size-3.5 shrink-0" />
          <span>{error}</span>
        </p>
      ) : null}
    </section>
  );
}

import { useCallback, useEffect, useState } from "react";
import { LoaderCircle, RefreshCw } from "lucide-react";
import { toast } from "sonner";
import { Button } from "../components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "../components/ui/dialog";
import { Textarea } from "../components/ui/textarea";
import {
  getSettings,
  replaceReplyText,
  replyCandidates,
  type ReplaceReplyReportDto,
} from "../api";

/**
 * 「修改这句台词」：一次给几句候选，挑一句替换掉那一行台词。
 *
 * # 它改的只有文案
 *
 * 轮次、位置、场景、这个角色的发言计数都不动 —— 后端用
 * `replace_turn_text_in_place` 落库，坐标直接沿用原来那一行。这里不做任何
 * 「重跑这一轮」的事：那是 `/retry`，它会把整轮的回复都撤掉重来。
 *
 * # 为什么条数是设置项
 *
 * 因为它是按次收费的：一次要五条 = 一次请求五句。设置页里能改条数，也能关掉
 * 「打开就生成」—— 只想改两个字的人不该为一次模型调用付钱。关掉之后这个面板
 * 只剩一个「生成候选」按钮。
 *
 * # 后台任务
 *
 * 替换之后，依赖这句台词的后台任务里**还没开始的**被取消，已经开始的不动。
 * 结果由后端如实返回，这里按数字说出来 —— 「取消了几个」是用户能核对的，
 * 「已替换」三个字不能。
 */

export interface RetryTarget {
  /** 要改写的那一行。 */
  turnId: string;
  /** 说话人名字，写在标题里。 */
  speaker: string;
  /** 现在这一句。 */
  text: string;
}

export interface RetryPanelProps {
  sessionId: string;
  target: RetryTarget;
  onClose: () => void;
  /** 替换成功之后调用；父层据此重读历史（旧的那一行不再是当前版本）。 */
  onReplaced: (report: ReplaceReplyReportDto) => void;
}

export function RetryPanel({ sessionId, target, onClose, onReplaced }: RetryPanelProps) {
  const [candidates, setCandidates] = useState<string[] | null>(null);
  const [selected, setSelected] = useState<number | null>(null);
  const [custom, setCustom] = useState("");
  const [busy, setBusy] = useState<"idle" | "loading" | "replacing">("idle");
  const [refreshing, setRefreshing] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  const generate = useCallback(
    async (count?: number) => {
      setBusy("loading");
      setError(null);
      try {
        const next = await replyCandidates(sessionId, target.turnId, count);
        setCandidates(next);
        setSelected(next.length > 0 ? 0 : null);
      } catch (e) {
        setError(`生成失败：${String(e)}`);
        setCandidates([]);
      } finally {
        setBusy("idle");
      }
    },
    [sessionId, target.turnId],
  );

  // 打开时按设置决定要不要立刻花钱。设置读不到就当成「不自动生成」：
  // 没读到的默认值不该替用户按下一次付费调用。
  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const settings = await getSettings();
        if (cancelled) return;
        if (settings.reply_autogen && settings.reply_candidates > 0) {
          await generate();
        } else {
          setCandidates([]);
        }
      } catch {
        if (!cancelled) setCandidates([]);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [generate]);

  const refresh = async (index: number) => {
    setRefreshing(index);
    setError(null);
    try {
      // 一次只要一条：刷新是「这一条不满意，换一条」，不是「整组重来」。
      const [one] = await replyCandidates(sessionId, target.turnId, 1);
      if (!one) {
        setError("未取得新的候选。");
        return;
      }
      setCandidates((prev) => {
        const next = [...(prev ?? [])];
        next[index] = one;
        return next;
      });
      setSelected(index);
    } catch (e) {
      setError(`重新生成失败：${String(e)}`);
    } finally {
      setRefreshing(null);
    }
  };

  const apply = async () => {
    const text = custom.trim() !== "" ? custom.trim() : (selected !== null ? candidates?.[selected] : undefined);
    if (!text) {
      setError("尚未选择候选，也没有填写自定义台词。");
      return;
    }
    setBusy("replacing");
    setError(null);
    try {
      const report = await replaceReplyText(sessionId, target.turnId, text);
      onReplaced(report);
      toast.success(describeReport(report));
      onClose();
    } catch (e) {
      setError(`替换失败：${String(e)}`);
    } finally {
      setBusy("idle");
    }
  };

  const canApply =
    busy === "idle" && (custom.trim() !== "" || (selected !== null && Boolean(candidates?.[selected])));

  return (
    <Dialog open onOpenChange={(open) => (!open ? onClose() : undefined)}>
      <DialogContent className="grid max-h-[calc(85dvh-var(--ime-bottom))] grid-rows-[auto_minmax(0,1fr)_auto] sm:max-h-[calc(85dvh-var(--ime-bottom))] sm:max-w-[560px]">
        <DialogHeader>
          <DialogTitle>修改这句台词</DialogTitle>
          <DialogDescription>
            替换「{target.speaker}」的一句台词。发言位置与所属用户回合都不变；依赖该台词、尚未开始的后台任务取消。
          </DialogDescription>
        </DialogHeader>

        <div data-slot="rewrite-body" className="min-h-0 space-y-3 overflow-y-auto pr-1">
          <div>
            <p className="text-[11px] text-muted-foreground">当前台词</p>
            <p className="mt-1 rounded-md border border-border/60 bg-muted/30 px-3 py-2 font-serif text-sm text-muted-foreground">
              {target.text}
            </p>
          </div>

          <div>
            <div className="flex items-center justify-between">
              <p className="text-[11px] text-muted-foreground">候选</p>
              <Button
                type="button"
                size="sm"
                variant="ghost"
                onClick={() => void generate()}
                disabled={busy !== "idle"}
              >
                {busy === "loading" ? (
                  <LoaderCircle className="size-4 animate-spin" />
                ) : (
                  <RefreshCw className="size-4" />
                )}
                生成候选
              </Button>
            </div>

            {busy === "loading" ? (
              <p className="mt-2 text-xs text-muted-foreground">正在生成。</p>
            ) : (candidates ?? []).length === 0 ? (
              <p className="mt-2 text-xs text-muted-foreground">
                暂无候选。点「生成候选」发起一次模型调用。
              </p>
            ) : (
              <ul className="mt-2 space-y-1">
                {(candidates ?? []).map((text, index) => (
                  <li key={`${index}-${text}`} className="flex items-start gap-2">
                    <button
                      type="button"
                      onClick={() => {
                        setSelected(index);
                        setCustom("");
                      }}
                      aria-pressed={selected === index}
                      className={`min-w-0 flex-1 rounded-md border px-3 py-2 text-left font-serif text-sm transition-colors ${
                        selected === index
                          ? "border-primary/40 bg-primary/10 text-foreground"
                          : "border-border/60 text-muted-foreground hover:bg-accent"
                      }`}
                    >
                      {text}
                    </button>
                    <Button
                      type="button"
                      size="icon"
                      variant="ghost"
                      aria-label="重新生成该条"
                      title="重新生成该条"
                      onClick={() => void refresh(index)}
                      disabled={busy !== "idle" || refreshing !== null}
                    >
                      {refreshing === index ? (
                        <LoaderCircle className="size-4 animate-spin" />
                      ) : (
                        <RefreshCw className="size-4" />
                      )}
                    </Button>
                  </li>
                ))}
              </ul>
            )}
          </div>

          <div>
            <p className="text-[11px] text-muted-foreground">自定义台词</p>
            <Textarea
              value={custom}
              onChange={(e) => {
                setCustom(e.target.value);
                if (e.target.value.trim() !== "") setSelected(null);
              }}
              rows={2}
              placeholder="填写替换后的台词"
              className="mt-1 font-serif text-sm"
            />
          </div>

          {error ? (
            <p role="alert" className="text-xs text-destructive">
              {error}
            </p>
          ) : null}
        </div>

        <DialogFooter>
          <Button type="button" variant="ghost" onClick={onClose} disabled={busy === "replacing"}>
            关闭
          </Button>
          <Button type="button" onClick={() => void apply()} disabled={!canApply}>
            {busy === "replacing" ? "替换中…" : "替换"}
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/**
 * 把后台任务的下场说清楚。
 *
 * 三个数各有含义，不能合成一句「已替换」：取消了几个是用户能核对的账，
 * 「已经开始所以没动」是**故意**没动，不说会让人以为漏了。
 */
function describeReport(report: ReplaceReplyReportDto): string {
  const parts: string[] = ["已替换台词。"];
  if (report.cancelled > 0) parts.push(`取消 ${report.cancelled} 个尚未开始的后台任务。`);
  if (report.kept > 0) parts.push(`${report.kept} 个后台任务已开始，未作改动。`);
  return parts.join("");
}

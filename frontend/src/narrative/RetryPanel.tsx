import type { SpeakerChoice } from "./speakerChoices";
import { useCallback, useEffect, useRef, useState } from "react";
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
import { PendingLines } from "../components/wait/PendingLines";
import { explainGenerationError } from "../character/generationFeedback";
import {
  editLineText,
  getSettings,
  replaceReplyText,
  replyCandidates,
  type ReplaceReplyReportDto,
  cancelLlmCall,
  isCancelled,
  newCallId,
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
  /**
   * 谁说的。玩家的话只能手改（模型候选是替角色写的）；缺省按角色算。
   */
  role?: "user" | "character";
  /** 现在的说话人 id（角色台词才有）。 */
  speakerId?: string;
}

/**
 * 台词正文剥掉「名字：」开头（owner 2026-12-24）。
 *
 * 老会话的台词正文带着说话人名字前缀落库（「米迦勒：规矩我只说一遍……」），
 * 而编辑面板里说话人是单独一栏 —— 正文再带一遍前缀，改一个字还得连名字一起
 * 照顾，生成的候选也会学着带。进编辑器和候选列表之前都剥掉；保存存的就是
 * 没有前缀的正文。全角半角冒号都认。
 */
export function stripSpeakerPrefix(text: string, speaker: string): string {
  const trimmed = text.trimStart();
  for (const colon of ["：", ":"] as const) {
    const prefix = `${speaker}${colon}`;
    if (trimmed.startsWith(prefix)) return trimmed.slice(prefix.length).trimStart();
  }
  return text;
}

export interface RetryPanelProps {
  sessionId: string;
  target: RetryTarget;
  /** 可换成的说话人，在场的在前（`speakerChoices`）。不给就不显示换人。 */
  speakers?: SpeakerChoice[];
  onClose: () => void;
  /** 替换成功之后调用；父层据此重读历史（旧的那一行不再是当前版本）。 */
  onReplaced: (report: ReplaceReplyReportDto) => void;
}

export function RetryPanel({ sessionId, target, speakers = [], onClose, onReplaced }: RetryPanelProps) {
  const [candidates, setCandidates] = useState<string[] | null>(null);
  const [selected, setSelected] = useState<number | null>(null);
  //  手改的文字，打开时就是现在这一句（剥掉正文里的名字前缀）—— 改两个字不用从头打。
  const [custom, setCustom] = useState(() => stripSpeakerPrefix(target.text, target.speaker));
  const isCharacter = target.role !== "user";
  //  换说话人：只有角色台词能换，换成这个世界的任意角色。
  const [speakerId, setSpeakerId] = useState(target.speakerId ?? "");
  const canSwitchSpeaker = isCharacter && Boolean(target.speakerId) && speakers.length > 0;
  const speakerChanged = canSwitchSpeaker && speakerId !== "" && speakerId !== target.speakerId;
  const presentSpeakers = speakers.filter((c) => c.present);
  const absentSpeakers = speakers.filter((c) => !c.present);
  const chosenAbsent = speakerChanged && absentSpeakers.some((c) => c.id === speakerId);
  //  候选按「此刻选中的说话人」生成。用 ref 而不是放进 `generate` 的依赖：
  //  依赖一变，打开时那次自动生成会重跑一遍 —— 换个人不该悄悄花一次钱。
  const speakerForCandidates = useRef<string | undefined>(undefined);
  speakerForCandidates.current = speakerChanged ? speakerId : undefined;
  //  名单同样走 ref：generate 的依赖数组刻意保持最小（见上），名单换人时取
  //  最新值剥离前缀就行，不值得为它重跑打开时的自动生成。
  const speakersRef = useRef(speakers);
  speakersRef.current = speakers;
  //  候选是为哪个说话人生成的；与当前选中的人对不上就作废，不拿甲的口吻给乙。
  const [candidatesFor, setCandidatesFor] = useState<string | undefined>(undefined);
  const [busy, setBusy] = useState<"idle" | "loading" | "replacing">("idle");
  const [refreshing, setRefreshing] = useState<number | null>(null);
  const [error, setError] = useState<string | null>(null);

  //  将要拿到几句：占位卡按它摆。设置读到之前先按 3。
  const [expected, setExpected] = useState(3);
  //  进行中的那次调用。面板关掉时作废它：结果回来也没人看了。
  const liveCall = useRef<string | null>(null);
  useEffect(
    () => () => {
      if (liveCall.current) void cancelLlmCall(liveCall.current).catch(() => {});
    },
    [],
  );

  const generate = useCallback(
    async (count?: number) => {
      setBusy("loading");
      setError(null);
      const callId = newCallId();
      liveCall.current = callId;
      try {
        const who = speakerForCandidates.current;
        const next = await replyCandidates(sessionId, target.turnId, count, callId, who);
        //  候选正文里的名字前缀剥掉：面板里说话人单独一栏，正文不该再带一遍。
        const whoName = who
          ? (speakersRef.current.find((c) => c.id === who)?.name ?? target.speaker)
          : target.speaker;
        setCandidates(next.map((text) => stripSpeakerPrefix(text, whoName)));
        setCandidatesFor(who);
        //  不预选：打开时「保存」对应的是手改，挑候选要玩家自己点。
        setSelected(null);
      } catch (e) {
        if (isCancelled(e)) return;
        setError(`生成失败：${explainGenerationError(String(e))}`);
        setCandidates([]);
      } finally {
        if (liveCall.current === callId) liveCall.current = null;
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
        if (settings.reply_candidates > 0) setExpected(settings.reply_candidates);
        if (isCharacter && settings.reply_autogen && settings.reply_candidates > 0) {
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
  }, [generate, isCharacter]);

  const refresh = async (index: number) => {
    setRefreshing(index);
    setError(null);
    try {
      // 一次只要一条：刷新是「这一条不满意，换一条」，不是「整组重来」。
      const callId = newCallId();
      liveCall.current = callId;
      const [one] = await replyCandidates(
        sessionId,
        target.turnId,
        1,
        callId,
        speakerForCandidates.current,
      );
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
      if (isCancelled(e)) return;
      setError(`重新生成失败：${explainGenerationError(String(e))}`);
    } finally {
      liveCall.current = null;
      setRefreshing(null);
    }
  };

  const edited = custom.trim() !== "" && custom.trim() !== target.text.trim();
  const picked = selected !== null ? candidates?.[selected] : undefined;

  /**
   * 两条路，落库不同（作者 2026-12-12）：
   * - 挑一句模型候选 = 重新生成：直接顶替，不留版本；
   * - 手改文字 = 编辑：原文字留作上一版，‹ n/m › 能切回去。
   */
  const apply = async () => {
    if (!picked && !edited && !speakerChanged) {
      setError("没有改动：挑一句候选，或者改一改文字。");
      return;
    }
    setBusy("replacing");
    setError(null);
    try {
      //  换了说话人就走编辑（留版本）：文字取挑中的候选，没挑就取手改的。
      const report = speakerChanged
        ? await editLineText(sessionId, target.turnId, (picked ?? custom).trim(), speakerId)
        : picked
          ? await replaceReplyText(sessionId, target.turnId, picked)
          : await editLineText(sessionId, target.turnId, custom.trim());
      onReplaced(report);
      toast.success(picked && !speakerChanged ? describeReport(report) : `${describeReport(report).replace("已替换台词。", "已修改，原文字留作上一版。")}`);
      onClose();
    } catch (e) {
      setError(`保存失败：${String(e)}`);
    } finally {
      setBusy("idle");
    }
  };

  const canApply = busy === "idle" && (Boolean(picked) || edited || speakerChanged);

  //  标题跟着下拉走：玩家切到另一个人（比如把加百列的台词改挂到米迦勒），
  //  标题还写旧人名字会让人以为改动没生效。
  const activeSpeakerName =
    speakers.find((c) => c.id === speakerId)?.name ?? target.speaker;

  return (
    <Dialog open onOpenChange={(open) => (!open ? onClose() : undefined)}>
      <DialogContent className="grid max-h-[calc(85dvh-var(--ime-bottom))] grid-rows-[auto_minmax(0,1fr)_auto] sm:max-h-[calc(85dvh-var(--ime-bottom))] sm:max-w-[560px]">
        <DialogHeader>
          <DialogTitle>编辑「{activeSpeakerName}」的发言</DialogTitle>
          <DialogDescription>
            {isCharacter
              ? "手改文字会把原文字留作上一版；挑模型候选是重新生成，直接顶替。位置与回合都不变，之后的发言不重新生成。"
              : "手改文字，原文字留作上一版。位置与回合都不变，之后的发言不重新生成。"}
          </DialogDescription>
        </DialogHeader>

        <div data-slot="rewrite-body" className="min-h-0 space-y-3 overflow-y-auto pr-1">
          {canSwitchSpeaker ? (
            <div>
              <p className="text-caption text-muted-foreground">角色</p>
              <select
                aria-label="角色"
                data-slot="rewrite-speaker"
                value={speakerId}
                onChange={(e) => {
                  const next = e.target.value;
                  setSpeakerId(next);
                  //  换了人，手上的候选是上一个人的口吻：清掉，让玩家按新的人再生成。
                  const nextFor = next !== target.speakerId ? next : undefined;
                  if (nextFor !== candidatesFor) {
                    setCandidates((prev) => ((prev ?? []).length > 0 ? [] : prev));
                    setSelected(null);
                  }
                }}
                className="mt-1 w-full min-w-0 rounded-md border border-border bg-transparent px-2 py-1.5 text-sm"
              >
                {presentSpeakers.length > 0 ? (
                  <optgroup label="在场">
                    {presentSpeakers.map((c) => (
                      <option key={c.id} value={c.id}>{c.name}</option>
                    ))}
                  </optgroup>
                ) : null}
                {absentSpeakers.length > 0 ? (
                  <optgroup label="不在场">
                    {absentSpeakers.map((c) => (
                      <option key={c.id} value={c.id}>{c.name}</option>
                    ))}
                  </optgroup>
                ) : null}
              </select>
              {chosenAbsent ? (
                <p className="mt-1 text-caption text-muted-foreground">
                  所选角色当时不在场：台词记在其名下，但本人不知道说过，在场的人照旧听得见。
                </p>
              ) : null}
            </div>
          ) : null}

          <div>
            <p className="text-caption text-muted-foreground">文字</p>
            <Textarea
              aria-label="发言内容"
              value={custom}
              onChange={(e) => {
                setCustom(e.target.value);
                setSelected(null);
              }}
              rows={4}
              className="mt-1 max-h-[40dvh] font-serif text-sm"
            />
          </div>

          {isCharacter ? (
          <div>
            <div className="flex items-center justify-between">
              <p className="text-caption text-muted-foreground">让模型重写（挑一句即重新生成）</p>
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
              <div className="mt-2">
                <PendingLines count={expected} testId="candidate-pending" />
              </div>
            ) : (candidates ?? []).length === 0 ? (
              <p className="mt-2 text-xs text-muted-foreground">
                {speakerChanged
                  ? "已换角色。点「生成候选」按新角色的口吻与视角生成。"
                  : "暂无候选。点「生成候选」发起一次模型调用。"}
              </p>
            ) : (
              <ul className="mt-2 space-y-1">
                {(candidates ?? []).map((text, index) => (
                  <li key={`${index}-${text}`} className="flex items-start gap-2">
                    <button
                      type="button"
                      onClick={() => setSelected(selected === index ? null : index)}
                      aria-pressed={selected === index}
                      className={`min-w-0 flex-1 rounded-md border px-3 py-2 text-left font-serif text-sm transition-colors ${
                        selected === index
                          ? "border-primary/40 bg-primary-soft text-foreground"
                          : "border-border-hairline text-muted-foreground hover:bg-accent"
                      }`}
                    >
                      {refreshing === index ? (
                        <span
                          data-testid="candidate-refreshing"
                          className="dio-shimmer my-1 block h-3 w-4/5 rounded"
                          aria-label="正在重新生成"
                        />
                      ) : (
                        text
                      )}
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

          ) : null}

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
            {busy === "replacing" ? "保存中…" : picked ? "用这句" : "保存"}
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

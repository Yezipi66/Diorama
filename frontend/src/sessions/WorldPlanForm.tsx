import { useEffect, useState } from "react";
import { ElapsedText } from "../components/wait/ElapsedText";
import { Loader2, Sparkles } from "lucide-react";
import { Button } from "../components/ui/button";
import { Label } from "../components/ui/label";
import { Textarea } from "../components/ui/textarea";
import {
  planWorld,
  type WorldPlanDto,
  type WorldPlanQuestionAnswerDto,
} from "../api";

/**
 * 「AI 创建世界」的问卷。
 *
 * 一张预设问卷，每题都可以留空，全空也能提交（由 AI 自由发挥）。追问是可选的、
 * 默认关闭：每轮追问多一次模型调用。开关与次数存在本机，下次沿用；作者可以随时
 * 跳过追问直接生成。提交后模型读角色库与旧世界（只读），交回一份方案，
 * 由外层回填到向导草稿里逐步检查。
 *
 * 问卷的回答由外层持有（`answers` / `onAnswersChange`），收起问卷再展开时不丢。
 */

/** 预设问卷。题目原文也是发给模型的问题。 */
export const PRESET_QUESTIONS: ReadonlyArray<{ id: string; question: string; hint: string }> = [
  { id: "world", question: "想要怎样的世界", hint: "题材、时代、氛围，一句话也可以" },
  { id: "scenes", question: "主要场景", hint: "城市、地域、具体地点" },
  { id: "cast", question: "主要角色", hint: "玩家扮演谁，身边有谁" },
  { id: "lore", question: "世界观", hint: "规则、势力、历史、超自然设定" },
  { id: "tone", question: "基调与风格", hint: "轻松、悬疑、史诗、日常" },
  { id: "extra", question: "其他要求", hint: "想复用的角色、想避开的内容" },
];

/** 与后端 `MAX_FOLLOW_UP_ROUNDS` 一致：默认的追问次数。 */
export const MAX_FOLLOW_UP_ROUNDS = 2;

export interface WorldPlanFormProps {
  cardsDir: string;
  answers: Record<string, string>;
  onAnswersChange: (answers: Record<string, string>) => void;
  onPlan: (plan: WorldPlanDto) => void;
  onCancel: () => void;
}

/** 把错误的英文包裹层换成中文前缀，细节原样保留（与车卡的错误说明同一做法）。 */
export function explainPlanError(raw: string): string {
  const text = raw.trim();
  if (text.includes("card role not configured")) {
    return "角色卡通道未配置。AI 创建世界使用角色卡通道，配置后重试。";
  }
  const rules: ReadonlyArray<readonly [string, string]> = [
    ["world plan model failed: ", "模型调用失败："],
    ["world plan rejected: ", "世界方案未通过校验："],
    ["the model did not submit a world plan: ", "模型没有交回世界方案。最后一条回复："],
  ];
  for (const [prefix, chinese] of rules) {
    if (text.startsWith(prefix)) return `${chinese}${text.slice(prefix.length)}`;
  }
  return `生成世界方案失败：${text}`;
}

/** 追问开关与次数存在本机（localStorage），下次打开向导沿用。 */
export const FOLLOW_UP_STORAGE_KEY = "dio.worldPlan.followUp";

interface StoredFollowUp {
  allow: boolean;
  rounds: number;
}

export function loadFollowUpPrefs(): StoredFollowUp {
  try {
    const raw = window.localStorage.getItem(FOLLOW_UP_STORAGE_KEY);
    if (!raw) return { allow: false, rounds: MAX_FOLLOW_UP_ROUNDS };
    const parsed = JSON.parse(raw) as Partial<StoredFollowUp>;
    const rounds = Number(parsed.rounds);
    return {
      allow: parsed.allow === true,
      rounds: Number.isInteger(rounds) && rounds >= 1 ? rounds : MAX_FOLLOW_UP_ROUNDS,
    };
  } catch {
    return { allow: false, rounds: MAX_FOLLOW_UP_ROUNDS };
  }
}

function saveFollowUpPrefs(prefs: StoredFollowUp): void {
  try {
    window.localStorage.setItem(FOLLOW_UP_STORAGE_KEY, JSON.stringify(prefs));
  } catch {
    // 存不下（隐私模式、配额满）不影响本次使用。
  }
}

export function WorldPlanForm({
  cardsDir,
  answers,
  onAnswersChange,
  onPlan,
  onCancel,
}: WorldPlanFormProps) {
  const [stored] = useState(loadFollowUpPrefs);
  const [allowFollowUp, setAllowFollowUp] = useState(stored.allow);
  /** 输入框里的原文；不设上限，按预算与上下文由作者决定。 */
  const [roundsText, setRoundsText] = useState(String(stored.rounds));
  const parsedRounds = Number.parseInt(roundsText, 10);
  const followUpRounds = Number.isFinite(parsedRounds) && parsedRounds >= 1 ? parsedRounds : MAX_FOLLOW_UP_ROUNDS;
  useEffect(() => {
    saveFollowUpPrefs({ allow: allowFollowUp, rounds: followUpRounds });
  }, [allowFollowUp, followUpRounds]);
  /** 已答过的追问轮。 */
  const [rounds, setRounds] = useState<WorldPlanQuestionAnswerDto[][]>([]);
  /** 当前待答的追问；null = 没有在追问。 */
  const [followUp, setFollowUp] = useState<string[] | null>(null);
  const [followUpAnswers, setFollowUpAnswers] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const questionnaire = (): WorldPlanQuestionAnswerDto[] =>
    PRESET_QUESTIONS.map((item) => ({
      question: item.question,
      answer: (answers[item.id] ?? "").trim(),
    }));

  const run = async (doneRounds: WorldPlanQuestionAnswerDto[][], mayAsk: boolean) => {
    setBusy(true);
    setError(null);
    try {
      const outcome = await planWorld(cardsDir, {
        answers: questionnaire(),
        follow_ups: doneRounds,
        allow_follow_up: mayAsk,
        max_follow_up_rounds: followUpRounds,
      });
      if (outcome.kind === "follow_up") {
        setFollowUp(outcome.questions);
        setFollowUpAnswers(outcome.questions.map(() => ""));
      } else {
        setFollowUp(null);
        onPlan(outcome.plan);
      }
    } catch (e) {
      setError(explainPlanError(String(e)));
    } finally {
      setBusy(false);
    }
  };

  const submit = () => {
    setRounds([]);
    setFollowUp(null);
    void run([], allowFollowUp);
  };

  /** 答完这一轮追问（空答案 = 跳过该题）。`stop` = 不再追问，直接生成。 */
  const answerFollowUp = (stop: boolean) => {
    if (!followUp) return;
    const round = followUp.map((question, index) => ({
      question,
      answer: stop ? "" : (followUpAnswers[index] ?? "").trim(),
    }));
    const done = [...rounds, round];
    setRounds(done);
    setFollowUp(null);
    void run(done, !stop && allowFollowUp && done.length < followUpRounds);
  };

  if (followUp) {
    return (
      <div className="space-y-4" data-testid="world-plan-follow-up">
        <p className="text-xs text-muted-foreground">
          AI 追问（第 {rounds.length + 1} 次，最多 {followUpRounds} 次）。每题都可以留空。
        </p>
        {followUp.map((question, index) => (
          <div key={`${rounds.length}-${index}`} className="space-y-1.5">
            <Label htmlFor={`world-plan-follow-up-${index}`}>{question}</Label>
            <Textarea
              id={`world-plan-follow-up-${index}`}
              rows={2}
              value={followUpAnswers[index] ?? ""}
              onChange={(event) =>
                setFollowUpAnswers((prev) =>
                  prev.map((value, i) => (i === index ? event.target.value : value)),
                )
              }
              disabled={busy}
            />
          </div>
        ))}
        {error ? (
          <p className="text-xs text-destructive" role="alert">
            {error}
          </p>
        ) : null}
        <div className="flex flex-wrap justify-end gap-2">
          <Button type="button" size="sm" variant="ghost" onClick={() => answerFollowUp(true)} disabled={busy}>
            跳过追问，直接生成
          </Button>
          <Button type="button" size="sm" onClick={() => answerFollowUp(false)} disabled={busy}>
            {busy ? <Loader2 className="size-3 animate-spin" /> : null}
            回答并继续
          </Button>
        </div>
      </div>
    );
  }

  return (
    <div className="space-y-4" data-testid="world-plan-form">
      <p className="text-xs text-muted-foreground">
        每一题都可以留空，全部留空时由 AI 自由发挥。AI 会参考现有角色库与以前的世界，生成名称、角色、场景与设定，回填后逐步检查。
      </p>
      {/* 窄屏一列；`sm:` 起两列，六题不至于拉成一长条。 */}
      <div className="grid grid-cols-1 gap-4 sm:grid-cols-2">
        {PRESET_QUESTIONS.map((item) => (
          <div key={item.id} className="min-w-0 space-y-1.5">
            <Label htmlFor={`world-plan-${item.id}`}>{item.question}</Label>
            <Textarea
              id={`world-plan-${item.id}`}
              rows={2}
              placeholder={item.hint}
              value={answers[item.id] ?? ""}
              onChange={(event) => onAnswersChange({ ...answers, [item.id]: event.target.value })}
              disabled={busy}
            />
          </div>
        ))}
      </div>
      <label className="flex items-start gap-2 text-xs">
        <input
          type="checkbox"
          className="mt-0.5"
          checked={allowFollowUp}
          onChange={(event) => setAllowFollowUp(event.target.checked)}
          disabled={busy}
        />
        <span>
          允许 AI 追问
          <span className="block text-muted-foreground">
            回答模糊时 AI 会补问；每次追问多一次模型调用。
          </span>
        </span>
      </label>
      {allowFollowUp ? (
        <label className="flex items-center gap-2 pl-5 text-xs">
          最多追问
          <input
            type="number"
            inputMode="numeric"
            min={1}
            step={1}
            aria-label="最多追问次数"
            className="h-7 w-16 rounded-md border border-input bg-background px-1 text-xs"
            value={roundsText}
            onChange={(event) => setRoundsText(event.target.value)}
            onBlur={() => setRoundsText(String(followUpRounds))}
            disabled={busy}
          />
          次
        </label>
      ) : null}
      {error ? (
        <p className="text-xs text-destructive" role="alert">
          {error}
        </p>
      ) : null}
      <div className="flex flex-wrap items-center justify-end gap-2">
        {busy ? (
          <span className="mr-auto flex items-center gap-1.5 text-xs text-muted-foreground">
            <Loader2 className="size-3 animate-spin" />
            正在生成世界方案，可能需要几十秒 · <ElapsedText />
          </span>
        ) : null}
        <Button type="button" size="sm" variant="ghost" onClick={onCancel} disabled={busy}>
          收起问卷
        </Button>
        <Button type="button" size="sm" onClick={submit} disabled={busy}>
          <Sparkles className="size-3" />
          生成世界方案
        </Button>
      </div>
    </div>
  );
}

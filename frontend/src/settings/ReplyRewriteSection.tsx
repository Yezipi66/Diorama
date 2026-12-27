import { useState } from "react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import { saveSettings, type AppSettingsDto } from "../api";

/**
 * 「修改候选」的两个设置：一次要几句，打开面板时要不要立刻生成。
 *
 * # 为什么单独一节而不是塞进别处
 *
 * 这两项都直接影响**模型调用次数**。放在「对话」页里、名字带「候选」，是因为
 * 用户改它们的心智模型是「我想少花点钱」或者「三个选项不够挑」，而不是
 * 「调整连接参数」。
 *
 * # 条数的范围
 *
 * 1–6。上限不是随手写的：一次请求要 N 行，行数一多模型就开始交半句，而且一屏里
 * 能比较的选项也不该超过六个（`reply_rewrite::MAX_CANDIDATES` 是同一个数）。
 * 下限是 1 —— 「0 条」不是条数，是下面那个开关。
 */
export function ReplyRewriteSection({
  settings,
  onSaved,
}: {
  settings: AppSettingsDto | null;
  onSaved: () => void;
}) {
  /** `null` = 没动过，显示盘上的值。 */
  const [countDraft, setCountDraft] = useState<string | null>(null);
  const [autoDraft, setAutoDraft] = useState<boolean | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const currentCount = settings?.reply_candidates ?? 3;
  const currentAuto = settings?.reply_autogen ?? true;
  const countText = countDraft ?? String(currentCount);
  const auto = autoDraft ?? currentAuto;

  const parsed = Number.parseInt(countText, 10);
  const countValid = Number.isFinite(parsed) && parsed >= 1 && parsed <= 6;
  const dirty = (countDraft !== null && parsed !== currentCount) || auto !== currentAuto;

  const save = () => {
    if (!settings) return;
    setSaving(true);
    setError(null);
    void saveSettings({
      ...settings,
      reply_candidates: parsed,
      reply_autogen: auto,
    })
      .then(() => {
        setCountDraft(null);
        setAutoDraft(null);
        onSaved();
      })
      .catch((e) => setError(String(e)))
      .finally(() => setSaving(false));
  };

  if (!settings) {
    // UI 第二守则 #10：骨架与真实结构一致——标题 + 「标签 + 输入框」。
    return (
      <section className="grid gap-2" aria-busy="true" data-testid="settings-loading-skeleton">
        <h3 className="font-serif text-sm font-semibold">修改候选</h3>
        <div className="grid gap-1.5">
          <div className="h-4 w-16 animate-pulse rounded-md bg-muted" />
          <div className="h-9 w-full animate-pulse rounded-md bg-muted" />
        </div>
      </section>
    );
  }

  return (
    <section data-slot="settings-reply-rewrite" className="grid gap-3">
      <div>
        <h3 className="font-serif text-sm font-semibold">修改候选</h3>
        <p className="mt-1 text-xs text-muted-foreground">
          叙事流末尾的修改按钮每点一次，向对话模型发起一次调用，按「一次生成几条」取回候选。
        </p>
      </div>

      <div className="flex items-end gap-3">
        <div className="grid gap-1">
          <Label htmlFor="reply-candidates" className="text-xs">
            一次生成几条
          </Label>
          <Input
            id="reply-candidates"
            data-testid="field-reply-candidates"
            value={countText}
            onChange={(e) => setCountDraft(e.target.value)}
            inputMode="numeric"
            className="h-8 w-24 text-xs"
          />
        </div>
        <p className="pb-1 text-caption text-muted-foreground">1 到 6 条。</p>
      </div>

      <label className="flex items-center gap-2 text-xs text-muted-foreground">
        <input
          type="checkbox"
          data-testid="field-reply-autogen"
          checked={auto}
          onChange={(e) => setAutoDraft(e.target.checked)}
          className="size-3.5 accent-primary"
        />
        打开修改面板时自动生成候选
      </label>
      <p className="text-caption text-muted-foreground">
        关闭后，打开面板时不发起调用；点「生成候选」才生成。
      </p>

      {!countValid ? (
        <p role="alert" className="text-xs text-destructive">
          条数须为 1 到 6 之间的整数。
        </p>
      ) : null}
      {error ? (
        <p role="alert" className="text-xs text-destructive">
          {error}
        </p>
      ) : null}

      <div>
        <Button
          type="button"
          size="sm"
          data-testid="reply-rewrite-save"
          onClick={save}
          disabled={!dirty || saving || !countValid}
        >
          {saving ? "保存中…" : "保存"}
        </Button>
      </div>
    </section>
  );
}

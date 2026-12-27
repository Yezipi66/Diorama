import { useState } from "react";
import { Button } from "../components/ui/button";
import { Input } from "../components/ui/input";
import { Label } from "../components/ui/label";
import { saveSettings, type AppSettingsDto } from "../api";

/**
 * 「历史图片」的两个设置：按哪种轮次算、保留几轮。
 *
 * # 两种方式都留着
 *
 * 用户回合：与角色说不说话无关。群聊里一直沉默的角色不会因此把范围放大。
 * 角色回合：这个角色自己最近 N 次开口之间。沉默久了范围会变宽 —— 那是这个方式的
 * 定义，不是缺陷。
 *
 * 不写「建议用哪种」：选哪种取决于玩法，代码只负责把两种都算对。
 *
 * # 轮数没有上限
 *
 * 更早的发言已经被上下文窗口裁掉，图跟着发言走。窗口 20 轮时，这里写 50 实际也只有
 * 20 轮。再设一个上限等于把窗口大小抄一份过来，两份迟早对不上。
 */
export function ImageReplaySection({
  settings,
  onSaved,
}: {
  settings: AppSettingsDto | null;
  onSaved: () => void;
}) {
  const [modeDraft, setModeDraft] = useState<string | null>(null);
  const [roundsDraft, setRoundsDraft] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const currentMode = settings?.image_replay_mode ?? "user";
  const currentRounds = settings?.image_replay_rounds ?? 5;
  const mode = modeDraft ?? currentMode;
  const roundsText = roundsDraft ?? String(currentRounds);

  const parsed = Number.parseInt(roundsText, 10);
  const roundsValid = Number.isFinite(parsed) && parsed >= 0;
  const dirty = mode !== currentMode || parsed !== currentRounds;

  const save = () => {
    if (!settings) return;
    setSaving(true);
    setError(null);
    void saveSettings({
      ...settings,
      image_replay_mode: mode,
      image_replay_rounds: parsed,
    })
      .then(() => {
        setModeDraft(null);
        setRoundsDraft(null);
        onSaved();
      })
      .catch((e) => setError(String(e)))
      .finally(() => setSaving(false));
  };

  if (!settings) {
    // UI 第二守则 #10：骨架与真实结构一致——标题、说明、两个带标签的字段。
    return (
      <section className="grid gap-3" aria-busy="true" data-testid="settings-loading-skeleton">
        <h3 className="font-serif text-sm font-semibold">历史图片</h3>
        <div className="h-4 w-3/4 animate-pulse rounded-md bg-muted" />
        <div className="grid gap-1">
          <div className="h-4 w-16 animate-pulse rounded-md bg-muted" />
          <div className="h-8 w-48 animate-pulse rounded-md bg-muted" />
        </div>
        <div className="grid gap-1">
          <div className="h-4 w-20 animate-pulse rounded-md bg-muted" />
          <div className="h-8 w-24 animate-pulse rounded-md bg-muted" />
        </div>
      </section>
    );
  }

  return (
    <section data-slot="settings-image-replay" className="grid gap-3">
      <div>
        <h3 className="font-serif text-sm font-semibold">历史图片</h3>
        <p className="mt-1 text-xs text-muted-foreground">
          发送时带上「保留回合数」以内玩家贴过的图。更早的图不重发，只留在记录里。
        </p>
      </div>

      <div className="grid gap-1">
        <Label htmlFor="image-replay-mode" className="text-xs">
          计算方式
        </Label>
        <select
          id="image-replay-mode"
          data-testid="field-image-replay-mode"
          value={mode}
          onChange={(e) => setModeDraft(e.target.value)}
          className="h-8 w-48 rounded-md border border-border bg-background px-2 text-xs text-foreground"
        >
          <option value="user">按用户回合</option>
          <option value="character">按角色回合</option>
        </select>
        <p className="text-caption text-muted-foreground">
          按用户回合：从最近几条玩家发言算起，与角色是否开口无关。按角色回合：从该角色自己最近几次开口算起。
        </p>
      </div>

      <div className="flex items-end gap-3">
        <div className="grid gap-1">
          <Label htmlFor="image-replay-rounds" className="text-xs">
            保留回合数
          </Label>
          <Input
            id="image-replay-rounds"
            data-testid="field-image-replay-rounds"
            value={roundsText}
            onChange={(e) => setRoundsDraft(e.target.value)}
            inputMode="numeric"
            className="h-8 w-24 text-xs"
          />
        </div>
        <p className="pb-1 text-caption text-muted-foreground">
          0 表示只带当前这一回合。
        </p>
      </div>

      {!roundsValid ? (
        <p role="alert" className="text-xs text-destructive">
          回合数须为 0 或正整数。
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
          data-testid="image-replay-save"
          onClick={save}
          disabled={!dirty || saving || !roundsValid}
        >
          {saving ? "保存中…" : "保存"}
        </Button>
      </div>
    </section>
  );
}

/**
 * 会话卡实例弹窗 —— 左栏角色行上的「会话卡实例」入口。
 *
 * 这里管的是**这一局**对某个角色持有的工作副本，不是角色自己的版本链：
 * - 「变基」把这一局跟上链上某一代（全局链不动）；
 * - 「保存」只改这一局的副本，`base_version` 不动 —— 于是 `tag` 大概率读成
 *   `detached`，那正是这次改动的代价，弹窗把它明写在最上面。
 *
 * 和角色管理页的字段编辑是两扇门：那扇改的是所有会话共用的链，这扇改的是
 * 当前这一局的副本。不要把它们合并 —— 合并会让「我只改这一局」这件事没有
 * 入口。
 */

import { useCallback, useEffect, useRef, useState } from "react";
import { useBackGuard } from "../layout/useBackGuard";
import { Layers, RotateCcw, Save, X } from "lucide-react";
import { INSTANCE_DETACHED_HINT, INSTANCE_IN_SYNC_HINT } from "./instanceLabels";
import {
  editSessionCardInstanceField,
  getCardHistory,
  getSessionCardInstance,
  rebaseSessionCardInstance,
  type CardVersionDto,
  type SessionCardInstanceDto,
} from "../api";
import { CARD_FIELDS, type CharacterCardData } from "./types";
import { SkeletonBar } from "../components/skeleton/Skeleton";

export interface SessionInstanceDialogProps {
  characterId: string;
  onClose: () => void;
}

/**
 * 实例上给人改的核心字段。
 *
 * 和角色管理页共用 `CARD_FIELDS` 的 read/write（列表字段一律 `"; "` 拼接），
 * 但只取这几项：物种 / 性别是身份设定，开场三问归 cold_start，都不属于
 * 「这一局漂了没有」这件事要回答的范围。
 */
const INSTANCE_FIELDS = [
  "core.name",
  "core.core_identity",
  "core.core_personality",
  "core.core_principles",
  "core.role_anchors",
  "core.long_term_goals",
].map((path) => {
  const field = CARD_FIELDS.find((f) => f.path === path);
  if (!field) throw new Error(`unknown card field: ${path}`);
  return field;
});

/** 把实例卡读成一份可编辑的草稿（每个字段一条字符串）。 */
function readAll(card: CharacterCardData): Record<string, string> {
  const values: Record<string, string> = {};
  for (const f of INSTANCE_FIELDS) values[f.path] = f.read(card);
  return values;
}

function labelFor(path: string): string {
  return INSTANCE_FIELDS.find((f) => f.path === path)?.label ?? path;
}

/** detached 要把 base 版本一起说出来 —— 否则用户不知道它「基于」哪一代。 */
function tagText(tag: string, baseVersion: number): string {
  return tag === "detached" ? `已偏离 · 基于 v${baseVersion}` : `与 ${tag} 一致`;
}

function tagHint(tag: string): string {
  return tag === "detached" ? INSTANCE_DETACHED_HINT : INSTANCE_IN_SYNC_HINT;
}

/**
 * 多行输入框。
 *
 * IME 合成期间绝不触发受控 value 回写（同 CharacterManager）：webkit2gtk 会在
 * 重渲染时打断中文输入法合成，表现为打一半字被吞。
 */
function FieldTextArea({
  value,
  onChange,
}: {
  value: string;
  onChange: (next: string) => void;
}) {
  const composingRef = useRef(false);
  return (
    <textarea
      value={value}
      onChange={(e) => {
        if (composingRef.current) return;
        onChange(e.target.value);
      }}
      onCompositionStart={() => {
        composingRef.current = true;
      }}
      onCompositionEnd={(e) => {
        composingRef.current = false;
        onChange(e.currentTarget.value);
      }}
      rows={2}
      className="min-w-0 flex-1 resize-none rounded-md border border-border bg-muted/30 px-2 py-1 text-body outline-none focus-visible:ring-1 focus-visible:ring-ring"
      style={{ fontFamily: "var(--font-serif)" }}
    />
  );
}

export function SessionInstanceDialog({ characterId, onClose }: SessionInstanceDialogProps) {
  const [dto, setDto] = useState<SessionCardInstanceDto | null>(null);
  const [drafts, setDrafts] = useState<Record<string, string>>({});
  const [history, setHistory] = useState<CardVersionDto[]>([]);
  const [selectedVersion, setSelectedVersion] = useState<number | null>(null);
  const [warnings, setWarnings] = useState<{ field: string; message: string }[]>([]);
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError(null);
    void (async () => {
      try {
        // 版本链读不到不该挡住实例本身 —— 变基区降级成一句说明，其余照常用。
        const [instance, versions] = await Promise.all([
          getSessionCardInstance(characterId),
          getCardHistory(characterId).catch(() => []),
        ]);
        if (cancelled) return;
        setDto(instance);
        setDrafts(readAll(instance.card));
        setWarnings(instance.warnings);
        setHistory(versions);
        setSelectedVersion(null);
      } catch (e) {
        if (!cancelled) setError(e instanceof Error ? e.message : String(e));
      } finally {
        if (!cancelled) setLoading(false);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [characterId]);

  /** 把一个字段写回这一局的实例；链上卡不动，base_version 不动。 */
  const saveField = useCallback(
    async (path: string) => {
      if (!dto) return;
      setBusy(true);
      setError(null);
      setNotice(null);
      try {
        const field = INSTANCE_FIELDS.find((f) => f.path === path);
        const next = await editSessionCardInstanceField(
          characterId,
          path,
          field ? field.write(drafts[path] ?? "") : (drafts[path] ?? ""),
        );
        setDto(next);
        setDrafts(readAll(next.card));
        setWarnings(next.warnings);
        setNotice(`已保存「${labelFor(path)}」。共用角色卡未改动，仅更新本世界的角色卡。`);
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusy(false);
      }
    },
    [characterId, dto, drafts],
  );

  /** 变基：卡体换成目标版本，base 移到目标，tag 重新推导。 */
  const rebase = useCallback(async () => {
    if (selectedVersion === null) return;
    setBusy(true);
    setError(null);
    setNotice(null);
    try {
      const next = await rebaseSessionCardInstance(characterId, selectedVersion);
      setDto(next);
      setDrafts(readAll(next.card));
      setWarnings(next.warnings);
      setSelectedVersion(null);
      setNotice(`已对齐到 v${selectedVersion}，本世界的角色卡已更新为该版本。`);
    } catch (e) {
      setError(e instanceof Error ? e.message : String(e));
    } finally {
      setBusy(false);
    }
  }, [characterId, selectedVersion]);

  // 返回键先关这一层：它是盖在角色管理页上的浮层，不是页面本身。
  useBackGuard(onClose);

  const name = dto?.card.core.name ?? characterId;

  return (
    <div
      className="fixed inset-0 z-[1500] box-border flex items-center justify-center bg-scrim pt-[var(--safe-top)] pr-[var(--safe-right)] pl-[var(--safe-left)] pb-[calc(var(--safe-bottom)+var(--ime-bottom))]"
      onClick={onClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        className="max-h-[calc(100%-1rem)] w-[640px] max-w-[calc(100%-1rem)] overflow-y-auto rounded-xl border border-border bg-card p-4 text-foreground shadow-2xl"
      >
        <div className="mb-3 flex items-center gap-2">
          <Layers className="size-4 text-muted-foreground" />
          <span className="text-sm font-semibold">本世界的角色卡</span>
          <span className="truncate text-caption text-muted-foreground">
            {name} · 本世界使用的副本
          </span>
          <button
            onClick={onClose}
            className="ml-auto cursor-pointer border-none bg-transparent text-muted-foreground"
            aria-label="关闭"
          >
            <X className="size-4" />
          </button>
        </div>

        {loading ? (
          <div role="status" aria-busy="true" aria-label="读取中" data-testid="session-instance-skeleton">
            <SkeletonBar className="mb-4 h-[72px] w-full rounded-lg" />
            <SkeletonBar className="mb-1.5 h-4 w-16" />
            <div className="flex flex-col gap-2">
              {[0, 1, 2].map((i) => (
                <SkeletonBar key={i} className="h-9 w-full" />
              ))}
            </div>
          </div>
        ) : error && !dto ? (
          <p className="text-xs text-destructive">{error}</p>
        ) : dto ? (
          <>
            {/* ── 标签：这一局现在跟的是哪一代 ───────────────────────── */}
            <div className="mb-4 rounded-lg border border-border bg-muted/30 px-3 py-2">
              <div className="flex items-baseline gap-2">
                <span
                  className="text-xl font-bold tabular-nums"
                  data-testid="session-instance-tag"
                >
                  {tagText(dto.tag, dto.base_version)}
                </span>
                <span className="text-caption text-muted-foreground">{tagHint(dto.tag)}</span>
              </div>
              <div className="mt-1 text-caption text-subtle-foreground">
                基础版本 v{dto.base_version} · 可在下方对齐到某个历史版本
              </div>
            </div>

            {/* ── 实例字段：每个字段一颗保存 ─────────────────────────── */}
            <div className="mb-4">
              <div className="mb-1.5 text-xs font-semibold">实例字段</div>
              <div className="flex flex-col gap-2">
                {INSTANCE_FIELDS.map((f) => {
                  const original = f.read(dto.card);
                  const draft = drafts[f.path] ?? "";
                  const changed = draft !== original;
                  return (
                    <div key={f.path} className="flex items-start gap-2">
                      <span className="w-[72px] shrink-0 pt-1 text-xs text-muted-foreground">
                        {f.label}
                      </span>
                      <FieldTextArea
                        value={draft}
                        onChange={(next) => setDrafts((prev) => ({ ...prev, [f.path]: next }))}
                      />
                      <button
                        onClick={() => void saveField(f.path)}
                        disabled={busy || !changed}
                        aria-label={`保存${f.label}`}
                        className="flex shrink-0 cursor-pointer items-center gap-1 rounded-md border border-border px-2.5 py-1 text-caption text-muted-foreground transition-colors hover:bg-hover-surface disabled:cursor-not-allowed disabled:opacity-40"
                        title={changed ? "仅更新本世界的此项，共用角色卡不变" : "没有改动"}
                      >
                        <Save className="size-3" />
                        保存
                      </button>
                    </div>
                  );
                })}
              </div>
            </div>

            {/* ── 这次改动的后果（后端原样带回）─────────────────────── */}
            {warnings.length > 0 && (
              <div className="mb-4 rounded-lg border border-border bg-muted/30 px-3 py-2">
                <div className="mb-1 text-xs font-semibold">本次修改的影响</div>
                {warnings.map((w, i) => (
                  <div key={i} className="text-caption text-destructive">
                    {labelFor(w.field)}：{w.message}
                  </div>
                ))}
              </div>
            )}

            {/* ── 变基：把这一局跟上链上某一代 ───────────────────────── */}
            <div className="mb-3">
              <div className="mb-1.5 text-xs font-semibold">对齐到某个历史版本</div>
              {history.length === 0 ? (
                <p className="text-caption text-subtle-foreground">角色卡还没有版本记录。</p>
              ) : (
                <div className="flex items-center gap-2">
                  <select
                    value={selectedVersion === null ? "" : String(selectedVersion)}
                    onChange={(e) =>
                      setSelectedVersion(e.target.value === "" ? null : Number(e.target.value))
                    }
                    disabled={busy}
                    className="min-w-0 flex-1 rounded-md border border-border bg-muted/30 px-2 py-1 text-xs outline-none focus-visible:ring-1 focus-visible:ring-ring"
                  >
                    <option value="">选择目标版本</option>
                    {history.map((v) => (
                      <option key={v.version} value={v.version}>
                        v{v.version}
                        {v.is_head ? "（链头）" : ""} · {v.reason}
                      </option>
                    ))}
                  </select>
                  <button
                    onClick={() => void rebase()}
                    disabled={busy || selectedVersion === null}
                    className="flex shrink-0 cursor-pointer items-center gap-1 rounded-md bg-primary px-2.5 py-1 text-caption text-primary-foreground transition-colors hover:bg-primary/90 disabled:cursor-not-allowed disabled:opacity-40"
                    title="把本世界的角色卡副本换为目标版本（角色卡的版本记录不变）"
                  >
                    <RotateCcw className="size-3" />
                    对齐到此版本
                  </button>
                </div>
              )}
            </div>

            {error && <p className="mb-2 text-caption text-destructive">{error}</p>}
            {notice && <p className="mb-2 text-caption text-muted-foreground">{notice}</p>}
          </>
        ) : null}
      </div>
    </div>
  );
}

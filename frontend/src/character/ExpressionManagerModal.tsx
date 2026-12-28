import { useEffect, useRef, useState } from "react";
import { X } from "lucide-react";
import { getCharacterExpressions, saveCharacterExpressions } from "../api";
import { STANDARD_EXPRESSIONS } from "./expressions";
import { invalidateSquareAvatar } from "./useSquareAvatar";
import { useConfirm } from "../components/useConfirm";
import { SkeletonBar } from "../components/skeleton/Skeleton";

interface ImageGroup {
  id: string;
  dataUrl: string;
  labels: string[];
  fileName?: string;
}

/**
 * 表情管理：按图片列出，给每张图勾选它对应的标准情绪。
 * 同一张图可以勾多个标签；同一个标签只属于一张图。
 */
export function ExpressionManagerModal({
  characterId,
  name,
  onClose,
}: {
  characterId: string;
  name: string;
  onClose: () => void;
}) {
  const [groups, setGroups] = useState<ImageGroup[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const nextId = useRef(1);
  const fileInput = useRef<HTMLInputElement>(null);

  useEffect(() => {
    let alive = true;
    setGroups(null);
    setError(null);
    void getCharacterExpressions(characterId)
      .then((images) => {
        if (!alive) return;
        const byImage = new Map<string, ImageGroup>();
        for (const [label, dataUrl] of Object.entries(images)) {
          if (!dataUrl) continue;
          const existing = byImage.get(dataUrl);
          if (existing) {
            if (!existing.labels.includes(label)) existing.labels.push(label);
          } else {
            byImage.set(dataUrl, {
              id: `existing-${nextId.current++}`,
              dataUrl,
              labels: [label],
            });
          }
        }
        setGroups(Array.from(byImage.values()));
      })
      .catch((e) => {
        if (!alive) return;
        setGroups([]);
        setError(`读取表情失败：${String(e)}`);
      });
    return () => {
      alive = false;
    };
  }, [characterId]);

  const addFiles = (files: FileList | null) => {
    if (!files || files.length === 0) return;
    const selected = Array.from(files).filter((file) =>
      /^image\/(png|apng|jpeg|webp|gif)$/i.test(file.type) || /\.(apng|png|jpe?g|webp|gif)$/i.test(file.name),
    );
    if (selected.length === 0) {
      setError("仅支持 PNG、APNG、JPEG、WebP 或 GIF 图片。");
      return;
    }
    let remaining = selected.length;
    const loaded: ImageGroup[] = [];
    selected.forEach((file) => {
      const reader = new FileReader();
      reader.onerror = () => {
        remaining -= 1;
        if (remaining === 0 && loaded.length > 0) {
          setGroups((prev) => [...(prev ?? []), ...loaded]);
        }
      };
      reader.onload = () => {
        if (typeof reader.result === "string") {
          loaded.push({
            id: `new-${nextId.current++}`,
            dataUrl: reader.result,
            labels: [],
            fileName: file.name,
          });
        }
        remaining -= 1;
        if (remaining === 0) {
          setGroups((prev) => [...(prev ?? []), ...loaded]);
          setError(null);
        }
      };
      reader.readAsDataURL(file);
    });
    if (fileInput.current) fileInput.current.value = "";
  };

  const toggle = (groupId: string, label: string) => {
    setGroups((prev) =>
      (prev ?? []).map((group) => {
        if (group.id === groupId) {
          return {
            ...group,
            labels: group.labels.includes(label)
              ? group.labels.filter((item) => item !== label)
              : [...group.labels, label],
          };
        }
        // 一个标签只指向一张图：在另一张图上勾选时，从旧图上移走。
        return group.labels.includes(label)
          ? { ...group, labels: group.labels.filter((item) => item !== label) }
          : group;
      }),
    );
  };

  const [confirm, confirmDialog] = useConfirm();
  const askRemoveGroup = async (groupId: string) => {
    const group = (groups ?? []).find((g) => g.id === groupId);
    const labels = group && group.labels.length > 0 ? `（对应 ${group.labels.length} 个表情）` : "";
    const ok = await confirm({
      title: "移除表情图片",
      detail: `从列表移除${labels}，点保存后生效；不保存直接关闭则不改动。`,
      action: "移除",
    });
    if (ok) setGroups((prev) => (prev ?? []).filter((g) => g.id !== groupId));
  };

  const save = async () => {
    if (!groups) return;
    const mapping: Record<string, string> = {};
    for (const group of groups) {
      for (const label of group.labels) mapping[label] = group.dataUrl;
    }
    setSaving(true);
    setError(null);
    try {
      await saveCharacterExpressions(characterId, mapping);
      // 头部、列表、聊天、PresenceStrip 共用缓存，保存后一起刷新。
      invalidateSquareAvatar(characterId);
      onClose();
    } catch (e) {
      setError(`保存失败：${String(e)}`);
    } finally {
      setSaving(false);
    }
  };

  const assignedCount = (groups ?? []).reduce((sum, group) => sum + group.labels.length, 0);

  return (
    <>
    {confirmDialog}
    <div
      className="fixed inset-0 z-[1600] flex items-center justify-center bg-scrim p-3"
      role="dialog"
      aria-modal="true"
      aria-label="表情管理"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !saving) onClose();
      }}
    >
      <div className="flex max-h-[92vh] w-full max-w-[720px] flex-col overflow-hidden rounded-xl border bg-background shadow-xl">
        <div className="flex items-center justify-between border-b px-4 py-3">
          <div className="min-w-0">
            <h2 className="text-sm font-semibold">表情管理</h2>
            <p className="truncate text-caption text-muted-foreground">
              {name || characterId} · 已指定 {assignedCount} / 28 种情绪
            </p>
          </div>
          <button
            type="button"
            aria-label="关闭表情管理"
            disabled={saving}
            onClick={onClose}
            className="rounded p-1 hover:bg-muted disabled:opacity-50"
          >
            <X className="size-4" />
          </button>
        </div>

        <div className="min-h-0 flex-1 overflow-y-auto px-4 py-3">
          <div className="mb-3 flex flex-wrap items-center gap-2">
            <input
              ref={fileInput}
              id={`expression-files-${characterId}`}
              type="file"
              accept="image/png,image/apng,image/jpeg,image/webp,image/gif,.apng"
              multiple
              className="sr-only"
              onChange={(e) => addFiles(e.target.files)}
            />
            <label
              htmlFor={`expression-files-${characterId}`}
              className="inline-flex cursor-pointer items-center rounded-md border px-3 py-1.5 text-xs hover:bg-muted"
            >
              添加表情图片
            </label>
            <span className="text-caption text-muted-foreground">
              支持 PNG / APNG / GIF / WebP；一张图可勾选多个情绪。
            </span>
          </div>

          <p className="mb-3 rounded-md bg-muted/50 px-3 py-2 text-caption text-muted-foreground">
            未指定的情绪使用「平静」的图；「平静」也未指定时使用默认头像。情绪正文仍保留模型写出的补充文字，
            只有冒号前的标准标签决定图片。一张都不配时与以前完全相同。
          </p>

          {groups === null ? (
            <div role="status" aria-busy="true" aria-label="读取中" data-testid="expressions-skeleton" className="space-y-3">
              {[0, 1].map((i) => (
                <div key={i} className="flex items-start gap-3 rounded-lg border p-3">
                  <SkeletonBar className="size-20 shrink-0" />
                  <div className="min-w-0 flex-1 space-y-2">
                    <SkeletonBar className="h-3 w-1/3" />
                    <SkeletonBar className="h-7 w-full" />
                  </div>
                </div>
              ))}
            </div>
          ) : groups.length === 0 ? (
            <div className="rounded-lg border border-dashed py-10 text-center text-xs text-muted-foreground">
              还没有表情图。点击「添加表情图片」开始配置。
            </div>
          ) : (
            <div className="space-y-3">
              {groups.map((group) => (
                <div key={group.id} className="rounded-lg border p-3">
                  <div className="flex items-start gap-3">
                    <img
                      src={group.dataUrl}
                      alt={group.fileName ?? "表情图片"}
                      className="size-20 shrink-0 rounded-md border object-contain"
                    />
                    <div className="min-w-0 flex-1">
                      <div className="mb-2 flex items-center justify-between gap-2">
                        <span className="truncate text-xs text-muted-foreground">
                          {group.fileName ?? "已导入图片"}
                        </span>
                        <button
                          type="button"
                          onClick={() => void askRemoveGroup(group.id)}
                          className="shrink-0 rounded px-2 py-0.5 text-caption text-destructive hover:bg-destructive-soft"
                        >
                          移除
                        </button>
                      </div>
                      <div className="grid grid-cols-2 gap-x-3 gap-y-1 sm:grid-cols-4">
                        {STANDARD_EXPRESSIONS.map((expression) => {
                          const checked = group.labels.includes(expression.label);
                          return (
                            <label
                              key={expression.label}
                              className="flex cursor-pointer items-center gap-1.5 text-caption"
                              title={expression.label}
                            >
                              <input
                                type="checkbox"
                                checked={checked}
                                aria-label={`${group.fileName ?? "表情"}：${expression.name}`}
                                onChange={() => toggle(group.id, expression.label)}
                                className="size-3.5 accent-primary"
                              />
                              <span>{expression.name}</span>
                            </label>
                          );
                        })}
                      </div>
                    </div>
                  </div>
                </div>
              ))}
            </div>
          )}
          {error ? (
            <p role="alert" className="mt-3 text-xs text-destructive">
              {error}
            </p>
          ) : null}
        </div>

        <div className="flex items-center justify-end gap-2 border-t px-4 py-3">
          <button
            type="button"
            disabled={saving}
            onClick={onClose}
            className="rounded-md border px-3 py-1.5 text-xs hover:bg-muted disabled:opacity-50"
          >
            取消
          </button>
          <button
            type="button"
            disabled={saving || groups === null}
            onClick={() => void save()}
            className="rounded-md bg-primary px-3 py-1.5 text-xs text-primary-foreground hover:opacity-90 disabled:opacity-50"
          >
            {saving ? "保存中…" : "保存表情"}
          </button>
        </div>
      </div>
    </div>
    </>
  );
}

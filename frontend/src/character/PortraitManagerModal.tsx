/**
 * 立绘管理弹窗 —— 角色卡「立绘」那一行的齿轮入口，立绘的唯一综合入口。
 *
 * 暂存模型（重大变更，2026-11 定）：
 * - 上传 / 截取立绘 / 截取头像都只在内存里，磁盘文件和版本链一动不动；
 * - 只有「保存」是一次「改角色」：一次原子写入 + 版本链上一条 revision；
 * - 没保存就关掉 = 放弃操作 —— 这是语义，不是丢数据。
 *
 * 版本语义只有角色卡这一套，不分叉：这里的版本号就是 `card_revisions` 的版本号，
 * 归档目录 `v{n}` 的 n 就是「取代那一代的那条 revision」的号，回滚走卡片回滚
 * （立绘感知：目标世代的文件会从归档里恢复回来）。
 */

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useBackGuard } from "../layout/useBackGuard";
import { Crop, RotateCcw, Settings, Trash2, Upload, X } from "lucide-react";
import {
  deletePortraitVersion,
  getCardHistory,
  getCharacterAvatar,
  getCharacterPortraitRaw,
  listPortraitVersions,
  rollbackCardVersion,
  saveCharacterPortrait,
  type CardVersionDto,
  type PortraitVersionDto,
} from "../api";
import {
  DEFAULT_AVATAR_CROP,
  bakePortraitCrop,
  importPortraitFile,
  renderAvatarSquare,
  type AvatarCrop,
  type RectCrop,
} from "./portrait";
import { AvatarBadge } from "./AvatarBadge";
import { useSquareAvatar } from "./useSquareAvatar";
import { CropEditor } from "../layout/CropEditor";

/** 一次未保存的编辑攒在内存里的东西（null = 内存里没有暂存）。 */
interface Staging {
  /** 新上传的原图 data URL；null = 原图不动。 */
  raw: string | null;
  /** 立绘取景框（该次保存的完整状态，null = 全图）。 */
  portraitCrop: RectCrop | null;
  /** 头像取景框（1:1，该次保存的完整状态）。 */
  avatarCrop: AvatarCrop;
  /** 已烤好的立绘；null = 保存时按「原图即立绘」处理。 */
  portraitBaked: string | null;
  /** 已烤好的 1:1 头像；null = 头像不动。 */
  avatarBaked: string | null;
  /**
   * 单独上传的头像原图（与立绘分开的一张）；null = 头像从立绘原图里截。
   * 只在内存里：落盘的只有截好的方形头像，所以以后想重截这张，要再传一次。
   */
  avatarSource: string | null;
  /** 保存时把三个槽一起清空。 */
  cleared: boolean;
}

export interface PortraitManagerModalProps {
  characterId: string;
  /** 回落首字用的名字（头像预览）。 */
  name: string;
  /** 草稿角色（还没落盘）没有卡目录，也没有版本链：弹窗只说明，不给操作。 */
  isDraft: boolean;
  /** 卡片当前存的取景框，作为暂存的起点（保存时是全量状态，不是补丁）。 */
  loadedPortraitCrop: RectCrop | null;
  loadedAvatarCrop: AvatarCrop;
  onClose: () => void;
  /** 落盘 / 回滚 / 删档之后：外部重读卡片与立绘。 */
  onChanged: () => void;
  /** 内存里有暂存 → 外部的「未保存改动」守卫要看它。 */
  onDirtyChange: (dirty: boolean) => void;
  /** 「保存并继续」要在导航前落盘：把弹窗的保存函数交出去。 */
  saveRef: { current: (() => Promise<boolean>) | null };
}

function formatTime(millis: number | null): string {
  if (millis === null) return "";
  return new Date(millis).toLocaleString();
}

export function PortraitManagerModal({
  characterId,
  name,
  isDraft,
  loadedPortraitCrop,
  loadedAvatarCrop,
  onClose,
  onChanged,
  onDirtyChange,
  saveRef,
}: PortraitManagerModalProps) {
  const [loaded, setLoaded] = useState<{ raw: string | null; portrait: string | null }>({
    raw: null,
    portrait: null,
  });
  const [staged, setStaged] = useState<Staging | null>(null);
  const [audit, setAudit] = useState<CardVersionDto[]>([]);
  const [archives, setArchives] = useState<PortraitVersionDto[]>([]);
  const [crop, setCrop] = useState<"portrait" | "avatar" | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [pending, setPending] = useState<{
    title: string;
    detail: string;
    action: string;
    run: () => Promise<void>;
  } | null>(null);
  const fileRef = useRef<HTMLInputElement>(null);
  const avatarFileRef = useRef<HTMLInputElement>(null);
  const savedAvatar = useSquareAvatar(characterId);

  /** 卡目录里现在读得到的三张图 + 链上的立绘 revision + 归档世代。 */
  const reload = useCallback(async () => {
    const [raw, portrait, history, versions] = await Promise.all([
      getCharacterPortraitRaw(characterId).catch(() => null),
      getCharacterAvatar(characterId).catch(() => null),
      getCardHistory(characterId).catch(() => []),
      listPortraitVersions(characterId).catch(() => []),
    ]);
    setLoaded({ raw, portrait });
    setAudit(history.filter((r) => r.reason.startsWith("portrait")).reverse());
    setArchives(versions);
  }, [characterId]);

  useEffect(() => {
    if (isDraft) return;
    void reload();
  }, [isDraft, reload]);

  useEffect(() => {
    onDirtyChange(staged !== null);
  }, [staged, onDirtyChange]);

  const base = useCallback(
    (): Staging => ({
      raw: null,
      portraitCrop: loadedPortraitCrop,
      avatarCrop: loadedAvatarCrop,
      portraitBaked: null,
      avatarBaked: null,
      avatarSource: null,
      cleared: false,
    }),
    [loadedPortraitCrop, loadedAvatarCrop],
  );

  /** 第一次暂存以「卡上现在的状态」起步，之后各次只改自己那一项。 */
  const stage = useCallback(
    (change: (s: Staging) => Staging) => setStaged((prev) => change(prev ?? base())),
    [base],
  );

  // 裁剪器永远开在原图上；老卡没有 raw 时退到已存的立绘（唯一的例外，
  // 因为那种卡根本没有原图可退）。暂存里有新原图就用它。
  const editSource = staged?.raw ?? loaded.raw ?? loaded.portrait;
  // 头像的裁剪源：单独传过头像图就用它，否则和立绘同一张原图。
  const avatarEditSource = staged?.avatarSource ?? editSource;
  const previewPortrait = staged?.cleared ? null : (staged?.portraitBaked ?? staged?.raw ?? loaded.portrait);
  const previewAvatar = staged?.cleared ? null : (staged?.avatarBaked ?? savedAvatar);
  const hasSavedArt = loaded.raw !== null || loaded.portrait !== null;

  const pickFile = useCallback(async (file: File) => {
    setError(null);
    const result = await importPortraitFile(file);
    if (result.error) {
      setError(result.error);
      return;
    }
    const square = await renderAvatarSquare(result.asset, 512);
    setStaged({
      raw: result.asset.dataUrl,
      portraitCrop: null,
      avatarCrop: result.asset.avatar,
      portraitBaked: null,
      avatarBaked: square,
      avatarSource: null,
      cleared: false,
    });
    setNotice("新原图已暂存，头像也按新图重新截取。保存后才会保留。");
  }, []);

  /** 头像单独用一张图（作者 2026-12-11：头像和立绘可以是两张图）。 */
  const pickAvatarFile = useCallback(
    async (file: File) => {
      setError(null);
      const result = await importPortraitFile(file);
      if (result.error) {
        setError(result.error);
        return;
      }
      const square = await renderAvatarSquare(result.asset, 512);
      stage((s) => ({
        ...s,
        avatarSource: result.asset.dataUrl,
        avatarCrop: result.asset.avatar,
        avatarBaked: square,
        cleared: false,
      }));
      setNotice("头像已换成单独的一张图并暂存，可以再截取头像调整取景。保存后才会保留。");
    },
    [stage],
  );

  const confirmCrop = useCallback(
    async (value: AvatarCrop | RectCrop) => {
      const target = crop;
      setCrop(null);
      const src = target === "avatar" ? avatarEditSource : editSource;
      if (!target || !src) return;
      if (target === "portrait") {
        const rc = value as RectCrop;
        const baked = await bakePortraitCrop(
          { dataUrl: src, naturalWidth: 0, naturalHeight: 0, avatar: DEFAULT_AVATAR_CROP },
          rc,
        );
        stage((s) => ({ ...s, portraitCrop: rc, portraitBaked: baked, cleared: false }));
        setNotice("立绘已暂存。保存后才会保留。");
      } else {
        const ac = value as AvatarCrop;
        const square = await renderAvatarSquare({ dataUrl: src, avatar: ac }, 512);
        stage((s) => ({ ...s, avatarCrop: ac, avatarBaked: square }));
        setNotice("头像已暂存。保存后才会保留。");
      }
    },
    [crop, editSource, avatarEditSource, stage],
  );

  /** 一次原子落盘：把内存里的这套状态写进磁盘 + 版本链。 */
  const commit = useCallback(
    async (s: Staging): Promise<boolean> => {
      setBusy(true);
      setError(null);
      setNotice(null);
      const rawOut = s.cleared ? "" : s.raw;
      const portraitOut = s.cleared ? "" : (s.portraitBaked ?? s.raw);
      const avatarOut = s.cleared ? "" : s.avatarBaked;
      const reason = s.cleared
        ? "portrait: 清除立绘"
        : s.raw
          ? "portrait: 更换立绘"
          : "portrait: 保存取景";
      try {
        const outcome = await saveCharacterPortrait(
          characterId,
          rawOut,
          portraitOut,
          avatarOut,
          s.cleared ? null : s.portraitCrop,
          s.cleared ? null : s.avatarCrop,
          reason,
        );
        setStaged(null);
        setNotice(
          `已保存为 v${outcome.summary.version}` +
            (outcome.archived_into ? `，上一世代归档为 v${outcome.archived_into}` : ""),
        );
        await reload();
        onChanged();
        return true;
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
        return false;
      } finally {
        setBusy(false);
      }
    },
    [characterId, reload, onChanged],
  );

  const save = useCallback(
    () => (staged ? commit(staged) : Promise.resolve(false)),
    [staged, commit],
  );

  useEffect(() => {
    saveRef.current = save;
    return () => {
      saveRef.current = null;
    };
  }, [save, saveRef]);

  const rollbackTo = useCallback(
    async (version: number) => {
      setBusy(true);
      setError(null);
      setNotice(null);
      try {
        // reason 必须以 `portrait` 开头：后端按「目标之后第一条立绘 revision」
        // 定位要恢复哪一代归档，回滚自身也算一次立绘变更。
        const report = await rollbackCardVersion(characterId, version, `portrait: 回滚到 v${version}`);
        setStaged(null);
        setNotice(`已回滚到 v${version}${report ? ` —— ${report}` : ""}`);
        await reload();
        onChanged();
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      } finally {
        setBusy(false);
      }
    },
    [characterId, reload, onChanged],
  );

  const deleteArchive = useCallback(
    async (version: number) => {
      setError(null);
      try {
        await deletePortraitVersion(characterId, version);
        setArchives((prev) => prev.filter((a) => a.version !== version));
        setNotice(`已删除归档 v${version}`);
      } catch (e) {
        setError(e instanceof Error ? e.message : String(e));
      }
    },
    [characterId],
  );

  const requestClose = useCallback(() => {
    if (staged) {
      setPending({
        title: "有未保存的立绘修改",
        detail: "关闭后未保存的修改会丢弃，已有文件与历史记录不改变。",
        action: "放弃并关闭",
        run: async () => onClose(),
      });
      return;
    }
    onClose();
  }, [staged, onClose]);

  // 返回键走 `requestClose`：立绘暂存未保存时会先问一句。
  useBackGuard(requestClose);

  const btnStyle = useMemo(
    () => ({ padding: "4px 10px", fontSize: "var(--text-caption)", borderRadius: "var(--radius-md)", cursor: busy ? "wait" : "pointer" }),
    [busy],
  );

  return (
    <div
      style={{
        position: "fixed",
        inset: 0,
        zIndex: 1500,
        display: "flex",
        alignItems: "center",
        justifyContent: "center",
        background: "var(--scrim)",
        // 让出系统栏与软键盘；面板 maxHeight 按 100% 取剩下的区域。
        paddingTop: "var(--safe-top)",
        paddingLeft: "var(--safe-left)",
        paddingRight: "var(--safe-right)",
        paddingBottom: "calc(var(--safe-bottom) + var(--ime-bottom))",
        boxSizing: "border-box",
      }}
      onClick={requestClose}
    >
      <div
        onClick={(e) => e.stopPropagation()}
        style={{
          width: 680,
          maxWidth: "calc(100% - 1rem)",
          maxHeight: "calc(100% - 1rem)",
          overflowY: "auto",
          background: "var(--background)",
          border: "1px solid var(--border)",
          borderRadius: "var(--radius-xl)",
          padding: 18,
          color: "var(--foreground)",
          boxShadow: "var(--shadow-dialog)",
        }}
      >
        <div className="flex items-center gap-2" style={{ marginBottom: 12 }}>
          <Settings style={{ width: 15, height: 15, color: "var(--muted-foreground)" }} />
          <span style={{ fontSize: "var(--text-sm)", fontWeight: 600 }}>立绘管理</span>
          <span style={{ fontSize: "var(--text-caption)", color: "var(--subtle-foreground)" }}>
            上传和裁剪在保存前不生效，保存后记一次版本
          </span>
          <button
            onClick={requestClose}
            style={{ marginLeft: "auto", background: "transparent", border: "none", color: "var(--muted-foreground)", cursor: "pointer" }}
            aria-label="关闭"
          >
            <X style={{ width: 16, height: 16 }} />
          </button>
        </div>

        {isDraft && (
          <p style={{ fontSize: "var(--text-xs)", color: "var(--destructive)", marginBottom: 12 }}>
            角色尚未保存。立绘需待角色创建完成后保存。
          </p>
        )}

        {/* ── 预览 + 动作 ───────────────────────────────────────────── */}
        <div className="flex gap-4" style={{ alignItems: "flex-start" }}>
          <div
            style={{
              width: 180,
              height: 240,
              flexShrink: 0,
              borderRadius: "var(--radius-lg)",
              border: "1px solid var(--border-hairline)",
              background: "var(--accent)",
              display: "flex",
              alignItems: "center",
              justifyContent: "center",
              overflow: "hidden",
            }}
          >
            {previewPortrait ? (
              <img src={previewPortrait} alt="" style={{ width: "100%", height: "100%", objectFit: "contain" }} />
            ) : (
              <span style={{ fontSize: "var(--text-caption)", color: "var(--subtle-foreground)" }}>无立绘</span>
            )}
          </div>
          <div className="flex-1 min-w-0">
            <div className="flex items-center gap-2" style={{ marginBottom: 10 }}>
              <AvatarBadge src={previewAvatar} name={name} size={40} />
              <span style={{ fontSize: "var(--text-caption)", color: "var(--subtle-foreground)" }}>
                头像（1:1，取景好的一张）
              </span>
              {staged && (
                <span style={{ marginLeft: "auto", fontSize: "var(--text-caption)", color: "var(--info)" }}>
                  有未保存的暂存
                </span>
              )}
            </div>

            <input
              ref={fileRef}
              type="file"
              accept="image/png,image/jpeg,image/webp"
              className="hidden"
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) void pickFile(f);
                e.target.value = "";
              }}
            />
            <input
              ref={avatarFileRef}
              type="file"
              accept="image/png,image/jpeg,image/webp"
              className="hidden"
              data-testid="avatar-file-input"
              onChange={(e) => {
                const f = e.target.files?.[0];
                if (f) void pickAvatarFile(f);
                e.target.value = "";
              }}
            />
            <div className="flex flex-wrap gap-2">
              <button
                onClick={() => fileRef.current?.click()}
                disabled={isDraft || busy}
                className="cm-btn"
                style={{ ...btnStyle, display: "inline-flex", alignItems: "center", gap: 5, opacity: isDraft ? 0.4 : 1 }}
              >
                <Upload style={{ width: 12, height: 12 }} />
                {hasSavedArt ? "更换原图" : "上传原图"}
              </button>
              <button
                onClick={() => setCrop("portrait")}
                disabled={isDraft || busy || !editSource}
                className="cm-btn"
                style={{ ...btnStyle, display: "inline-flex", alignItems: "center", gap: 5, opacity: !editSource ? 0.4 : 1 }}
                title="在原图上取景，剪出来的是独立的一张立绘"
              >
                <Crop style={{ width: 12, height: 12 }} />
                截取立绘
              </button>
              <button
                onClick={() => setCrop("avatar")}
                disabled={isDraft || busy || !avatarEditSource}
                className="cm-btn"
                style={{ ...btnStyle, display: "inline-flex", alignItems: "center", gap: 5, opacity: !avatarEditSource ? 0.4 : 1 }}
                title="取 1:1 方框，用于列表 / 聊天的圆头像"
              >
                <Crop style={{ width: 12, height: 12 }} />
                截取头像
              </button>
              <button
                onClick={() => avatarFileRef.current?.click()}
                disabled={isDraft || busy}
                className="cm-btn"
                style={{ ...btnStyle, display: "inline-flex", alignItems: "center", gap: 5, opacity: isDraft ? 0.4 : 1 }}
                title="头像用另一张图，和立绘分开"
              >
                <Upload style={{ width: 12, height: 12 }} />
                单独上传头像
              </button>
              <button
                onClick={() => void save()}
                disabled={!staged || busy}
                className="cm-btn-accent"
                style={{ ...btnStyle, opacity: staged ? 1 : 0.4 }}
              >
                {busy ? "处理中…" : "保存"}
              </button>
              {staged && (
                <button
                  onClick={() => {
                    setStaged(null);
                    setNotice("已放弃未保存的修改");
                  }}
                  className="cm-btn"
                  style={btnStyle}
                >
                  放弃暂存
                </button>
              )}
            </div>

            {hasSavedArt && !isDraft && (
              <button
                onClick={() =>
                  setPending({
                    title: "清除当前立绘",
                    detail: "原图、立绘、头像三项一并清空，并生成一条版本记录。已归档的世代不受影响。",
                    action: "清除并保存",
                    run: async () => {
                      const clearing: Staging = { ...base(), cleared: true };
                      setStaged(clearing);
                      await commit(clearing);
                    },
                  })
                }
                className="cm-btn-danger"
                style={{ ...btnStyle, marginTop: 10 }}
              >
                清除当前立绘
              </button>
            )}

            {error && (
              <p style={{ marginTop: 10, fontSize: "var(--text-caption)", color: "var(--destructive)" }}>{error}</p>
            )}
            {notice && (
              <p style={{ marginTop: 10, fontSize: "var(--text-caption)", color: "var(--muted-foreground)" }}>{notice}</p>
            )}
          </div>
        </div>

        {/* ── 版本审计（角色卡链上关于立绘的那些 revision）────────────── */}
        <div style={{ marginTop: 18 }}>
          <div style={{ fontSize: "var(--text-xs)", fontWeight: 600, marginBottom: 6 }}>版本审计</div>
          {audit.length === 0 ? (
            <p style={{ fontSize: "var(--text-caption)", color: "var(--subtle-foreground)" }}>
              尚无立绘保存记录。版本号与角色卡共用。
            </p>
          ) : (
            <div style={{ display: "flex", flexDirection: "column", gap: 4 }}>
              {audit.map((r) => (
                <div
                  key={r.version}
                  className="flex items-center gap-2"
                  style={{
                    padding: "6px 10px",
                    fontSize: "var(--text-caption)",
                    border: "1px solid var(--border-hairline)",
                    borderRadius: "var(--radius-md)",
                    background: r.is_head ? "var(--accent)" : "transparent",
                  }}
                >
                  <span style={{ fontWeight: 600, minWidth: 42 }}>v{r.version}</span>
                  <span className="flex-1 min-w-0" style={{ color: "var(--muted-foreground)" }}>
                    {r.reason}
                    {r.is_head ? "（当前）" : ""}
                  </span>
                  <span style={{ color: "var(--subtle-foreground)" }}>{formatTime(r.recorded_at)}</span>
                  {!r.is_head && (
                    <button
                      onClick={() =>
                        setPending({
                          title: `回滚到 v${r.version}`,
                          detail:
                            "整张卡片回到 v" +
                            r.version +
                            "（不只是立绘），并把这一代当前立绘归档、把 v" +
                            r.version +
                            " 的世代从归档恢复回来。回滚是追加一条新版本，历史不会被抹掉。",
                          action: "回滚这一版",
                          run: async () => rollbackTo(r.version),
                        })
                      }
                      disabled={busy || staged !== null}
                      className="cm-btn"
                      style={{ ...btnStyle, padding: "2px 8px", display: "inline-flex", alignItems: "center", gap: 4, opacity: staged ? 0.4 : 1 }}
                      title={staged ? "先保存或放弃内存里的暂存，再回滚" : "卡片与立绘一起回到这一版"}
                    >
                      <RotateCcw style={{ width: 11, height: 11 }} />
                      回滚
                    </button>
                  )}
                </div>
              ))}
            </div>
          )}
        </div>

        {/* ── 已归档世代（被取代时整体存进 {id}_old/v{n}/ 的那些）──────── */}
        {archives.length > 0 && (
          <div style={{ marginTop: 18 }}>
            <div style={{ fontSize: "var(--text-xs)", fontWeight: 600, marginBottom: 6 }}>已归档世代</div>
            <div style={{ display: "flex", flexDirection: "column", gap: 6 }}>
              {archives.map((a) => (
                <div
                  key={a.version}
                  className="flex items-center gap-3"
                  style={{ padding: "6px 10px", fontSize: "var(--text-caption)", border: "1px solid var(--border-hairline)", borderRadius: "var(--radius-md)" }}
                >
                  <div className="flex gap-1" style={{ flexShrink: 0 }}>
                    {[a.raw, a.portrait, a.avatar].map((thumb, i) =>
                      thumb ? (
                        <img
                          key={i}
                          src={thumb}
                          alt=""
                          style={{ width: 34, height: 34, objectFit: "cover", borderRadius: "var(--radius-sm)" }}
                        />
                      ) : (
                        <div
                          key={i}
                          style={{
                            width: 34,
                            height: 34,
                            borderRadius: "var(--radius-sm)",
                            background: "var(--accent)",
                            display: "flex",
                            alignItems: "center",
                            justifyContent: "center",
                            fontSize: "var(--text-micro)",
                            color: "var(--subtle-foreground)",
                          }}
                        >
                          {["原", "立", "像"][i]}
                        </div>
                      ),
                    )}
                  </div>
                  <div className="flex-1 min-w-0">
                    <div style={{ color: "var(--muted-foreground)" }}>
                      v{a.version}
                      {a.card_version !== null ? `（被 v${a.card_version} 取代）` : "（旧实现归档，无版本号）"}
                    </div>
                    <div style={{ color: "var(--subtle-foreground)" }}>
                      {a.reason ?? ""} {a.recorded_at !== null ? formatTime(a.recorded_at) : ""}
                    </div>
                  </div>
                  <button
                    onClick={() =>
                      setPending({
                        title: `删除归档 v${a.version}`,
                        detail: "永久删除该世代的归档目录，操作不可撤销。当前立绘不受影响；回滚到更早版本时，该世代的图片无法恢复。",
                        action: "删除",
                        run: async () => deleteArchive(a.version),
                      })
                    }
                    disabled={busy}
                    className="cm-btn-danger"
                    style={{ ...btnStyle, padding: "2px 8px" }}
                  >
                    <Trash2 style={{ width: 11, height: 11 }} />
                  </button>
                </div>
              ))}
            </div>
          </div>
        )}

        {/* ── 就地确认条（回滚 / 删档 / 清除 / 放弃暂存）────────────────── */}
        {pending && (
          <div
            style={{
              marginTop: 16,
              padding: "12px 14px",
              border: "1px solid var(--border)",
              borderRadius: "var(--radius-lg)",
              background: "var(--accent)",
            }}
          >
            <div style={{ fontSize: "var(--text-xs)", marginBottom: 4 }}>{pending.title}</div>
            <div style={{ fontSize: "var(--text-caption)", color: "var(--muted-foreground)", marginBottom: 10 }}>{pending.detail}</div>
            <div className="flex gap-2" style={{ justifyContent: "flex-end" }}>
              <button className="cm-btn" style={btnStyle} onClick={() => setPending(null)}>
                取消
              </button>
              <button
                className="cm-btn-danger-solid"
                style={btnStyle}
                onClick={() => {
                  const action = pending.run;
                  setPending(null);
                  void action();
                }}
              >
                {pending.action}
              </button>
            </div>
          </div>
        )}
      </div>

      {crop && (crop === "avatar" ? avatarEditSource : editSource) && (
        <CropEditor
          src={(crop === "avatar" ? avatarEditSource : editSource) as string}
          initial={
            crop === "avatar"
              ? (staged?.avatarCrop ?? loadedAvatarCrop)
              : (staged?.portraitCrop ?? loadedPortraitCrop ?? { x: 0, y: 0, w: 1, h: 1 })
          }
          square={crop === "avatar"}
          onConfirm={(value) => void confirmCrop(value)}
          onCancel={() => setCrop(null)}
        />
      )}
    </div>
  );
}

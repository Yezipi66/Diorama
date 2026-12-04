/**
 * 车卡提案审批面板 —— 自动车卡生成的暂存区（阶段 1 纯文本）。
 *
 * 提案不落盘：同意才发号落卡，拒绝即丢弃，「同意并加入世界」在批准后
 * 还会用新角色重启对话。展开后能读原图、裁立绘 / 头像，批准时才烤出
 * 派生图一并落盘；没有原图的纯文本提案直接按文本批准。
 */
import { useCallback, useEffect, useState } from "react";
import {
  approveAndJoin,
  approveCardProposal,
  fillCardDraft,
  getCardProposalRaw,
  listCardProposals,
  rejectCardProposal,
  type CardProposalDto,
} from "../api";
import { CARD_FIELDS, DASH, type CharacterCardData } from "../character/types";
import {
  DEFAULT_AVATAR_CROP,
  bakePortraitCrop,
  renderAvatarSquare,
  type AvatarCrop,
  type RectCrop,
} from "./portrait";
import { CropEditor } from "../layout/CropEditor";

/** 整帧：用户没裁过立绘时的初始框（和 CropEditor 内部的全帧一致）。 */
const FULL_RECT: RectCrop = { x: 0, y: 0, w: 1, h: 1 };

const IMPORTANCE_LABELS: Record<CardProposalDto["importance"], string> = {
  one_shot: "一次性",
  minor: "次要",
  major: "重要",
  protagonist: "主角",
};

const CALLER_LABELS: Record<CardProposalDto["caller"], string> = {
  user: "用户",
  chat: "对话",
  director: "导演",
};

export interface CardProposalPanelProps {
  cardsDir: string;
  onApproved?: (characterId: string) => void;
  onClose?: () => void;
}

export function CardProposalPanel({ cardsDir, onApproved, onClose }: CardProposalPanelProps) {
  const [proposals, setProposals] = useState<CardProposalDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // 任一请求在途时锁住全部动作按钮，避免同一条提案被连点两次。
  const [busyId, setBusyId] = useState<string | null>(null);
  const [viewingId, setViewingId] = useState<string | null>(null);
  // 原图按提案暂存：展开时才去读（`""` = 这条提案没有原图）。
  const [rawById, setRawById] = useState<Record<string, string>>({});
  const [rawLoadingId, setRawLoadingId] = useState<string | null>(null);
  // 裁剪框按提案暂存：只存框，不在这里烤图 —— 批准时才派生。
  const [cropsById, setCropsById] = useState<Record<string, { portraitCrop?: RectCrop; avatarCrop?: AvatarCrop }>>({});
  // 当前开着的裁剪器：哪条提案 + 立绘（false）还是头像（true）。
  const [editor, setEditor] = useState<{ proposalId: string; square: boolean } | null>(null);
  /**
   * 保存时是否同时把新角色加入当前世界。
   *
   * 一个勾选，不是第二个按钮：两阶段统一之后，「入库」与「入库并加入世界」是同一个
   * 动作的两种去向，摆成两个按钮会让人以为它们是两件事。
   */
  const [joinWorld, setJoinWorld] = useState(false);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setProposals(await listCardProposals(cardsDir));
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, [cardsDir]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  /** 展开 / 收起：展开时按需读原图（读过的不再读）。 */
  /**
   * 把草稿变成成品：**唯一花钱且不可逆**的动作。
   *
   * 成功后草稿被消耗、列表里换成成品（id 会变），刷新即可。失败时草稿原样留着，
   * 用户可以改完意图再点一次。
   */
  const generate = useCallback(
    async (proposalId: string) => {
      setBusyId(proposalId);
      setError(null);
      setNotice(null);
      try {
        await fillCardDraft(cardsDir, proposalId);
        setNotice("已生成，请查看后决定保存或丢弃");
        await refresh();
      } catch (e) {
        setError(String(e));
      } finally {
        setBusyId(null);
      }
    },
    [cardsDir, refresh],
  );

  const toggleView = useCallback(
    async (proposalId: string) => {
      if (viewingId === proposalId) {
        setViewingId(null);
        return;
      }
      setViewingId(proposalId);
      if (rawById[proposalId] !== undefined) return;
      setRawLoadingId(proposalId);
      setError(null);
      try {
        const raw = await getCardProposalRaw(cardsDir, proposalId);
        setRawById((m) => ({ ...m, [proposalId]: raw }));
      } catch (e) {
        setError(String(e));
      } finally {
        setRawLoadingId(null);
      }
    },
    [cardsDir, rawById, viewingId],
  );

  /** 裁剪器确认：把框存进对应提案的槽位（立绘 / 头像各自独立）。 */
  const onCropConfirm = useCallback(
    (crop: AvatarCrop | RectCrop) => {
      if (!editor) return;
      const { proposalId, square } = editor;
      setCropsById((m) => {
        const prev = m[proposalId] ?? {};
        return square
          ? { ...m, [proposalId]: { ...prev, avatarCrop: crop as AvatarCrop } }
          : { ...m, [proposalId]: { ...prev, portraitCrop: crop as RectCrop } };
      });
      setEditor(null);
    },
    [editor],
  );

  const act = useCallback(
    async (proposalId: string, action: "approve" | "reject" | "join") => {
      setBusyId(proposalId);
      setError(null);
      setNotice(null);
      try {
        if (action === "reject") {
          await rejectCardProposal(cardsDir, proposalId);
          setNotice("已拒绝提案");
        } else {
          // 有原图才派生：按当前裁剪框烤立绘与方形头像。没有原图就是纯文本批准，
          // 派生图与裁剪框都交 null/undefined，后端不会凭空造图。
          // 同意前必须确保原图已读——用户可能不点「查看」就直接同意，否则会静默丢图。
          const cached = rawById[proposalId];
          const raw = cached ?? (await getCardProposalRaw(cardsDir, proposalId));
          if (cached === undefined) {
            setRawById((m) => ({ ...m, [proposalId]: raw }));
          }
          let portrait: string | undefined;
          let avatar: string | undefined;
          let portraitCrop: RectCrop | null = null;
          let avatarCrop: AvatarCrop | null = null;
          if (raw) {
            const crops = cropsById[proposalId];
            portraitCrop = crops?.portraitCrop ?? null;
            avatarCrop = crops?.avatarCrop ?? null;
            const [pb, ab] = await Promise.all([
              bakePortraitCrop(
                { dataUrl: raw, naturalWidth: 0, naturalHeight: 0, avatar: DEFAULT_AVATAR_CROP },
                crops?.portraitCrop,
              ),
              renderAvatarSquare({ dataUrl: raw, avatar: crops?.avatarCrop ?? DEFAULT_AVATAR_CROP }, 512),
            ]);
            portrait = pb ?? undefined;
            avatar = ab ?? undefined;
          }
          const newId =
            action === "approve"
              ? await approveCardProposal(cardsDir, proposalId, portrait, avatar, portraitCrop, avatarCrop)
              : await approveAndJoin(cardsDir, proposalId, portrait, avatar, portraitCrop, avatarCrop);
          setNotice(
            action === "approve"
              ? `已同意，新角色：${newId}`
              : `已同意并加入世界，对话已用新角色重启：${newId}`,
          );
          onApproved?.(newId);
        }
        await refresh();
      } catch (e) {
        setError(String(e));
      } finally {
        setBusyId(null);
      }
    },
    [cardsDir, onApproved, refresh, rawById, cropsById],
  );

  const busy = busyId !== null;

  return (
    <div
      className="cm-panel"
      style={{ background: "var(--accent)", border: "1px solid var(--border)", color: "var(--foreground)" }}
    >
      <div className="cm-row">
        <span style={{ fontSize: 13, fontWeight: 600 }}>角色卡提案</span>
        <span style={{ marginLeft: "auto", display: "flex", gap: 6 }}>
          <button
            className="cm-btn"
            style={{ padding: "3px 10px", fontSize: 11 }}
            disabled={loading || busy}
            onClick={() => void refresh()}
          >
            刷新
          </button>
          {onClose && (
            <button className="cm-btn" style={{ padding: "3px 10px", fontSize: 11 }} onClick={onClose}>
              关闭
            </button>
          )}
        </span>
      </div>

      {notice && <div style={{ padding: "8px 14px", fontSize: 11, color: "var(--primary)" }}>{notice}</div>}
      {error && <div style={{ padding: "8px 14px", fontSize: 11, color: "var(--destructive)" }}>{error}</div>}

      {loading ? (
        <div style={{ padding: "12px 14px", fontSize: 12, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>加载中…</div>
      ) : proposals.length === 0 ? (
        <div style={{ padding: "12px 14px", fontSize: 12, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>暂无待审批提案</div>
      ) : (
        proposals.map((p) => {
          const expanded = viewingId === p.proposal_id;
          // 旧提案没有 `status`：后端按 generated 读，这里跟着同一个缺省。
          const isDraft = p.status === "draft";
          // 提案卡体没有 character_id；占位 id 只为复用 CARD_FIELDS 的只读渲染。
          const body: CharacterCardData = { ...p.card, character_id: `proposal-${p.proposal_id}` };
          return (
            <div key={p.proposal_id} style={{ borderTop: "1px solid color-mix(in srgb, var(--border) 50%, transparent)" }}>
              <div className="cm-row" style={{ flexWrap: "wrap" }}>
                <div style={{ flex: 1, minWidth: 160 }}>
                  <div style={{ fontSize: 13, fontWeight: 500 }}>{p.card?.core?.name || "（未命名）"}</div>
                  <div style={{ fontSize: 11, color: "var(--muted-foreground)", marginTop: 2 }}>{p.intent}</div>
                  <div style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", marginTop: 2 }}>
                    重要性：{IMPORTANCE_LABELS[p.importance] ?? p.importance} · 来源：{CALLER_LABELS[p.caller] ?? p.caller}
                  </div>
                </div>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                  {isDraft ? (
                    <>
                      {/* 草稿：还没有卡体可看。两个出口 —— 生成（花钱、不可逆）
                          与拒绝。没有「同意」：进编辑本身就等于不拒绝。 */}
                      <span style={{ fontSize: 10, color: "var(--primary)" }}>草稿</span>
                      <button
                        className="cm-btn-accent"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void generate(p.proposal_id)}
                      >
                        生成
                      </button>
                      <button
                        className="cm-btn-danger"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void act(p.proposal_id, "reject")}
                      >
                        拒绝
                      </button>
                    </>
                  ) : (
                    <>
                      <button
                        className="cm-btn"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        onClick={() => void toggleView(p.proposal_id)}
                      >
                        {expanded ? "收起" : "查看"}
                      </button>
                      <label
                        style={{
                          display: "flex",
                          alignItems: "center",
                          gap: 4,
                          fontSize: 10,
                          color: "var(--muted-foreground)",
                        }}
                      >
                        <input
                          type="checkbox"
                          checked={joinWorld}
                          onChange={(e) => setJoinWorld(e.target.checked)}
                        />
                        同时加入当前世界
                      </label>
                      <button
                        className="cm-btn-accent"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void act(p.proposal_id, joinWorld ? "join" : "approve")}
                      >
                        保存
                      </button>
                      <button
                        className="cm-btn-danger"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void act(p.proposal_id, "reject")}
                      >
                        丢弃
                      </button>
                    </>
                  )}
                </div>
              </div>
              {expanded && (
                <div style={{ padding: "0 14px 10px" }}>
                  {CARD_FIELDS.map((f) => (
                    <div key={f.path} className="cm-row" style={{ padding: "6px 0" }}>
                      <span style={{ fontSize: 11, color: "var(--muted-foreground)", minWidth: 84 }}>{f.label}</span>
                      <span style={{ flex: 1, fontSize: 11, color: "var(--foreground)", whiteSpace: "pre-wrap", textAlign: "right" }}>
                        {f.read(body) || DASH}
                      </span>
                    </div>
                  ))}
                  {rawLoadingId === p.proposal_id ? (
                    <div style={{ padding: "6px 0", fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>读取原图…</div>
                  ) : rawById[p.proposal_id] ? (
                    <div
                      className="cm-row"
                      style={{ padding: "6px 0", flexWrap: "wrap", alignItems: "center", gap: 6 }}
                    >
                      <span style={{ fontSize: 11, color: "var(--muted-foreground)", minWidth: 84 }}>立绘 / 头像</span>
                      <button
                        className="cm-btn"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => setEditor({ proposalId: p.proposal_id, square: false })}
                      >
                        裁剪立绘
                      </button>
                      <button
                        className="cm-btn"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => setEditor({ proposalId: p.proposal_id, square: true })}
                      >
                        裁剪头像
                      </button>
                      {cropsById[p.proposal_id]?.portraitCrop && (
                        <span style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>立绘已裁</span>
                      )}
                      {cropsById[p.proposal_id]?.avatarCrop && (
                        <span style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>头像已裁</span>
                      )}
                    </div>
                  ) : (
                    <div style={{ padding: "6px 0", fontSize: 11, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)" }}>
                      {rawById[p.proposal_id] === "" ? "无原图（纯文本提案）" : null}
                    </div>
                  )}
                </div>
              )}
            </div>
          );
        })
      )}

      {editor && rawById[editor.proposalId] ? (
        <CropEditor
          src={rawById[editor.proposalId]}
          square={editor.square}
          initial={
            editor.square
              ? (cropsById[editor.proposalId]?.avatarCrop ?? DEFAULT_AVATAR_CROP)
              : (cropsById[editor.proposalId]?.portraitCrop ?? FULL_RECT)
          }
          onConfirm={onCropConfirm}
          onCancel={() => setEditor(null)}
        />
      ) : null}
    </div>
  );
}
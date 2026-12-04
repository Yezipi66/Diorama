/**
 * 车卡提案面板 —— 自动车卡生成的暂存区。
 *
 * # 一条提案就是一张**已经填好的表单**
 *
 * 所以审核与「新建角色」用的是同一套字段行（`CardFieldRow`）：角色或导演提的请求
 * 先把意图摆进来，用户打开它、改两行、再决定要不要花这笔钱；软件用户自己点「生成」
 * 的那条路，落到这里时字段已经由模型填满了。
 *
 * 两态与出口：
 *
 * - **草稿**：只有意图与参数。出口是「生成」（唯一花钱且不可逆）与「拒绝」。
 * - **已生成**：卡体在 `.pending/` 里。出口是「保存」（带发号落盘）与「丢弃」。
 *
 * 改过的值两条路都要能落进去：草稿改的是输入（意图 / 等级 / 提示），走
 * `fillCardDraft` 的 `edits`；成品改的是字段，走 `approveCardProposal` 的 `edits`。
 * 少了这一段，界面就变成「改了保存不上」。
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
import { CARD_FIELDS, type CharacterCardData } from "../character/types";
import { AutoTextarea, CardFieldRow } from "../character/CardFieldRow";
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
  user: "软件用户",
  chat: "对话角色",
  director: "导演",
};

/** 草稿上可以改的四行输入。 */
interface DraftInputs {
  intent: string;
  importance: CardProposalDto["importance"];
  nameHint: string;
  speciesHint: string;
}

function draftInputsOf(p: CardProposalDto): DraftInputs {
  return {
    intent: p.intent,
    importance: p.importance,
    nameHint: p.name_hint ?? "",
    speciesHint: p.species_hint ?? "",
  };
}

/** 成品卡体的当前输入：一开始就是卡里写的那一版。 */
function cardValuesOf(p: CardProposalDto): Record<string, string> {
  const body = p.card as CharacterCardData;
  const values: Record<string, string> = {};
  for (const f of CARD_FIELDS) values[f.path] = f.read(body);
  return values;
}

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
  // 展开时才初始化：草稿的四行输入、成品的字段值。只留改过的那一份。
  const [draftInputs, setDraftInputs] = useState<Record<string, DraftInputs>>({});
  const [cardValues, setCardValues] = useState<Record<string, Record<string, string>>>({});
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

  /**
   * 把草稿变成成品：**唯一花钱且不可逆**的动作。
   *
   * 带上展开态里改过的输入。成功后草稿被消耗、列表里换成成品（id 会变），刷新即可；
   * 失败时草稿原样留着 —— 改过的输入也已经存回草稿，可以再点一次。
   */
  const generate = useCallback(
    async (proposalId: string, inputs: DraftInputs | undefined) => {
      setBusyId(proposalId);
      setError(null);
      setNotice(null);
      try {
        await fillCardDraft(
          cardsDir,
          proposalId,
          inputs
            ? {
                intent: inputs.intent,
                importance: inputs.importance,
                nameHint: inputs.nameHint.trim() || undefined,
                speciesHint: inputs.speciesHint.trim() || undefined,
              }
            : undefined,
        );
        setNotice("角色卡已生成");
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
    async (p: CardProposalDto) => {
      if (viewingId === p.proposal_id) {
        setViewingId(null);
        return;
      }
      setViewingId(p.proposal_id);
      // 展开就装填入场值：之后所有改动都在这份内存里，不碰盘。
      if (p.status === "draft") {
        setDraftInputs((m) => (m[p.proposal_id] ? m : { ...m, [p.proposal_id]: draftInputsOf(p) }));
      } else {
        setCardValues((m) => (m[p.proposal_id] ? m : { ...m, [p.proposal_id]: cardValuesOf(p) }));
      }
      if (rawById[p.proposal_id] !== undefined) return;
      setRawLoadingId(p.proposal_id);
      setError(null);
      try {
        const raw = await getCardProposalRaw(cardsDir, p.proposal_id);
        setRawById((m) => ({ ...m, [p.proposal_id]: raw }));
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
    async (p: CardProposalDto, action: "approve" | "reject" | "join") => {
      const proposalId = p.proposal_id;
      setBusyId(proposalId);
      setError(null);
      setNotice(null);
      try {
        if (action === "reject") {
          await rejectCardProposal(cardsDir, proposalId);
          setNotice("已丢弃提案");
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
          // 只带**改过的**字段：值用 `write` 转成后端认的写法，与角色管理页同一条。
          const body = p.card as CharacterCardData;
          const values = cardValues[proposalId] ?? cardValuesOf(p);
          const edits = CARD_FIELDS.filter((f) => (values[f.path] ?? f.read(body)) !== f.read(body)).map(
            (f) => ({ field: f.path, value: f.write(values[f.path] ?? f.read(body)) }),
          );
          const newId =
            action === "approve"
              ? await approveCardProposal(cardsDir, proposalId, portrait, avatar, portraitCrop, avatarCrop, edits)
              : await approveAndJoin(cardsDir, proposalId, portrait, avatar, portraitCrop, avatarCrop, edits);
          setNotice(
            action === "approve"
              ? `已保存，新角色：${newId}`
              : `已保存并加入世界，对话已用新角色重启：${newId}`,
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
    [cardsDir, onApproved, refresh, rawById, cropsById, cardValues],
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
          // 提案卡体没有 character_id；占位 id 只为复用 CARD_FIELDS 的渲染。
          const body: CharacterCardData = { ...p.card, character_id: `proposal-${p.proposal_id}` };
          const inputs = draftInputs[p.proposal_id];
          const values = cardValues[p.proposal_id];
          return (
            <div key={p.proposal_id} style={{ borderTop: "1px solid color-mix(in srgb, var(--border) 50%, transparent)" }}>
              <div className="cm-row" style={{ flexWrap: "wrap" }}>
                <div style={{ flex: 1, minWidth: 160 }}>
                  <div style={{ fontSize: 13, fontWeight: 500 }}>{p.card?.core?.name || (isDraft ? "（未命名）" : "（无卡体）")}</div>
                  <div style={{ fontSize: 11, color: "var(--muted-foreground)", marginTop: 2 }}>{p.intent}</div>
                  <div style={{ fontSize: 10, color: "color-mix(in srgb, var(--muted-foreground) 60%, transparent)", marginTop: 2 }}>
                    重要等级：{IMPORTANCE_LABELS[p.importance] ?? p.importance} · 来源：{CALLER_LABELS[p.caller] ?? p.caller}
                  </div>
                </div>
                <div style={{ display: "flex", gap: 6, flexWrap: "wrap", alignItems: "center" }}>
                  {isDraft ? (
                    <>
                      {/* 草稿：还没有卡体。两个出口 —— 编辑（展开）与决定花钱。
                          没有「同意」：进编辑本身就等于不拒绝。 */}
                      <span style={{ fontSize: 10, color: "var(--primary)" }}>草稿</span>
                      <button
                        className="cm-btn"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void toggleView(p)}
                      >
                        {expanded ? "收起" : "编辑"}
                      </button>
                      <button
                        className="cm-btn-accent"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void generate(p.proposal_id, draftInputs[p.proposal_id])}
                      >
                        生成
                      </button>
                      <button
                        className="cm-btn-danger"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void act(p, "reject")}
                      >
                        拒绝
                      </button>
                    </>
                  ) : (
                    <>
                      <button
                        className="cm-btn"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        onClick={() => void toggleView(p)}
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
                        onClick={() => void act(p, joinWorld ? "join" : "approve")}
                      >
                        保存
                      </button>
                      <button
                        className="cm-btn-danger"
                        style={{ padding: "3px 10px", fontSize: 11 }}
                        disabled={busy}
                        onClick={() => void act(p, "reject")}
                      >
                        丢弃
                      </button>
                    </>
                  )}
                </div>
              </div>
              {expanded && (
                <div style={{ padding: "0 14px 10px" }}>
                  {isDraft ? (
                    <div className="flex flex-col gap-2" style={{ padding: "6px 0" }}>
                      <div className="cm-row">
                        <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 84 }}>设想</span>
                        <AutoTextarea
                          value={inputs?.intent ?? p.intent}
                          onChange={(e) =>
                            setDraftInputs((m) => ({
                              ...m,
                              [p.proposal_id]: { ...(m[p.proposal_id] ?? draftInputsOf(p)), intent: e.target.value },
                            }))
                          }
                          rows={2}
                          className="cm-input flex-1"
                          style={{ padding: "5px 8px", fontSize: 12, fontFamily: "var(--font-serif)" }}
                        />
                      </div>
                      <div className="cm-row">
                        <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 84 }}>重要等级</span>
                        <select
                          value={inputs?.importance ?? p.importance}
                          onChange={(e) =>
                            setDraftInputs((m) => ({
                              ...m,
                              [p.proposal_id]: {
                                ...(m[p.proposal_id] ?? draftInputsOf(p)),
                                importance: e.target.value as CardProposalDto["importance"],
                              },
                            }))
                          }
                          className="cm-input cm-select flex-1"
                          style={{ padding: "4px 8px", fontSize: 12 }}
                        >
                          {(Object.keys(IMPORTANCE_LABELS) as CardProposalDto["importance"][]).map((value) => (
                            <option key={value} value={value}>{IMPORTANCE_LABELS[value]}</option>
                          ))}
                        </select>
                      </div>
                      <div className="cm-row">
                        <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 84 }}>名字提示</span>
                        <input
                          value={inputs?.nameHint ?? p.name_hint ?? ""}
                          onChange={(e) =>
                            setDraftInputs((m) => ({
                              ...m,
                              [p.proposal_id]: { ...(m[p.proposal_id] ?? draftInputsOf(p)), nameHint: e.target.value },
                            }))
                          }
                          className="cm-input flex-1"
                          style={{ padding: "5px 8px", fontSize: 12 }}
                        />
                      </div>
                      <div className="cm-row">
                        <span style={{ fontSize: 12, color: "var(--muted-foreground)", minWidth: 84 }}>物种提示</span>
                        <input
                          value={inputs?.speciesHint ?? p.species_hint ?? ""}
                          onChange={(e) =>
                            setDraftInputs((m) => ({
                              ...m,
                              [p.proposal_id]: { ...(m[p.proposal_id] ?? draftInputsOf(p)), speciesHint: e.target.value },
                            }))
                          }
                          className="cm-input flex-1"
                          style={{ padding: "5px 8px", fontSize: 12 }}
                        />
                      </div>
                    </div>
                  ) : (
                    CARD_FIELDS.map((f) => (
                      <CardFieldRow
                        key={f.path}
                        spec={f}
                        card={body}
                        value={values?.[f.path]}
                        editing
                        keyPrefix={p.proposal_id}
                        labelWidth={84}
                        onChange={(path, value) =>
                          setCardValues((m) => ({
                            ...m,
                            [p.proposal_id]: { ...(m[p.proposal_id] ?? cardValuesOf(p)), [path]: value },
                          }))
                        }
                      />
                    ))
                  )}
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

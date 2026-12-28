/**
 * 车卡提案面板 —— 自动车卡生成的暂存区。
 *
 * # 一条提案就是一张**已经填好的表单**
 *
 * 所以审核与「新建角色」用的是同一套字段行（`CardFieldRow`）：角色或导演提的请求
 * 先把意图摆进来，用户打开它、改两行、再决定要不要花这笔钱；软件用户自己点「生成」
 * 的那条路，落到这里时字段已经由模型填满了。
 *
 * 两态与出口，**两种界面各管一态**：
 *
 * - **草稿**：只有意图与参数。审阅它用的是「生成角色」那个对话框（同一套四行输入，
 *   预填好）—— 本面板只给两个出口：「审阅」与「拒绝」。点「审阅」把提案交给宿主
 *   打开对话框，批准确认就在那里（那是唯一花钱的动作）。
 * - **已生成**：卡体在 `.pending/` 里。展开就是新建角色那一套字段行，出口是「保存」
 *   （带发号落盘）与「拒绝」。没有「丢弃」：拒绝一张已经生成过的提案，卡不会销毁，
 *   它进草稿箱 —— 生成过的卡是花过钱的资产，「不落盘」不等于「不存在」。
 *
 * 为什么不在这里再画一遍草稿的四行输入：同一个请求字段有两份实现，就一定会分叉
 * （占位文案、等级选项、必填校验）。草稿归对话框，成品归字段行，各一份。
 */
import { useCallback, useEffect, useRef, useState } from "react";
import { toast } from "sonner";
import {
  approveAndJoin,
  approveCardProposal,
  fillCardDraft,
  getCardProposalRaw,
  listCardDrafts,
  listCardProposals,
  rejectCardProposal,
  refineImportProposal,
  restoreCardDraft,
  type CardProposalDto,
  cancelLlmCall,
  isCancelled,
  newCallId,
} from "../api";
import { CARD_FIELDS, type CharacterCardData } from "../character/types";
import { CardFieldRow } from "../character/CardFieldRow";
import {
  DEFAULT_AVATAR_CROP,
  bakePortraitCrop,
  isAnimatedImage,
  renderAvatarSquare,
  type AvatarCrop,
  type RectCrop,
} from "./portrait";
import { CropEditor } from "../layout/CropEditor";
import { explainGenerationError } from "./generationFeedback";
import { WaitDialog } from "../components/wait/WaitDialog";
import { SkeletonList } from "../components/skeleton/Skeleton";
import { rowButton } from "../components/rowButton";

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

/** 成品卡体的当前输入：一开始就是卡里写的那一版。 */
function cardValuesOf(p: CardProposalDto): Record<string, string> {
  const body = p.card as CharacterCardData;
  const values: Record<string, string> = {};
  for (const f of CARD_FIELDS) values[f.path] = f.read(body);
  return values;
}

export interface CardProposalPanelProps {
  cardsDir: string;
  /**
   * 面板所在的世界。只列这一世界的提案，外加没有世界的那些；不给就不按世界过滤。
   *
   * 不按世界过滤会让别的世界的提案串进这张面板 —— 用户会以为自己在批一个
   * 跟当前对话无关的角色。
   */
  sessionId?: string | null;
  onApproved?: (characterId: string) => void;
  onClose?: () => void;
  /**
   * 审阅一张草稿：交给宿主的「生成角色」对话框，用同一套四行输入并预填好。
   *
   * 面板**不自己画**那四行。同一个请求字段有两份实现就一定会分叉（占位的说法、
   * 等级的选项、必填的判定），而分叉的结果是「面板里能改，生成时不算数」。
   */
  onReviewDraft: (proposal: CardProposalDto) => void;
}

export function CardProposalPanel({ cardsDir, sessionId = null, onApproved, onClose, onReviewDraft }: CardProposalPanelProps) {
  const [proposals, setProposals] = useState<CardProposalDto[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  /** 错误属于哪张提案：生成失败要贴在那一张下面，不能只挂在面板顶上。 */
  const [errorFor, setErrorFor] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  // 任一请求在途时锁住全部动作按钮，避免同一条提案被连点两次。
  const [busyId, setBusyId] = useState<string | null>(null);
  /** 等待弹窗文案：生成与精修共用同一套 busy 状态，标签随动作切换。 */
  const [busyLabel, setBusyLabel] = useState("正在生成角色卡");
  /** 进行中的「生成」调用；取消时清空，迟到的结果据此丢弃。 */
  const fillCallRef = useRef<string | null>(null);
  const [viewingId, setViewingId] = useState<string | null>(null);
  // 原图按提案暂存：展开时才去读（`""` = 这条提案没有原图）。
  const [rawById, setRawById] = useState<Record<string, string>>({});
  const [rawLoadingId, setRawLoadingId] = useState<string | null>(null);
  // 裁剪框按提案暂存：只存框，不在这里烤图 —— 批准时才派生。
  const [cropsById, setCropsById] = useState<Record<string, { portraitCrop?: RectCrop; avatarCrop?: AvatarCrop }>>({});
  // 当前开着的裁剪器：哪条提案 + 立绘（false）还是头像（true）。
  const [editor, setEditor] = useState<{ proposalId: string; square: boolean } | null>(null);
  // 展开时才初始化成品字段值。只留改过的那一份。
  const [cardValues, setCardValues] = useState<Record<string, Record<string, string>>>({});
  // 草稿箱：拒绝过但没有销毁的卡。打开时才读，避免每次进面板都多一次 IO。
  const [draftsOpen, setDraftsOpen] = useState(false);
  const [drafts, setDrafts] = useState<CardProposalDto[]>([]);
  const [draftsLoading, setDraftsLoading] = useState(false);
  const [draftsBusy, setDraftsBusy] = useState(false);

  const resetError = useCallback(() => {
    setError(null);
    setErrorFor(null);
  }, []);

  const fail = useCallback((e: unknown, proposalId: string | null = null) => {
    setError(String(e));
    setErrorFor(proposalId);
  }, []);

  const refresh = useCallback(async () => {
    setLoading(true);
    setError(null);
    setErrorFor(null);
    try {
      setProposals(await listCardProposals(cardsDir, sessionId));
    } catch (e) {
      setError(String(e));
      setErrorFor(null);
    } finally {
      setLoading(false);
    }
  }, [cardsDir, sessionId]);

  useEffect(() => {
    void refresh();
  }, [refresh]);

  const loadDrafts = useCallback(async () => {
    setDraftsLoading(true);
    setError(null);
    try {
      setDrafts(await listCardDrafts(cardsDir, sessionId));
    } catch (e) {
      setError(String(e));
    } finally {
      setDraftsLoading(false);
    }
  }, [cardsDir, sessionId]);

  const toggleDrafts = useCallback(() => {
    if (!draftsOpen) void loadDrafts();
    setDraftsOpen((open) => !open);
  }, [draftsOpen, loadDrafts]);

  /** 放回审批：从 `.drafts/` 搬回 `.pending/`，之后它就是一条普通待决提案。 */
  const restoreDraft = useCallback(
    async (draftId: string) => {
      setDraftsBusy(true);
      resetError();
      setNotice(null);
      try {
        await restoreCardDraft(cardsDir, draftId);
        setNotice("提案已放回审批");
        await Promise.all([loadDrafts(), refresh()]);
      } catch (e) {
        fail(e);
      } finally {
        setDraftsBusy(false);
      }
    },
    [cardsDir, loadDrafts, refresh],
  );

  /**
   * 把草稿变成成品：**唯一花钱且不可逆**的动作。
   *
   * 成功后草稿被消耗、列表里换成成品（id 会变），刷新即可。失败时草稿原样留着，
   * 可以再点一次。
   */
  const generate = useCallback(
    async (proposalId: string) => {
      setBusyId(proposalId);
      resetError();
      setNotice(null);
      const callId = newCallId();
      fillCallRef.current = callId;
      const live = () => fillCallRef.current === callId;
      try {
        // 不带改动：手上的输入就是提案里那一份。要改先「审阅」——改在对话框里做，
        // 那里才有唯一的四行输入实现，改完 `fill_draft` 会把改动存回草稿再生成。
        await fillCardDraft(cardsDir, proposalId, undefined, callId);
        if (!live()) return;
        setNotice("角色卡已生成");
        await refresh();
      } catch (e) {
        if (!live() || isCancelled(e)) return;
        fail(e, proposalId);
      } finally {
        if (live()) {
          fillCallRef.current = null;
          setBusyId(null);
        }
      }
    },
    [cardsDir, fail, refresh, resetError],
  );

  /** 等待弹窗的「取消」：停止等待；草稿已交给模型，补好的卡之后照常出现在列表里。 */
  const cancelFill = useCallback(() => {
    const callId = fillCallRef.current;
    fillCallRef.current = null;
    setBusyId(null);
    if (callId) void cancelLlmCall(callId).catch(() => {});
    toast("已停止等待；结果仍会进入角色卡提案。");
  }, []);

  /**
   * #82 导入提案精修：用卡模型把机械解析的降级文本整理成结构化字段。
   *
   * 失败安全在后端：任何一段整体失败时 `.pending/` 里的卡不被改写，机械结果
   * 原样保留 —— 这里只需如实报错。成功后清掉展开时的字段缓存，让新卡重填。
   */
  const refine = useCallback(
    async (proposalId: string) => {
      setBusyId(proposalId);
      setBusyLabel("正在精修角色卡");
      resetError();
      setNotice(null);
      const callId = newCallId();
      fillCallRef.current = callId;
      const live = () => fillCallRef.current === callId;
      try {
        await refineImportProposal(proposalId, callId);
        if (!live()) return;
        setNotice("已按源卡文本精修提案字段；源卡仍原样保留在提案里");
        setCardValues((m) => {
          if (!(proposalId in m)) return m;
          const { [proposalId]: _drop, ...rest } = m;
          return rest;
        });
        await refresh();
      } catch (e) {
        if (!live() || isCancelled(e)) return;
        fail(e, proposalId);
      } finally {
        if (live()) {
          fillCallRef.current = null;
          setBusyId(null);
          setBusyLabel("正在生成角色卡");
        }
      }
    },
    [fail, refresh, resetError],
  );

  const toggleView = useCallback(
    async (p: CardProposalDto) => {
      if (viewingId === p.proposal_id) {
        setViewingId(null);
        return;
      }
      setViewingId(p.proposal_id);
      // 展开就装填入场值：之后所有改动都在这份内存里，不碰盘。
      setCardValues((m) => (m[p.proposal_id] ? m : { ...m, [p.proposal_id]: cardValuesOf(p) }));
      if (rawById[p.proposal_id] !== undefined) return;
      setRawLoadingId(p.proposal_id);
      resetError();
      try {
        const raw = await getCardProposalRaw(cardsDir, p.proposal_id);
        setRawById((m) => ({ ...m, [p.proposal_id]: raw }));
      } catch (e) {
        fail(e);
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
    async (p: CardProposalDto, action: "approve" | "reject") => {
      const proposalId = p.proposal_id;
      setBusyId(proposalId);
      resetError();
      setNotice(null);
      try {
        if (action === "reject") {
          await rejectCardProposal(cardsDir, proposalId);
          //  拒绝的回答是「这个人这次不进故事」，不是「把卡扔掉」。
          setNotice(
            p.status === "draft"
              ? "已拒绝提案"
              : "已拒绝提案，这张卡收进了草稿箱",
          );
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
            // 动图源不走 canvas：烘焙会把动画压成第一帧。原图原样落盘，
            // 显示端 img 直接播动画；静态源维持烘焙。
            if (isAnimatedImage(raw)) {
              portrait = raw;
              avatar = raw;
            } else {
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
          }
          // 只带**改过的**字段：值用 `write` 转成后端认的写法，与角色管理页同一条。
          const body = p.card as CharacterCardData;
          const values = cardValues[proposalId] ?? cardValuesOf(p);
          const edits = CARD_FIELDS.filter((f) => (values[f.path] ?? f.read(body)) !== f.read(body)).map(
            (f) => ({ field: f.path, value: f.write(values[f.path] ?? f.read(body)) }),
          );
          //  导不导入由**提案来源**决定，不是保存时的一个勾选：
          //  导演提的是「这一场缺这个人」，导入是那条链的一部分，不给取消；
          //  角色提的与软件用户自按的只创建卡，导入是之后显式的动作（角色管理页
          //  的「导入到本世界」）。一个勾选框会让前一条链随时断掉。
          const fromDirector = p.caller === "director";
          const newId = fromDirector
            ? await approveAndJoin(cardsDir, proposalId, portrait, avatar, portraitCrop, avatarCrop, edits)
            : await approveCardProposal(cardsDir, proposalId, portrait, avatar, portraitCrop, avatarCrop, edits);
          setNotice(
            fromDirector
              ? `已保存并导入本世界，新角色：${newId}`
              : `已保存，新角色：${newId}`,
          );
          onApproved?.(newId);
        }
        await refresh();
      } catch (e) {
        fail(e);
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
        <span className="text-body font-semibold" >角色卡提案</span>
        <span style={{ marginLeft: "auto", display: "flex", gap: 6 }}>
          <button
            className="cm-btn"
            style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
            disabled={loading || busy}
            onClick={() => void refresh()}
          >
            刷新
          </button>
          {onClose && (
            <button className="cm-btn" style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }} onClick={onClose}>
              关闭
            </button>
          )}
        </span>
      </div>

      {notice && <div style={{ padding: "8px 14px", fontSize: "var(--text-caption)", color: "var(--primary)" }}>{notice}</div>}
      {error && errorFor === null ? <div style={{ padding: "8px 14px", fontSize: "var(--text-caption)", color: "var(--destructive)" }}>{error}</div> : null}

      {/* 草稿箱：拒绝过的卡没有销毁，用户得能看见它们、把其中一张放回审批。 */}
      <div className="cm-row border-t border-t-border-hairline" >
        <span className="text-xs text-muted-foreground" >草稿箱</span>
        <button
          className="cm-btn"
          style={{ marginLeft: "auto", padding: "3px 10px", fontSize: "var(--text-caption)" }}
          disabled={draftsLoading || draftsBusy}
          onClick={toggleDrafts}
        >
          {draftsOpen ? "收起草稿箱" : "打开草稿箱"}
        </button>
      </div>
      {draftsOpen && (
        <div style={{ padding: "4px 14px 10px" }}>
          {draftsLoading ? (
            <SkeletonList rows={2} lines={2} testId="drafts-skeleton" className="flex flex-col gap-3 py-1.5" />
          ) : drafts.length === 0 ? (
            <div className="text-caption text-subtle-foreground" >草稿箱是空的</div>
          ) : (
            drafts.map((d) => (
              <div key={d.proposal_id} className="cm-row" style={{ padding: "6px 0" }}>
                <div className="flex-1 min-w-35" >
                  <div className="text-xs" >{d.card?.core?.name || "（无卡体）"}</div>
                  <div className="text-micro text-subtle-foreground" >{d.intent}</div>
                </div>
                <button
                  className="cm-btn"
                  style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                  disabled={draftsBusy}
                  onClick={() => void restoreDraft(d.proposal_id)}
                >
                  放回提案
                </button>
              </div>
            ))
          )}
        </div>
      )}

      {loading ? (
        <SkeletonList rows={2} lines={2} testId="proposals-skeleton" className="flex flex-col gap-4 px-3.5 py-3" />
      ) : proposals.length === 0 ? (
        <div style={{ padding: "12px 14px", fontSize: "var(--text-xs)", color: "var(--subtle-foreground)" }}>暂无待审批提案</div>
      ) : (
        proposals.map((p) => {
          const expanded = viewingId === p.proposal_id;
          // 旧提案没有 `status`：后端按 generated 读，这里跟着同一个缺省。
          const isDraft = p.status === "draft";
          // 提案卡体没有 character_id；占位 id 只为复用 CARD_FIELDS 的渲染。
          const body: CharacterCardData = { ...p.card, character_id: `proposal-${p.proposal_id}` };
          const values = cardValues[p.proposal_id];
          return (
            <div className="border-t border-t-border-hairline" key={p.proposal_id} >
              <div className="cm-row flex-wrap" >
                {/* UI 第二守则 #8：已生成的提案，点摘要任意位置展开 / 收起；
                    「查看」按钮留作视觉提示，拒绝等动作仍是独立按钮。 */}
                <div
                  className={`flex-1 min-w-40 ${isDraft ? "" : "cursor-pointer"}`}
                  {...(isDraft ? {} : rowButton(() => void toggleView(p)))}
                  aria-expanded={isDraft ? undefined : expanded}
                >
                  <div className="text-body font-medium" >{p.card?.core?.name || (isDraft ? "（未命名）" : "（无卡体）")}</div>
                  <div className="text-caption text-muted-foreground mt-[2px]" >{p.intent}</div>
                  <div className="text-micro text-subtle-foreground mt-[2px]" >
                    重要等级：{IMPORTANCE_LABELS[p.importance] ?? p.importance} · 来源：{CALLER_LABELS[p.caller] ?? p.caller}
                  </div>
                  {/* 保存前要先看见它会落在哪；空位置不画，不把「不知道」写成地点。 */}
                  {p.position && p.position.realm && p.position.zone && p.position.scene ? (
                    <div className="text-micro text-subtle-foreground mt-[2px]" >
                      位置：{p.position.realm}/{p.position.zone}/{p.position.scene}
                    </div>
                  ) : null}
                </div>
                <div className="flex gap-[6px] flex-wrap items-center" >
                  {isDraft ? (
                    <>
                      {/* 草稿：还没有卡体。出口是「审阅」（把这张提案交给「生成角色」
                          对话框，同一套四行输入，预填好）与「拒绝」。「生成」是审阅之后
                          那一步的快捷方式：不打算改就不必先打开对话框。
                          没有「同意」——花钱的动作只有一个，就是「生成」。 */}
                      <span className="text-micro text-primary" >草稿</span>
                      <button
                        className="cm-btn"
                        style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                        disabled={busy}
                        onClick={() => onReviewDraft(p)}
                      >
                        审阅
                      </button>
                      <button
                        className="cm-btn-accent"
                        style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                        disabled={busy}
                        onClick={() => void generate(p.proposal_id)}
                      >
                        {busyId === p.proposal_id ? "生成中…" : "生成"}
                      </button>
                      <button
                        className="cm-btn-danger"
                        style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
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
                        style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                        onClick={() => void toggleView(p)}
                      >
                        {expanded ? "收起" : "查看"}
                      </button>
                      {p.card?.extensions?.import_source_card != null && (
                        //  #82 导入提案：机械解析是兜底，模型精修是可选的第二步。
                        //  失败时后端不写盘，机械结果原样保留，可以重试也可以人工改。
                        <button
                          className="cm-btn"
                          style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                          disabled={busy}
                          onClick={() => void refine(p.proposal_id)}
                        >
                          AI 精修
                        </button>
                      )}
                      {p.caller === "director" && (
                        //  生效时机要说在前面：这条保存会连带重启对话。
                        <span className="text-micro text-muted-foreground" >
                          导演提案：保存后自动导入本世界
                        </span>
                      )}
                      <button
                        className="cm-btn-accent"
                        style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                        disabled={busy}
                        onClick={() => void act(p, "approve")}
                      >
                        保存
                      </button>
                      <button
                        className="cm-btn-danger"
                        style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                        disabled={busy}
                        onClick={() => void act(p, "reject")}
                      >
                        拒绝
                      </button>
                    </>
                  )}
                </div>
              </div>
              {/* 生成可能等几十秒到几分钟：进度条与已用时间贴在**这一张**下面，
                  失败原因也贴在这里，不让人去面板顶上找。 */}
              <WaitDialog open={busyId === p.proposal_id} label={busyLabel} onCancel={cancelFill} />
              {errorFor === p.proposal_id && error ? (
                <div role="alert" style={{ padding: "0 14px 8px", fontSize: "var(--text-caption)", color: "var(--destructive)" }}>
                  {explainGenerationError(error)}
                </div>
              ) : null}
              {expanded && !isDraft && (
                <div style={{ padding: "0 14px 10px" }}>
                    {CARD_FIELDS.map((f) => (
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
                    ))}
                  {rawLoadingId === p.proposal_id ? (
                    <div style={{ padding: "6px 0", fontSize: "var(--text-caption)", color: "var(--subtle-foreground)" }}>读取原图…</div>
                  ) : rawById[p.proposal_id] ? (
                    <div
                      className="cm-row"
                      style={{ padding: "6px 0", flexWrap: "wrap", alignItems: "center", gap: 6 }}
                    >
                      <span className="text-caption text-muted-foreground min-w-21" >立绘 / 头像</span>
                      <button
                        className="cm-btn"
                        style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                        disabled={busy}
                        onClick={() => setEditor({ proposalId: p.proposal_id, square: false })}
                      >
                        裁剪立绘
                      </button>
                      <button
                        className="cm-btn"
                        style={{ padding: "3px 10px", fontSize: "var(--text-caption)" }}
                        disabled={busy}
                        onClick={() => setEditor({ proposalId: p.proposal_id, square: true })}
                      >
                        裁剪头像
                      </button>
                      {cropsById[p.proposal_id]?.portraitCrop && (
                        <span className="text-micro text-subtle-foreground" >立绘已裁</span>
                      )}
                      {cropsById[p.proposal_id]?.avatarCrop && (
                        <span className="text-micro text-subtle-foreground" >头像已裁</span>
                      )}
                    </div>
                  ) : (
                    <div style={{ padding: "6px 0", fontSize: "var(--text-caption)", color: "var(--subtle-foreground)" }}>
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

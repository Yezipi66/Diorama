import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { CardProposalPanel } from "./CardProposalPanel";
import {
  approveCardProposal,
  fillCardDraft,
  getCardProposalRaw,
  listCardDrafts,
  listCardProposals,
  refineImportProposal,
  rejectCardProposal,
  restoreCardDraft,
  type CardProposalDto,
} from "../api";
import type { CharacterCardData } from "./types";

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn().mockResolvedValue(() => {}),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: vi.fn(),
}));
vi.mock("../api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../api")>();
  return {
    ...actual,
    listCardProposals: vi.fn(async () => [proposal]),
    listCardDrafts: vi.fn(async () => []),
    restoreCardDraft: vi.fn(async () => undefined),
    approveCardProposal: vi.fn(async () => "char_new_1"),
    rejectCardProposal: vi.fn(async () => undefined),
    approveAndJoin: vi.fn(async () => "char_new_1"),
    getCardProposalRaw: vi.fn(async () => ""),
    fillCardDraft: vi.fn(async () => proposal),
    refineImportProposal: vi.fn(async () => proposal),
  };
});
// jsdom 没有 canvas：只 mock 两个烤图函数，其余（裁剪数学）保留真实实现。
vi.mock("../character/portrait", async (importOriginal) => {
  const actual = await importOriginal<typeof import("../character/portrait")>();
  return {
    ...actual,
    bakePortraitCrop: vi.fn(async () => "data:image/png;base64,PORTRAIT"),
    renderAvatarSquare: vi.fn(async () => "data:image/png;base64,AVATAR"),
  };
});

const proposal: CardProposalDto = {
  proposal_id: "prop_1",
  session_id: null,
  caller: "user",
  importance: "minor",
  intent: "一个沉默的女人",
  created_at: 0,
  source_turn_ids: [],
  card: {
    schema_version: "v2",
    core: {
      name: "林晚",
      species: "人类",
      core_identity: "驿丞",
      core_personality: [],
      core_principles: [],
      role_anchors: [],
      long_term_goals: [],
      gender: "unspecified",
    },
    cold_start: null,
    adaptive_interface: {},
    extensions: {},
  } satisfies Omit<CharacterCardData, "character_id">,
  portrait_prompt: null,
  portrait_crop: null,
  avatar_crop: null,
  raw: null,
};

const rawProposal: CardProposalDto = { ...proposal, raw: [137, 80, 78] };

const CARDS_DIR = "/tmp/cards";

beforeEach(() => {
  vi.clearAllMocks();
});

describe("CardProposalPanel", () => {
  it("渲染提案的名字与意图", async () => {
    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />);

    await waitFor(() => {
      expect(screen.getByText("林晚")).toBeTruthy();
    });
    expect(screen.getByText("一个沉默的女人")).toBeTruthy();
  });

  // 保存前要先看见它会落在哪；空位置不画。
  it("提案带位置时显示它，空位置不显示", async () => {
    vi.mocked(listCardProposals).mockResolvedValueOnce([
      { ...proposal, position: { realm: "冥界", zone: "渡口", scene: "石阶" } },
    ]);
    const { queryByText, unmount } = render(
      <CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />,
    );
    await waitFor(() => expect(queryByText("位置：冥界/渡口/石阶")).not.toBeNull());
    unmount();

    vi.mocked(listCardProposals).mockResolvedValueOnce([
      { ...proposal, position: { realm: "", zone: "", scene: "" } },
    ]);
    const second = render(
      <CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />,
    );
    await waitFor(() => expect(second.getByText("林晚")).toBeTruthy());
    expect(second.queryByText(/^位置：/)).toBeNull();
  });

  // 生成不是瞬时的：按钮要变成「生成中」，卡片下要有进度与已用时间；
  // 失败原因也必须贴在同一个位置，不能只挂在面板顶上。
  it("生成时显示进度，失败原因贴在提案下", async () => {
    const draft: CardProposalDto = {
      ...proposal,
      status: "draft",
      card: {} as Omit<CharacterCardData, "character_id">,
    };
    vi.mocked(listCardProposals).mockResolvedValueOnce([draft]);
    let rejectGeneration: (reason: unknown) => void = () => {};
    vi.mocked(fillCardDraft).mockImplementationOnce(
      () =>
        new Promise<CardProposalDto>((_resolve, reject) => {
          rejectGeneration = reject;
        }),
    );

    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "生成" })).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "生成" }));

    await waitFor(() =>
      expect(screen.getByTestId("wait-dialog").textContent).toContain("正在生成角色卡"),
    );
    expect(screen.getByRole("button", { name: "生成中…" })).toBeTruthy();

    rejectGeneration("generated card failed validation: 必填字段缺失或为空：core.gender");
    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toBe(
        "角色卡未通过校验：必填字段缺失或为空：core.gender",
      ),
    );
    expect(screen.queryByRole("button", { name: "生成中…" })).toBeNull();
  });

  // #82 导入提案：机械解析是兜底，模型精修是可选的第二步。
  // 只有带 import_source_card 的提案显示「AI 精修」；失败时机械结果保留并如实报错。
  it("只有导入提案显示 AI 精修，成功后刷新提案", async () => {
    const imported: CardProposalDto = {
      ...proposal,
      card: {
        ...proposal.card,
        extensions: { import_source_card: { spec: "chara_card_v2" } },
      },
    };
    const refined: CardProposalDto = {
      ...imported,
      card: {
        ...imported.card,
        core: { ...imported.card.core, core_personality: ["沉静"] },
      },
    };
    vi.mocked(listCardProposals).mockResolvedValueOnce([imported]);
    vi.mocked(refineImportProposal).mockResolvedValueOnce(refined);

    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "AI 精修" })).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "AI 精修" }));

    await waitFor(() => expect(refineImportProposal).toHaveBeenCalledWith("prop_1", expect.any(String)));
    await waitFor(() => expect(screen.getByText(/已按源卡文本精修/)).toBeTruthy());
    await waitFor(() => expect(listCardProposals).toHaveBeenCalledTimes(2));
  });

  it("非导入提案不显示 AI 精修；精修失败时报错贴在提案下且提案保留", async () => {
    vi.mocked(listCardProposals).mockResolvedValueOnce([proposal]);
    const { unmount } = render(
      <CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />,
    );
    await waitFor(() => expect(screen.getByText("林晚")).toBeTruthy());
    expect(screen.queryByRole("button", { name: "AI 精修" })).toBeNull();
    unmount();

    const imported: CardProposalDto = {
      ...proposal,
      card: {
        ...proposal.card,
        extensions: { import_source_card: { spec: "chara_card_v2" } },
      },
    };
    vi.mocked(listCardProposals).mockResolvedValueOnce([imported]);
    vi.mocked(refineImportProposal).mockRejectedValueOnce("第 1 段（性格）连续 3 次未得到合法 JSON");

    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />);
    await waitFor(() => expect(screen.getByRole("button", { name: "AI 精修" })).toBeTruthy());
    fireEvent.click(screen.getByRole("button", { name: "AI 精修" }));

    await waitFor(() =>
      expect(screen.getByRole("alert").textContent).toContain("连续 3 次未得到合法 JSON"),
    );
    // 机械结果没有被破坏：提案还在列表里，可以人工确认。
    await waitFor(() => expect(screen.getByText("林晚")).toBeTruthy());
  });

  it("把面板所在的世界交给后端，只列这一世界的提案", async () => {
    render(
      <CardProposalPanel
        cardsDir={CARDS_DIR}
        sessionId="story_1"
        onApproved={() => {}}
        onClose={() => {}}
        onReviewDraft={() => {}}
      />,
    );

    await waitFor(() => {
      expect(listCardProposals).toHaveBeenCalledWith(CARDS_DIR, "story_1");
    });
  });

  // 拒绝过的卡没有销毁；草稿箱是用户看见它、把它放回审批的唯一入口。
  it("草稿箱里的卡可以放回审批", async () => {
    vi.mocked(listCardDrafts).mockResolvedValue([proposal]);

    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />);

    fireEvent.click(screen.getByText("打开草稿箱"));
    await waitFor(() => {
      expect(listCardDrafts).toHaveBeenCalledWith(CARDS_DIR, null);
      expect(screen.getByText("放回提案")).toBeTruthy();
    });

    fireEvent.click(screen.getByText("放回提案"));
    await waitFor(() => {
      expect(restoreCardDraft).toHaveBeenCalledWith(CARDS_DIR, "prop_1");
      expect(screen.getByText("提案已放回审批")).toBeTruthy();
    });
  });

  it("无原图：点「保存」按 cardsDir + proposal_id 纯文本批准", async () => {
    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />);

    await waitFor(() => {
      expect(screen.getByText("林晚")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("保存"));

    await waitFor(() => {
      // 第七个参数是「预览里改过的字段」：没改过就是空数组。
      expect(approveCardProposal).toHaveBeenCalledWith(
        CARDS_DIR,
        "prop_1",
        undefined,
        undefined,
        null,
        null,
        [],
      );
    });
  });

  it("有原图：展开读原图，批准时带上烤好的立绘与头像", async () => {
    vi.mocked(listCardProposals).mockResolvedValueOnce([rawProposal]);
    vi.mocked(getCardProposalRaw).mockResolvedValue("data:image/png;base64,RAW");

    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />);

    await waitFor(() => {
      expect(screen.getByText("林晚")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("查看"));

    await waitFor(() => {
      expect(getCardProposalRaw).toHaveBeenCalledWith(CARDS_DIR, "prop_1");
    });
    await waitFor(() => {
      expect(screen.getByText("裁剪立绘")).toBeTruthy();
      expect(screen.getByText("裁剪头像")).toBeTruthy();
    });

    fireEvent.click(screen.getByText("保存"));

    await waitFor(() => {
      expect(approveCardProposal).toHaveBeenCalledWith(
        CARDS_DIR,
        "prop_1",
        "data:image/png;base64,PORTRAIT",
        "data:image/png;base64,AVATAR",
        null,
        null,
        [],
      );
    });
  });

  it("点「拒绝」按 cardsDir + proposal_id 拒绝", async () => {
    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} onReviewDraft={() => {}} />);

    await waitFor(() => {
      expect(screen.getByText("林晚")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("拒绝"));

    await waitFor(() => {
      expect(rejectCardProposal).toHaveBeenCalledWith(CARDS_DIR, "prop_1");
    });
    // 生成过的卡不销毁：界面要说清它去了草稿箱，而不是暗示已经删除。
    expect(screen.getByText("已拒绝提案，这张卡收进了草稿箱")).toBeTruthy();
  });
});

// ── 草稿态 ──────────────────────────────────────────────────────────────
//
// 角色提请求只落草稿：没有卡体、没有「查看」，出口是「生成」（花钱、不可逆）
// 与「拒绝」。没有「同意」—— 进编辑本身就等于不拒绝。

describe("草稿态的提案", () => {
  const draft: CardProposalDto = {
    ...proposal,
    proposal_id: "prop_draft",
    status: "draft",
    intent: "一个在渡口等人的信使",
    // 草稿没有卡体。
    card: {} as CharacterCardData,
  };

  beforeEach(() => {
    vi.mocked(listCardProposals).mockResolvedValue([draft]);
  });

  it("草稿的出口是「审阅」「生成」「拒绝」，没有「查看」与「保存」", async () => {
    render(<CardProposalPanel cardsDir="/cards" onReviewDraft={() => {}} />);
    expect(await screen.findByText("草稿")).toBeTruthy();
    expect(screen.getByRole("button", { name: "审阅" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "生成" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "拒绝" })).toBeTruthy();
    // 「查看」是成品那一侧的展开态：草稿没有卡体可看。
    expect(screen.queryByRole("button", { name: "查看" })).toBeNull();
    expect(screen.queryByRole("button", { name: "保存" })).toBeNull();
  });

  it("「审阅」把提案交给宿主 —— 四行输入由「生成角色」对话框实现，面板不再画一份", async () => {
    const onReviewDraft = vi.fn();
    render(<CardProposalPanel cardsDir="/cards" onReviewDraft={onReviewDraft} />);
    fireEvent.click(await screen.findByRole("button", { name: "审阅" }));
    expect(onReviewDraft).toHaveBeenCalledTimes(1);
    expect(onReviewDraft.mock.calls[0][0]).toMatchObject({
      proposal_id: "prop_draft",
      intent: "一个在渡口等人的信使",
    });
  });

  it("点「生成」把这张草稿变成成品", async () => {
    const { fillCardDraft } = await import("../api");
    render(<CardProposalPanel cardsDir="/cards" onReviewDraft={() => {}} />);
    const button = await screen.findByRole("button", { name: "生成" });
    fireEvent.click(button);
    // 不带改动：手上的输入就是提案里那一份。要改先「审阅」，改在对话框里做。
    await waitFor(() =>
      expect(vi.mocked(fillCardDraft)).toHaveBeenCalledWith("/cards", "prop_draft", undefined, expect.any(String)),
    );
  });

  it("草稿没有卡体时也能显示意图，用户知道自己在批什么", async () => {
    render(<CardProposalPanel cardsDir="/cards" onReviewDraft={() => {}} />);
    expect(await screen.findByText("一个在渡口等人的信使")).toBeTruthy();
  });
});

// ── 改动必须落得进去 ────────────────────────────────────────────────────
//
// 面板与角色管理页共用同一套字段行（`CardFieldRow`）。既然人是在界面上改的，
// 「保存」就必须把那一版交出去；否则界面说改了、卡里还是旧的。

// ── 导不导入由来源决定 ──────────────────────────────────────────────────
//
// owner 的图：G → H{通过导演提案生成} → 是：默认把角色导入当前对话 / 否：只创建卡，
// 导入是之后的显式动作。判据是提案自己的 `caller`，不是保存时的一个勾选。

describe("保存时导不导入世界", () => {
  beforeEach(() => {
    vi.mocked(getCardProposalRaw).mockResolvedValue("");
  });

  it("导演来源：保存走「保存并加入世界」，且不给取消的开关", async () => {
    vi.mocked(listCardProposals).mockResolvedValue([{ ...proposal, caller: "director" }]);
    const { approveAndJoin } = await import("../api");
    render(<CardProposalPanel cardsDir={CARDS_DIR} onReviewDraft={() => {}} />);

    await waitFor(() => expect(screen.getByText("林晚")).toBeTruthy());
    // 生效时机写在按钮旁边，不是等保存完才知道。
    expect(screen.getByText("导演提案：保存后自动导入本世界")).toBeTruthy();
    expect(screen.queryByLabelText("同时加入当前世界")).toBeNull();

    fireEvent.click(screen.getByText("保存"));
    await waitFor(() => expect(approveAndJoin).toHaveBeenCalled());
    expect(approveCardProposal).not.toHaveBeenCalled();
  });

  it("角色/用户来源：保存只入库，不碰当前世界", async () => {
    // `clearAllMocks` 不清实现：上一条把清单钉在导演来源上了，这里要显式改回来。
    vi.mocked(listCardProposals).mockResolvedValue([proposal]);
    const { approveAndJoin } = await import("../api");
    render(<CardProposalPanel cardsDir={CARDS_DIR} onReviewDraft={() => {}} />);

    await waitFor(() => expect(screen.getByText("林晚")).toBeTruthy());
    expect(screen.queryByText("导演提案：保存后自动导入本世界")).toBeNull();
    fireEvent.click(screen.getByText("保存"));

    await waitFor(() => expect(approveCardProposal).toHaveBeenCalled());
    expect(approveAndJoin).not.toHaveBeenCalled();
  });
});

describe("展开后改的值", () => {
  // 上一组把列表钉在草稿上了：`clearAllMocks` 只清调用记录，不清实现。
  beforeEach(() => {
    vi.mocked(listCardProposals).mockResolvedValue([proposal]);
    // 上一个用例把原图钉成了一张 data URL，同样不会被 clearAllMocks 清掉。
    vi.mocked(getCardProposalRaw).mockResolvedValue("");
  });

  it("成品：改姓名，保存时把这一处交出去", async () => {
    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onReviewDraft={() => {}} />);
    await waitFor(() => expect(screen.getByText("林晚")).toBeTruthy());

    fireEvent.click(screen.getByText("查看"));
    const nameBox = await screen.findByDisplayValue("林晚");
    fireEvent.change(nameBox, { target: { value: "林小晚" } });
    fireEvent.click(screen.getByText("保存"));

    await waitFor(() =>
      expect(approveCardProposal).toHaveBeenCalledWith(
        CARDS_DIR,
        "prop_1",
        undefined,
        undefined,
        null,
        null,
        [{ field: "core.name", value: "林小晚" }],
      ),
    );
  });

});

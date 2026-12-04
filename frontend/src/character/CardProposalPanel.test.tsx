import { describe, it, expect, vi, beforeEach } from "vitest";
import { render, screen, fireEvent, waitFor } from "@testing-library/react";
import { CardProposalPanel } from "./CardProposalPanel";
import {
  approveCardProposal,
  getCardProposalRaw,
  listCardProposals,
  rejectCardProposal,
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
    approveCardProposal: vi.fn(async () => "char_new_1"),
    rejectCardProposal: vi.fn(async () => undefined),
    approveAndJoin: vi.fn(async () => "char_new_1"),
    getCardProposalRaw: vi.fn(async () => ""),
    fillCardDraft: vi.fn(async () => proposal),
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
    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} />);

    await waitFor(() => {
      expect(screen.getByText("林晚")).toBeTruthy();
    });
    expect(screen.getByText("一个沉默的女人")).toBeTruthy();
  });

  it("无原图：点「保存」按 cardsDir + proposal_id 纯文本批准", async () => {
    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} />);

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

    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} />);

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
    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} onClose={() => {}} />);

    await waitFor(() => {
      expect(screen.getByText("林晚")).toBeTruthy();
    });
    fireEvent.click(screen.getByText("丢弃"));

    await waitFor(() => {
      expect(rejectCardProposal).toHaveBeenCalledWith(CARDS_DIR, "prop_1");
    });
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

  it("草稿只有「生成」与「拒绝」，没有「查看」", async () => {
    render(<CardProposalPanel cardsDir="/cards" />);
    expect(await screen.findByText("草稿")).toBeTruthy();
    expect(screen.getByRole("button", { name: "生成" })).toBeTruthy();
    expect(screen.getByRole("button", { name: "拒绝" })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "查看" })).toBeNull();
    expect(screen.queryByRole("button", { name: "保存" })).toBeNull();
  });

  it("点「生成」把这张草稿变成成品", async () => {
    const { fillCardDraft } = await import("../api");
    render(<CardProposalPanel cardsDir="/cards" />);
    const button = await screen.findByRole("button", { name: "生成" });
    fireEvent.click(button);
    // 没展开过（没改输入）时第三项是 `undefined`：后端按草稿原样生成。
    await waitFor(() =>
      expect(vi.mocked(fillCardDraft)).toHaveBeenCalledWith("/cards", "prop_draft", undefined),
    );
  });

  it("草稿没有卡体时也能显示意图，用户知道自己在批什么", async () => {
    render(<CardProposalPanel cardsDir="/cards" />);
    expect(await screen.findByText("一个在渡口等人的信使")).toBeTruthy();
  });
});

// ── 改动必须落得进去 ────────────────────────────────────────────────────
//
// 面板与角色管理页共用同一套字段行（`CardFieldRow`）。既然人是在界面上改的，
// 「保存」就必须把那一版交出去；否则界面说改了、卡里还是旧的。

describe("展开后改的值", () => {
  // 上一组把列表钉在草稿上了：`clearAllMocks` 只清调用记录，不清实现。
  beforeEach(() => {
    vi.mocked(listCardProposals).mockResolvedValue([proposal]);
    // 上一个用例把原图钉成了一张 data URL，同样不会被 clearAllMocks 清掉。
    vi.mocked(getCardProposalRaw).mockResolvedValue("");
  });

  it("成品：改姓名，保存时把这一处交出去", async () => {
    render(<CardProposalPanel cardsDir={CARDS_DIR} onApproved={() => {}} />);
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

  it("草稿：改设想，生成时把改过的那一句交出去", async () => {
    const { fillCardDraft } = await import("../api");
    const draft: CardProposalDto = {
      ...proposal,
      proposal_id: "prop_draft",
      status: "draft",
      intent: "一个在渡口等人的信使",
      card: {} as CharacterCardData,
    };
    vi.mocked(listCardProposals).mockResolvedValue([draft]);

    render(<CardProposalPanel cardsDir="/cards" />);
    fireEvent.click(await screen.findByText("编辑"));
    const intentBox = await screen.findByDisplayValue("一个在渡口等人的信使");
    fireEvent.change(intentBox, { target: { value: "一个在渡口等了三天的信使" } });
    fireEvent.click(screen.getByRole("button", { name: "生成" }));

    await waitFor(() =>
      expect(vi.mocked(fillCardDraft)).toHaveBeenCalledWith(
        "/cards",
        "prop_draft",
        expect.objectContaining({ intent: "一个在渡口等了三天的信使" }),
      ),
    );
  });
});

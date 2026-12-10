import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { WorldCreationWizard } from "./WorldCreationWizard";
import { PRESET_QUESTIONS, explainPlanError } from "./WorldPlanForm";

const getStartupInfoMock = vi.fn();
const listSessionsMock = vi.fn();
const startChatMock = vi.fn();
const saveWorldLorebookMock = vi.fn();
const createSceneNodeMock = vi.fn();
const getSceneTreeMock = vi.fn();
const planWorldMock = vi.fn();

vi.mock("../api", () => ({
  getStartupInfo: () => getStartupInfoMock(),
  getSceneTree: (sessionId?: string | null) => getSceneTreeMock(sessionId),
  listSessions: () => listSessionsMock(),
  startChat: (params: unknown) => startChatMock(params),
  saveWorldLorebook: (sessionId: string, chapters: unknown, reason: string) =>
    saveWorldLorebookMock(sessionId, chapters, reason),
  createSceneNode: (parent: string, name: string, sessionId?: string | null) =>
    createSceneNodeMock(parent, name, sessionId),
  planWorld: (cardsDir: string, request: unknown) => planWorldMock(cardsDir, request),
}));

const STARTUP = {
  cards_dir: "/cards",
  store: "/store.db",
  user_cards: [{ character_id: "user_1", name: "玩家", species: "human", active: true }],
  characters: [{ character_id: "char_1", name: "巡夜人", species: "human", active: true }],
};

const PLAN = {
  world_name: "雾港",
  summary: "终年起雾的港口城",
  characters: [
    { name: "旅人", intent: "外来的冒险者", importance: "protagonist", is_player: true, existing_id: null, location: null },
    { name: "巡夜人", intent: "守夜人", importance: "minor", is_player: false, existing_id: "char_1", location: "人界/雾港" },
    { name: "灯塔看守", intent: "沉默的老人", importance: "major", is_player: false, existing_id: null, location: "人界/雾港" },
  ],
  scenes: ["人界", "人界/雾港"],
  lore: [{ title: "地理", entries: [{ name: "雾", content: "港口终年起雾", keys: ["雾"] }] }],
};

function props(extra: Partial<React.ComponentProps<typeof WorldCreationWizard>> = {}) {
  return {
    open: true,
    onOpenChange: () => {},
    onEditCharacter: () => {},
    onCreated: () => {},
    onOpenLorebook: () => {},
    ...extra,
  };
}

beforeEach(() => {
  window.localStorage.clear();
  for (const mock of [
    getStartupInfoMock,
    listSessionsMock,
    startChatMock,
    saveWorldLorebookMock,
    createSceneNodeMock,
    getSceneTreeMock,
    planWorldMock,
  ]) {
    mock.mockReset();
  }
  getSceneTreeMock.mockResolvedValue({ nodes: [], current_path: [] });
  getStartupInfoMock.mockResolvedValue(STARTUP);
  listSessionsMock.mockResolvedValue([]);
  startChatMock.mockResolvedValue("story_00000099");
  saveWorldLorebookMock.mockResolvedValue(1);
  createSceneNodeMock.mockResolvedValue("map_1");
});

async function openQuestionnaire() {
  fireEvent.click(await screen.findByRole("button", { name: "AI 创建世界" }));
  return screen.findByTestId("world-plan-form");
}

describe("第 1 步：AI 创建世界", () => {
  it("问卷默认收起，手动命名仍是默认路径", async () => {
    render(<WorldCreationWizard {...props()} />);
    await screen.findByLabelText("世界名称");
    expect(screen.queryByTestId("world-plan-form")).toBeNull();
    fireEvent.change(screen.getByLabelText("世界名称"), { target: { value: "手动" } });
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("选择要加入的角色");
    expect(planWorldMock).not.toHaveBeenCalled();
  });

  it("预设问卷全部留空也能提交；追问默认关闭", async () => {
    planWorldMock.mockResolvedValue({ kind: "plan", plan: PLAN });
    render(<WorldCreationWizard {...props()} />);
    const form = await openQuestionnaire();
    for (const item of PRESET_QUESTIONS) {
      expect(within(form).getByLabelText(item.question)).toBeTruthy();
    }
    const checkbox = within(form).getByRole("checkbox") as HTMLInputElement;
    expect(checkbox.checked).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));
    await waitFor(() => expect(planWorldMock).toHaveBeenCalledTimes(1));
    const [cardsDir, request] = planWorldMock.mock.calls[0];
    expect(cardsDir).toBe("/cards");
    expect(request.allow_follow_up).toBe(false);
    expect(request.follow_ups).toEqual([]);
    expect(request.answers).toHaveLength(PRESET_QUESTIONS.length);
    expect(request.answers.every((qa: { answer: string }) => qa.answer === "")).toBe(true);
  });

  it("方案回填：名字、角色、场景与设定都进草稿，复用的卡已勾选", async () => {
    planWorldMock.mockResolvedValue({ kind: "plan", plan: PLAN });
    const onCreateCharacter = vi.fn();
    render(<WorldCreationWizard {...props({ onCreateCharacter })} />);
    const form = await openQuestionnaire();
    fireEvent.change(within(form).getByLabelText("想要怎样的世界"), {
      target: { value: "雾气港口" },
    });
    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));

    await screen.findByTestId("world-plan-applied");
    expect(planWorldMock.mock.calls[0][1].answers[0]).toEqual({
      question: "想要怎样的世界",
      answer: "雾气港口",
    });
    expect((screen.getByLabelText("世界名称") as HTMLInputElement).value).toBe("雾港");
    expect(screen.queryByTestId("world-plan-form")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("选择要加入的角色");
    const panel = screen.getByTestId("ai-cast-panel");
    expect(within(panel).getAllByTestId("ai-cast-row")).toHaveLength(3);
    expect(within(panel).getByText("已选用 巡夜人")).toBeTruthy();
    expect(screen.getByText("加入角色 · 已选 1")).toBeTruthy();

    // 待生成的角色：点「生成」才走车卡链路，预填意图与名字。
    fireEvent.click(within(panel).getByRole("button", { name: "生成灯塔看守" }));
    expect(onCreateCharacter).toHaveBeenCalledWith({
      mode: "generate",
      kind: "character",
      intent: "沉默的老人",
      nameHint: "灯塔看守",
      speciesHint: undefined,
      importance: "major",
    });
    fireEvent.click(within(panel).getByRole("button", { name: "生成旅人" }));
    expect(onCreateCharacter.mock.calls[1][0]).toMatchObject({ kind: "user", nameHint: "旅人" });
  });

  it("开启追问：先答一轮追问，再拿到方案", async () => {
    planWorldMock
      .mockResolvedValueOnce({ kind: "follow_up", questions: ["偏好的基调"] })
      .mockResolvedValueOnce({ kind: "plan", plan: PLAN });
    render(<WorldCreationWizard {...props()} />);
    const form = await openQuestionnaire();
    fireEvent.click(within(form).getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));

    const followUp = await screen.findByTestId("world-plan-follow-up");
    expect(planWorldMock.mock.calls[0][1].allow_follow_up).toBe(true);
    fireEvent.change(within(followUp).getByLabelText("偏好的基调"), { target: { value: "轻松" } });
    fireEvent.click(screen.getByRole("button", { name: "回答并继续" }));

    await screen.findByTestId("world-plan-applied");
    const second = planWorldMock.mock.calls[1][1];
    expect(second.follow_ups).toEqual([[{ question: "偏好的基调", answer: "轻松" }]]);
    expect(second.allow_follow_up).toBe(true);
  });

  it("追问次数可设：只设 1 次时，答完第一轮就不再允许追问", async () => {
    planWorldMock
      .mockResolvedValueOnce({ kind: "follow_up", questions: ["偏好的基调"] })
      .mockResolvedValueOnce({ kind: "plan", plan: PLAN });
    render(<WorldCreationWizard {...props()} />);
    const form = await openQuestionnaire();
    expect(within(form).queryByLabelText("最多追问次数")).toBeNull();
    fireEvent.click(within(form).getByRole("checkbox"));
    const rounds = within(form).getByLabelText("最多追问次数") as HTMLInputElement;
    expect(rounds.value).toBe("2");
    fireEvent.change(rounds, { target: { value: "1" } });
    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));

    const followUp = await screen.findByTestId("world-plan-follow-up");
    expect(planWorldMock.mock.calls[0][1]).toMatchObject({ allow_follow_up: true, max_follow_up_rounds: 1 });
    expect(followUp.textContent).toContain("最多 1 次");
    fireEvent.click(screen.getByRole("button", { name: "回答并继续" }));

    await screen.findByTestId("world-plan-applied");
    expect(planWorldMock.mock.calls[1][1].allow_follow_up).toBe(false);
  });

  it("追问次数不设上限：填多少传多少，乱填回到默认", async () => {
    planWorldMock.mockResolvedValue({ kind: "plan", plan: PLAN });
    render(<WorldCreationWizard {...props()} />);
    const form = await openQuestionnaire();
    fireEvent.click(within(form).getByRole("checkbox"));
    const rounds = within(form).getByLabelText("最多追问次数") as HTMLInputElement;
    fireEvent.change(rounds, { target: { value: "0" } });
    fireEvent.blur(rounds);
    expect(rounds.value).toBe("2");

    fireEvent.change(rounds, { target: { value: "12" } });
    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));
    await waitFor(() => expect(planWorldMock).toHaveBeenCalledTimes(1));
    expect(planWorldMock.mock.calls[0][1].max_follow_up_rounds).toBe(12);
  });

  it("跳过追问：不再允许追问，直接生成", async () => {
    planWorldMock
      .mockResolvedValueOnce({ kind: "follow_up", questions: ["时代"] })
      .mockResolvedValueOnce({ kind: "plan", plan: PLAN });
    render(<WorldCreationWizard {...props()} />);
    const form = await openQuestionnaire();
    fireEvent.click(within(form).getByRole("checkbox"));
    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));
    await screen.findByTestId("world-plan-follow-up");
    fireEvent.click(screen.getByRole("button", { name: "跳过追问，直接生成" }));

    await screen.findByTestId("world-plan-applied");
    expect(planWorldMock.mock.calls[1][1].allow_follow_up).toBe(false);
  });

  it("生成失败时错误留在问卷里，可以重试", async () => {
    planWorldMock.mockRejectedValueOnce("world plan model failed: timeout");
    render(<WorldCreationWizard {...props()} />);
    await openQuestionnaire();
    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));
    expect((await screen.findByRole("alert")).textContent).toBe("模型调用失败：timeout");
    expect(screen.getByRole("button", { name: "生成世界方案" })).toBeTruthy();
  });

  it("错误说明把英文前缀换成中文", () => {
    expect(explainPlanError("world plan model failed: card role not configured: set X")).toContain(
      "角色卡通道未配置",
    );
    expect(explainPlanError("world plan rejected: characters 为空")).toBe(
      "世界方案未通过校验：characters 为空",
    );
    expect(explainPlanError("boom")).toBe("生成世界方案失败：boom");
  });
});

describe("第 2 步：新建角色入口", () => {
  async function toCastStep(extra: Partial<React.ComponentProps<typeof WorldCreationWizard>>) {
    const view = render(<WorldCreationWizard {...props(extra)} />);
    fireEvent.change(await screen.findByLabelText("世界名称"), { target: { value: "雾港" } });
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("选择要加入的角色");
    return view;
  }

  it("没有 onCreateCharacter 时不显示新建入口", async () => {
    await toCastStep({});
    expect(screen.queryByRole("button", { name: "新建角色" })).toBeNull();
    expect(screen.queryByRole("button", { name: "AI 生成角色" })).toBeNull();
  });

  it("新建与 AI 生成入口把请求交给外层", async () => {
    const onCreateCharacter = vi.fn();
    await toCastStep({ onCreateCharacter });
    fireEvent.click(screen.getByRole("button", { name: "新建角色" }));
    fireEvent.click(screen.getByRole("button", { name: "AI 生成角色" }));
    fireEvent.click(screen.getByRole("button", { name: "AI 生成玩家角色" }));
    expect(onCreateCharacter.mock.calls.map((call) => call[0])).toEqual([
      { mode: "manual" },
      { mode: "generate", kind: "character" },
      { mode: "generate", kind: "user" },
    ]);
  });

  it("回来后清单刷新，新建的角色自动勾选，新玩家卡设为玩家", async () => {
    const onCreateCharacter = vi.fn();
    const view = await toCastStep({ onCreateCharacter });
    fireEvent.click(screen.getByRole("button", { name: "新建角色" }));

    getStartupInfoMock.mockResolvedValue({
      ...STARTUP,
      user_cards: [...STARTUP.user_cards, { character_id: "user_2", name: "新玩家", species: "human", active: true }],
      characters: [...STARTUP.characters, { character_id: "char_2", name: "新角色", species: "elf", active: true }],
    });
    view.rerender(<WorldCreationWizard {...props({ onCreateCharacter, refreshToken: 1 })} />);
    await screen.findByText("加入角色 · 已选 1");
    expect(screen.getByRole("button", { name: /^新角色/ })).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("世界设定与场景");
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));
    await waitFor(() => expect(startChatMock).toHaveBeenCalledTimes(1));
    expect(startChatMock.mock.calls[0][0]).toMatchObject({ user: "user_2", characters: ["char_2"] });
  });

  it("编辑现有角色回来时，没有新卡就不改勾选", async () => {
    const onEditCharacter = vi.fn();
    const view = await toCastStep({ onEditCharacter });
    fireEvent.click(screen.getByRole("button", { name: "编辑 巡夜人" }));
    expect(onEditCharacter).toHaveBeenCalledWith("char_1");
    view.rerender(<WorldCreationWizard {...props({ onEditCharacter, refreshToken: 1 })} />);
    await waitFor(() => expect(getStartupInfoMock).toHaveBeenCalledTimes(2));
    expect(screen.getByText("加入角色 · 已选 0")).toBeTruthy();
  });

  it("为 AI 角色生成的卡即使改了名字也对上那名角色，并按方案落位", async () => {
    planWorldMock.mockResolvedValue({ kind: "plan", plan: PLAN });
    const onCreateCharacter = vi.fn();
    const view = render(<WorldCreationWizard {...props({ onCreateCharacter })} />);
    await openQuestionnaire();
    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));
    await screen.findByTestId("world-plan-applied");
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("选择要加入的角色");

    fireEvent.click(screen.getByRole("button", { name: "生成灯塔看守" }));
    getStartupInfoMock.mockResolvedValue({
      ...STARTUP,
      characters: [...STARTUP.characters, { character_id: "char_7", name: "老灯塔看守", species: "human", active: true }],
    });
    view.rerender(<WorldCreationWizard {...props({ onCreateCharacter, refreshToken: 1 })} />);
    await screen.findByText("已选用 老灯塔看守");
    expect(screen.getByText("加入角色 · 已选 2")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "生成灯塔看守" })).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("世界设定与场景");
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    // 玩家仍待生成：确认页如实说明。
    expect(screen.getByText(/1 名 AI 角色未生成/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));
    await waitFor(() => expect(startChatMock).toHaveBeenCalledTimes(1));
    expect(startChatMock.mock.calls[0][0]).toMatchObject({
      world_name: "雾港",
      characters: ["char_1@人界:雾港::", "char_7@人界:雾港::"],
    });
    await waitFor(() => expect(saveWorldLorebookMock).toHaveBeenCalledTimes(1));
  });

  it("移除 AI 提议的角色", async () => {
    planWorldMock.mockResolvedValue({ kind: "plan", plan: PLAN });
    render(<WorldCreationWizard {...props({ onCreateCharacter: vi.fn() })} />);
    await openQuestionnaire();
    fireEvent.click(screen.getByRole("button", { name: "生成世界方案" }));
    await screen.findByTestId("world-plan-applied");
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("选择要加入的角色");
    fireEvent.click(screen.getByRole("button", { name: "移除灯塔看守" }));
    expect(screen.getAllByTestId("ai-cast-row")).toHaveLength(2);
  });
});

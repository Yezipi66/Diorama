import { beforeEach, describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { WorldCreationWizard } from "./WorldCreationWizard";

const getStartupInfoMock = vi.fn();
const listSessionsMock = vi.fn();
const startChatMock = vi.fn();
const saveWorldLorebookMock = vi.fn();
const createSceneNodeMock = vi.fn();
const getSceneTreeMock = vi.fn();

/** 只关心 node_id 的树：补建时按它判断哪些节点已经存在。 */
function treeWith(paths: string[]) {
  return {
    nodes: paths.map((path) => ({
      node_id: path,
      level: path.split("/").length,
      name: path.split("/").slice(-1)[0],
      parent_id: null,
      character_ids: [],
      pending_long_term: [],
    })),
    current_path: [],
  };
}

vi.mock("../api", () => ({
  getStartupInfo: () => getStartupInfoMock(),
  getSceneTree: (sessionId?: string | null) => getSceneTreeMock(sessionId),
  listSessions: () => listSessionsMock(),
  startChat: (params: unknown) => startChatMock(params),
  saveWorldLorebook: (sessionId: string, chapters: unknown, reason: string) =>
    saveWorldLorebookMock(sessionId, chapters, reason),
  createSceneNode: (parent: string, name: string, sessionId?: string | null) =>
    createSceneNodeMock(parent, name, sessionId),
}));

const STARTUP = {
  cards_dir: "/cards",
  store: "/store.db",
  user_cards: [
    { character_id: "user_1", name: "玩家", species: "human", active: true },
  ],
  characters: [
    { character_id: "char_1", name: "巡夜人", species: "human", active: true },
  ],
};

function renderWizard(props: Partial<React.ComponentProps<typeof WorldCreationWizard>> = {}) {
  return render(
    <WorldCreationWizard
      open
      onOpenChange={() => {}}
      onEditCharacter={() => {}}
      onCreated={() => {}}
      onOpenLorebook={() => {}}
      {...props}
    />,
  );
}

beforeEach(() => {
  getStartupInfoMock.mockReset();
  listSessionsMock.mockReset();
  startChatMock.mockReset();
  saveWorldLorebookMock.mockReset();
  createSceneNodeMock.mockReset();
  getSceneTreeMock.mockReset();
  getSceneTreeMock.mockResolvedValue(treeWith([]));
  getStartupInfoMock.mockResolvedValue(STARTUP);
  listSessionsMock.mockResolvedValue([
    {
      session_id: "story_00000001",
      title: "世界1",
      turn_count: 0,
      last_user_message_at: null,
      last_reply_at: null,
    },
  ]);
  startChatMock.mockResolvedValue("story_00000099");
  saveWorldLorebookMock.mockResolvedValue(1);
  createSceneNodeMock.mockResolvedValue("map_1");
});

async function toCastStep() {
  fireEvent.change(await screen.findByLabelText("世界名称"), {
    target: { value: "雾港" },
  });
  fireEvent.click(screen.getByRole("button", { name: "下一步" }));
  await screen.findByText("选择要加入的角色");
}

/** 第 2 步选上巡夜人，进到第 3 步。 */
async function toSceneStep(
  withCast = true,
  props: Partial<React.ComponentProps<typeof WorldCreationWizard>> = {},
) {
  renderWizard(props);
  await toCastStep();
  if (withCast) fireEvent.click(screen.getByRole("button", { name: /^巡夜人/ }));
  fireEvent.click(screen.getByRole("button", { name: "下一步" }));
  await screen.findByText("世界设定与场景");
}

/** 按路径定位场景树节点（树里同时有根与新节点，不能只按 testid 取）。 */
function sceneNode(path: string) {
  const element = document.querySelector(
    `[data-testid="wizard-scene-node"][data-id="${path}"]`,
  );
  if (!element) throw new Error(`场景节点 ${path} 不存在`);
  return element as HTMLElement;
}

/** 按路径定位某个节点下的「添加」按钮。 */
function sceneAddButton(path: string) {
  const element = document.querySelector(
    `[data-testid="wizard-scene-add"][data-id="${path}"]`,
  );
  if (!element) throw new Error(`节点 ${path} 的添加按钮不存在`);
  return element as HTMLElement;
}

/**
 * 空树里建 界「仙界」→ 域「瑶池」→ 场「蟠桃园」。
 *
 * 第一级就是界，界由用户命名，与世界标题无关。
 */
function buildTwoLevels() {
  fireEvent.click(screen.getByTestId("wizard-scene-add-first"));
  fireEvent.change(screen.getByPlaceholderText("界名称"), { target: { value: "仙界" } });
  fireEvent.click(screen.getByRole("button", { name: "创建" }));
  fireEvent.click(sceneAddButton("仙界"));
  fireEvent.change(screen.getByPlaceholderText("域名称"), { target: { value: "瑶池" } });
  fireEvent.click(screen.getByRole("button", { name: "创建" }));
  fireEvent.click(sceneAddButton("仙界/瑶池"));
  fireEvent.change(screen.getByPlaceholderText("场名称"), { target: { value: "蟠桃园" } });
  fireEvent.click(screen.getByRole("button", { name: "创建" }));
}

/** 后打开的 Portal 排在 DOM 末尾，最后一个 content 就是当前子编辑器。 */
function activeSubDialog() {
  const contents = document.querySelectorAll('[data-slot="dialog-content"]');
  return contents[contents.length - 1] as HTMLElement | undefined;
}

describe("新建世界四步向导", () => {
  it("四步共用固定尺寸的壳子，内容区独立滚动", async () => {
    renderWizard();
    await screen.findByLabelText("世界名称");
    const shell = document.querySelector('[data-slot="dialog-content"]');
    expect(shell?.className).toContain("sm:h-[min(860px,calc(90dvh-var(--ime-bottom)))]");
    expect(shell?.className).toContain("sm:w-[min(1180px,94vw)]");
    // DialogContent 基础类带 sm:max-w-lg；这里必须是同变体，否则大屏仍被压成窄版。
    expect(shell?.className).toContain("sm:max-w-none");
    expect(shell?.className).not.toContain("sm:max-w-lg");
    expect(shell?.className).toContain("gap-0");
    expect(shell?.className).toContain("p-0");
    expect(shell?.querySelector(".overflow-y-auto")).not.toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("选择要加入的角色");
    expect(document.querySelector('[data-slot="dialog-content"]')?.className).toBe(shell?.className);
  });

  it("两个子编辑器同样用 sm 变体覆盖基础窄版限制", async () => {
    await toSceneStep();

    fireEvent.click(screen.getByRole("button", { name: "编辑世界设定" }));
    expect(activeSubDialog()?.className).toContain("sm:max-w-4xl");
    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "取消" }));
    await waitFor(() =>
      expect(document.querySelectorAll('[data-slot="dialog-content"]').length).toBe(1),
    );

    fireEvent.click(screen.getByRole("button", { name: "编辑场景" }));
    expect(activeSubDialog()?.className).toContain("sm:max-w-4xl");

    // 右上角的 × 与底部「取消」重复，且说不清是保存还是丢弃 —— 编辑器里不该有它。
    expect(
      within(activeSubDialog()!).queryByRole("button", { name: "关闭" }),
    ).toBeNull();
  }, 15000);

  it("重名时禁用下一步，改名后放行", async () => {
    renderWizard();
    const input = await screen.findByLabelText("世界名称");
    fireEvent.change(input, { target: { value: "世界1" } });
    expect(await screen.findByText("已有同名世界。")).toBeTruthy();
    expect(screen.getByRole("button", { name: "下一步" }).hasAttribute("disabled")).toBe(true);

    fireEvent.change(input, { target: { value: "雾港" } });
    await waitFor(() =>
      expect(screen.getByRole("button", { name: "下一步" }).hasAttribute("disabled")).toBe(false),
    );
  });

  it("已完成的步骤高亮并可点击回退", async () => {
    renderWizard();
    await toCastStep();
    const done = screen.getByRole("button", { name: "返回第 1 步：命名" });
    // 完成节点与进度线同为实心前景色，避免半透圆点叠在实心线上发糊。
    const classes = done.className.split(/\s+/);
    expect(classes).toContain("bg-foreground");
    expect(classes.some((c) => c.startsWith("bg-foreground/"))).toBe(false);
    fireEvent.click(done);
    await screen.findByText("为新世界命名");
  });

  it("两列角色行用同一容器结构，首行对齐", async () => {
    renderWizard();
    await toCastStep();
    const playerRow = screen.getByRole("button", { name: /^玩家/ }).parentElement;
    const castRow = screen.getByRole("button", { name: /^巡夜人/ }).parentElement;
    const rowShell = "flex items-center gap-2 rounded-lg border border-border-hairline px-2 py-1.5";
    expect(playerRow?.className).toContain(rowShell);
    expect(castRow?.className).toContain(rowShell);
  });

  it("两列角色名后显示灰色小一号 id，与角色名基线对齐", async () => {
    renderWizard();
    await toCastStep();
    const playerBtn = screen.getByRole("button", { name: /^玩家/ });
    const castBtn = screen.getByRole("button", { name: /^巡夜人/ });
    // 按钮本身垂直居中，内层 wrapper 用 items-baseline 让小字贴角色名底部。
    const playerRow = playerBtn.querySelector("span");
    const castRow = castBtn.querySelector("span");
    expect(playerRow?.className).toContain("items-baseline");
    expect(castRow?.className).toContain("items-baseline");
    expect(screen.getByText("user_1")).toBeTruthy();
    expect(screen.getByText("char_1")).toBeTruthy();
    // 顺序固定为「名字 → id → species」，species 靠 ml-auto 贴到最右。
    const spans = Array.from(castRow?.children ?? []).map((s) => s.textContent);
    expect(spans).toEqual(["巡夜人", "char_1", "human"]);
    const speciesEl = castRow?.lastElementChild as HTMLElement;
    expect(speciesEl.className).toContain("ml-auto");
    // species 垂直居中（self-center 抵消 wrapper 的基线对齐），id 仍走基线。
    expect(speciesEl.className).toContain("self-center");
    expect((castRow?.children[1] as HTMLElement).className).not.toContain("self-center");
  });

  it("窄屏角色两列上下叠放，sm 起恢复两列；名字与 id 可截断不溢出", async () => {
    renderWizard();
    await toCastStep();
    const castBtn = screen.getByRole("button", { name: /^巡夜人/ });
    const grid = castBtn.closest(".grid") as HTMLElement;
    const classes = grid.className.split(/\s+/);
    expect(classes).toContain("grid-cols-1");
    expect(classes).toContain("sm:grid-cols-2");
    expect(classes).not.toContain("grid-cols-2");
    // id 不再 shrink-0：长 id 会把名字挤没并撑出行外。
    const idEl = screen.getByText("char_1");
    expect(idEl.className).toContain("truncate");
    expect(idEl.className).not.toContain("shrink-0");
    expect(castBtn.className).toContain("overflow-hidden");
    // 铅笔按钮不参与收缩。
    expect(screen.getByRole("button", { name: "编辑 巡夜人" }).className).toContain("shrink-0");
  });

  it("窄屏设定与场景两卡上下叠放，按钮行可换行", async () => {
    await toSceneStep();
    const editLore = screen.getByRole("button", { name: "编辑世界设定" });
    const actions = editLore.parentElement as HTMLElement;
    expect(actions.className).toContain("flex-wrap");
    const grid = editLore.closest(".grid") as HTMLElement;
    const classes = grid.className.split(/\s+/);
    expect(classes).toContain("grid-cols-1");
    expect(classes).toContain("sm:grid-cols-2");
    expect(classes).not.toContain("grid-cols-2");
  });

  it("第 2 步只选角色，不出现地点树", async () => {
    renderWizard();
    await toCastStep();
    expect(screen.queryByTestId("wizard-scene-node")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: /^巡夜人/ }));
    expect(screen.queryByTestId("wizard-scene-node")).toBeNull();
  });

  it("没有画地点时场景完全为空：不预置任何节点", async () => {
    renderWizard();
    // 不填世界名，直接往下走：名字交给系统分配。
    fireEvent.click(await screen.findByRole("button", { name: "下一步" }));
    await screen.findByText("选择要加入的角色");
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("世界设定与场景");
    fireEvent.click(screen.getByRole("button", { name: "编辑场景" }));

    expect(await screen.findByText("还没有场景。场景可以留空，需要时再建。")).toBeTruthy();
    // 一个节点都不渲染：不预置「世界」，也不预置世界名根。
    expect(screen.queryByTestId("wizard-scene-node")).toBeNull();
  });

  it("把角色拖到地点上，提交时按落位生成位置、按章写设定集", async () => {
    const onCreated = vi.fn();
    // 角色落位由开局 seed 落成节点：树上已经有界、域、场。
    getSceneTreeMock.mockResolvedValue(
      treeWith(["仙界", "仙界/瑶池", "仙界/瑶池/蟠桃园"]),
    );
    await toSceneStep(true, { onCreated });

    // 场景：雾港 › 码头 › 栈桥，把巡夜人放到栈桥上。
    fireEvent.click(screen.getByRole("button", { name: "编辑场景" }));
    buildTwoLevels();
    fireEvent.click(screen.getByTestId("wizard-cast-chip"));
    fireEvent.click(sceneNode("仙界/瑶池/蟠桃园"));
    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "保存并返回" }));

    expect(screen.getByText("3 个地点，1 名角色已落位")).toBeTruthy();

    // 设定：新增章节 → 新增条目 → 填内容。
    fireEvent.click(screen.getByRole("button", { name: "编辑世界设定" }));
    fireEvent.click(screen.getByRole("button", { name: "新增章节" }));
    fireEvent.change(screen.getByLabelText("章节标题"), { target: { value: "地理" } });
    fireEvent.click(screen.getByRole("button", { name: "新增条目" }));
    fireEvent.change(screen.getByLabelText("内容"), { target: { value: "终年有雾。" } });
    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "保存并返回" }));

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));

    await waitFor(() => expect(startChatMock).toHaveBeenCalledTimes(1));
    expect(startChatMock.mock.calls[0][0]).toMatchObject({
      session: "",
      user: "user_1",
      cards_dir: "/cards",
      world_name: "雾港",
      characters: ["char_1@仙界:瑶池:蟠桃园:"],
    });
    // 角色路径上的节点由开局 seed 落库，不需要再补建。
    expect(createSceneNodeMock).not.toHaveBeenCalled();
    expect(saveWorldLorebookMock).toHaveBeenCalledTimes(1);
    expect(saveWorldLorebookMock.mock.calls[0][1]).toEqual([
      { id: "", title: "地理", entries: [{ id: "", name: "", content: "终年有雾。", keys: [] }] },
    ]);
    // 这条要开两次子编辑器、走完整提交链，单独跑约 4s，并发下会顶到默认 5s 上限。
  }, 15000);

  it("「移出」清的是出场地点，不是把这个角色删掉", async () => {
    await toSceneStep();
    fireEvent.click(screen.getByRole("button", { name: "编辑场景" }));
    buildTwoLevels();
    fireEvent.click(screen.getByTestId("wizard-cast-chip"));
    fireEvent.click(sceneNode("仙界/瑶池/蟠桃园"));
    expect(screen.getByText("场 · 仙界/瑶池/蟠桃园")).toBeTruthy();

    // 移出入作成图标按钮，不能回退成文字链接；语义由图钉斜杠 + 可访问名承担。
    const clearBtn = screen.getByTestId("wizard-cast-clear");
    expect(clearBtn.querySelector("svg")).toBeTruthy();
    expect(within(clearBtn).queryByText("移出")).toBeNull();

    fireEvent.click(clearBtn);
    expect(screen.getByText("待安排")).toBeTruthy();
    // 角色还在出场名单里，只是没有位置。
    expect(screen.getByTestId("wizard-cast-chip")).toBeTruthy();

    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "保存并返回" }));
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));

    await waitFor(() => expect(startChatMock).toHaveBeenCalledTimes(1));
    expect(startChatMock.mock.calls[0][0].characters).toEqual(["char_1"]);
  }, 15000);

  it("移出按钮的按下不冒泡到可拖拽卡片，click 才落得到按钮上", async () => {
    await toSceneStep();
    fireEvent.click(screen.getByRole("button", { name: "编辑场景" }));
    buildTwoLevels();
    fireEvent.click(screen.getByTestId("wizard-cast-chip"));
    fireEvent.click(sceneNode("仙界/瑶池/蟠桃园"));

    // 卡片在 onPointerDown 里 setPointerCapture；一旦按下冒泡到卡片，
    // 后续 click 就会被重定向到卡片，按钮的 onClick 收不到 —— 这正是「图标点了没反应」的根因。
    const chip = screen.getByTestId("wizard-cast-chip");
    const capture = vi.fn();
    Object.defineProperty(chip, "setPointerCapture", { value: capture, configurable: true });

    const clearBtn = screen.getByTestId("wizard-cast-clear");
    fireEvent.pointerDown(clearBtn, { button: 0, pointerId: 1 });
    expect(capture).not.toHaveBeenCalled();

    fireEvent.pointerUp(clearBtn, { button: 0, pointerId: 1 });
    fireEvent.click(clearBtn);
    expect(screen.getByText("待安排")).toBeTruthy();
  }, 15000);

  it("没人站的界在开局后补建", async () => {
    await toSceneStep(false);
    fireEvent.click(screen.getByRole("button", { name: "编辑场景" }));
    fireEvent.click(screen.getByTestId("wizard-scene-add-first"));
    fireEvent.change(screen.getByPlaceholderText("界名称"), {
      target: { value: "天界" },
    });
    fireEvent.click(screen.getByRole("button", { name: "创建" }));
    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "保存并返回" }));

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));

    await waitFor(() => expect(startChatMock).toHaveBeenCalledTimes(1));
    // 开局没有角色位置 = 一个节点都没建；画了界才补（父路径为空 = 新建界）。
    expect(createSceneNodeMock).toHaveBeenCalledTimes(1);
    expect(createSceneNodeMock).toHaveBeenCalledWith("", "天界", "story_00000099");
  }, 15000);

  it("第四层「处」不进 seed，开局后单独补建", async () => {
    // seed 按位置建到「场」为止；「处」只能靠补建。
    getSceneTreeMock.mockResolvedValue(
      treeWith(["仙界", "仙界/瑶池", "仙界/瑶池/蟠桃园"]),
    );
    await toSceneStep();
    fireEvent.click(screen.getByRole("button", { name: "编辑场景" }));
    buildTwoLevels();
    // 在「栈桥」下再建一层「桃树下」，把角色放到最深处。
    fireEvent.click(sceneAddButton("仙界/瑶池/蟠桃园"));
    fireEvent.change(screen.getByPlaceholderText("处名称"), { target: { value: "桃树下" } });
    fireEvent.click(screen.getByRole("button", { name: "创建" }));
    fireEvent.click(screen.getByTestId("wizard-cast-chip"));
    fireEvent.click(sceneNode("仙界/瑶池/蟠桃园/桃树下"));
    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "保存并返回" }));

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));

    await waitFor(() => expect(startChatMock).toHaveBeenCalledTimes(1));
    expect(startChatMock.mock.calls[0][0].characters).toEqual([
      "char_1@仙界:瑶池:蟠桃园:桃树下",
    ]);
    expect(createSceneNodeMock).toHaveBeenCalledWith(
      "仙界/瑶池/蟠桃园",
      "桃树下",
      "story_00000099",
    );
  }, 15000);

  it("跳过场景后提交的角色不带位置", async () => {
    await toSceneStep();
    fireEvent.click(screen.getAllByRole("button", { name: "跳过" })[1]);
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));

    await waitFor(() => expect(startChatMock).toHaveBeenCalledTimes(1));
    expect(startChatMock.mock.calls[0][0].characters).toEqual(["char_1"]);
  }, 15000);

  it("场景编辑器取消后丢弃落位", async () => {
    await toSceneStep();
    fireEvent.click(screen.getByRole("button", { name: "编辑场景" }));
    buildTwoLevels();
    fireEvent.click(screen.getByTestId("wizard-cast-chip"));
    fireEvent.click(sceneNode("仙界/瑶池/蟠桃园"));
    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "取消" }));

    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));

    await waitFor(() => expect(startChatMock).toHaveBeenCalledTimes(1));
    expect(startChatMock.mock.calls[0][0].characters).toEqual(["char_1"]);
  }, 15000);

  it("设定集没有内容时拦截保存，避免后端拒写", async () => {
    await toSceneStep();
    fireEvent.click(screen.getByRole("button", { name: "编辑世界设定" }));
    fireEvent.click(screen.getByRole("button", { name: "新增章节" }));
    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "保存并返回" }));

    // 弹窗没关：内容为空时保存被拦下。
    expect(screen.getByLabelText("章节标题")).toBeTruthy();
    fireEvent.click(within(activeSubDialog()!).getByRole("button", { name: "取消" }));
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    expect(screen.getByText("尚未写设定")).toBeTruthy();
  });

  it("提交前复查重名：编辑期间被占用则停在第 1 步，不落盘", async () => {
    listSessionsMock
      .mockResolvedValueOnce([
        {
          session_id: "story_00000001",
          title: "世界1",
          turn_count: 0,
          last_user_message_at: null,
          last_reply_at: null,
        },
      ])
      .mockResolvedValueOnce([
        {
          session_id: "story_00000002",
          title: "雾港",
          turn_count: 0,
          last_user_message_at: null,
          last_reply_at: null,
        },
      ]);
    renderWizard();
    await toCastStep();
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("世界设定与场景");
    fireEvent.click(screen.getByRole("button", { name: "下一步" }));
    await screen.findByText("确认并创建");
    fireEvent.click(screen.getByRole("button", { name: "创建世界" }));

    await screen.findByText("为新世界命名");
    expect(startChatMock).not.toHaveBeenCalled();
  });

  it("关闭后草稿丢弃：再次打开从空名字开始", async () => {
    const { rerender } = renderWizard();
    const input = await screen.findByLabelText("世界名称");
    fireEvent.change(input, { target: { value: "雾港" } });
    expect((input as HTMLInputElement).value).toBe("雾港");

    const props = {
      open: false,
      onOpenChange: () => {},
      onEditCharacter: () => {},
      onCreated: () => {},
      onOpenLorebook: () => {},
    };
    rerender(<WorldCreationWizard {...props} />);
    rerender(<WorldCreationWizard {...props} open />);
    await waitFor(() =>
      expect((screen.getByLabelText("世界名称") as HTMLInputElement).value).toBe(""),
    );
  });
});
